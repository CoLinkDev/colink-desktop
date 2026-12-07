use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataRoute {
    Lan,
    Tunnel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteAvailability {
    pub lan: bool,
    pub tunnel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteFailure {
    Retry { route: DataRoute, delay: Duration },
    Exhausted,
}

const RETRY_BACKOFF_MS: [u64; 7] = [250, 500, 1_000, 2_000, 4_000, 8_000, 16_000];

#[derive(Debug, Clone)]
pub struct RouteSelector {
    available: RouteAvailability,
    tunnel_disabled: bool,
    last_failed: Option<DataRoute>,
    current: Option<DataRoute>,
    attempts: u32,
    consecutive_retries: u32,
    last_progress_at_ms: i64,
    max_attempts: u32,
    progress_timeout: Duration,
    active_tunnel_id: Option<Uuid>,
}

impl RouteSelector {
    pub fn new(available: RouteAvailability, now_ms: i64) -> Self {
        Self {
            available,
            tunnel_disabled: false,
            last_failed: None,
            current: None,
            attempts: 0,
            consecutive_retries: 0,
            last_progress_at_ms: now_ms,
            max_attempts: 8,
            progress_timeout: Duration::from_secs(60),
            active_tunnel_id: None,
        }
    }

    pub fn select(&mut self, now_ms: i64) -> Result<DataRoute, RouteFailure> {
        if self.exhausted(now_ms) {
            return Err(RouteFailure::Exhausted);
        }
        let route = self.next_route()?;
        self.attempts += 1;
        self.current = Some(route);
        Ok(route)
    }

    pub fn failed(&mut self, route: DataRoute, now_ms: i64) -> RouteFailure {
        self.last_failed = Some(route);
        self.current = None;
        if self.exhausted(now_ms) {
            return RouteFailure::Exhausted;
        }
        match self.next_route() {
            Ok(next_route) => {
                let delay = if next_route == route {
                    let delay = self.retry_delay();
                    self.consecutive_retries = self.consecutive_retries.saturating_add(1);
                    delay
                } else {
                    self.consecutive_retries = 0;
                    Duration::ZERO
                };
                RouteFailure::Retry {
                    route: next_route,
                    delay,
                }
            }
            Err(_) => RouteFailure::Exhausted,
        }
    }

    pub fn update_availability(&mut self, mut available: RouteAvailability) {
        if self.tunnel_disabled {
            available.tunnel = false;
        }
        self.available = available;
    }

    #[cfg(test)]
    pub fn update_lan_availability(&mut self, available: bool) {
        self.available.lan = available;
    }

    pub fn disable_tunnel(&mut self) {
        self.tunnel_disabled = true;
        self.available.tunnel = false;
    }

    pub fn no_progress_remaining(&self, now_ms: i64) -> Duration {
        self.progress_timeout.saturating_sub(Duration::from_millis(
            now_ms.saturating_sub(self.last_progress_at_ms).max(0) as u64,
        ))
    }

    pub fn progress(&mut self, now_ms: i64) {
        self.last_progress_at_ms = now_ms;
        self.consecutive_retries = 0;
    }

    pub fn defer_quota_wait(&mut self, duration: Duration) {
        self.attempts = self.attempts.saturating_sub(1);
        self.last_progress_at_ms = self
            .last_progress_at_ms
            .saturating_add(duration.as_millis() as i64);
    }

    pub fn extend_for_quota_wait(&mut self, duration: Duration) {
        self.last_progress_at_ms = self
            .last_progress_at_ms
            .saturating_add(duration.as_millis() as i64);
    }

    pub fn resume_after_quota_wait(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
    }

    pub fn replace_tunnel(&mut self, tunnel_id: Uuid) -> Option<Uuid> {
        self.current = Some(DataRoute::Tunnel);
        self.active_tunnel_id.replace(tunnel_id)
    }

    #[cfg(test)]
    pub fn is_current_tunnel(&self, tunnel_id: Uuid) -> bool {
        self.active_tunnel_id == Some(tunnel_id)
    }

    #[cfg(test)]
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    #[cfg(test)]
    pub fn last_failed(&self) -> Option<DataRoute> {
        self.last_failed
    }

    fn next_route(&self) -> Result<DataRoute, RouteFailure> {
        if self.available.lan && self.last_failed != Some(DataRoute::Lan) {
            Ok(DataRoute::Lan)
        } else if self.available.tunnel {
            Ok(DataRoute::Tunnel)
        } else if self.available.lan {
            Ok(DataRoute::Lan)
        } else {
            Err(RouteFailure::Exhausted)
        }
    }

    fn retry_delay(&self) -> Duration {
        let index = self
            .consecutive_retries
            .min(RETRY_BACKOFF_MS.len().saturating_sub(1) as u32) as usize;
        Duration::from_millis(RETRY_BACKOFF_MS[index])
    }

    fn exhausted(&self, now_ms: i64) -> bool {
        self.attempts >= self.max_attempts
            || now_ms.saturating_sub(self.last_progress_at_ms)
                >= self.progress_timeout.as_millis() as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectedProtocol {
    V2,
    V3,
    V4,
    Unavailable,
}

pub fn select_protocol(
    local_version: &str,
    peer_version: Option<&str>,
    route_available: bool,
    single_file: bool,
) -> SelectedProtocol {
    let Some(peer) = peer_version else {
        return if single_file {
            SelectedProtocol::V2
        } else {
            SelectedProtocol::Unavailable
        };
    };
    let (Some(local), Some(peer)) = (parse_version(local_version), parse_version(peer)) else {
        return SelectedProtocol::Unavailable;
    };
    if local.0 != peer.0 {
        return SelectedProtocol::Unavailable;
    }
    let effective = local.min(peer);
    if effective >= (1, 19, 0) && route_available {
        SelectedProtocol::V4
    } else if single_file && effective >= (1, 15, 0) {
        SelectedProtocol::V3
    } else if single_file {
        SelectedProtocol::V2
    } else {
        SelectedProtocol::Unavailable
    }
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let mut components = version.split('.');
    let major = components.next()?.parse().ok()?;
    let minor = components.next()?.parse().ok()?;
    let patch = components.next()?.parse().ok()?;
    if components.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_selection_matches_the_normative_table() {
        assert_eq!(
            select_protocol("1.19.0", Some("1.19.0"), true, false),
            SelectedProtocol::V4
        );
        assert_eq!(
            select_protocol("1.19.0", Some("1.19.0"), false, true),
            SelectedProtocol::V3
        );
        assert_eq!(
            select_protocol("1.19.0", Some("1.18.9"), true, true),
            SelectedProtocol::V3
        );
        assert_eq!(
            select_protocol("1.19.0", Some("1.14.9"), true, true),
            SelectedProtocol::V2
        );
        assert_eq!(
            select_protocol("1.19.0", Some("1.18.9"), true, false),
            SelectedProtocol::Unavailable
        );
        assert_eq!(
            select_protocol("1.19.0", Some("1.14.9"), true, false),
            SelectedProtocol::Unavailable
        );
        assert_eq!(
            select_protocol("1.19.0", None, true, true),
            SelectedProtocol::V2
        );
        assert_eq!(
            select_protocol("1.19.0", Some("2.19.0"), true, true),
            SelectedProtocol::Unavailable
        );
        assert_eq!(
            select_protocol("1.19.0", None, true, false),
            SelectedProtocol::Unavailable
        );
        assert_eq!(
            select_protocol("invalid", Some("1.19.0"), true, true),
            SelectedProtocol::Unavailable
        );
    }

    #[test]
    fn lan_failure_uses_tunnel_then_reconsiders_lan() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: true,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Lan));
        assert_eq!(
            selector.failed(DataRoute::Lan, 1),
            RouteFailure::Retry {
                route: DataRoute::Tunnel,
                delay: Duration::ZERO,
            }
        );
        assert_eq!(selector.last_failed(), Some(DataRoute::Lan));
        assert_eq!(selector.select(1), Ok(DataRoute::Tunnel));
        selector.progress(2);
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 3),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::ZERO,
            }
        );
        assert_eq!(selector.select(3), Ok(DataRoute::Lan));
    }

    #[test]
    fn lone_lan_is_retried_with_backoff() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: true,
                tunnel: false,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Lan));
        assert_eq!(
            selector.failed(DataRoute::Lan, 1),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::from_millis(250),
            }
        );
        assert_eq!(selector.select(251), Ok(DataRoute::Lan));
        assert_eq!(
            selector.failed(DataRoute::Lan, 252),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::from_millis(500),
            }
        );
        assert_eq!(selector.select(752), Ok(DataRoute::Lan));
        assert_eq!(
            selector.failed(DataRoute::Lan, 753),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::from_millis(1_000),
            }
        );
    }

    #[test]
    fn progress_resets_same_route_backoff() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: false,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Tunnel));
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 1),
            RouteFailure::Retry {
                route: DataRoute::Tunnel,
                delay: Duration::from_millis(250),
            }
        );
        assert_eq!(selector.select(251), Ok(DataRoute::Tunnel));
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 252),
            RouteFailure::Retry {
                route: DataRoute::Tunnel,
                delay: Duration::from_millis(500),
            }
        );
        assert_eq!(selector.select(752), Ok(DataRoute::Tunnel));
        selector.progress(753);
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 754),
            RouteFailure::Retry {
                route: DataRoute::Tunnel,
                delay: Duration::from_millis(250),
            }
        );
    }

    #[test]
    fn lan_availability_is_rederived_before_selection() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: false,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Tunnel));
        selector.update_lan_availability(true);
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 1),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::ZERO,
            }
        );
    }

    #[test]
    fn non_retryable_tunnel_failure_uses_newly_available_lan() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: false,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Tunnel));
        selector.update_lan_availability(true);
        selector.disable_tunnel();
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 1),
            RouteFailure::Retry {
                route: DataRoute::Lan,
                delay: Duration::ZERO,
            }
        );
    }

    #[test]
    fn routes_are_serial_and_share_one_recovery_budget() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: false,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Tunnel));
        for (attempt, delay) in [250, 500, 1_000, 2_000, 4_000, 8_000, 16_000]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                selector.failed(DataRoute::Tunnel, attempt as i64),
                RouteFailure::Retry {
                    route: DataRoute::Tunnel,
                    delay: Duration::from_millis(delay),
                }
            );
            assert_eq!(selector.select(attempt as i64), Ok(DataRoute::Tunnel));
        }
        assert_eq!(
            selector.failed(DataRoute::Tunnel, 8),
            RouteFailure::Exhausted
        );
        assert_eq!(selector.attempts(), 8);
    }

    #[test]
    fn no_progress_timeout_exhausts_across_attempts() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: true,
                tunnel: true,
            },
            0,
        );
        assert_eq!(selector.select(0), Ok(DataRoute::Lan));
        assert_eq!(
            selector.no_progress_remaining(59_999),
            Duration::from_millis(1)
        );
        assert_eq!(selector.no_progress_remaining(60_000), Duration::ZERO);
        assert_eq!(
            selector.failed(DataRoute::Lan, 60_000),
            RouteFailure::Exhausted
        );
    }

    #[test]
    fn newest_tunnel_replaces_previous_tunnel() {
        let mut selector = RouteSelector::new(
            RouteAvailability {
                lan: false,
                tunnel: true,
            },
            0,
        );
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        assert_eq!(selector.replace_tunnel(first), None);
        assert_eq!(selector.replace_tunnel(second), Some(first));
        assert!(!selector.is_current_tunnel(first));
        assert!(selector.is_current_tunnel(second));
    }
}
