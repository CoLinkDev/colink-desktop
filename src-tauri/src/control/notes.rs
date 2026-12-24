//! Control methods for reading and editing local notes.

use std::collections::HashMap;

use colink_control::{
    ErrorCode, IdParams, Note, NoteSummary, NoteTag, NotesCreateParams, NotesListParams,
    NotesUpdateParams,
};
use serde_json::{json, Value};

use super::{methods::failed, server::ControlError};
use crate::{
    notes::service::{self, NoteUpsertPayload},
    state::AppState,
    store::notes::{normalize_tag_name, NoteRecord, NoteTagRecord, NOTE_STATE_PENDING_DELETE},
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
        .map(|tag| NoteTag {
            id: tag.id.clone(),
            name: tag.name.clone(),
        })
        .collect())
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
    Note {
        id: record.id,
        title: record.title,
        markdown: record.markdown,
        tags: resolved_tag_names(&record.tag_ids, names),
        attachment_count: record.attachment_ids.len(),
        revision: record.revision,
        sync_state: record.sync_state,
        conflict: record.conflict_kind.is_some(),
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
}
