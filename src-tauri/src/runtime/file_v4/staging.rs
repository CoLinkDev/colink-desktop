use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use filetime::{set_file_mtime, FileTime};
use uuid::Uuid;

use super::manifest::{relative_path_to_native, EntryKind, Manifest, ManifestError};

pub const REASON_NAME_CONFLICT: &str = "colink:transfer.name_conflict.v1";
pub const REASON_WRITE_FAILED: &str = "colink:transfer.write_failed.v1";
pub const REASON_DESTINATION_EXISTS: &str = "colink:transfer.destination_exists.v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryFailure {
    pub index: usize,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedItem {
    pub source_name: String,
    pub published_name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationResult {
    pub published: Vec<PublishedItem>,
    pub failures: Vec<EntryFailure>,
}

pub struct StagingArea {
    destination: PathBuf,
    root: PathBuf,
    manifest: Manifest,
    failed: BTreeMap<usize, String>,
    failed_prefixes: HashSet<String>,
    successful: HashSet<usize>,
    validators: HashMap<usize, String>,
    checksum_failures: HashMap<usize, u8>,
    publishing: bool,
    authorized_target: Option<PathBuf>,
    #[cfg(test)]
    pub(super) write_fault: Option<(usize, u64, io::ErrorKind)>,
}

impl StagingArea {
    pub fn create(destination: &Path, session_id: Uuid, manifest: Manifest) -> io::Result<Self> {
        let root = destination.join(format!(".colink-partial-{session_id}"));
        create_private_dir(&root)?;
        Ok(Self {
            destination: destination.to_path_buf(),
            root,
            manifest,
            failed: BTreeMap::new(),
            failed_prefixes: HashSet::new(),
            successful: HashSet::new(),
            validators: HashMap::new(),
            checksum_failures: HashMap::new(),
            publishing: false,
            authorized_target: None,
            #[cfg(test)]
            write_fault: None,
        })
    }

    pub fn create_authorized(
        authorized_target: &Path,
        session_id: Uuid,
        manifest: Manifest,
    ) -> io::Result<Self> {
        let destination = authorized_target.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "authorized path has no parent")
        })?;
        revalidate_authorized_parent(destination)?;
        let mut area = Self::create(destination, session_id, manifest)?;
        area.authorized_target = Some(authorized_target.to_path_buf());
        Ok(area)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn entry_succeeded(&self, index: usize) -> bool {
        self.successful.contains(&index)
    }

    pub fn entry_failed(&self, index: usize) -> bool {
        self.failed.contains_key(&index)
    }

    pub fn restart_file(&mut self, index: usize) -> io::Result<()> {
        let path = self.staged_file_path(index)?;
        self.successful.remove(&index);
        self.validators.remove(&index);
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub fn checksum_mismatch_is_final(&mut self, index: usize) -> bool {
        let failures = self.checksum_failures.entry(index).or_default();
        *failures = failures.saturating_add(1);
        *failures >= 2
    }

    pub fn validator(&self, index: usize) -> Option<&str> {
        self.validators.get(&index).map(String::as_str)
    }

    pub fn set_validator(&mut self, index: usize, validator: String) {
        self.validators.insert(index, validator);
    }

    pub fn staged_file_path(&self, index: usize) -> io::Result<PathBuf> {
        let entry =
            self.manifest.entries.get(index).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "entry index is invalid")
            })?;
        if entry.kind != EntryKind::File {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry is not a file",
            ));
        }
        relative_path_to_native(&self.root, &entry.path).map_err(manifest_io)
    }

    pub fn complete_staged_file(&mut self, index: usize) -> io::Result<()> {
        let entry = self
            .manifest
            .entries
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "entry index is invalid"))?
            .clone();
        let path = self.staged_file_path(index)?;
        let size = i64::try_from(fs::metadata(&path)?.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file is too large"))?;
        if entry.size != Some(size) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "file size does not match manifest",
            ));
        }
        if let Some(mtime) = entry.mtime {
            let _ = set_file_mtime(&path, file_time_from_millis(mtime));
        }
        self.failed.remove(&index);
        self.successful.insert(index);
        Ok(())
    }

    pub fn prepare_entries(&mut self) {
        let mut seen_native = HashMap::<PathBuf, usize>::new();
        for index in 0..self.manifest.entries.len() {
            let entry = self.manifest.entries[index].clone();
            if self.is_below_failed_prefix(&entry.path) {
                self.fail(index, REASON_NAME_CONFLICT);
                continue;
            }
            let path = match relative_path_to_native(&self.root, &entry.path) {
                Ok(path) => path,
                Err(_) => {
                    self.fail(index, REASON_NAME_CONFLICT);
                    continue;
                }
            };
            let native_key = native_collision_key(&path);
            if seen_native.insert(native_key, index).is_some() {
                self.fail(index, REASON_NAME_CONFLICT);
                if entry.kind == EntryKind::Dir {
                    self.failed_prefixes.insert(entry.path.clone());
                }
                continue;
            }
            if entry.kind == EntryKind::Dir {
                match fs::create_dir(&path) {
                    Ok(()) => {
                        self.successful.insert(index);
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        self.fail(index, REASON_NAME_CONFLICT);
                        self.failed_prefixes.insert(entry.path.clone());
                    }
                    Err(_) => {
                        self.fail(index, REASON_WRITE_FAILED);
                        self.failed_prefixes.insert(entry.path.clone());
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn write_file(&mut self, index: usize, bytes: &[u8]) -> io::Result<()> {
        self.write_unverified_file(index, bytes)?;
        if !self.entry_failed(index) {
            self.complete_staged_file(index)?;
        }
        Ok(())
    }

    pub fn write_unverified_file(&mut self, index: usize, bytes: &[u8]) -> io::Result<()> {
        let entry = self
            .manifest
            .entries
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "entry index is invalid"))?
            .clone();
        if entry.kind != EntryKind::File {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry is not a file",
            ));
        }
        if self.is_below_failed_prefix(&entry.path) || self.failed.contains_key(&index) {
            return Ok(());
        }
        let expected_size = entry.size.unwrap_or(-1);
        if expected_size < 0 || bytes.len() as i64 != expected_size {
            self.fail(index, REASON_WRITE_FAILED);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "file size does not match manifest",
            ));
        }
        let path = relative_path_to_native(&self.root, &entry.path).map_err(manifest_io)?;
        let result = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| io::Write::write_all(&mut file, bytes));
        if let Err(error) = result {
            self.fail(
                index,
                if error.kind() == io::ErrorKind::AlreadyExists {
                    REASON_NAME_CONFLICT
                } else {
                    REASON_WRITE_FAILED
                },
            );
            return Err(error);
        }
        Ok(())
    }

    pub fn mark_failed(&mut self, index: usize, reason: &str) {
        self.fail(index, reason);
    }

    pub fn mark_incomplete_files_failed(&mut self, reason: &str) {
        let indices = self
            .manifest
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (entry.kind == EntryKind::File && !self.successful.contains(&index))
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        for index in indices {
            self.fail(index, reason);
        }
    }

    pub fn cancel(self) -> io::Result<()> {
        if self.publishing {
            return Err(io::Error::other("publication has started"));
        }
        if self.authorized_target.is_some() {
            revalidate_authorized_parent(&self.destination)?;
        }
        remove_staging(&self.root)
    }

    pub fn publish(&mut self) -> io::Result<PublicationResult> {
        self.publish_with_parent_check(revalidate_authorized_parent)
    }

    fn publish_with_parent_check(
        &mut self,
        revalidate: impl Fn(&Path) -> io::Result<()>,
    ) -> io::Result<PublicationResult> {
        self.publishing = true;
        let mut published = Vec::new();
        let top_levels = self.top_level_entries();
        for (index, source_name) in top_levels {
            if !self.top_level_has_success(index, &source_name) {
                continue;
            }
            if self.authorized_target.is_some() && revalidate(&self.destination).is_err() {
                self.fail_subtree(&source_name, REASON_WRITE_FAILED);
                continue;
            }
            let staged = self.root.join(&source_name);
            if !staged.exists() {
                continue;
            }
            let target = if let Some(authorized) = self.authorized_target.as_ref() {
                match rename_no_replace(&staged, authorized) {
                    Ok(()) => Some(authorized.clone()),
                    Err(error) => {
                        let reason = if error.kind() == io::ErrorKind::AlreadyExists {
                            REASON_DESTINATION_EXISTS
                        } else {
                            REASON_WRITE_FAILED
                        };
                        self.fail_subtree(&source_name, reason);
                        None
                    }
                }
            } else {
                let mut suffix = 0_u64;
                loop {
                    let candidate = publication_target(
                        &self.destination,
                        &source_name,
                        self.manifest.entries[index].kind,
                        suffix,
                    );
                    match rename_no_replace(&staged, &candidate) {
                        Ok(()) => break Some(candidate),
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            suffix = suffix.saturating_add(1);
                        }
                        Err(_) => {
                            self.fail_subtree(&source_name, REASON_WRITE_FAILED);
                            break None;
                        }
                    }
                }
            };
            if let Some(target) = target {
                let published_name = target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&source_name)
                    .to_string();
                published.push(PublishedItem {
                    source_name,
                    published_name,
                    path: target,
                });
            }
        }
        // Do not follow a replaced parent during best-effort cleanup either.
        if self.authorized_target.is_none() || revalidate_authorized_parent(&self.destination).is_ok() {
            let _ = remove_staging(&self.root);
        }
        Ok(PublicationResult {
            published,
            failures: self
                .failed
                .iter()
                .map(|(index, reason)| EntryFailure {
                    index: *index,
                    reason: reason.clone(),
                })
                .collect(),
        })
    }

    fn fail_subtree(&mut self, root: &str, reason: &str) {
        let prefix = format!("{root}/");
        let indices = self
            .manifest
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (entry.path == root || entry.path.starts_with(&prefix)).then_some(index)
            })
            .collect::<Vec<_>>();
        for index in indices {
            self.fail(index, reason);
        }
    }

    fn fail(&mut self, index: usize, reason: &str) {
        self.successful.remove(&index);
        self.failed
            .entry(index)
            .or_insert_with(|| reason.to_string());
    }

    fn is_below_failed_prefix(&self, path: &str) -> bool {
        self.failed_prefixes.iter().any(|prefix| {
            path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/')
        })
    }

    fn top_level_entries(&self) -> Vec<(usize, String)> {
        self.manifest
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.path.contains('/'))
            .map(|(index, entry)| (index, entry.path.clone()))
            .collect()
    }

    fn top_level_has_success(&self, index: usize, name: &str) -> bool {
        self.successful.contains(&index)
            || self
                .manifest
                .entries
                .iter()
                .enumerate()
                .any(|(child_index, entry)| {
                    entry.path.starts_with(name)
                        && entry.path.as_bytes().get(name.len()) == Some(&b'/')
                        && self.successful.contains(&child_index)
                })
    }
}

impl Drop for StagingArea {
    fn drop(&mut self) {
        if !self.publishing {
            let _ = remove_staging(&self.root);
        }
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn publication_target(
    destination: &Path,
    source_name: &str,
    kind: EntryKind,
    suffix: u64,
) -> PathBuf {
    if suffix == 0 {
        return destination.join(source_name);
    }
    if kind == EntryKind::Dir {
        return destination.join(format!("{source_name} ({suffix})"));
    }
    let path = Path::new(source_name);
    let extension = path.extension().and_then(|value| value.to_str());
    let stem = path.file_stem().and_then(|value| value.to_str());
    match (stem, extension) {
        (Some(stem), Some(extension)) if !stem.is_empty() => {
            destination.join(format!("{stem} ({suffix}).{extension}"))
        }
        _ => destination.join(format!("{source_name} ({suffix})")),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn rename_no_replace(source: &Path, target: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains NUL"))?;
    let target = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "target path contains NUL"))?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn rename_no_replace(source: &Path, target: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains NUL"))?;
    let target = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "target path contains NUL"))?;
    let result = unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_no_replace(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let target = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            windows::core::PCWSTR(source.as_ptr()),
            windows::core::PCWSTR(target.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            let code = (error.code().0 as u32 & 0xffff) as i32;
            let kind = if matches!(code, 80 | 183) {
                io::ErrorKind::AlreadyExists
            } else {
                io::ErrorKind::Other
            };
            Err(io::Error::new(kind, error))
        }
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    windows
)))]
fn rename_no_replace(_source: &Path, _target: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic no-replace publication is unavailable",
    ))
}

fn file_time_from_millis(millis: i64) -> FileTime {
    FileTime::from_unix_time(
        millis.div_euclid(1000),
        (millis.rem_euclid(1000) as u32) * 1_000_000,
    )
}

fn remove_staging(root: &Path) -> io::Result<()> {
    match fs::remove_dir_all(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn revalidate_authorized_parent(parent: &Path) -> io::Result<()> {
    crate::runtime::filesystem::revalidate_upload_parent(parent)
        .map(|_| ())
        .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error.message))
}

fn manifest_io(error: ManifestError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

fn native_collision_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::runtime::file_v4::manifest::ManifestEntry;

    fn manifest() -> Manifest {
        Manifest {
            entries: vec![
                ManifestEntry::directory("Tree".to_string()),
                ManifestEntry::directory("Tree/empty".to_string()),
                ManifestEntry::file("Tree/a.txt".to_string(), 1, 1_763_800_000_000),
                ManifestEntry::file("single.txt".to_string(), 1, 1_763_800_000_000),
            ],
        }
    }

    #[test]
    fn publishes_with_conflict_names_and_preserves_empty_directories() {
        let destination = tempdir().unwrap();
        fs::create_dir(destination.path().join("Tree")).unwrap();
        fs::write(destination.path().join("single.txt"), b"existing").unwrap();
        let mut staging =
            StagingArea::create(destination.path(), Uuid::new_v4(), manifest()).unwrap();
        staging.prepare_entries();
        staging.write_file(2, b"a").unwrap();
        staging.write_file(3, b"b").unwrap();
        let result = staging.publish().unwrap();
        assert_eq!(
            result
                .published
                .iter()
                .map(|item| item.published_name.as_str())
                .collect::<Vec<_>>(),
            ["Tree (1)", "single (1).txt"]
        );
        assert!(destination.path().join("Tree (1)/empty").is_dir());
        assert_eq!(
            fs::read(destination.path().join("single (1).txt")).unwrap(),
            b"b"
        );
    }

    #[test]
    fn publication_conflict_names_follow_entry_kind_and_last_extension() {
        let destination = Path::new("destination");
        for (name, kind, expected) in [
            ("a.exe", EntryKind::File, "a (1).exe"),
            ("a", EntryKind::File, "a (1)"),
            (".env", EntryKind::File, ".env (1)"),
            ("archive.tar.gz", EntryKind::File, "archive.tar (1).gz"),
            ("my.folder", EntryKind::Dir, "my.folder (1)"),
        ] {
            assert_eq!(
                publication_target(destination, name, kind, 1),
                destination.join(expected)
            );
        }
    }

    #[test]
    fn partial_tree_is_published_and_failures_are_reported() {
        let destination = tempdir().unwrap();
        let mut staging =
            StagingArea::create(destination.path(), Uuid::new_v4(), manifest()).unwrap();
        staging.prepare_entries();
        staging.write_file(2, b"a").unwrap();
        staging.mark_failed(3, "colink:transfer.source_changed.v1");
        let result = staging.publish().unwrap();
        assert_eq!(result.published.len(), 1);
        assert!(destination.path().join("Tree/a.txt").is_file());
        assert_eq!(result.failures[0].index, 3);
    }

    #[test]
    fn cancel_before_publication_removes_everything_and_publishes_nothing() {
        let destination = tempdir().unwrap();
        let staging_root;
        {
            let mut staging =
                StagingArea::create(destination.path(), Uuid::new_v4(), manifest()).unwrap();
            staging_root = staging.root().to_path_buf();
            staging.prepare_entries();
            staging.write_file(2, b"a").unwrap();
            staging.cancel().unwrap();
        }
        assert!(!staging_root.exists());
        assert!(!destination.path().join("Tree").exists());
    }

    #[test]
    fn cancel_is_rejected_after_publication_starts() {
        let destination = tempdir().unwrap();
        let mut staging =
            StagingArea::create(destination.path(), Uuid::new_v4(), manifest()).unwrap();
        staging.prepare_entries();
        staging.write_file(2, b"a").unwrap();
        staging.publishing = true;
        assert!(staging.cancel().is_err());
    }

    #[test]
    fn authorized_publication_never_renames_or_overwrites() {
        let destination = tempdir().unwrap();
        let target = fs::canonicalize(destination.path()).unwrap().join("exact.txt");
        let single = Manifest {
            entries: vec![ManifestEntry::file(
                "exact.txt".to_string(),
                1,
                1_763_800_000_000,
            )],
        };
        let mut staging = StagingArea::create_authorized(&target, Uuid::new_v4(), single).unwrap();
        staging.prepare_entries();
        staging.write_file(0, b"x").unwrap();
        fs::write(&target, b"existing").unwrap();
        let result = staging.publish().unwrap();
        assert!(result.published.is_empty());
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert_eq!(result.failures[0].reason, REASON_DESTINATION_EXISTS);
    }

    #[test]
    fn authorized_publication_uses_target_despite_different_file_name() {
        let destination = tempdir().unwrap();
        let target = fs::canonicalize(destination.path()).unwrap().join("exact.txt");
        let manifest = Manifest {
            entries: vec![ManifestEntry::file(
                "other.txt".to_string(),
                1,
                1_763_800_000_000,
            )],
        };
        let mut staging =
            StagingArea::create_authorized(&target, Uuid::new_v4(), manifest).unwrap();
        staging.prepare_entries();
        staging.write_file(0, b"x").unwrap();
        let result = staging.publish().unwrap();
        assert!(result.failures.is_empty());
        assert_eq!(result.published[0].path, target);
        assert_eq!(fs::read(&target).unwrap(), b"x");
        assert!(!destination.path().join("other.txt").exists());
    }

    #[test]
    fn authorized_publication_uses_target_despite_different_directory_name() {
        let destination = tempdir().unwrap();
        let target = fs::canonicalize(destination.path()).unwrap().join("renamed");
        let manifest = Manifest { entries: vec![
            ManifestEntry::directory("original".to_string()),
            ManifestEntry::file("original/a.txt".to_string(), 1, 0),
        ] };
        let mut staging = StagingArea::create_authorized(&target, Uuid::new_v4(), manifest).unwrap();
        staging.prepare_entries();
        staging.write_file(1, b"x").unwrap();
        let result = staging.publish().unwrap();
        assert!(result.failures.is_empty());
        assert_eq!(result.published[0].path, target);
        assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"x");
        assert!(!destination.path().join("original").exists());
    }

    #[test]
    fn authorized_publication_revalidation_failure_removes_staging_and_preserves_target() {
        let destination = tempdir().unwrap();
        let target = fs::canonicalize(destination.path()).unwrap().join("target");
        let manifest = Manifest { entries: vec![ManifestEntry::file("source".into(), 1, 0)] };
        let mut staging = StagingArea::create_authorized(&target, Uuid::new_v4(), manifest).unwrap();
        staging.prepare_entries();
        staging.write_file(0, b"x").unwrap();
        fs::write(&target, b"existing").unwrap();
        let result = staging.publish_with_parent_check(|_| Err(io::ErrorKind::PermissionDenied.into())).unwrap();
        assert!(result.published.is_empty());
        assert_eq!(result.failures[0].reason, REASON_WRITE_FAILED);
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert!(!staging.root().exists());
    }

    #[cfg(windows)]
    #[test]
    fn authorized_staging_rejects_replaced_parent_junction() {
        let root = tempdir().unwrap();
        let parent = root.path().join("parent");
        let outside = root.path().join("outside");
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&outside).unwrap();
        let target = fs::canonicalize(&parent).unwrap().join("target");
        fs::remove_dir(&parent).unwrap();
        let output = std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
            .arg(&parent).arg(&outside).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let result = StagingArea::create_authorized(&target, Uuid::new_v4(), Manifest { entries: vec![] });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_dir(&parent).unwrap();
    }

    #[test]
    fn entry_creation_is_no_replace() {
        let destination = tempdir().unwrap();
        let mut staging =
            StagingArea::create(destination.path(), Uuid::new_v4(), manifest()).unwrap();
        staging.prepare_entries();
        let file = staging.root().join("Tree/a.txt");
        fs::write(&file, b"other").unwrap();
        assert!(staging.write_file(2, b"a").is_err());
        assert_eq!(fs::read(file).unwrap(), b"other");
    }
}
