//! Control methods for text messages, file transfers, and incoming file offers.

use std::{collections::HashMap, path::Path};

use colink_control::{
    is_terminal_transfer_status, ErrorCode, IdParams, Message, MessagesListParams,
    MessagesSendParams, Offer, OffersRespondParams, Transfer, TransfersListParams,
    TransfersSendParams, DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT,
};

use super::{
    methods::{failed, resolve_device},
    server::ControlError,
};
use crate::{
    models::{
        FileOfferDecisionPayload, FileOfferRequest, FileTransferRecord, SendFilePayload,
        SendTextPayload, TextMessageRecord,
    },
    state::AppState,
};

pub(super) async fn send_message(
    state: &AppState,
    params: MessagesSendParams,
) -> Result<Message, ControlError> {
    let device = resolve_device(state, &params.device)?;
    let record = state
        .runtime
        .send_text(SendTextPayload {
            device_id: device.device_id,
            text: params.text,
        })
        .await
        .map_err(failed)?;
    Ok(message(record, &device_names(state)?))
}

pub(super) fn list_messages(
    state: &AppState,
    params: MessagesListParams,
) -> Result<Vec<Message>, ControlError> {
    let limit = list_limit(params.limit)?;
    let device_id = params
        .device
        .as_deref()
        .map(|query| resolve_device(state, query).map(|device| device.device_id))
        .transpose()?;
    let records = state
        .database
        .load_recent_messages(device_id.as_deref(), params.since, limit)
        .map_err(failed)?;
    let names = device_names(state)?;
    Ok(records.into_iter().map(|record| message(record, &names)).collect())
}

pub(super) async fn send_transfer(
    state: &AppState,
    params: TransfersSendParams,
) -> Result<Vec<Transfer>, ControlError> {
    if params.paths.is_empty() {
        return Err(ControlError::new(ErrorCode::BadRequest, "no paths to send"));
    }
    if let Some(path) = params.paths.iter().find(|path| !Path::new(path).is_absolute()) {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("path must be absolute: {path}"),
        ));
    }
    let device = resolve_device(state, &params.device)?;
    let mut records = state
        .runtime
        .send_files(SendFilePayload {
            device_id: device.device_id,
            paths: params.paths,
        })
        .await
        .map_err(failed)?;
    transfers(state, &mut records)
}

pub(super) fn list_transfers(
    state: &AppState,
    params: TransfersListParams,
) -> Result<Vec<Transfer>, ControlError> {
    let limit = list_limit(params.limit)?;
    let device_id = params
        .device
        .as_deref()
        .map(|query| resolve_device(state, query).map(|device| device.device_id))
        .transpose()?;
    let mut records = state
        .database
        .load_recent_transfers(device_id.as_deref(), limit)
        .map_err(failed)?;
    transfers(state, &mut records)
}

pub(super) fn get_transfer(state: &AppState, params: IdParams) -> Result<Transfer, ControlError> {
    let record = load_transfer(state, &params.id)?;
    Ok(transfers(state, &mut [record])?.remove(0))
}

pub(super) fn cancel_transfer(state: &AppState, params: IdParams) -> Result<(), ControlError> {
    let record = load_transfer(state, &params.id)?;
    if is_terminal_transfer_status(&record.status) {
        return Err(ControlError::new(
            ErrorCode::Failed,
            format!("transfer {} has already ended: {}", record.file_id, record.status),
        ));
    }
    state.runtime.cancel_transfer(&record.file_id).map_err(failed)
}

pub(super) fn list_offers(state: &AppState) -> Vec<Offer> {
    state.runtime.pending_file_offers().into_iter().map(offer).collect()
}

pub(super) async fn respond_offer(
    state: &AppState,
    params: OffersRespondParams,
) -> Result<(), ControlError> {
    if let Some(destination) = params.destination.as_deref() {
        if !Path::new(destination).is_absolute() {
            return Err(ControlError::new(
                ErrorCode::BadRequest,
                format!("destination must be absolute: {destination}"),
            ));
        }
    }
    // The app ignores answers to offers it no longer has, so check first.
    if !state
        .runtime
        .pending_file_offers()
        .iter()
        .any(|offer| offer.session_id == params.id)
    {
        return Err(ControlError::new(
            ErrorCode::NotFound,
            format!("no pending file offer with id {}", params.id),
        ));
    }
    state
        .runtime
        .respond_file_offer(FileOfferDecisionPayload {
            session_id: params.id,
            accepted: params.accept,
            destination_path: params.destination,
        })
        .await
        .map_err(failed)
}

fn list_limit(limit: Option<u32>) -> Result<usize, ControlError> {
    match limit.unwrap_or(DEFAULT_LIST_LIMIT) {
        limit @ 1..=MAX_LIST_LIMIT => Ok(limit as usize),
        _ => Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("limit must be between 1 and {MAX_LIST_LIMIT}"),
        )),
    }
}

fn load_transfer(state: &AppState, id: &str) -> Result<FileTransferRecord, ControlError> {
    state
        .database
        .load_transfer(id)
        .map_err(failed)?
        .ok_or_else(|| ControlError::new(ErrorCode::NotFound, format!("no transfer with id {id}")))
}

pub(super) fn device_names(state: &AppState) -> Result<HashMap<String, String>, ControlError> {
    Ok(state
        .database
        .load_cached_devices()
        .map_err(failed)?
        .into_iter()
        .map(|device| (device.device_id, device.name))
        .collect())
}

/// Error texts are stored as reason codes; the app formats them in its language.
fn transfers(
    state: &AppState,
    records: &mut [FileTransferRecord],
) -> Result<Vec<Transfer>, ControlError> {
    state.runtime.format_transfer_records(records);
    let names = device_names(state)?;
    Ok(records.iter().cloned().map(|record| transfer(record, &names)).collect())
}

fn message(record: TextMessageRecord, names: &HashMap<String, String>) -> Message {
    Message {
        device_name: names.get(&record.device_id).cloned(),
        id: record.message_id,
        device_id: record.device_id,
        direction: record.direction,
        text: record.text,
        route: record.route,
        created_at: record.created_at,
        delivered_at: record.delivered_at,
    }
}

fn transfer(record: FileTransferRecord, names: &HashMap<String, String>) -> Transfer {
    Transfer {
        device_name: names.get(&record.device_id).cloned(),
        id: record.file_id,
        device_id: record.device_id,
        direction: record.direction,
        name: record.file_name,
        size: record.file_size,
        transferred_bytes: record.transferred_bytes,
        status: record.status,
        route: record.route,
        error: record.error,
        path: record.final_path,
        item_count: record.item_count,
        file_count: record.file_count,
        dir_count: record.dir_count,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn offer(request: FileOfferRequest) -> Offer {
    Offer {
        id: request.session_id,
        device_id: request.device_id,
        device_name: request.device_name,
        name: request.file_name,
        size: request.file_size,
        item_count: request.item_count,
        file_count: request.file_count,
        dir_count: request.dir_count,
        purpose: request.purpose,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_limit_defaults_and_rejects_out_of_range_values() {
        assert_eq!(list_limit(None).unwrap(), DEFAULT_LIST_LIMIT as usize);
        assert_eq!(list_limit(Some(1)).unwrap(), 1);
        assert_eq!(list_limit(Some(MAX_LIST_LIMIT)).unwrap(), MAX_LIST_LIMIT as usize);
        assert_eq!(list_limit(Some(0)).unwrap_err().code, ErrorCode::BadRequest);
        assert_eq!(list_limit(Some(MAX_LIST_LIMIT + 1)).unwrap_err().code, ErrorCode::BadRequest);
    }

    #[test]
    fn message_and_transfer_take_names_from_the_device_cache() {
        let names = HashMap::from([("d1".to_string(), "MacBook".to_string())]);
        let mapped = message(
            TextMessageRecord {
                message_id: "m1".into(),
                device_id: "d1".into(),
                direction: "inbound".into(),
                text: "你好".into(),
                route: "lan".into(),
                created_at: 5,
                delivered_at: None,
            },
            &names,
        );
        assert_eq!(mapped.device_name.as_deref(), Some("MacBook"));
        assert_eq!(mapped.id, "m1");

        let mapped = transfer(
            FileTransferRecord {
                file_id: "f1".into(),
                device_id: "gone".into(),
                direction: "inbound".into(),
                file_name: "a.txt".into(),
                file_size: 10,
                transferred_bytes: 4,
                total_chunks: 1,
                status: "receiving".into(),
                checksum: String::new(),
                route: "lan".into(),
                temp_path: Some("tmp".into()),
                final_path: Some("D:/a.txt".into()),
                error: None,
                protocol: "v4".into(),
                item_count: 1,
                file_count: 1,
                dir_count: 0,
                top_level_names: Vec::new(),
                retry_count: 0,
                result_json: None,
                created_at: 1,
                updated_at: 2,
            },
            &names,
        );
        assert_eq!(mapped.device_name, None);
        assert_eq!(mapped.path.as_deref(), Some("D:/a.txt"));
        assert_eq!((mapped.size, mapped.transferred_bytes), (10, 4));
    }
}
