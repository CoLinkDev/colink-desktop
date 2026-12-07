use uuid::Uuid;

use crate::protocol::{FileV4Failure, FileV4ResultCounts, FileV4ResultPayload};

use super::{manifest::Manifest, EntryKind, OfferSummary, PublicationResult};

pub(crate) fn publication_result(
    session_id: Uuid,
    summary: &OfferSummary,
    manifest: &Manifest,
    publication: &PublicationResult,
    session_reason: Option<&str>,
    generic_reason: &str,
) -> FileV4ResultPayload {
    let failed = publication.failures.len();
    let outcome = if publication.published.is_empty() {
        "failed"
    } else if failed > 0 || session_reason.is_some() {
        "partial"
    } else {
        "success"
    };
    let failures = publication
        .failures
        .iter()
        .take(1000)
        .map(|failure| FileV4Failure {
            index: failure.index as i64,
            reason: failure.reason.clone(),
        })
        .collect::<Vec<_>>();
    let failed_dirs = publication
        .failures
        .iter()
        .filter(|failure| {
            manifest
                .entries
                .get(failure.index)
                .is_some_and(|entry| entry.kind == EntryKind::Dir)
        })
        .count() as i64;
    let failed_files = failed as i64 - failed_dirs;
    let reason = if outcome == "failed" && publication.failures.iter().any(|failure| {
        failure.reason == super::staging::REASON_DESTINATION_EXISTS
            && manifest.entries.get(failure.index).is_some_and(|entry| !entry.path.contains('/'))
    }) {
        super::staging::REASON_DESTINATION_EXISTS
    } else {
        session_reason.unwrap_or(generic_reason)
    };
    FileV4ResultPayload {
        session_id: session_id.to_string(),
        message_id: String::new(),
        outcome: outcome.to_string(),
        reason: (outcome != "success")
            .then(|| reason.to_string()),
        message: None,
        counts: FileV4ResultCounts {
            files: summary.file_count as i64,
            dirs: summary.dir_count as i64,
            succeeded_files: summary.file_count as i64 - failed_files,
            failed_files,
            failed_dirs,
        },
        failures,
        failures_truncated: publication.failures.len() > 1000,
    }
}

pub(crate) fn failed_result(
    session_id: Uuid,
    summary: &OfferSummary,
    reason: &str,
    message: &str,
) -> FileV4ResultPayload {
    FileV4ResultPayload {
        session_id: session_id.to_string(),
        message_id: String::new(),
        outcome: "failed".to_string(),
        reason: Some(reason.to_string()),
        message: Some(message.to_string()),
        counts: FileV4ResultCounts {
            files: summary.file_count as i64,
            dirs: summary.dir_count as i64,
            succeeded_files: 0,
            failed_files: summary.file_count as i64,
            failed_dirs: summary.dir_count as i64,
        },
        failures: Vec::new(),
        failures_truncated: false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::runtime::file_v4::{
        manifest::ManifestEntry,
        staging::{EntryFailure, PublishedItem},
        TopLevelSummary,
    };

    fn summary(files: usize, dirs: usize) -> OfferSummary {
        OfferSummary {
            top_level_count: files + dirs,
            top_level: Vec::<TopLevelSummary>::new(),
            file_count: files,
            dir_count: dirs,
            total_bytes: files as i64,
            skipped_count: 0,
        }
    }

    fn published() -> PublishedItem {
        PublishedItem {
            source_name: "item".to_string(),
            published_name: "item".to_string(),
            path: PathBuf::from("item"),
        }
    }

    #[test]
    fn publication_result_builds_success_partial_and_failed_outcomes() {
        let session_id = Uuid::new_v4();
        let manifest = Manifest {
            entries: vec![
                ManifestEntry::file("file".to_string(), 1, 1),
                ManifestEntry::directory("dir".to_string()),
            ],
        };
        let summary = summary(1, 1);
        let success = publication_result(
            session_id,
            &summary,
            &manifest,
            &PublicationResult {
                published: vec![published()],
                failures: vec![],
            },
            None,
            "generic",
        );
        assert_eq!(success.outcome, "success");
        assert_eq!(success.counts.succeeded_files, 1);
        assert!(success.reason.is_none());

        let partial = publication_result(
            session_id,
            &summary,
            &manifest,
            &PublicationResult {
                published: vec![published()],
                failures: vec![EntryFailure {
                    index: 1,
                    reason: "dir-failed".to_string(),
                }],
            },
            Some("route-failed"),
            "generic",
        );
        assert_eq!(partial.outcome, "partial");
        assert_eq!(partial.counts.failed_dirs, 1);
        assert_eq!(partial.counts.failed_files, 0);
        assert_eq!(partial.reason.as_deref(), Some("route-failed"));

        let failed = publication_result(
            session_id,
            &summary,
            &manifest,
            &PublicationResult {
                published: vec![],
                failures: vec![EntryFailure {
                    index: 0,
                    reason: "file-failed".to_string(),
                }],
            },
            None,
            "generic",
        );
        assert_eq!(failed.outcome, "failed");
        assert_eq!(failed.counts.failed_files, 1);
        assert_eq!(failed.reason.as_deref(), Some("generic"));
    }

    #[test]
    fn authorized_destination_conflict_is_the_top_level_reason() {
        use super::super::staging::{REASON_DESTINATION_EXISTS, REASON_WRITE_FAILED};
        for kind in [EntryKind::File, EntryKind::Dir] {
            let entry = if kind == EntryKind::File { ManifestEntry::file("source".into(), 1, 0) } else { ManifestEntry::directory("source".into()) };
            let summary = summary(usize::from(kind == EntryKind::File), usize::from(kind == EntryKind::Dir));
            for (failure, expected) in [(REASON_DESTINATION_EXISTS, REASON_DESTINATION_EXISTS), (REASON_WRITE_FAILED, "generic")] {
                let result = publication_result(Uuid::new_v4(), &summary, &Manifest { entries: vec![entry.clone()] },
                    &PublicationResult { published: vec![], failures: vec![EntryFailure { index: 0, reason: failure.into() }] },
                    None, "generic");
                assert_eq!(result.outcome, "failed");
                assert_eq!(result.reason.as_deref(), Some(expected));
            }
        }
    }

    #[test]
    fn publication_result_caps_failures_at_one_thousand() {
        let failures = (0..1001)
            .map(|index| EntryFailure {
                index,
                reason: "failed".to_string(),
            })
            .collect::<Vec<_>>();
        let manifest = Manifest {
            entries: (0..1001)
                .map(|index| ManifestEntry::file(format!("file-{index}"), 1, 1))
                .collect(),
        };
        let result = publication_result(
            Uuid::new_v4(),
            &summary(1001, 0),
            &manifest,
            &PublicationResult {
                published: vec![published()],
                failures,
            },
            None,
            "generic",
        );
        assert_eq!(result.failures.len(), 1000);
        assert!(result.failures_truncated);
        assert_eq!(result.counts.failed_files, 1001);
    }

    #[test]
    fn failed_result_counts_every_file_and_directory() {
        let result = failed_result(Uuid::new_v4(), &summary(3, 2), "reason", "message");
        assert_eq!(result.outcome, "failed");
        assert_eq!(result.counts.succeeded_files, 0);
        assert_eq!(result.counts.failed_files, 3);
        assert_eq!(result.counts.failed_dirs, 2);
        assert_eq!(result.reason.as_deref(), Some("reason"));
    }
}
