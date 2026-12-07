use crate::{
    error::{AppError, AppResult},
    i18n::{self, TextKey},
    network::{cloud::CloudConnectionManager, lan::LanManager},
    protocol::BusinessEnvelope,
    store::db::Database,
};

#[derive(Clone)]
pub struct TransportManager {
    database: Database,
    lan: LanManager,
    cloud: CloudConnectionManager,
    developer: crate::developer::DeveloperState,
}

impl TransportManager {
    pub fn new(
        database: Database,
        lan: LanManager,
        cloud: CloudConnectionManager,
        developer: crate::developer::DeveloperState,
    ) -> Self {
        Self {
            database,
            lan,
            cloud,
            developer,
        }
    }

    pub async fn send(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
        envelope_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppResult<String> {
        let traffic_started = crate::developer::traffic_enabled().then(std::time::Instant::now);
        let serialized = traffic_started.and_then(|_| serde_json::to_string(&message).ok());
        let size = serialized.as_ref().map_or(0, |value| value.len() as i64);
        let body = serialized.clone();
        let kind = traffic_started
            .map(|_| message.message_type.clone())
            .unwrap_or_default();
        let route_override = self.developer.message_route(device_id);
        if route_override != crate::developer::MessageRouteOverride::RelayOnly
            && self.lan.is_available(device_id)
        {
            match self
                .lan
                .send(
                    device_id,
                    message.clone(),
                    envelope_id.clone(),
                    correlation_id.clone(),
                )
                .await
            {
                Ok(()) => {
                    self.record_message(device_id, &kind, "lan", "ok", size, traffic_started, body.clone());
                    return Ok("lan".to_string());
                }
                Err(error) => {
                    self.record_message(device_id, &kind, "lan", "failed", size, traffic_started, body.clone());
                    if route_override == crate::developer::MessageRouteOverride::LanOnly {
                        return Err(error);
                    }
                    tracing::warn!(%device_id, %error, "lan send failed; trying cloud fallback");
                }
            }
        }

        if route_override != crate::developer::MessageRouteOverride::LanOnly
            && self.cloud.is_connected()
        {
            self.cloud.ensure_business_compatible(device_id)?;
            match self.cloud.send_relay(device_id, message, envelope_id, correlation_id) {
                Ok(()) => {
                    self.record_message(device_id, &kind, "relay", "ok", size, traffic_started, body);
                    return Ok("cloud".to_string());
                }
                Err(error) => {
                    self.record_message(device_id, &kind, "relay", "failed", size, traffic_started, body);
                    return Err(error);
                }
            }
        }

        self.record_message(device_id, &kind, "none", "failed", size, traffic_started, body);
        Err(AppError::localized(
            self.user_text(TextKey::DeviceNotConnected),
        ))
    }

    #[allow(dead_code)]
    pub async fn send_lan_only(
        &self,
        device_id: &str,
        message: BusinessEnvelope,
    ) -> AppResult<String> {
        if self.lan.is_available(device_id) {
            self.lan.send(device_id, message, None, None).await?;
            return Ok("lan".to_string());
        }

        Err(AppError::localized(
            self.user_text(TextKey::DeviceNotConnected),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_message(
        &self,
        device_id: &str,
        kind: &str,
        route: &str,
        status: &str,
        size_bytes: i64,
        started: Option<std::time::Instant>,
        body: Option<String>,
    ) {
        let Some(started) = started else { return };
        crate::developer::record_traffic(crate::developer::TrafficEvent {
            created_at: crate::models::unix_now_millis(), direction: "out".into(),
            category: match route { "lan" => "lan", "relay" | "cloud" => "cloud", _ => "other" }.into(), peer_device_id: Some(device_id.to_string()),
            route: Some(route.to_string()), kind: kind.to_string(), size_bytes,
            status: status.to_string(), duration_ms: started.elapsed().as_millis() as i64,
            detail: "{}".into(), body, ..Default::default()
        });
    }

    fn user_text(&self, key: TextKey) -> String {
        let language = self
            .database
            .load_settings()
            .ok()
            .flatten()
            .map(|settings| settings.language)
            .unwrap_or_else(i18n::default_language_code);
        i18n::text(&language, key).to_string()
    }
}
