use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;
use uuid::Uuid;

pub const DELIVERY_DEADLINE_MS: i64 = 120_000;
pub const TOMBSTONE_RETENTION_MS: i64 = 120_000;
const RETRY_DELAYS_MS: [i64; 5] = [2_000, 4_000, 8_000, 16_000, 30_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Sender,
    Receiver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Offered,
    Pending,
    Waiting,
    ConnectingLan,
    ConnectingTunnel,
    Transferring,
    Serving,
    Publishing,
    Finalizing,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    Ordered,
    Cancel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReliableMessage {
    pub message_type: String,
    pub session_id: Uuid,
    pub message_id: Uuid,
    pub payload: Value,
    pub envelope_id: Uuid,
    pub correlation_id: Option<String>,
}

impl ReliableMessage {
    pub fn new(
        message_type: impl Into<String>,
        session_id: Uuid,
        payload: Value,
        correlation_id: Option<String>,
    ) -> Self {
        Self {
            message_type: message_type.into(),
            session_id,
            message_id: Uuid::new_v4(),
            payload,
            envelope_id: Uuid::new_v4(),
            correlation_id,
        }
    }

    pub fn lane(&self) -> Lane {
        if self.message_type == "file.v4.cancel" {
            Lane::Cancel
        } else {
            Lane::Ordered
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeliveryAction {
    Send(ReliableMessage),
    DeliveryExpired { message: ReliableMessage },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptOutcome {
    Matched,
    UnknownSession,
    Unmatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundDisposition {
    Process,
    Duplicate,
    UnknownSession,
    WrongPeer,
}

#[derive(Debug, Clone)]
struct PendingDelivery {
    message: ReliableMessage,
    first_sent_at: i64,
    next_send_at: i64,
    retransmit_until: Option<i64>,
    delivery_deadline_enabled: bool,
    attempts: usize,
}

impl PendingDelivery {
    fn new(message: ReliableMessage, now_ms: i64) -> Self {
        let delivery_deadline_enabled = message.message_type != "file.v4.route";
        Self {
            message,
            first_sent_at: now_ms,
            next_send_at: now_ms,
            retransmit_until: None,
            delivery_deadline_enabled,
            attempts: 0,
        }
    }

    fn next_delay(&self) -> i64 {
        RETRY_DELAYS_MS[self
            .attempts
            .saturating_sub(1)
            .min(RETRY_DELAYS_MS.len() - 1)]
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryEngine {
    pub session_id: Uuid,
    pub peer_device_id: String,
    _side: Side,
    pub phase: Phase,
    pending: HashMap<Lane, PendingDelivery>,
    queued: VecDeque<ReliableMessage>,
    received_message_ids: HashSet<Uuid>,
    completed_retries: u32,
    terminal_at: Option<i64>,
}

impl DeliveryEngine {
    pub fn new(
        session_id: Uuid,
        peer_device_id: impl Into<String>,
        side: Side,
        phase: Phase,
    ) -> Self {
        Self {
            session_id,
            peer_device_id: peer_device_id.into(),
            _side: side,
            phase,
            pending: HashMap::new(),
            queued: VecDeque::new(),
            received_message_ids: HashSet::new(),
            completed_retries: 0,
            terminal_at: None,
        }
    }

    pub fn queue(&mut self, message: ReliableMessage, now_ms: i64) -> Result<(), &'static str> {
        if self.phase == Phase::Terminal {
            return Err("session is terminal");
        }
        if message.session_id != self.session_id {
            return Err("message belongs to a different session");
        }
        let lane = message.lane();
        if lane == Lane::Ordered && self.pending.contains_key(&Lane::Ordered) {
            self.queued.push_back(message);
            return Ok(());
        }
        if self.pending.contains_key(&lane) {
            return Err("a message is already in flight in this lane");
        }
        self.pending
            .insert(lane, PendingDelivery::new(message, now_ms));
        Ok(())
    }

    pub fn tick(&mut self, now_ms: i64) -> Vec<DeliveryAction> {
        let mut actions = Vec::new();
        let lanes = self.pending.keys().copied().collect::<Vec<_>>();
        for lane in lanes {
            let Some(pending) = self.pending.get_mut(&lane) else {
                continue;
            };
            if pending.delivery_deadline_enabled
                && now_ms.saturating_sub(pending.first_sent_at) >= DELIVERY_DEADLINE_MS
            {
                let pending = self.pending.remove(&lane).expect("pending lane exists");
                self.completed_retries = self
                    .completed_retries
                    .saturating_add(pending.attempts.saturating_sub(1) as u32);
                actions.push(DeliveryAction::DeliveryExpired {
                    message: pending.message,
                });
                continue;
            }
            if pending
                .retransmit_until
                .is_some_and(|deadline| now_ms >= deadline)
                || now_ms < pending.next_send_at
            {
                continue;
            }
            pending.attempts += 1;
            pending.next_send_at = now_ms.saturating_add(pending.next_delay());
            actions.push(DeliveryAction::Send(pending.message.clone()));
        }
        actions
    }

    pub fn receive_receipt(
        &mut self,
        message_id: Uuid,
        unknown_session: bool,
        now_ms: i64,
    ) -> ReceiptOutcome {
        let matched_lane = self.pending.iter().find_map(|(lane, pending)| {
            (pending.message.message_id == message_id).then_some(*lane)
        });
        let Some(lane) = matched_lane else {
            return ReceiptOutcome::Unmatched;
        };
        let completed = self
            .pending
            .remove(&lane)
            .expect("matched pending delivery");
        self.completed_retries = self
            .completed_retries
            .saturating_add(completed.attempts.saturating_sub(1) as u32);
        if lane == Lane::Ordered {
            if let Some(next) = self.queued.pop_front() {
                self.pending
                    .insert(Lane::Ordered, PendingDelivery::new(next, now_ms));
            }
        }
        if unknown_session {
            ReceiptOutcome::UnknownSession
        } else {
            ReceiptOutcome::Matched
        }
    }

    pub fn receive_reliable(
        &mut self,
        from_device_id: &str,
        message_id: Uuid,
    ) -> InboundDisposition {
        if from_device_id != self.peer_device_id {
            return InboundDisposition::WrongPeer;
        }
        if !self.received_message_ids.insert(message_id) {
            return InboundDisposition::Duplicate;
        }
        if self.phase == Phase::Terminal {
            return InboundDisposition::Duplicate;
        }
        InboundDisposition::Process
    }

    pub fn configure_route(&mut self, message_id: Uuid, retransmit_until: i64) -> bool {
        let Some(pending) = self.pending.get_mut(&Lane::Ordered) else {
            return false;
        };
        if pending.message.message_id != message_id
            || pending.message.message_type != "file.v4.route"
        {
            return false;
        }
        pending.retransmit_until = Some(retransmit_until);
        true
    }

    pub fn mark_route_paired(&mut self, message_id: Uuid) -> bool {
        let Some(pending) = self.pending.get_mut(&Lane::Ordered) else {
            return false;
        };
        if pending.message.message_id != message_id
            || pending.message.message_type != "file.v4.route"
        {
            return false;
        }
        pending.delivery_deadline_enabled = true;
        true
    }

    pub fn supersede(&mut self, message_id: Uuid, now_ms: i64) -> bool {
        let pending_matches = self.pending.get(&Lane::Ordered).is_some_and(|pending| {
            pending.message.message_id == message_id
                && pending.message.message_type == "file.v4.route"
        });
        if pending_matches {
            let completed = self
                .pending
                .remove(&Lane::Ordered)
                .expect("matched route delivery");
            self.completed_retries = self
                .completed_retries
                .saturating_add(completed.attempts.saturating_sub(1) as u32);
            if let Some(next) = self.queued.pop_front() {
                self.pending
                    .insert(Lane::Ordered, PendingDelivery::new(next, now_ms));
            }
            return true;
        }

        let Some(position) = self.queued.iter().position(|message| {
            message.message_id == message_id && message.message_type == "file.v4.route"
        }) else {
            return false;
        };
        self.queued.remove(position);
        true
    }

    pub fn pending_message_type(&self, message_id: Uuid) -> Option<&str> {
        self.pending
            .values()
            .find(|pending| pending.message.message_id == message_id)
            .map(|pending| pending.message.message_type.as_str())
    }

    #[cfg(test)]
    pub fn pending_message(&self, lane: Lane) -> Option<&ReliableMessage> {
        self.pending.get(&lane).map(|pending| &pending.message)
    }

    #[cfg(test)]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.queued.is_empty()
    }

    pub fn retry_count(&self) -> u32 {
        self.completed_retries.saturating_add(
            self.pending
                .values()
                .map(|pending| pending.attempts.saturating_sub(1) as u32)
                .sum::<u32>(),
        )
    }

    pub fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
    }

    pub fn make_terminal(&mut self, now_ms: i64) {
        self.make_terminal_preserving(now_ms, None);
    }

    pub fn make_terminal_preserving(&mut self, now_ms: i64, preserve_message_type: Option<&str>) {
        let preserved_pending = preserve_message_type.and_then(|message_type| {
            self.pending
                .iter()
                .find_map(|(lane, pending)| {
                    (pending.message.message_type == message_type).then_some(*lane)
                })
                .and_then(|lane| self.pending.remove(&lane).map(|pending| (lane, pending)))
        });
        let preserved_queued = if preserved_pending.is_none() {
            preserve_message_type.and_then(|message_type| {
                self.queued
                    .iter()
                    .position(|message| message.message_type == message_type)
                    .and_then(|index| self.queued.remove(index))
            })
        } else {
            None
        };
        self.phase = Phase::Terminal;
        self.terminal_at = Some(now_ms);
        self.pending.clear();
        self.queued.clear();
        if let Some((lane, pending)) = preserved_pending {
            self.pending.insert(lane, pending);
        } else if let Some(message) = preserved_queued {
            self.pending
                .insert(message.lane(), PendingDelivery::new(message, now_ms));
        }
    }

    pub fn tombstone_expired(&self, now_ms: i64) -> bool {
        self.terminal_at
            .is_some_and(|terminal_at| now_ms.saturating_sub(terminal_at) >= TOMBSTONE_RETENTION_MS)
    }
}

pub fn unknown_session_disposition(known_session: bool, message_type: &str) -> InboundDisposition {
    if known_session || message_type == "file.v4.offer" {
        InboundDisposition::Process
    } else {
        InboundDisposition::UnknownSession
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message(kind: &str, session_id: Uuid) -> ReliableMessage {
        ReliableMessage::new(kind, session_id, json!({"value": 1}), None)
    }

    #[test]
    fn retransmits_with_stable_ids_and_exponential_backoff() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Sender, Phase::Offered);
        let offered = message("file.v4.offer", session_id);
        let message_id = offered.message_id;
        let envelope_id = offered.envelope_id;
        engine.queue(offered, 0).unwrap();

        let sends = [0, 2_000, 6_000, 14_000, 30_000, 60_000];
        for now in sends {
            let actions = engine.tick(now);
            assert_eq!(actions.len(), 1, "expected send at {now}");
            let DeliveryAction::Send(sent) = &actions[0] else {
                panic!("expected send");
            };
            assert_eq!(sent.message_id, message_id);
            assert_eq!(sent.envelope_id, envelope_id);
        }
        assert!(engine.tick(89_999).is_empty());
        assert!(matches!(
            engine.tick(90_000).as_slice(),
            [DeliveryAction::Send(_)]
        ));
    }

    #[test]
    fn terminal_rejects_new_messages_but_finalizing_allows_result() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Receiver, Phase::Finalizing);
        assert!(engine.queue(message("file.v4.result", session_id), 0).is_ok());
        engine.make_terminal(1);
        for kind in ["file.v4.result", "file.v4.route-failed", "file.v4.cancel"] {
            assert!(engine.queue(message(kind, session_id), 2).is_err());
        }
        assert!(!engine.has_pending());
        assert!(engine.tick(2).is_empty());
    }

    #[test]
    fn ordered_lane_is_stop_and_wait_but_cancel_is_exempt() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Sender, Phase::Offered);
        let offer = message("file.v4.offer", session_id);
        let offer_id = offer.message_id;
        let ready = message("file.v4.ready", session_id);
        let ready_id = ready.message_id;
        let cancel = message("file.v4.cancel", session_id);
        engine.queue(offer, 0).unwrap();
        engine.queue(ready, 0).unwrap();
        engine.queue(cancel, 0).unwrap();

        let actions = engine.tick(0);
        assert_eq!(actions.len(), 2);
        assert!(actions.iter().any(|action| matches!(action, DeliveryAction::Send(item) if item.message_type == "file.v4.offer")));
        assert!(actions.iter().any(|action| matches!(action, DeliveryAction::Send(item) if item.message_type == "file.v4.cancel")));
        assert_eq!(
            engine.receive_receipt(offer_id, false, 1),
            ReceiptOutcome::Matched
        );
        assert_eq!(
            engine
                .pending_message(Lane::Ordered)
                .map(|item| item.message_id),
            Some(ready_id)
        );
    }

    #[test]
    fn duplicates_across_transports_are_processed_once_and_receipted_again() {
        let session_id = Uuid::new_v4();
        let message_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Receiver, Phase::Pending);
        assert_eq!(
            engine.receive_reliable("peer", message_id),
            InboundDisposition::Process
        );
        assert_eq!(
            engine.receive_reliable("peer", message_id),
            InboundDisposition::Duplicate
        );
        assert_eq!(
            engine.receive_reliable("attacker", Uuid::new_v4()),
            InboundDisposition::WrongPeer
        );
    }

    #[test]
    fn unknown_session_receipt_ends_the_sender_session() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Sender, Phase::Offered);
        let offer = message("file.v4.offer", session_id);
        let message_id = offer.message_id;
        engine.queue(offer, 0).unwrap();
        engine.tick(0);
        assert_eq!(
            engine.receive_receipt(message_id, true, 10),
            ReceiptOutcome::UnknownSession
        );
    }

    #[test]
    fn delivery_deadline_expires_even_when_transport_keeps_accepting_sends() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Sender, Phase::Offered);
        let offer = message("file.v4.offer", session_id);
        engine.queue(offer.clone(), 0).unwrap();
        engine.tick(0);
        assert!(matches!(
            engine.tick(DELIVERY_DEADLINE_MS).as_slice(),
            [DeliveryAction::DeliveryExpired { message }] if message.message_id == offer.message_id
        ));
        assert!(!engine.has_pending());
    }

    #[test]
    fn superseding_a_route_stops_retransmission_and_promotes_the_next_message() {
        let session_id = Uuid::new_v4();
        let mut engine =
            DeliveryEngine::new(session_id, "peer", Side::Receiver, Phase::ConnectingTunnel);
        let route = message("file.v4.route", session_id);
        let next = message("file.v4.result", session_id);
        engine.queue(route.clone(), 0).unwrap();
        engine.queue(next.clone(), 0).unwrap();
        assert!(matches!(
            engine.tick(0).as_slice(),
            [DeliveryAction::Send(message)] if message.message_id == route.message_id
        ));

        assert!(engine.supersede(route.message_id, 1_000));
        assert_eq!(
            engine
                .pending_message(Lane::Ordered)
                .map(|message| message.message_id),
            Some(next.message_id)
        );
        assert!(matches!(
            engine.tick(1_000).as_slice(),
            [DeliveryAction::Send(message)] if message.message_id == next.message_id
        ));
        assert!(engine.tick(2_000).is_empty());
    }

    #[test]
    fn route_stops_retransmitting_at_exchange_deadline_and_expires_only_after_pairing() {
        let session_id = Uuid::new_v4();
        let mut engine =
            DeliveryEngine::new(session_id, "peer", Side::Receiver, Phase::ConnectingTunnel);
        let route = message("file.v4.route", session_id);
        engine.queue(route.clone(), 0).unwrap();
        assert!(engine.configure_route(route.message_id, 5_000));

        assert!(matches!(
            engine.tick(0).as_slice(),
            [DeliveryAction::Send(message)] if message.message_id == route.message_id
        ));
        assert!(engine.tick(5_000).is_empty());
        assert!(engine.tick(DELIVERY_DEADLINE_MS).is_empty());

        assert!(engine.mark_route_paired(route.message_id));
        assert!(matches!(
            engine.tick(DELIVERY_DEADLINE_MS).as_slice(),
            [DeliveryAction::DeliveryExpired { message }] if message.message_id == route.message_id
        ));
    }

    #[test]
    fn terminalization_discards_stale_messages_and_preserves_terminal_delivery() {
        let session_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Sender, Phase::Offered);
        engine
            .queue(message("file.v4.offer", session_id), 0)
            .unwrap();
        engine
            .queue(message("file.v4.cancel", session_id), 0)
            .unwrap();

        engine.make_terminal_preserving(1, Some("file.v4.cancel"));
        let actions = engine.tick(1);
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            DeliveryAction::Send(message) if message.message_type == "file.v4.cancel"
        ));
        assert!(engine.pending_message(Lane::Ordered).is_none());
    }

    #[test]
    fn terminal_sessions_keep_deduplication_tombstones_for_two_minutes() {
        let session_id = Uuid::new_v4();
        let message_id = Uuid::new_v4();
        let mut engine = DeliveryEngine::new(session_id, "peer", Side::Receiver, Phase::Pending);
        assert_eq!(
            engine.receive_reliable("peer", message_id),
            InboundDisposition::Process
        );
        engine.make_terminal(10);
        assert_eq!(
            engine.receive_reliable("peer", message_id),
            InboundDisposition::Duplicate
        );
        assert!(!engine.tombstone_expired(10 + TOMBSTONE_RETENTION_MS - 1));
        assert!(engine.tombstone_expired(10 + TOMBSTONE_RETENTION_MS));
    }

    #[test]
    fn out_of_order_messages_across_sessions_remain_transport_independent() {
        let first_session = Uuid::new_v4();
        let second_session = Uuid::new_v4();
        let first_message = Uuid::new_v4();
        let second_message = Uuid::new_v4();
        let mut first = DeliveryEngine::new(first_session, "peer", Side::Receiver, Phase::Waiting);
        let mut second =
            DeliveryEngine::new(second_session, "peer", Side::Receiver, Phase::Waiting);

        // The control transport is deliberately absent from the deduplication key. A cloud
        // message for the second session may arrive before a LAN message for the first session.
        assert_eq!(
            second.receive_reliable("peer", second_message),
            InboundDisposition::Process
        );
        assert_eq!(
            first.receive_reliable("peer", first_message),
            InboundDisposition::Process
        );
        assert_eq!(
            second.receive_reliable("peer", second_message),
            InboundDisposition::Duplicate
        );
        assert_eq!(
            first.receive_reliable("peer", first_message),
            InboundDisposition::Duplicate
        );
    }

    #[test]
    fn cancel_lane_is_accepted_in_every_nonterminal_phase() {
        for phase in [
            Phase::Offered,
            Phase::Pending,
            Phase::Waiting,
            Phase::ConnectingLan,
            Phase::ConnectingTunnel,
            Phase::Transferring,
            Phase::Serving,
            Phase::Publishing,
            Phase::Finalizing,
        ] {
            let mut engine = DeliveryEngine::new(Uuid::new_v4(), "peer", Side::Receiver, phase);
            assert_eq!(
                engine.receive_reliable("peer", Uuid::new_v4()),
                InboundDisposition::Process,
                "{phase:?}"
            );
        }
    }

    #[test]
    fn non_offer_for_unknown_session_is_not_processed() {
        assert_eq!(
            unknown_session_disposition(false, "file.v4.ready"),
            InboundDisposition::UnknownSession
        );
        assert_eq!(
            unknown_session_disposition(false, "file.v4.offer"),
            InboundDisposition::Process
        );
    }
}
