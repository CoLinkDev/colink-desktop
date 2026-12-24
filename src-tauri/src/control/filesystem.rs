//! Control methods for browsing and transferring files on another device.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use colink_control::{
    DeviceParams, ErrorCode, FsDownloadParams, FsEntry, FsListParams, FsListing, FsRequest,
    FsRequestKind, FsRoot, FsUploadParams, IdParams,
};

use super::{
    messaging::device_names,
    methods::{failed, resolve_device},
    server::ControlError,
};
use crate::{
    error::AppError,
    models::{RemoteFilesystemDownload, RemoteFilesystemUpload},
    state::AppState,
};

const FS_ERROR_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "colink:filesystem.unsupported.v1",
        "the remote device does not support remote file browsing",
    ),
    (
        "colink:filesystem.upload_unsupported.v1",
        "the remote device does not support remote file uploads",
    ),
    (
        "colink:fs.already_exists.v1",
        "the destination already exists on the remote device",
    ),
    (
        "colink:fs.not_found.v1",
        "the path was not found on the remote device",
    ),
    (
        "colink:fs.permission_denied.v1",
        "permission denied on the remote device",
    ),
    (
        "colink:fs.io_error.v1",
        "an I/O error occurred on the remote device",
    ),
    (
        "colink:fs.not_directory.v1",
        "the path is not a directory on the remote device",
    ),
    (
        "colink:fs.invalid_type.v1",
        "the path is not a regular file or directory on the remote device",
    ),
    (
        "colink:fs.invalid_path.v1",
        "the path is invalid on the remote device",
    ),
    (
        "colink:fs.transfer_unavailable.v1",
        "file transfer is unavailable on the remote device",
    ),
    (
        "colink:fs.general.v1",
        "the remote file request failed",
    ),
    (
        "colink:fs.generic.v1",
        "the remote file request failed",
    ),
];

fn describe_fs_error(message: &str) -> String {
    for (token, description) in FS_ERROR_DESCRIPTIONS {
        if let Some(pos) = message.find(token) {
            let mut out = String::with_capacity(message.len() + description.len() + 3);
            out.push_str(&message[..pos]);
            out.push_str(description);
            out.push_str(" (");
            out.push_str(token);
            out.push(')');
            out.push_str(&message[pos + token.len()..]);
            return out;
        }
    }
    message.to_string()
}

fn fs_failed(error: AppError) -> ControlError {
    let error = failed(error);
    ControlError::new(error.code, describe_fs_error(&error.message))
}

pub(super) async fn roots(state: &AppState, params: DeviceParams) -> Result<Vec<FsRoot>, ControlError> {
    let device = resolve_device(state, &params.device)?;
    let result = state
        .runtime
        .list_remote_filesystem_roots(&device.device_id)
        .await
        .map_err(fs_failed)?;
    Ok(result
        .roots
        .into_iter()
        .map(|root| FsRoot {
            path: root.path,
            label: root.label,
            total_bytes: root.total_bytes,
            free_bytes: root.free_bytes,
        })
        .collect())
}

pub(super) async fn list(state: &AppState, params: FsListParams) -> Result<FsListing, ControlError> {
    let device = resolve_device(state, &params.device)?;
    let result = state
        .runtime
        .list_remote_filesystem(&device.device_id, params.path, params.offset)
        .await
        .map_err(fs_failed)?;
    Ok(FsListing {
        path: result.path,
        entries: result
            .entries
            .into_iter()
            .map(|entry| FsEntry {
                name: entry.name,
                kind: entry.kind,
                size: entry.size,
                modified: entry.modified,
                created: entry.created,
                readonly: entry.readonly,
                hidden: entry.hidden,
            })
            .collect(),
        total: result.total,
        offset: result.offset,
        has_more: result.has_more,
    })
}

pub(super) async fn download(
    state: &AppState,
    params: FsDownloadParams,
) -> Result<FsRequest, ControlError> {
    let device = resolve_device(state, &params.device)?;
    let record = state
        .runtime
        .download_remote_filesystem_file(&device.device_id, params.path)
        .await
        .map_err(fs_failed)?;
    let names = device_names(state)?;
    Ok(request_from_download(record, &names))
}

pub(super) fn upload(state: &AppState, params: FsUploadParams) -> Result<FsRequest, ControlError> {
    require_absolute_source(&params.source)?;
    let device = resolve_device(state, &params.device)?;
    let record = state
        .runtime
        .upload_remote_filesystem_file(&device.device_id, params.path, PathBuf::from(&params.source))
        .map_err(fs_failed)?;
    let names = device_names(state)?;
    Ok(request_from_upload(record, &names))
}

pub(super) fn get_request(state: &AppState, params: IdParams) -> Result<FsRequest, ControlError> {
    let names = device_names(state)?;
    if let Some(record) = state
        .runtime
        .remote_filesystem_downloads()
        .into_iter()
        .find(|item| item.request_id == params.id)
    {
        return Ok(request_from_download(record, &names));
    }
    if let Some(record) = state
        .runtime
        .remote_filesystem_uploads()
        .into_iter()
        .find(|item| item.request_id == params.id)
    {
        return Ok(request_from_upload(record, &names));
    }
    Err(ControlError::new(
        ErrorCode::NotFound,
        format!("no remote filesystem request with id {}", params.id),
    ))
}

fn require_absolute_source(source: &str) -> Result<(), ControlError> {
    if !Path::new(source).is_absolute() {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("source must be absolute: {source}"),
        ));
    }
    Ok(())
}

fn request_from_download(
    record: RemoteFilesystemDownload,
    names: &HashMap<String, String>,
) -> FsRequest {
    FsRequest {
        device_name: names.get(&record.device_id).cloned(),
        id: record.request_id,
        kind: FsRequestKind::Download,
        device_id: record.device_id,
        remote_path: record.remote_path,
        requested_at: record.requested_at,
        transfer_id: record.session_id,
        error: record.error.map(|message| describe_fs_error(&message)),
    }
}

fn request_from_upload(
    record: RemoteFilesystemUpload,
    names: &HashMap<String, String>,
) -> FsRequest {
    FsRequest {
        device_name: names.get(&record.device_id).cloned(),
        id: record.request_id,
        kind: FsRequestKind::Upload,
        device_id: record.device_id,
        remote_path: record.remote_path,
        requested_at: record.requested_at,
        transfer_id: record.session_id,
        error: record.error.map(|message| describe_fs_error(&message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_download_and_upload_records_to_fs_request() {
        let names = HashMap::from([("d1".to_string(), "MacBook".to_string())]);
        let download = request_from_download(
            RemoteFilesystemDownload {
                request_id: "r1".into(),
                device_id: "d1".into(),
                remote_path: "/tmp/a.txt".into(),
                requested_at: 10,
                session_id: Some("t1".into()),
                error: None,
            },
            &names,
        );
        assert_eq!(download.id, "r1");
        assert_eq!(download.kind, FsRequestKind::Download);
        assert_eq!(download.device_name.as_deref(), Some("MacBook"));
        assert_eq!(download.transfer_id.as_deref(), Some("t1"));
        assert_eq!(download.error, None);

        let upload = request_from_upload(
            RemoteFilesystemUpload {
                request_id: "r2".into(),
                device_id: "gone".into(),
                remote_path: "/tmp/b.txt".into(),
                requested_at: 20,
                session_id: None,
                error: Some("already exists".into()),
            },
            &names,
        );
        assert_eq!(upload.id, "r2");
        assert_eq!(upload.kind, FsRequestKind::Upload);
        assert_eq!(upload.device_name, None);
        assert_eq!(upload.transfer_id, None);
        assert_eq!(upload.error.as_deref(), Some("already exists"));
    }

    #[test]
    fn upload_rejects_relative_source_path() {
        let error = require_absolute_source("relative/file.txt").unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert!(error.message.contains("relative/file.txt"), "{}", error.message);

        #[cfg(windows)]
        assert!(require_absolute_source(r"C:\tmp\file.txt").is_ok());
        #[cfg(not(windows))]
        assert!(require_absolute_source("/tmp/file.txt").is_ok());
    }

    #[test]
    fn describes_known_fs_error_tokens_and_preserves_unknown_ones() {
        for (token, description) in FS_ERROR_DESCRIPTIONS {
            let formatted = describe_fs_error(token);
            assert_eq!(formatted, format!("{description} ({token})"));
        }
        assert_eq!(
            describe_fs_error("prefix: colink:fs.not_found.v1"),
            "prefix: the path was not found on the remote device (colink:fs.not_found.v1)"
        );
        assert_eq!(describe_fs_error("colink:fs.future_reason.v1"), "colink:fs.future_reason.v1");
        assert_eq!(describe_fs_error("plain error"), "plain error");
    }

    #[test]
    fn fs_request_mapping_translates_error_tokens() {
        let names = HashMap::new();
        let request = request_from_upload(
            RemoteFilesystemUpload {
                request_id: "r3".into(),
                device_id: "d1".into(),
                remote_path: "/private/tmp/a.txt".into(),
                requested_at: 30,
                session_id: None,
                error: Some("colink:fs.already_exists.v1".into()),
            },
            &names,
        );
        assert_eq!(
            request.error.as_deref(),
            Some("the destination already exists on the remote device (colink:fs.already_exists.v1)")
        );
    }
}
