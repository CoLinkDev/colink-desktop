use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata},
    io,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

pub const MAX_MANIFEST_ENTRIES: usize = 100_000;
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PATH_SEGMENTS: usize = 64;
pub const MAX_PATH_BYTES: usize = 1024;
pub const MAX_SEGMENT_BYTES: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub path: String,
    pub kind: EntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

impl ManifestEntry {
    pub fn directory(path: String) -> Self {
        Self {
            path,
            kind: EntryKind::Dir,
            size: None,
            mtime: None,
            checksum: None,
        }
    }

    pub fn file(path: String, size: i64, mtime: i64) -> Self {
        Self {
            path,
            kind: EntryKind::File,
            size: Some(size),
            mtime: Some(mtime),
            checksum: Some("none:none".to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub entries: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopLevelSummary {
    pub name: String,
    pub kind: EntryKind,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferSummary {
    pub top_level_count: usize,
    pub top_level: Vec<TopLevelSummary>,
    pub file_count: usize,
    pub dir_count: usize,
    pub total_bytes: i64,
    pub skipped_count: usize,
}

#[derive(Debug, Clone)]
pub struct ManifestSource {
    pub manifest: Manifest,
    pub summary: OfferSummary,
    pub paths: Vec<Option<PathBuf>>,
    pub metadata: Vec<Option<SourceMetadata>>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceMetadata {
    pub size: u64,
    pub mtime: i64,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ManifestError {
    #[error("there is nothing transferable in the selection")]
    Empty,
    #[error("manifest exceeds its entry limit")]
    TooManyEntries,
    #[error("manifest exceeds its byte limit")]
    TooLarge,
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("manifest paths conflict: {0}")]
    PathConflict(String),
    #[error("manifest hierarchy is invalid: {0}")]
    Hierarchy(String),
    #[error("manifest entry is invalid: {0}")]
    InvalidEntry(String),
    #[error("manifest does not match its offer summary")]
    SummaryMismatch,
    #[error("source entry cannot be read")]
    SourceUnreadable,
    #[error("source size exceeds the protocol limit")]
    SourceTooLarge,
    #[error("selected items have conflicting names")]
    SelectionConflict,
    #[error("manifest serialization failed")]
    Serialization,
}

pub fn build_manifest(selected: &[PathBuf]) -> Result<ManifestSource, ManifestError> {
    let mut builder = ManifestBuilder::default();
    for selected_path in selected {
        builder.walk_top_level(selected_path)?;
    }
    if builder.entries.is_empty() {
        return Err(ManifestError::Empty);
    }
    let manifest = Manifest {
        entries: builder.entries,
    };
    let summary = summary_from_manifest(&manifest, builder.skipped_count)?;
    validate_manifest(&manifest, &summary)?;
    let bytes = serde_json::to_vec(&manifest).map_err(|_| ManifestError::Serialization)?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    Ok(ManifestSource {
        manifest,
        summary,
        paths: builder.paths,
        metadata: builder.metadata,
        bytes,
    })
}

#[derive(Default)]
struct ManifestBuilder {
    entries: Vec<ManifestEntry>,
    paths: Vec<Option<PathBuf>>,
    metadata: Vec<Option<SourceMetadata>>,
    skipped_count: usize,
    top_level_keys: HashSet<String>,
}

impl ManifestBuilder {
    fn walk_top_level(&mut self, selected: &Path) -> Result<(), ManifestError> {
        let resolved = resolve_selected_item(selected)?;
        let name = resolved
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| ManifestError::InvalidPath(selected.to_string_lossy().to_string()))?;
        validate_segment(name)?;
        let relative = name.nfc().collect::<String>();
        let key = path_key(&relative);
        if !self.top_level_keys.insert(key) {
            return Err(ManifestError::SelectionConflict);
        }
        self.walk_entry(&resolved, relative, true)
    }

    fn walk_entry(
        &mut self,
        source: &Path,
        relative: String,
        selected_root: bool,
    ) -> Result<(), ManifestError> {
        if self.entries.len() >= MAX_MANIFEST_ENTRIES {
            return Err(ManifestError::TooManyEntries);
        }
        if let Err(error) = validate_protocol_path(&relative) {
            if selected_root {
                return Err(error);
            }
            self.skipped_count += 1;
            return Ok(());
        }
        let metadata = match fs::symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(_) if !selected_root => {
                self.skipped_count += 1;
                return Ok(());
            }
            Err(_) => return Err(ManifestError::SourceUnreadable),
        };
        if !selected_root && (metadata.file_type().is_symlink() || is_reparse_point(&metadata)) {
            self.skipped_count += 1;
            return Ok(());
        }
        if metadata.is_file() {
            let size = i64::try_from(metadata.len()).map_err(|_| ManifestError::SourceTooLarge)?;
            let mtime = modified_millis(&metadata).ok_or(ManifestError::SourceUnreadable)?;
            self.entries
                .push(ManifestEntry::file(relative, size, mtime));
            self.paths.push(Some(source.to_path_buf()));
            self.metadata.push(Some(SourceMetadata {
                size: metadata.len(),
                mtime,
            }));
            return Ok(());
        }
        if !metadata.is_dir() {
            if selected_root {
                return Err(ManifestError::SourceUnreadable);
            }
            self.skipped_count += 1;
            return Ok(());
        }
        self.entries
            .push(ManifestEntry::directory(relative.clone()));
        self.paths.push(None);
        self.metadata.push(None);

        let entries = match fs::read_dir(source) {
            Ok(entries) => entries,
            Err(_) if !selected_root => {
                self.skipped_count += 1;
                return Ok(());
            }
            Err(_) => return Err(ManifestError::SourceUnreadable),
        };
        let mut children = entries
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(_) => {
                    self.skipped_count += 1;
                    None
                }
            })
            .collect::<Vec<_>>();
        children.sort_by_key(|left| left.file_name());
        for child in children {
            let Some(name) = child.file_name().to_str().map(str::to_string) else {
                self.skipped_count += 1;
                continue;
            };
            if validate_segment(&name).is_err() {
                self.skipped_count += 1;
                continue;
            }
            let child_relative = format!("{relative}/{}", name.nfc().collect::<String>());
            self.walk_entry(&child.path(), child_relative, false)?;
        }
        Ok(())
    }
}

fn resolve_selected_item(path: &Path) -> Result<PathBuf, ManifestError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| ManifestError::SourceUnreadable)?;
    if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
        fs::canonicalize(path).map_err(|_| ManifestError::SourceUnreadable)
    } else {
        Ok(path.to_path_buf())
    }
}

pub fn parse_manifest(bytes: &[u8], summary: &OfferSummary) -> Result<Manifest, ManifestError> {
    if bytes.is_empty()
        || bytes.len() > MAX_MANIFEST_BYTES
        || bytes.starts_with(&[0xef, 0xbb, 0xbf])
    {
        return Err(ManifestError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::Serialization)?;
    let manifest =
        serde_json::from_str::<Manifest>(text).map_err(|_| ManifestError::Serialization)?;
    validate_manifest(&manifest, summary)?;
    Ok(manifest)
}

pub fn validate_manifest(
    manifest: &Manifest,
    expected_summary: &OfferSummary,
) -> Result<(), ManifestError> {
    if manifest.entries.is_empty() {
        return Err(ManifestError::Empty);
    }
    if manifest.entries.len() > MAX_MANIFEST_ENTRIES {
        return Err(ManifestError::TooManyEntries);
    }
    let mut keys = HashSet::new();
    let mut kinds = HashMap::new();
    let mut previous_top_level = None::<String>;
    for entry in &manifest.entries {
        validate_protocol_path(&entry.path)?;
        let key = path_key(&entry.path);
        if !keys.insert(key) {
            return Err(ManifestError::PathConflict(entry.path.clone()));
        }
        match entry.kind {
            EntryKind::Dir => {
                if entry.size.is_some() || entry.mtime.is_some() || entry.checksum.is_some() {
                    return Err(ManifestError::InvalidEntry(entry.path.clone()));
                }
            }
            EntryKind::File => {
                if entry.size.is_none_or(|size| size < 0)
                    || entry.mtime.is_none()
                    || entry
                        .checksum
                        .as_deref()
                        .is_none_or(|checksum| !valid_checksum(checksum))
                {
                    return Err(ManifestError::InvalidEntry(entry.path.clone()));
                }
            }
        }
        let segments = entry.path.split('/').collect::<Vec<_>>();
        if segments.len() > 1 {
            let mut parent = String::new();
            for (index, segment) in segments[..segments.len() - 1].iter().enumerate() {
                if index > 0 {
                    parent.push('/');
                }
                parent.push_str(segment);
                match kinds.get(&parent) {
                    Some(EntryKind::Dir) => {}
                    Some(EntryKind::File) => {
                        return Err(ManifestError::Hierarchy(entry.path.clone()))
                    }
                    None => return Err(ManifestError::Hierarchy(entry.path.clone())),
                }
            }
        }
        let top_level = segments[0].to_string();
        if previous_top_level
            .as_ref()
            .is_some_and(|previous| previous != &top_level && kinds.contains_key(&top_level))
        {
            return Err(ManifestError::Hierarchy(entry.path.clone()));
        }
        if segments.len() == 1 {
            previous_top_level = Some(top_level);
        }
        kinds.insert(entry.path.clone(), entry.kind);
    }

    let actual = summary_from_manifest(manifest, expected_summary.skipped_count)?;
    if &actual != expected_summary {
        return Err(ManifestError::SummaryMismatch);
    }
    Ok(())
}

pub fn validate_protocol_path(path: &str) -> Result<(), ManifestError> {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.nfc().collect::<String>() != path
    {
        return Err(ManifestError::InvalidPath(path.to_string()));
    }
    let segments = path.split('/').collect::<Vec<_>>();
    if segments.is_empty() || segments.len() > MAX_PATH_SEGMENTS {
        return Err(ManifestError::InvalidPath(path.to_string()));
    }
    for segment in segments {
        validate_segment(segment)?;
    }
    Ok(())
}

fn validate_segment(segment: &str) -> Result<(), ManifestError> {
    if segment.is_empty()
        || segment.len() > MAX_SEGMENT_BYTES
        || matches!(segment, "." | "..")
        || segment.ends_with('.')
        || segment.ends_with(' ')
        || segment.chars().any(|character| {
            character <= '\u{001f}'
                || character == '\u{007f}'
                || matches!(character, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        || is_windows_reserved(segment)
    {
        return Err(ManifestError::InvalidPath(segment.to_string()));
    }
    Ok(())
}

fn valid_checksum(checksum: &str) -> bool {
    match checksum.split_once(':') {
        Some(("none", "none")) => true,
        Some(("sha256" | "blake3", digest)) => {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }
        _ => false,
    }
}

fn is_windows_reserved(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| {
                matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
}

fn path_key(path: &str) -> String {
    path.nfc().map(|character| character.to_ascii_lowercase()).collect()
}

fn summary_from_manifest(
    manifest: &Manifest,
    skipped_count: usize,
) -> Result<OfferSummary, ManifestError> {
    let mut file_count = 0_usize;
    let mut dir_count = 0_usize;
    let mut total_bytes = 0_i64;
    let mut top_level = Vec::new();
    let mut top_level_index = HashMap::<String, usize>::new();

    for entry in &manifest.entries {
        let size = match entry.kind {
            EntryKind::File => {
                file_count += 1;
                let size = entry
                    .size
                    .filter(|size| *size >= 0)
                    .ok_or_else(|| ManifestError::InvalidEntry(entry.path.clone()))?;
                total_bytes = total_bytes
                    .checked_add(size)
                    .ok_or(ManifestError::SourceTooLarge)?;
                size
            }
            EntryKind::Dir => {
                dir_count += 1;
                0
            }
        };
        let name = entry.path.split('/').next().unwrap_or_default();
        let index = match top_level_index.get(name) {
            Some(index) => *index,
            None => {
                let index = top_level.len();
                top_level_index.insert(name.to_string(), index);
                top_level.push(TopLevelSummary {
                    name: name.to_string(),
                    kind: entry.kind,
                    size: 0,
                });
                index
            }
        };
        if entry.path == name && top_level[index].kind != entry.kind {
            return Err(ManifestError::Hierarchy(entry.path.clone()));
        }
        top_level[index].size = top_level[index]
            .size
            .checked_add(size)
            .ok_or(ManifestError::SourceTooLarge)?;
    }
    Ok(OfferSummary {
        top_level_count: top_level.len(),
        top_level: top_level.into_iter().take(32).collect(),
        file_count,
        dir_count,
        total_bytes,
        skipped_count,
    })
}

pub fn etag_for(metadata: SourceMetadata) -> String {
    format!("\"{:016x}-{:016x}\"", metadata.size, metadata.mtime as u64)
}

pub fn metadata_matches(path: &Path, expected: SourceMetadata) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    Ok(!metadata.file_type().is_symlink() && source_metadata_matches(&metadata, expected))
}

pub fn source_metadata_matches(metadata: &Metadata, expected: SourceMetadata) -> bool {
    metadata.is_file()
        && !is_reparse_point(metadata)
        && metadata.len() == expected.size
        && modified_millis(metadata) == Some(expected.mtime)
}

pub fn modified_millis(metadata: &Metadata) -> Option<i64> {
    let millis = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    i64::try_from(millis).ok()
}

#[cfg(windows)]
fn is_reparse_point(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &Metadata) -> bool {
    false
}

pub fn relative_path_to_native(root: &Path, relative: &str) -> Result<PathBuf, ManifestError> {
    validate_protocol_path(relative)?;
    let mut result = root.to_path_buf();
    for component in relative.split('/') {
        result.push(component);
    }
    if result
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ManifestError::InvalidPath(relative.to_string()));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::tempdir;

    use super::*;

    fn summary(entries: Vec<ManifestEntry>) -> (Manifest, OfferSummary) {
        let manifest = Manifest { entries };
        let summary = summary_from_manifest(&manifest, 0).unwrap();
        (manifest, summary)
    }

    #[test]
    fn validates_every_path_grammar_class() {
        for valid in ["a", "Dir/file.txt", "日本語 ファイル.txt", &"x".repeat(255)] {
            assert!(validate_protocol_path(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "", "/a", "a/", "a\\b", ".", "..", "a/./b", "a/../b", "a.", "a ", "a:b", "a*b", "a?b",
            "a\"b", "a<b", "a>b", "a|b", "a\u{0}", "a\u{1f}", "a\u{7f}", "CON", "con.txt",
            "PRN.log", "AUX", "NUL.bin", "COM1", "com9.any", "LPT1", "lpt9.any",
        ] {
            assert!(validate_protocol_path(invalid).is_err(), "{invalid:?}");
        }
        assert!(validate_protocol_path(&format!("a/{}", "x".repeat(256))).is_err());
        assert!(validate_protocol_path(&["a"; 65].join("/")).is_err());
        assert!(validate_protocol_path(&"a".repeat(1025)).is_err());
        assert!(validate_protocol_path("e\u{301}.txt").is_err());
    }

    #[test]
    fn path_keys_use_nfc_and_only_ascii_case_folding() {
        assert_ne!(path_key("Straße.txt"), path_key("STRASSE.TXT"));
        assert_ne!(path_key("ÄB.txt"), path_key("äb.txt"));
        assert_eq!(path_key("Readme.md"), path_key("README.MD"));
        assert_eq!(path_key("e\u{301}.txt"), path_key("é.txt"));
        for (left, right) in [("Straße.txt", "STRASSE.TXT"), ("ÄB.txt", "äb.txt")] {
            let (manifest, offer) = summary(vec![
                ManifestEntry::file(left.into(), 1, 1),
                ManifestEntry::file(right.into(), 1, 1),
            ]);
            assert!(validate_manifest(&manifest, &offer).is_ok());
        }
    }

    #[test]
    fn rejects_casefold_and_nfc_conflicts() {
        let (manifest, mut offer) = summary(vec![
            ManifestEntry::file("File.txt".to_string(), 1, 1),
            ManifestEntry::file("file.txt".to_string(), 1, 1),
        ]);
        offer.file_count = 2;
        offer.total_bytes = 2;
        assert!(matches!(
            validate_manifest(&manifest, &offer),
            Err(ManifestError::PathConflict(_))
        ));
    }

    #[test]
    fn rejects_exact_kind_and_discontiguous_tree_conflicts() {
        let cases = [
            Manifest {
                entries: vec![
                    ManifestEntry::file("same".to_string(), 1, 1),
                    ManifestEntry::file("same".to_string(), 1, 1),
                ],
            },
            Manifest {
                entries: vec![
                    ManifestEntry::directory("item".to_string()),
                    ManifestEntry::file("item".to_string(), 1, 1),
                ],
            },
        ];
        let irrelevant_offer = OfferSummary {
            top_level_count: 0,
            top_level: vec![],
            file_count: 0,
            dir_count: 0,
            total_bytes: 0,
            skipped_count: 0,
        };
        for manifest in cases {
            assert!(matches!(
                validate_manifest(&manifest, &irrelevant_offer),
                Err(ManifestError::PathConflict(_))
            ));
        }

        let discontiguous = Manifest {
            entries: vec![
                ManifestEntry::directory("A".to_string()),
                ManifestEntry::file("A/one".to_string(), 1, 1),
                ManifestEntry::directory("B".to_string()),
                ManifestEntry::file("A/two".to_string(), 1, 1),
            ],
        };
        assert!(matches!(
            validate_manifest(&discontiguous, &irrelevant_offer),
            Err(ManifestError::Hierarchy(_))
        ));
    }

    #[test]
    fn manifest_parser_enforces_empty_bom_byte_and_entry_limits() {
        let offer = OfferSummary {
            top_level_count: 1,
            top_level: vec![TopLevelSummary {
                name: "file".to_string(),
                kind: EntryKind::File,
                size: 1,
            }],
            file_count: 1,
            dir_count: 0,
            total_bytes: 1,
            skipped_count: 0,
        };
        assert!(parse_manifest(&[], &offer).is_err());
        assert!(parse_manifest(b"\xef\xbb\xbf{}", &offer).is_err());
        assert!(parse_manifest(&vec![b' '; MAX_MANIFEST_BYTES + 1], &offer).is_err());

        let too_many = Manifest {
            entries: (0..=MAX_MANIFEST_ENTRIES)
                .map(|index| ManifestEntry::file(format!("f{index}"), 1, 1))
                .collect(),
        };
        assert_eq!(
            validate_manifest(&too_many, &offer),
            Err(ManifestError::TooManyEntries)
        );
    }

    #[test]
    fn requires_explicit_parent_directories_before_descendants() {
        let (manifest, offer) = summary(vec![ManifestEntry::file(
            "folder/file.txt".to_string(),
            1,
            1,
        )]);
        assert!(matches!(
            validate_manifest(&manifest, &offer),
            Err(ManifestError::Hierarchy(_))
        ));

        let (manifest, offer) = summary(vec![
            ManifestEntry::file("folder".to_string(), 1, 1),
            ManifestEntry::file("folder/child".to_string(), 1, 1),
        ]);
        assert!(matches!(
            validate_manifest(&manifest, &offer),
            Err(ManifestError::Hierarchy(_))
        ));
    }

    #[test]
    fn rejects_wrong_kind_fields_and_summary_mismatch() {
        let manifest = Manifest {
            entries: vec![ManifestEntry {
                path: "dir".to_string(),
                kind: EntryKind::Dir,
                size: Some(1),
                mtime: None,
                checksum: None,
            }],
        };
        let offer = OfferSummary {
            top_level_count: 1,
            top_level: vec![TopLevelSummary {
                name: "dir".to_string(),
                kind: EntryKind::Dir,
                size: 0,
            }],
            file_count: 0,
            dir_count: 1,
            total_bytes: 0,
            skipped_count: 0,
        };
        assert!(matches!(
            validate_manifest(&manifest, &offer),
            Err(ManifestError::InvalidEntry(_))
        ));

        let (manifest, mut offer) = summary(vec![ManifestEntry::file("file".to_string(), 1, 1)]);
        offer.total_bytes = 2;
        assert_eq!(
            validate_manifest(&manifest, &offer),
            Err(ManifestError::SummaryMismatch)
        );
    }

    #[test]
    fn builds_directories_files_empty_directories_and_skips_links() {
        let root = tempdir().unwrap();
        let tree = root.path().join("Tree");
        fs::create_dir_all(tree.join("empty")).unwrap();
        fs::create_dir_all(tree.join("sub")).unwrap();
        let mut file = fs::File::create(tree.join("sub/file.txt")).unwrap();
        file.write_all(b"hello").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tree.join("sub/file.txt"), tree.join("link")).unwrap();

        let built = build_manifest(&[tree]).unwrap();
        let paths = built
            .manifest
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            ["Tree", "Tree/empty", "Tree/sub", "Tree/sub/file.txt"]
        );
        #[cfg(unix)]
        assert_eq!(built.summary.skipped_count, 1);
        assert_eq!(built.summary.file_count, 1);
        assert_eq!(built.summary.dir_count, 3);
        assert_eq!(built.summary.total_bytes, 5);
    }

    #[test]
    fn ignores_unknown_manifest_fields() {
        let offer = OfferSummary {
            top_level_count: 1,
            top_level: vec![TopLevelSummary {
                name: "file.txt".to_string(),
                kind: EntryKind::File,
                size: 1,
            }],
            file_count: 1,
            dir_count: 0,
            total_bytes: 1,
            skipped_count: 0,
        };
        let bytes = br#"{"entries":[{"path":"file.txt","kind":"file","size":1,"mtime":1,"checksum":"none:none","futureEntryField":true}],"futureManifestField":{"version":2}}"#;
        let manifest = parse_manifest(bytes, &offer).unwrap();
        assert_eq!(manifest.entries.len(), 1);
    }

    #[test]
    fn rejects_malformed_checksum_values() {
        let summary = OfferSummary {
            top_level_count: 1,
            top_level: vec![TopLevelSummary {
                name: "file.txt".to_string(),
                kind: EntryKind::File,
                size: 1,
            }],
            file_count: 1,
            dir_count: 0,
            total_bytes: 1,
            skipped_count: 0,
        };
        for checksum in [
            "none:bad",
            "sha256:ABCDEF",
            "sha256:abcd",
            "md5:d41d8cd98f00b204e9800998ecf8427e",
        ] {
            let mut manifest = Manifest {
                entries: vec![ManifestEntry::file("file.txt".to_string(), 1, 1)],
            };
            manifest.entries[0].checksum = Some(checksum.to_string());
            assert!(validate_manifest(&manifest, &summary).is_err());
        }
    }

    #[test]
    fn manifest_bytes_are_stable_for_the_session() {
        let root = tempdir().unwrap();
        let file = root.path().join("file.txt");
        fs::write(&file, b"first").unwrap();
        let built = build_manifest(std::slice::from_ref(&file)).unwrap();
        let original = built.bytes.clone();
        fs::write(file, b"changed later").unwrap();
        assert_eq!(built.bytes, original);
    }
}
