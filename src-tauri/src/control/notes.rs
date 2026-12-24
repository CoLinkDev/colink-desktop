//! Control methods for reading and editing local notes.

use std::{collections::HashMap, path::Path};

use colink_control::{
    ErrorCode, IdParams, Note, NoteAttachment, NoteAttachmentAddParams, NoteAttachmentRemoveParams,
    NoteConflictResolution, NoteIdParams, NoteResolveParams, NoteSummary, NoteTag,
    NotesCreateParams, NotesListParams, NotesStorageInfo, NotesSyncOutcome, NotesUpdateParams,
    TagNameParams, TagRenameParams,
};
use serde_json::{json, Value};

use super::{methods::failed, server::ControlError};
use crate::{
    notes::service::{self, AttachmentUploadPayload, ConflictResolutionPayload, NoteUpsertPayload},
    state::AppState,
    store::notes::{
        normalize_tag_name, NoteAttachmentRecord, NoteRecord, NoteTagRecord,
        NOTE_STATE_PENDING, NOTE_STATE_PENDING_DELETE,
    },
};

const CONFLICT_MESSAGE: &str = "note has a sync conflict; resolve it in CoLink Desktop first";

pub(super) fn list(state: &AppState, params: NotesListParams) -> Result<Vec<NoteSummary>, ControlError> {
    let notes = service::list_notes(state).map_err(failed)?;
    let tags = service::list_tags(state).map_err(failed)?;
    Ok(filter_notes(notes, &tags, params.tag.as_deref(), params.query.as_deref()))
}

pub(super) fn get(state: &AppState, params: IdParams) -> Result<Note, ControlError> {
    let record = load_live_note(state, &params.id)?;
    let tags = service::list_tags(state).map_err(failed)?;
    Ok(note_from_record(record, &tag_names_by_id(&tags)))
}

pub(super) fn create(state: &AppState, params: NotesCreateParams) -> Result<Note, ControlError> {
    let tags = service::list_tags(state).map_err(failed)?;
    let tag_ids = resolve_tag_ids(&tags, params.tags.as_deref().unwrap_or(&[]))?;
    let record = service::upsert_note(
        state,
        NoteUpsertPayload {
            id: None,
            title: params.title,
            markdown: params.markdown,
            tag_ids,
            attachment_ids: Vec::new(),
        },
    )
    .map_err(failed)?;
    Ok(note_from_record(record, &tag_names_by_id(&tags)))
}

pub(super) fn update(state: &AppState, params: NotesUpdateParams) -> Result<Note, ControlError> {
    let existing = load_live_note(state, &params.id)?;
    let tags = service::list_tags(state).map_err(failed)?;
    let payload = build_update_payload(&existing, params, &tags)?;
    let record = service::upsert_note(state, payload).map_err(failed)?;
    Ok(note_from_record(record, &tag_names_by_id(&tags)))
}

pub(super) fn delete(state: &AppState, params: IdParams) -> Result<Value, ControlError> {
    let existing = load_live_note(state, &params.id)?;
    let _ = existing;
    service::delete_note_locally(state, &params.id).map_err(failed)?;
    Ok(json!({ "id": params.id, "deleted": true }))
}

pub(super) fn list_tags(state: &AppState) -> Result<Vec<NoteTag>, ControlError> {
    let tags = service::list_tags(state).map_err(failed)?;
    Ok(live_tags(&tags)
        .into_iter()
        .map(tag_from_record)
        .collect())
}

pub(super) fn create_tag(state: &AppState, params: TagNameParams) -> Result<NoteTag, ControlError> {
    let record = service::create_tag(state, &params.name).map_err(failed)?;
    Ok(tag_from_record(&record))
}

pub(super) fn rename_tag(
    state: &AppState,
    params: TagRenameParams,
) -> Result<NoteTag, ControlError> {
    let tags = service::list_tags(state).map_err(failed)?;
    let (target_id, new_name) = validate_tag_rename(&tags, &params.name, &params.new_name)?;
    let record = service::rename_tag(state, &target_id, &new_name).map_err(failed)?;
    Ok(tag_from_record(&record))
}

pub(super) fn delete_tag(state: &AppState, params: TagNameParams) -> Result<Value, ControlError> {
    let tags = service::list_tags(state).map_err(failed)?;
    let target = find_live_tag_by_name(&tags, &params.name)?;
    service::delete_tag_locally(state, &target.id).map_err(failed)?;
    Ok(json!({ "name": target.name, "deleted": true }))
}

pub(super) fn list_attachments(
    state: &AppState,
    params: NoteIdParams,
) -> Result<Vec<NoteAttachment>, ControlError> {
    let note = load_live_note(state, &params.note_id)?;
    let all = service::list_attachments(state).map_err(failed)?;
    let by_id: HashMap<&str, &NoteAttachmentRecord> =
        all.iter().map(|item| (item.id.as_str(), item)).collect();
    Ok(note
        .attachment_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .map(attachment_from_record)
        .collect())
}

pub(super) fn add_attachment(
    state: &AppState,
    params: NoteAttachmentAddParams,
) -> Result<NoteAttachment, ControlError> {
    let existing = load_live_note(state, &params.note_id)?;
    if existing.conflict_kind.is_some() {
        return Err(ControlError::new(ErrorCode::Failed, CONFLICT_MESSAGE));
    }
    let path = Path::new(&params.path);
    if !path.is_absolute() {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("path must be absolute: {}", params.path),
        ));
    }
    if !path.is_file() {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("file does not exist: {}", params.path),
        ));
    }
    let kind = match params.kind.as_deref() {
        Some("image") => "image",
        Some("file") => "file",
        Some(other) => {
            return Err(ControlError::new(
                ErrorCode::BadRequest,
                format!("invalid attachment kind `{other}`; expected `image` or `file`"),
            ));
        }
        None => infer_attachment_kind(path),
    };
    let record = service::stage_attachment(
        state,
        AttachmentUploadPayload {
            path: params.path,
            kind: kind.to_string(),
        },
    )
    .map_err(failed)?;
    let payload = build_attach_payload(&existing, &record.id, &record.file_name, kind);
    service::upsert_note(state, payload).map_err(failed)?;
    Ok(attachment_from_record(&record))
}

pub(super) async fn get_attachment(
    state: &AppState,
    params: IdParams,
) -> Result<Value, ControlError> {
    let path = service::resolve_attachment_path(state, &params.id)
        .await
        .map_err(failed)?;
    let raw_name = service::list_attachments(state)
        .map_err(failed)?
        .into_iter()
        .find(|item| item.id == params.id)
        .map(|item| item.file_name)
        .unwrap_or_default();
    let file_name = safe_attachment_file_name(&raw_name, &params.id);
    Ok(json!({ "id": params.id, "path": path, "fileName": file_name }))
}

pub(super) async fn remove_attachment(
    state: &AppState,
    params: NoteAttachmentRemoveParams,
) -> Result<Value, ControlError> {
    let existing = load_live_note(state, &params.note_id)?;
    if existing.conflict_kind.is_some() {
        return Err(ControlError::new(ErrorCode::Failed, CONFLICT_MESSAGE));
    }
    if !existing.attachment_ids.iter().any(|id| id == &params.id) {
        return Err(ControlError::new(
            ErrorCode::NotFound,
            format!("attachment {} is not on note {}", params.id, params.note_id),
        ));
    }
    let needs_sync = service::list_attachments(state)
        .map_err(failed)?
        .into_iter()
        .find(|item| item.id == params.id)
        .is_some_and(|item| attachment_needs_sync_before_remove(&item.sync_state));
    let payload = build_detach_payload(&existing, &params.id);
    service::upsert_note(state, payload).map_err(failed)?;
    if needs_sync {
        let outcome = service::sync(state).await;
        if outcome.status != "ok" {
            return Err(ControlError::new(
                ErrorCode::Failed,
                format!(
                    "removed the reference from the note, but notes sync ended with status `{}`; attachment was not deleted",
                    outcome.status
                ),
            ));
        }
    }
    let outcome = service::remove_attachment(state, &params.id)
        .await
        .map_err(failed)?;
    Ok(json!({ "id": params.id, "removed": true, "unsupported": outcome.unsupported }))
}

fn attachment_needs_sync_before_remove(sync_state: &str) -> bool {
    sync_state != NOTE_STATE_PENDING
}

fn safe_attachment_file_name(raw: &str, fallback_id: &str) -> String {
    let candidate = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim();
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        fallback_id.to_string()
    } else {
        candidate.to_string()
    }
}

pub(super) async fn sync_notes(state: &AppState) -> NotesSyncOutcome {
    let outcome = service::sync(state).await;
    NotesSyncOutcome {
        status: outcome.status,
        pushed_notes: outcome.pushed_notes,
        pushed_tags: outcome.pushed_tags,
        pushed_attachments: outcome.pushed_attachments,
        pulled_notes: outcome.pulled_notes,
        pulled_tags: outcome.pulled_tags,
        conflicts: outcome.conflicts,
        repaired_references: outcome.repaired_references,
    }
}

pub(super) async fn storage(state: &AppState) -> Result<NotesStorageInfo, ControlError> {
    let info = service::fetch_storage(state).await.map_err(failed)?;
    Ok(NotesStorageInfo {
        used_bytes: info.used_bytes,
        limit_bytes: info.limit_bytes,
        remaining_bytes: info.remaining_bytes,
        attachment_bytes: info.attachment_bytes,
        markdown_bytes: info.markdown_bytes,
        max_attachment_bytes: info.max_attachment_bytes,
        max_markdown_bytes: info.max_markdown_bytes,
    })
}

pub(super) async fn resolve(
    state: &AppState,
    params: NoteResolveParams,
) -> Result<Note, ControlError> {
    let existing = load_live_note(state, &params.id)?;
    if existing.conflict_kind.is_none() {
        return Err(ControlError::new(ErrorCode::Failed, "note has no sync conflict"));
    }
    let tags = service::list_tags(state).map_err(failed)?;
    let resolution = resolution_wire(params.keep).to_string();
    let resolved = service::resolve_conflict(
        state,
        ConflictResolutionPayload {
            note_id: params.id,
            resolution,
            title: params.title,
            markdown: params.markdown,
            tag_ids: None,
            attachment_ids: None,
        },
    )
    .await
    .map_err(failed)?;
    Ok(note_from_record(resolved, &tag_names_by_id(&tags)))
}

fn tag_from_record(tag: &NoteTagRecord) -> NoteTag {
    NoteTag {
        id: tag.id.clone(),
        name: tag.name.clone(),
    }
}

fn attachment_from_record(record: &NoteAttachmentRecord) -> NoteAttachment {
    NoteAttachment {
        id: record.id.clone(),
        kind: record.kind.clone(),
        file_name: record.file_name.clone(),
        media_type: record.media_type.clone(),
        size: record.size,
        sync_state: record.sync_state.clone(),
    }
}

fn find_live_tag_by_name<'a>(
    tags: &'a [NoteTagRecord],
    name: &str,
) -> Result<&'a NoteTagRecord, ControlError> {
    let key = normalize_tag_name(name);
    live_tags(tags)
        .into_iter()
        .find(|tag| normalize_tag_name(&tag.name) == key)
        .ok_or_else(|| {
            ControlError::new(
                ErrorCode::NotFound,
                format!("no tag named \"{name}\"; run \"colink notes tags\" to list them"),
            )
        })
}

fn validate_tag_rename(
    tags: &[NoteTagRecord],
    current_name: &str,
    new_name: &str,
) -> Result<(String, String), ControlError> {
    let target = find_live_tag_by_name(tags, current_name)?;
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            "tag name must not be empty",
        ));
    }
    let new_key = normalize_tag_name(trimmed);
    if live_tags(tags)
        .into_iter()
        .any(|tag| tag.id != target.id && normalize_tag_name(&tag.name) == new_key)
    {
        return Err(ControlError::new(
            ErrorCode::BadRequest,
            format!("tag \"{trimmed}\" already exists"),
        ));
    }
    Ok((target.id.clone(), trimmed.to_string()))
}

fn infer_attachment_kind(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" | "ico" | "heic" | "heif") => "image",
        _ => "file",
    }
}

fn append_attachment_reference(markdown: &str, id: &str, file_name: &str, kind: &str) -> String {
    let reference = if kind == "image" {
        format!("![{file_name}](colink-attachment://{id})")
    } else {
        format!("[{file_name}](colink-attachment://{id})")
    };
    if markdown.is_empty() {
        reference
    } else if markdown.ends_with("\n\n") {
        format!("{markdown}{reference}")
    } else if markdown.ends_with('\n') {
        format!("{markdown}\n{reference}")
    } else {
        format!("{markdown}\n\n{reference}")
    }
}

fn remove_attachment_reference(markdown: &str, id: &str) -> String {
    let needle = format!("](colink-attachment://{id})");
    let mut result = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(mid) = rest.find(&needle) {
        if let Some(open) = rest[..mid].rfind('[') {
            let start = if open > 0 && rest.as_bytes()[open - 1] == b'!' {
                open - 1
            } else {
                open
            };
            result.push_str(&rest[..start]);
            rest = &rest[mid + needle.len()..];
            continue;
        }
        result.push_str(&rest[..mid + needle.len()]);
        rest = &rest[mid + needle.len()..];
    }
    result.push_str(rest);
    result
}

fn build_attach_payload(
    existing: &NoteRecord,
    attachment_id: &str,
    file_name: &str,
    kind: &str,
) -> NoteUpsertPayload {
    let mut attachment_ids = existing.attachment_ids.clone();
    if !attachment_ids.iter().any(|id| id == attachment_id) {
        attachment_ids.push(attachment_id.to_string());
    }
    NoteUpsertPayload {
        id: Some(existing.id.clone()),
        title: existing.title.clone(),
        markdown: append_attachment_reference(&existing.markdown, attachment_id, file_name, kind),
        tag_ids: existing.tag_ids.clone(),
        attachment_ids,
    }
}

fn build_detach_payload(existing: &NoteRecord, attachment_id: &str) -> NoteUpsertPayload {
    let attachment_ids = existing
        .attachment_ids
        .iter()
        .filter(|id| id.as_str() != attachment_id)
        .cloned()
        .collect();
    NoteUpsertPayload {
        id: Some(existing.id.clone()),
        title: existing.title.clone(),
        markdown: remove_attachment_reference(&existing.markdown, attachment_id),
        tag_ids: existing.tag_ids.clone(),
        attachment_ids,
    }
}

fn resolution_wire(keep: NoteConflictResolution) -> &'static str {
    match keep {
        NoteConflictResolution::Local => "local",
        NoteConflictResolution::Remote => "cloud",
        NoteConflictResolution::Merged => "merged",
        NoteConflictResolution::ConfirmDelete => "confirm_delete",
        NoteConflictResolution::CancelDelete => "cancel_delete",
    }
}

fn load_live_note(state: &AppState, id: &str) -> Result<NoteRecord, ControlError> {
    let record = service::get_note(state, id)
        .map_err(failed)?
        .filter(is_live_note);
    record.ok_or_else(|| ControlError::new(ErrorCode::NotFound, format!("no note with id {id}")))
}

fn is_live_note(note: &NoteRecord) -> bool {
    !note.deleted && note.sync_state != NOTE_STATE_PENDING_DELETE
}

fn is_live_tag(tag: &NoteTagRecord) -> bool {
    !tag.deleted && tag.sync_state != NOTE_STATE_PENDING_DELETE
}

fn live_tags(tags: &[NoteTagRecord]) -> Vec<&NoteTagRecord> {
    tags.iter().filter(|tag| is_live_tag(tag)).collect()
}

fn tag_names_by_id(tags: &[NoteTagRecord]) -> HashMap<String, String> {
    live_tags(tags)
        .into_iter()
        .map(|tag| (tag.id.clone(), tag.name.clone()))
        .collect()
}

fn resolve_tag_ids(tags: &[NoteTagRecord], names: &[String]) -> Result<Vec<String>, ControlError> {
    let by_key: HashMap<String, &NoteTagRecord> = live_tags(tags)
        .into_iter()
        .map(|tag| (normalize_tag_name(&tag.name), tag))
        .collect();
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        let key = normalize_tag_name(name);
        let tag = by_key.get(&key).ok_or_else(|| {
            ControlError::new(
                ErrorCode::BadRequest,
                format!("no tag named \"{name}\"; run \"colink notes tags\" to list them"),
            )
        })?;
        if !ids.contains(&tag.id) {
            ids.push(tag.id.clone());
        }
    }
    Ok(ids)
}

fn resolved_tag_names(tag_ids: &[String], names: &HashMap<String, String>) -> Vec<String> {
    let mut resolved: Vec<String> = tag_ids
        .iter()
        .filter_map(|id| names.get(id).cloned())
        .collect();
    resolved.sort_by(|left, right| left.to_lowercase().cmp(&right.to_lowercase()).then_with(|| left.cmp(right)));
    resolved
}

fn filter_notes(
    notes: Vec<NoteRecord>,
    tags: &[NoteTagRecord],
    tag_filter: Option<&str>,
    query: Option<&str>,
) -> Vec<NoteSummary> {
    let names = tag_names_by_id(tags);
    let wanted_tag = tag_filter.map(normalize_tag_name);
    let needle = query.map(|text| text.to_lowercase());
    let mut summaries: Vec<NoteSummary> = notes
        .into_iter()
        .filter(is_live_note)
        .filter(|note| {
            let matches_tag = wanted_tag.as_deref().is_none_or(|wanted| {
                note.tag_ids
                    .iter()
                    .filter_map(|id| names.get(id))
                    .any(|name| normalize_tag_name(name) == wanted)
            });
            let matches_query = needle.as_deref().is_none_or(|needle| {
                note.title.to_lowercase().contains(needle)
                    || note.markdown.to_lowercase().contains(needle)
            });
            matches_tag && matches_query
        })
        .map(|note| NoteSummary {
            id: note.id,
            title: note.title,
            tags: resolved_tag_names(&note.tag_ids, &names),
            sync_state: note.sync_state,
            conflict: note.conflict_kind.is_some(),
            created_at: note.created_at,
            updated_at: note.updated_at,
        })
        .collect();
    summaries.sort_by(|left, right| right.updated_at.cmp(&left.updated_at).then_with(|| left.id.cmp(&right.id)));
    summaries
}

fn build_update_payload(
    existing: &NoteRecord,
    params: NotesUpdateParams,
    tags: &[NoteTagRecord],
) -> Result<NoteUpsertPayload, ControlError> {
    if existing.conflict_kind.is_some() {
        return Err(ControlError::new(ErrorCode::Failed, CONFLICT_MESSAGE));
    }
    let tag_ids = match params.tags {
        Some(names) => resolve_tag_ids(tags, &names)?,
        None => existing.tag_ids.clone(),
    };
    Ok(NoteUpsertPayload {
        id: Some(existing.id.clone()),
        title: params.title.unwrap_or_else(|| existing.title.clone()),
        markdown: params.markdown.unwrap_or_else(|| existing.markdown.clone()),
        tag_ids,
        attachment_ids: existing.attachment_ids.clone(),
    })
}

fn note_from_record(record: NoteRecord, names: &HashMap<String, String>) -> Note {
    let conflict = record.conflict_kind.is_some();
    Note {
        id: record.id,
        title: record.title,
        markdown: record.markdown,
        tags: resolved_tag_names(&record.tag_ids, names),
        attachment_count: record.attachment_ids.len(),
        revision: record.revision,
        sync_state: record.sync_state,
        conflict,
        conflict_title: conflict.then_some(record.conflict_title).flatten(),
        conflict_markdown: conflict.then_some(record.conflict_markdown).flatten(),
        conflict_tags: if conflict {
            record
                .conflict_tag_ids
                .as_deref()
                .map(|ids| resolved_tag_names(ids, names))
        } else {
            None
        },
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: &str, name: &str, deleted: bool) -> NoteTagRecord {
        NoteTagRecord {
            id: id.into(),
            name: name.into(),
            revision: 1,
            base_revision: 1,
            sync_state: "synced".into(),
            deleted,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn note(id: &str, title: &str, markdown: &str, tag_ids: &[&str], updated_at: i64) -> NoteRecord {
        let mut record = NoteRecord::new(id.into(), 0);
        record.title = title.into();
        record.markdown = markdown.into();
        record.tag_ids = tag_ids.iter().map(|id| (*id).into()).collect();
        record.updated_at = updated_at;
        record
    }

    #[test]
    fn filters_deleted_tag_and_case_insensitive_query_sorted_newest_first() {
        let tags = vec![tag("t1", "Work", false), tag("t2", "Old", true)];
        let mut deleted = note("deleted", "Hello", "work", &["t1"], 500);
        deleted.deleted = true;
        let notes = vec![
            note("n1", "Meeting", "alpha notes", &["t1"], 100),
            note("n2", "Alpha Plan", "body", &["t1"], 300),
            note("n3", "Alpha Personal", "body", &["t2"], 400),
            deleted,
        ];

        let all = filter_notes(notes.clone(), &tags, None, None);
        assert_eq!(
            all.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["n3", "n2", "n1"]
        );

        let by_tag = filter_notes(notes.clone(), &tags, Some("work"), None);
        assert_eq!(
            by_tag.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["n2", "n1"]
        );

        let by_query = filter_notes(notes, &tags, None, Some("ALPHA"));
        assert_eq!(
            by_query.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["n3", "n2", "n1"]
        );
    }

    #[test]
    fn resolves_tag_names_and_rejects_missing_or_deleted_ones() {
        let tags = vec![tag("t1", "Work", false), tag("t2", "Gone", true)];
        assert_eq!(resolve_tag_ids(&tags, &["work".into()]).unwrap(), ["t1"]);

        let missing = resolve_tag_ids(&tags, &["Missing".into()]).unwrap_err();
        assert_eq!(missing.code, ErrorCode::BadRequest);
        assert!(missing.message.contains("Missing"), "{}", missing.message);

        let deleted = resolve_tag_ids(&tags, &["Gone".into()]).unwrap_err();
        assert_eq!(deleted.code, ErrorCode::BadRequest);
        assert!(deleted.message.contains("Gone"), "{}", deleted.message);
    }

    #[test]
    fn update_preserves_omitted_fields_and_rejects_conflicts() {
        let tags = vec![tag("t1", "Work", false)];
        let mut existing = note("n1", "Old", "Body", &["t1"], 10);
        existing.attachment_ids = vec!["a1".into()];

        let payload = build_update_payload(
            &existing,
            NotesUpdateParams {
                id: "n1".into(),
                title: Some("New".into()),
                markdown: None,
                tags: None,
            },
            &tags,
        )
        .unwrap();
        assert_eq!(payload.title, "New");
        assert_eq!(payload.markdown, "Body");
        assert_eq!(payload.tag_ids, ["t1"]);
        assert_eq!(payload.attachment_ids, ["a1"]);

        existing.conflict_kind = Some("edit".into());
        let error = build_update_payload(
            &existing,
            NotesUpdateParams {
                id: "n1".into(),
                title: Some("New".into()),
                markdown: None,
                tags: None,
            },
            &tags,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::Failed);
        assert_eq!(error.message, CONFLICT_MESSAGE);
    }

    #[test]
    fn delete_signature_runs_directly_without_confirmation() {
        // Also verify ensure_deletable rejects missing/deleted notes directly.
        let mut deleted = note("n-del", "Gone", "body", &[], 10);
        deleted.deleted = true;
        assert!(!is_live_note(&deleted));
        let live = note("n-live", "Live", "body", &[], 10);
        assert!(is_live_note(&live));
        let _fn_ptr: fn(&AppState, IdParams) -> Result<Value, ControlError> = delete;
    }

    #[test]
    fn tag_rename_detects_name_conflict() {
        let tags = vec![tag("t1", "Work", false), tag("t2", "Home", false)];
        assert_eq!(validate_tag_rename(&tags, "work", "Office").unwrap(), ("t1".into(), "Office".into()));
        assert_eq!(validate_tag_rename(&tags, "Work", "home").unwrap_err().code, ErrorCode::BadRequest);
        assert_eq!(validate_tag_rename(&tags, "Missing", "New").unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn attach_and_detach_update_ids_and_markdown_references() {
        let existing = note("n1", "T", "hello", &[], 1);
        let attached = build_attach_payload(&existing, "a1", "pic.png", "image");
        assert_eq!(attached.attachment_ids, ["a1"]);
        assert_eq!(attached.markdown, "hello\n\n![pic.png](colink-attachment://a1)");

        let mut with_file = existing;
        with_file.attachment_ids = vec!["a1".into(), "a2".into()];
        with_file.markdown = "before ![pic.png](colink-attachment://a1) and [doc.txt](colink-attachment://a2) after".into();

        let detached_img = build_detach_payload(&with_file, "a1");
        assert_eq!(detached_img.attachment_ids, ["a2"]);
        assert_eq!(detached_img.markdown, "before  and [doc.txt](colink-attachment://a2) after");

        let detached_file = build_detach_payload(&with_file, "a2");
        assert_eq!(detached_file.attachment_ids, ["a1"]);
        assert_eq!(detached_file.markdown, "before ![pic.png](colink-attachment://a1) and  after");
    }

    #[test]
    fn infers_image_kind_and_maps_resolution_values() {
        assert_eq!(infer_attachment_kind(Path::new("/tmp/a.PNG")), "image");
        assert_eq!(infer_attachment_kind(Path::new("/tmp/a.txt")), "file");
        assert_eq!(resolution_wire(NoteConflictResolution::Local), "local");
        assert_eq!(resolution_wire(NoteConflictResolution::Remote), "cloud");
        assert_eq!(resolution_wire(NoteConflictResolution::Merged), "merged");
        assert_eq!(resolution_wire(NoteConflictResolution::ConfirmDelete), "confirm_delete");
        assert_eq!(resolution_wire(NoteConflictResolution::CancelDelete), "cancel_delete");
    }

    #[test]
    fn synced_attachment_requires_sync_before_remove() {
        assert!(!attachment_needs_sync_before_remove(NOTE_STATE_PENDING));
        assert!(attachment_needs_sync_before_remove("synced"));
        assert!(attachment_needs_sync_before_remove("conflict"));
    }

    #[test]
    fn sanitizes_attachment_file_name_against_path_traversal() {
        assert_eq!(safe_attachment_file_name("../x.txt", "id-1"), "x.txt");
        assert_eq!(safe_attachment_file_name("a/b.txt", "id-1"), "b.txt");
        assert_eq!(safe_attachment_file_name("a\\b.txt", "id-1"), "b.txt");
        assert_eq!(safe_attachment_file_name("..", "id-1"), "id-1");
        assert_eq!(safe_attachment_file_name("", "id-1"), "id-1");
        assert_eq!(safe_attachment_file_name("attach.txt", "id-1"), "attach.txt");
    }
}
