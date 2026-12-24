//! Desktop-window confirmation gate for destructive control actions.

use std::{sync::Mutex, time::Duration};

use colink_control::ErrorCode;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::server::ControlError;
use crate::{shell, sync::MutexExt};

pub const CONFIRM_REQUESTED_EVENT: &str = "control-confirm-requested";
pub const CONFIRM_CLOSED_EVENT: &str = "control-confirm-closed";
/// Strictly shorter than the CLI's 120-second HTTP read timeout.
pub const DEFAULT_CONFIRM_TIMEOUT: Duration = Duration::from_secs(100);

const MSG_ALREADY_WAITING: &str = "another confirmation is already waiting in CoLink Desktop";
const MSG_DECLINED: &str = "declined in CoLink Desktop";
const MSG_TIMEOUT: &str = "no answer in CoLink Desktop within 100 seconds";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequestEvent {
    pub id: String,
    pub action: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmClosedEvent {
    pub id: String,
}

struct PendingConfirm {
    id: String,
    sender: oneshot::Sender<bool>,
}

#[derive(Default)]
pub struct ConfirmBroker {
    pending: Mutex<Option<PendingConfirm>>,
}

impl ConfirmBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn request(
        &self,
        app: &AppHandle,
        action: &str,
        subject: &str,
    ) -> Result<(), ControlError> {
        let app_handle = app.clone();
        let close_handle = app.clone();
        self.request_with(
            action,
            subject,
            DEFAULT_CONFIRM_TIMEOUT,
            move |event| {
                let _ = shell::show_main_window(&app_handle, None);
                let _ = app_handle.emit(CONFIRM_REQUESTED_EVENT, event);
            },
            move |event| {
                let _ = close_handle.emit(CONFIRM_CLOSED_EVENT, event);
            },
        )
        .await
    }

    async fn request_with(
        &self,
        action: &str,
        subject: &str,
        timeout: Duration,
        on_request: impl FnOnce(ConfirmRequestEvent),
        on_close: impl FnOnce(ConfirmClosedEvent),
    ) -> Result<(), ControlError> {
        let id = Uuid::new_v4().to_string();
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self.pending.lock_unpoisoned();
            if pending.is_some() {
                return Err(ControlError::new(ErrorCode::Declined, MSG_ALREADY_WAITING));
            }
            *pending = Some(PendingConfirm { id: id.clone(), sender });
        }
        // Runs on accept, decline, timeout, and caller cancellation (future drop).
        let mut guard = PendingGuard {
            pending: &self.pending,
            id: id.clone(),
            on_close: Some(on_close),
            accepted: false,
        };

        on_request(ConfirmRequestEvent {
            id,
            action: action.to_string(),
            subject: subject.to_string(),
        });

        let result = match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(true)) => {
                guard.accepted = true;
                Ok(())
            }
            Ok(Ok(false)) | Ok(Err(_)) => Err(ControlError::new(ErrorCode::Declined, MSG_DECLINED)),
            Err(_) => Err(ControlError::new(ErrorCode::Declined, MSG_TIMEOUT)),
        };

        drop(guard);
        result
    }

    pub fn respond(&self, id: &str, accept: bool) {
        let pending = {
            let mut slot = self.pending.lock_unpoisoned();
            if slot.as_ref().is_some_and(|item| item.id == id) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(pending) = pending {
            let _ = pending.sender.send(accept);
        }
    }

    #[cfg(test)]
    fn is_pending(&self) -> bool {
        self.pending.lock_unpoisoned().is_some()
    }
}

struct PendingGuard<'a, F: FnOnce(ConfirmClosedEvent)> {
    pending: &'a Mutex<Option<PendingConfirm>>,
    id: String,
    on_close: Option<F>,
    accepted: bool,
}

impl<F: FnOnce(ConfirmClosedEvent)> Drop for PendingGuard<'_, F> {
    fn drop(&mut self) {
        {
            let mut pending = self.pending.lock_unpoisoned();
            if pending.as_ref().is_some_and(|item| item.id == self.id) {
                *pending = None;
            }
        }
        if !self.accepted {
            if let Some(on_close) = self.on_close.take() {
                on_close(ConfirmClosedEvent { id: self.id.clone() });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn accepts_and_clears_pending_request() {
        let broker = Arc::new(ConfirmBroker::new());
        let broker_task = broker.clone();
        let (id_tx, id_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            broker_task
                .request_with(
                    "notes.delete",
                    "Plan",
                    Duration::from_secs(2),
                    |event| {
                        assert_eq!(event.action, "notes.delete");
                        assert_eq!(event.subject, "Plan");
                        let _ = id_tx.send(event.id);
                    },
                    |_| panic!("close event should not fire on accept"),
                )
                .await
        });

        let id = id_rx.await.unwrap();
        assert!(broker.is_pending());
        broker.respond(&id, true);
        assert!(task.await.unwrap().is_ok());
        assert!(!broker.is_pending());
    }

    #[tokio::test]
    async fn rejects_and_emits_close_event() {
        let broker = Arc::new(ConfirmBroker::new());
        let broker_task = broker.clone();
        let (id_tx, id_rx) = oneshot::channel();
        let (closed_tx, closed_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            broker_task
                .request_with(
                    "notes.delete",
                    "Plan",
                    Duration::from_secs(2),
                    |event| {
                        let _ = id_tx.send(event.id);
                    },
                    |event| {
                        let _ = closed_tx.send(event.id);
                    },
                )
                .await
        });

        let id = id_rx.await.unwrap();
        broker.respond(&id, false);
        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.code, ErrorCode::Declined);
        assert_eq!(error.message, MSG_DECLINED);
        assert_eq!(closed_rx.await.unwrap(), id);
        assert!(!broker.is_pending());
    }

    #[tokio::test]
    async fn timeout_cleans_up_and_emits_close_event() {
        let broker = ConfirmBroker::new();
        let mut requested_id = None;
        let mut closed_id = None;
        let error = broker
            .request_with(
                "notes.delete",
                "Old",
                Duration::from_millis(30),
                |event| requested_id = Some(event.id),
                |event| closed_id = Some(event.id),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Declined);
        assert_eq!(error.message, MSG_TIMEOUT);
        assert!(requested_id.is_some());
        assert_eq!(closed_id, requested_id);
        assert!(!broker.is_pending());
    }

    #[tokio::test]
    async fn second_concurrent_request_is_declined_immediately() {
        let broker = Arc::new(ConfirmBroker::new());
        let broker_task = broker.clone();
        let (id_tx, id_rx) = oneshot::channel();
        let first = tokio::spawn(async move {
            broker_task
                .request_with(
                    "notes.delete",
                    "First",
                    Duration::from_secs(2),
                    |event| {
                        let _ = id_tx.send(event.id);
                    },
                    |_| {},
                )
                .await
        });

        let id = id_rx.await.unwrap();
        let second_error = broker
            .request_with(
                "notes.delete",
                "Second",
                Duration::from_secs(2),
                |_| panic!("second request must not emit requested event"),
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(second_error.code, ErrorCode::Declined);
        assert_eq!(second_error.message, MSG_ALREADY_WAITING);

        broker.respond(&id, true);
        assert!(first.await.unwrap().is_ok());
    }

    #[test]
    fn respond_for_unknown_id_is_a_noop() {
        let broker = ConfirmBroker::new();
        broker.respond("missing", true);
        assert!(!broker.is_pending());
    }

    #[tokio::test]
    async fn dropped_request_cleans_up_emits_close_and_allows_next_request() {
        let broker = Arc::new(ConfirmBroker::new());
        let first_broker = broker.clone();
        let (first_id_tx, first_id_rx) = oneshot::channel();
        let (closed_tx, closed_rx) = oneshot::channel();
        let first = tokio::spawn(async move {
            first_broker
                .request_with(
                    "notes.delete",
                    "Aborted",
                    Duration::from_secs(10),
                    |event| {
                        let _ = first_id_tx.send(event.id);
                    },
                    |event| {
                        let _ = closed_tx.send(event.id);
                    },
                )
                .await
        });

        let first_id = first_id_rx.await.unwrap();
        assert!(broker.is_pending());
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(!broker.is_pending());
        assert_eq!(closed_rx.await.unwrap(), first_id);

        let second_broker = broker.clone();
        let (second_id_tx, second_id_rx) = oneshot::channel();
        let second = tokio::spawn(async move {
            second_broker
                .request_with(
                    "notes.delete",
                    "Next",
                    Duration::from_secs(2),
                    |event| {
                        let _ = second_id_tx.send(event.id);
                    },
                    |_| panic!("close event should not fire on accept"),
                )
                .await
        });

        let second_id = second_id_rx.await.unwrap();
        assert!(broker.is_pending());
        broker.respond(&second_id, true);
        assert!(second.await.unwrap().is_ok());
        assert!(!broker.is_pending());
    }
}
