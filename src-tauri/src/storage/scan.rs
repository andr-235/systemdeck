use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use windows::Win32::Globalization::{CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringOrdinal};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::storage::file_types::{
    FILE_TYPE_CATEGORIES, FileTypeCategory, classify_file_type_category,
};

pub const DEFAULT_MAX_LARGEST_FILES: usize = 100;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ScanError {
    #[error("Сканирование другого тома уже выполняется")]
    AlreadyActive,
    #[error("Нет активного сканирования")]
    NotActive,
    #[error("Invalid fixed-volume id")]
    InvalidVolume,
    #[error("Scan cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEntryKind {
    File,
    Directory,
    Other,
    ReparsePoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanEntryMetadata {
    pub size_bytes: u64,
    pub is_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDirEntry {
    pub name: String,
    pub kind: ScanEntryKind,
    /// `None` — metadata недоступна (stat error), запись пропускается.
    pub metadata: Option<ScanEntryMetadata>,
}

pub trait ScanFs: Send + Sync {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<ScanDirEntry>>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemScanFs;

impl ScanFs for SystemScanFs {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<ScanDirEntry>> {
        use std::os::windows::fs::MetadataExt;

        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let metadata = entry.metadata();
            let (kind, metadata) = match metadata {
                Ok(meta) => {
                    let attributes = meta.file_attributes();
                    let is_reparse_point = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
                    let kind = if is_reparse_point {
                        ScanEntryKind::ReparsePoint
                    } else if meta.is_dir() {
                        ScanEntryKind::Directory
                    } else if meta.is_file() {
                        ScanEntryKind::File
                    } else {
                        ScanEntryKind::Other
                    };
                    (
                        kind,
                        Some(ScanEntryMetadata {
                            size_bytes: meta.len(),
                            is_file: meta.is_file(),
                        }),
                    )
                }
                Err(_) => {
                    let kind = match entry.file_type() {
                        Ok(file_type) if file_type.is_symlink() => ScanEntryKind::ReparsePoint,
                        Ok(file_type) if file_type.is_dir() => ScanEntryKind::Directory,
                        Ok(file_type) if file_type.is_file() => ScanEntryKind::File,
                        _ => ScanEntryKind::Other,
                    };
                    (kind, None)
                }
            };
            entries.push(ScanDirEntry {
                name,
                kind,
                metadata,
            });
        }
        Ok(entries)
    }
}

pub trait ScanClock: Send + Sync {
    fn epoch_ms(&self) -> u64;
    fn monotonic_ms(&self) -> u64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemScanClock;

impl ScanClock for SystemScanClock {
    fn epoch_ms(&self) -> u64 {
        crate::util::time::now_epoch_ms()
    }

    fn monotonic_ms(&self) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargestFileEntry {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub category: FileTypeCategory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTypeTotal {
    pub category: FileTypeCategory,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryNode {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub files_bytes: u64,
    pub file_count: u64,
    pub inaccessible: bool,
    pub children: Vec<DirectoryNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub volume_id: String,
    pub timestamp: u64,
    pub duration_ms: u64,
    pub total_bytes: u64,
    pub file_count: u64,
    pub inaccessible_directories: u64,
    pub tree: DirectoryNode,
    pub largest_files: Vec<LargestFileEntry>,
    pub type_totals: Vec<FileTypeTotal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scanned_entries: u64,
    pub scanned_bytes: u64,
    pub inaccessible_directories: u64,
    pub current_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanTreeResult {
    pub tree: DirectoryNode,
    pub largest_files: Vec<LargestFileEntry>,
    pub type_totals: Vec<FileTypeTotal>,
    pub inaccessible_directories: u64,
    pub scanned_entries: u64,
    pub scanned_bytes: u64,
    pub total_bytes: u64,
    pub file_count: u64,
}

pub struct ScanOptions<'a> {
    pub max_largest_files: usize,
    pub is_cancelled: &'a dyn Fn() -> bool,
    pub on_progress: &'a mut dyn FnMut(ScanProgress),
}

/// Фиксированный том — буква диска с двоеточием ("C:").
pub fn is_fixed_volume_id(volume_id: &str) -> bool {
    let bytes = volume_id.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Корневой путь тома с завершающим разделителем ("C:" -> "C:\\").
pub fn volume_root_path(volume_id: &str) -> Result<PathBuf, ScanError> {
    if !is_fixed_volume_id(volume_id) {
        return Err(ScanError::InvalidVolume);
    }
    Ok(PathBuf::from(format!("{volume_id}\\")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TopEntry {
    size_bytes: u64,
    discovery: u64,
    entry: LargestFileEntry,
}

impl Ord for TopEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.size_bytes
            .cmp(&other.size_bytes)
            .then_with(|| other.discovery.cmp(&self.discovery))
    }
}

impl PartialOrd for TopEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct WalkState<'a> {
    max_largest_files: usize,
    largest_files: BinaryHeap<Reverse<TopEntry>>,
    type_totals: [FileTypeTotal; FILE_TYPE_CATEGORIES.len()],
    scanned_entries: u64,
    scanned_bytes: u64,
    inaccessible_directories: u64,
    discovery_counter: u64,
    is_cancelled: &'a dyn Fn() -> bool,
    on_progress: &'a mut dyn FnMut(ScanProgress),
}

impl<'a> WalkState<'a> {
    fn new(options: ScanOptions<'a>) -> Self {
        let type_totals = FILE_TYPE_CATEGORIES.map(|category| FileTypeTotal {
            category,
            size_bytes: 0,
            file_count: 0,
        });
        Self {
            max_largest_files: options.max_largest_files,
            largest_files: BinaryHeap::new(),
            type_totals,
            scanned_entries: 0,
            scanned_bytes: 0,
            inaccessible_directories: 0,
            discovery_counter: 0,
            is_cancelled: options.is_cancelled,
            on_progress: options.on_progress,
        }
    }

    fn check_cancelled(&self) -> Result<(), ScanError> {
        if (self.is_cancelled)() {
            Err(ScanError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn emit_progress(&mut self, current_path: &Path) {
        let progress = ScanProgress {
            scanned_entries: self.scanned_entries,
            scanned_bytes: self.scanned_bytes,
            inaccessible_directories: self.inaccessible_directories,
            current_path: current_path.to_string_lossy().into_owned(),
        };
        (self.on_progress)(progress);
    }

    fn add_largest_file(&mut self, size_bytes: u64, entry: LargestFileEntry) {
        if self.max_largest_files == 0 {
            return;
        }
        let discovery = self.discovery_counter;
        self.discovery_counter = self.discovery_counter.saturating_add(1);
        let candidate = TopEntry {
            size_bytes,
            discovery,
            entry,
        };
        if self.largest_files.len() < self.max_largest_files {
            self.largest_files.push(Reverse(candidate));
            return;
        }
        let should_replace = self
            .largest_files
            .peek()
            .is_some_and(|Reverse(worst)| size_bytes > worst.size_bytes);
        if should_replace {
            self.largest_files.pop();
            self.largest_files.push(Reverse(candidate));
        }
    }

    fn add_type_total(&mut self, category: FileTypeCategory, size_bytes: u64) {
        let total = &mut self.type_totals[category.index()];
        total.size_bytes = total.size_bytes.saturating_add(size_bytes);
        total.file_count = total.file_count.saturating_add(1);
    }

    fn largest_files_snapshot(&self) -> Vec<LargestFileEntry> {
        let mut entries: Vec<TopEntry> = self
            .largest_files
            .iter()
            .map(|Reverse(entry)| entry.clone())
            .collect();
        entries.sort_by(|left, right| {
            right
                .size_bytes
                .cmp(&left.size_bytes)
                .then_with(|| left.discovery.cmp(&right.discovery))
        });
        entries.into_iter().map(|entry| entry.entry).collect()
    }
}

fn join_path(dir_path: &Path, name: &str) -> PathBuf {
    dir_path.join(name)
}

fn root_node_name(root_path: &Path) -> String {
    let text = root_path.to_string_lossy();
    let trimmed = text.trim_end_matches('\\');
    match trimmed.rfind('\\') {
        Some(index) => trimmed[index + 1..].to_owned(),
        None => trimmed.to_owned(),
    }
}

fn compare_names_ordinal(left: &str, right: &str) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }
    let left_wide: Vec<u16> = left.encode_utf16().collect();
    let right_wide: Vec<u16> = right.encode_utf16().collect();
    // SAFETY: CompareStringOrdinal принимает валидные срезы UTF-16 и не удерживает их.
    let result = unsafe { CompareStringOrdinal(&left_wide, &right_wide, true) };
    if result == CSTR_LESS_THAN {
        Ordering::Less
    } else if result == CSTR_GREATER_THAN {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

fn walk_directory(
    dir_path: &Path,
    dir_name: &str,
    fs: &dyn ScanFs,
    state: &mut WalkState<'_>,
) -> Result<DirectoryNode, ScanError> {
    state.check_cancelled()?;
    let entries = match fs.read_dir(dir_path) {
        Ok(entries) => entries,
        Err(_) => {
            state.inaccessible_directories = state.inaccessible_directories.saturating_add(1);
            state.scanned_entries = state.scanned_entries.saturating_add(1);
            state.emit_progress(dir_path);
            return Ok(DirectoryNode {
                name: dir_name.to_owned(),
                path: dir_path.to_string_lossy().into_owned(),
                size_bytes: 0,
                files_bytes: 0,
                file_count: 0,
                inaccessible: true,
                children: Vec::new(),
            });
        }
    };

    state.scanned_entries = state.scanned_entries.saturating_add(entries.len() as u64);

    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries {
        match entry.kind {
            ScanEntryKind::Directory => dirs.push(entry),
            ScanEntryKind::File | ScanEntryKind::Other => files.push(entry),
            ScanEntryKind::ReparsePoint => {}
        }
    }

    let mut files_bytes = 0u64;
    let mut file_count = 0u64;
    for file in files {
        state.check_cancelled()?;
        if let Some(metadata) = file.metadata
            && metadata.is_file
        {
            let file_size = metadata.size_bytes;
            let file_path = join_path(dir_path, &file.name);
            let category = classify_file_type_category(&file.name);
            state.scanned_bytes = state.scanned_bytes.saturating_add(file_size);
            files_bytes = files_bytes.saturating_add(file_size);
            file_count = file_count.saturating_add(1);
            state.add_largest_file(
                file_size,
                LargestFileEntry {
                    path: file_path.to_string_lossy().into_owned(),
                    name: file.name,
                    size_bytes: file_size,
                    category,
                },
            );
            state.add_type_total(category, file_size);
        }
        state.emit_progress(dir_path);
    }

    dirs.sort_by(|left, right| compare_names_ordinal(&left.name, &right.name));
    let mut children = Vec::with_capacity(dirs.len());
    let mut children_bytes = 0u64;
    for subdir in dirs {
        state.check_cancelled()?;
        let child_path = join_path(dir_path, &subdir.name);
        let child = walk_directory(&child_path, &subdir.name, fs, state)?;
        children_bytes = children_bytes.saturating_add(child.size_bytes);
        file_count = file_count.saturating_add(child.file_count);
        children.push(child);
    }
    children.sort_by_key(|child| Reverse(child.size_bytes));

    Ok(DirectoryNode {
        name: dir_name.to_owned(),
        path: dir_path.to_string_lossy().into_owned(),
        size_bytes: files_bytes.saturating_add(children_bytes),
        files_bytes,
        file_count,
        inaccessible: false,
        children,
    })
}

pub fn scan_tree(
    root_path: &Path,
    fs: &dyn ScanFs,
    options: ScanOptions<'_>,
) -> Result<ScanTreeResult, ScanError> {
    let root_name = root_node_name(root_path);
    let mut state = WalkState::new(options);
    let tree = walk_directory(root_path, &root_name, fs, &mut state)?;
    let total_bytes = tree.size_bytes;
    let file_count = tree.file_count;
    Ok(ScanTreeResult {
        tree,
        largest_files: state.largest_files_snapshot(),
        type_totals: state.type_totals.to_vec(),
        inaccessible_directories: state.inaccessible_directories,
        scanned_entries: state.scanned_entries,
        scanned_bytes: state.scanned_bytes,
        total_bytes,
        file_count,
    })
}

pub fn run_scan(
    volume_id: &str,
    fs: &dyn ScanFs,
    clock: &dyn ScanClock,
    max_largest_files: usize,
    is_cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanResult, ScanError> {
    let root_path = volume_root_path(volume_id)?;
    let started_at = clock.monotonic_ms();
    let options = ScanOptions {
        max_largest_files,
        is_cancelled,
        on_progress,
    };
    let tree_result = scan_tree(&root_path, fs, options)?;
    let finished_at = clock.monotonic_ms();
    Ok(ScanResult {
        volume_id: volume_id.to_owned(),
        timestamp: clock.epoch_ms(),
        duration_ms: finished_at.saturating_sub(started_at),
        total_bytes: tree_result.total_bytes,
        file_count: tree_result.file_count,
        inaccessible_directories: tree_result.inaccessible_directories,
        tree: tree_result.tree,
        largest_files: tree_result.largest_files,
        type_totals: tree_result.type_totals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::fs;
    use std::io::{self, Write};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FakeKind {
        File,
        Dir,
        Reparse,
        StatError,
        NonFile,
    }

    #[derive(Debug, Clone)]
    struct FakeItem {
        name: String,
        kind: FakeKind,
        size: u64,
        children: Vec<FakeItem>,
        fail_readdir: bool,
    }

    impl FakeItem {
        fn file(name: &str, size: u64) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::File,
                size,
                children: Vec::new(),
                fail_readdir: false,
            }
        }

        fn dir(name: &str, children: Vec<FakeItem>) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::Dir,
                size: 0,
                children,
                fail_readdir: false,
            }
        }

        fn locked(name: &str, children: Vec<FakeItem>) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::Dir,
                size: 0,
                children,
                fail_readdir: true,
            }
        }

        fn reparse(name: &str) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::Reparse,
                size: 999,
                children: Vec::new(),
                fail_readdir: false,
            }
        }

        fn stat_error(name: &str) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::StatError,
                size: 0,
                children: Vec::new(),
                fail_readdir: false,
            }
        }

        fn non_file(name: &str, size: u64) -> Self {
            Self {
                name: name.to_owned(),
                kind: FakeKind::NonFile,
                size,
                children: Vec::new(),
                fail_readdir: false,
            }
        }
    }

    struct FakeDir {
        entries: Vec<ScanDirEntry>,
        fail_readdir: bool,
    }

    struct FakeFs {
        dirs: HashMap<String, FakeDir>,
    }

    fn join_fake(dir: &str, name: &str) -> String {
        if dir.ends_with('\\') {
            format!("{dir}{name}")
        } else {
            format!("{dir}\\{name}")
        }
    }

    fn build_fs(root_path: &str, root: FakeItem) -> FakeFs {
        fn insert(dirs: &mut HashMap<String, FakeDir>, path: &str, item: FakeItem) {
            let mut entries = Vec::new();
            let mut child_dirs = Vec::new();
            for child in item.children {
                let entry = match child.kind {
                    FakeKind::File => ScanDirEntry {
                        name: child.name.clone(),
                        kind: ScanEntryKind::File,
                        metadata: Some(ScanEntryMetadata {
                            size_bytes: child.size,
                            is_file: true,
                        }),
                    },
                    FakeKind::StatError => ScanDirEntry {
                        name: child.name.clone(),
                        kind: ScanEntryKind::File,
                        metadata: None,
                    },
                    FakeKind::NonFile => ScanDirEntry {
                        name: child.name.clone(),
                        kind: ScanEntryKind::Other,
                        metadata: Some(ScanEntryMetadata {
                            size_bytes: child.size,
                            is_file: false,
                        }),
                    },
                    FakeKind::Reparse => ScanDirEntry {
                        name: child.name.clone(),
                        kind: ScanEntryKind::ReparsePoint,
                        metadata: Some(ScanEntryMetadata {
                            size_bytes: child.size,
                            is_file: false,
                        }),
                    },
                    FakeKind::Dir => ScanDirEntry {
                        name: child.name.clone(),
                        kind: ScanEntryKind::Directory,
                        metadata: Some(ScanEntryMetadata {
                            size_bytes: 0,
                            is_file: false,
                        }),
                    },
                };
                entries.push(entry);
                if child.kind == FakeKind::Dir {
                    child_dirs.push((join_fake(path, &child.name), child));
                }
            }
            dirs.insert(
                path.to_owned(),
                FakeDir {
                    entries,
                    fail_readdir: item.fail_readdir,
                },
            );
            for (child_path, child) in child_dirs {
                insert(dirs, &child_path, child);
            }
        }

        let mut dirs = HashMap::new();
        insert(&mut dirs, root_path, root);
        FakeFs { dirs }
    }

    impl ScanFs for FakeFs {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<ScanDirEntry>> {
            let key = path.to_string_lossy().into_owned();
            let dir = self.dirs.get(&key).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("NO_SUCH_DIR {key}"))
            })?;
            if dir.fail_readdir {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("ACCESS_DENIED {key}"),
                ));
            }
            Ok(dir.entries.clone())
        }
    }

    struct FixedClock {
        now: u64,
    }

    impl ScanClock for FixedClock {
        fn epoch_ms(&self) -> u64 {
            self.now
        }

        fn monotonic_ms(&self) -> u64 {
            self.now
        }
    }

    fn volume_fixture() -> FakeItem {
        FakeItem::dir(
            "C:",
            vec![
                FakeItem::dir(
                    "Games",
                    vec![
                        FakeItem::file("quake.exe", 500),
                        FakeItem::dir("saves", vec![FakeItem::file("game.sav", 120)]),
                    ],
                ),
                FakeItem::dir(
                    "Windows",
                    vec![
                        FakeItem::file("system.dll", 100),
                        FakeItem::file("win.ini", 200),
                    ],
                ),
                FakeItem::locked("locked", vec![FakeItem::file("secret.dat", 999)]),
                FakeItem::file("readme.md", 50),
                FakeItem::reparse("shortcut.lnk"),
                FakeItem::file("file.weird", 10),
            ],
        )
    }

    fn no_progress() -> impl FnMut(ScanProgress) {
        |_| {}
    }

    #[test]
    fn validates_fixed_volume_ids_and_builds_root_path() {
        assert!(is_fixed_volume_id("C:"));
        assert!(is_fixed_volume_id("d:"));
        assert!(is_fixed_volume_id("c:"));
        for bad in ["C", "C:\\", "CC:", "1:", ":C", "", "c: ", "C:/"] {
            assert!(!is_fixed_volume_id(bad), "unexpected result for {bad:?}");
        }
        assert_eq!(volume_root_path("C:").unwrap(), PathBuf::from("C:\\"));
        assert_eq!(volume_root_path("d:").unwrap(), PathBuf::from("d:\\"));
        assert_eq!(volume_root_path("C"), Err(ScanError::InvalidVolume));
    }

    #[test]
    fn computes_fixture_result_and_top_100_default_matches_electron() {
        let fs = build_fs("C:\\", volume_fixture());
        let clock = FixedClock { now: 1_234 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan(
            "C:",
            &fs,
            &clock,
            DEFAULT_MAX_LARGEST_FILES,
            &is_cancelled,
            &mut progress,
        )
        .unwrap();

        assert_eq!(result.volume_id, "C:");
        assert_eq!(result.timestamp, 1_234);
        assert_eq!(result.duration_ms, 0);
        assert_eq!(result.total_bytes, 980);
        assert_eq!(result.file_count, 6);
        assert_eq!(result.inaccessible_directories, 1);
        assert_eq!(result.tree.name, "C:");
        assert_eq!(result.tree.path, "C:\\");
        assert_eq!(result.tree.size_bytes, 980);
        assert_eq!(result.tree.files_bytes, 60);
        assert_eq!(result.tree.file_count, 6);
        assert!(!result.tree.inaccessible);
        assert_eq!(
            result
                .tree
                .children
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Games", "Windows", "locked"]
        );
        let games = &result.tree.children[0];
        assert_eq!(games.size_bytes, 620);
        assert_eq!(games.files_bytes, 500);
        assert_eq!(games.file_count, 2);
        assert_eq!(games.children.len(), 1);
        assert_eq!(games.children[0].name, "saves");
        assert_eq!(games.children[0].size_bytes, 120);
        let windows = &result.tree.children[1];
        assert_eq!(windows.size_bytes, 300);
        assert_eq!(windows.files_bytes, 300);
        assert_eq!(windows.file_count, 2);
        let locked = &result.tree.children[2];
        assert!(locked.inaccessible);
        assert_eq!(locked.size_bytes, 0);
        assert_eq!(locked.files_bytes, 0);
        assert_eq!(locked.file_count, 0);
        assert!(locked.children.is_empty());

        assert_eq!(
            result.largest_files,
            vec![
                LargestFileEntry {
                    path: "C:\\Games\\quake.exe".to_owned(),
                    name: "quake.exe".to_owned(),
                    size_bytes: 500,
                    category: FileTypeCategory::Installers,
                },
                LargestFileEntry {
                    path: "C:\\Windows\\win.ini".to_owned(),
                    name: "win.ini".to_owned(),
                    size_bytes: 200,
                    category: FileTypeCategory::Code,
                },
                LargestFileEntry {
                    path: "C:\\Games\\saves\\game.sav".to_owned(),
                    name: "game.sav".to_owned(),
                    size_bytes: 120,
                    category: FileTypeCategory::Other,
                },
                LargestFileEntry {
                    path: "C:\\Windows\\system.dll".to_owned(),
                    name: "system.dll".to_owned(),
                    size_bytes: 100,
                    category: FileTypeCategory::System,
                },
                LargestFileEntry {
                    path: "C:\\readme.md".to_owned(),
                    name: "readme.md".to_owned(),
                    size_bytes: 50,
                    category: FileTypeCategory::Documents,
                },
                LargestFileEntry {
                    path: "C:\\file.weird".to_owned(),
                    name: "file.weird".to_owned(),
                    size_bytes: 10,
                    category: FileTypeCategory::Other,
                },
            ]
        );
        assert_eq!(
            result.type_totals,
            vec![
                FileTypeTotal {
                    category: FileTypeCategory::Documents,
                    size_bytes: 50,
                    file_count: 1,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Images,
                    size_bytes: 0,
                    file_count: 0,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Video,
                    size_bytes: 0,
                    file_count: 0,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Audio,
                    size_bytes: 0,
                    file_count: 0,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Archives,
                    size_bytes: 0,
                    file_count: 0,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Installers,
                    size_bytes: 500,
                    file_count: 1,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Code,
                    size_bytes: 200,
                    file_count: 1,
                },
                FileTypeTotal {
                    category: FileTypeCategory::System,
                    size_bytes: 100,
                    file_count: 1,
                },
                FileTypeTotal {
                    category: FileTypeCategory::Other,
                    size_bytes: 130,
                    file_count: 2,
                },
            ]
        );
    }

    #[test]
    fn keeps_only_requested_number_of_largest_files() {
        let fs = build_fs("C:\\", volume_fixture());
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan("C:", &fs, &clock, 2, &is_cancelled, &mut progress).unwrap();
        assert_eq!(
            result
                .largest_files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            vec!["quake.exe", "win.ini"]
        );
    }

    #[test]
    fn top_100_tie_break_keeps_earliest_discovered_files() {
        let files = (0..105)
            .map(|index| FakeItem::file(&format!("f{index:03}.bin"), 10))
            .collect();
        let fs = build_fs("C:\\", FakeItem::dir("C:", files));
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan(
            "C:",
            &fs,
            &clock,
            DEFAULT_MAX_LARGEST_FILES,
            &is_cancelled,
            &mut progress,
        )
        .unwrap();
        assert_eq!(result.largest_files.len(), 100);
        assert_eq!(result.largest_files[0].name, "f000.bin");
        assert_eq!(result.largest_files[99].name, "f099.bin");
        assert!(
            !result
                .largest_files
                .iter()
                .any(|file| file.name == "f100.bin")
        );
    }

    #[test]
    fn top_k_replaces_smallest_and_orders_ties_by_discovery() {
        let fs = build_fs(
            "C:\\",
            FakeItem::dir(
                "C:",
                vec![
                    FakeItem::file("a.bin", 10),
                    FakeItem::file("b.bin", 10),
                    FakeItem::file("c.bin", 10),
                    FakeItem::file("d.bin", 10),
                    FakeItem::file("e.bin", 20),
                ],
            ),
        );
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan("C:", &fs, &clock, 3, &is_cancelled, &mut progress).unwrap();
        assert_eq!(
            result
                .largest_files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            vec!["e.bin", "a.bin", "b.bin"]
        );
    }

    #[test]
    fn sorts_directories_with_case_insensitive_ordinal_and_children_by_size() {
        let equal_dirs = vec![
            FakeItem::dir("gamma", vec![FakeItem::file("g.txt", 10)]),
            FakeItem::dir("Beta", vec![FakeItem::file("b.txt", 10)]),
            FakeItem::dir("alpha", vec![FakeItem::file("a.txt", 10)]),
        ];
        let fs = build_fs("C:\\", FakeItem::dir("C:", equal_dirs));
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan("C:", &fs, &clock, 10, &is_cancelled, &mut progress).unwrap();
        assert_eq!(
            result
                .tree
                .children
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "Beta", "gamma"]
        );

        let sized_dirs = vec![
            FakeItem::dir("small", vec![FakeItem::file("s.txt", 5)]),
            FakeItem::dir("large", vec![FakeItem::file("l.txt", 50)]),
        ];
        let fs = build_fs("C:\\", FakeItem::dir("C:", sized_dirs));
        let result = run_scan("C:", &fs, &clock, 10, &is_cancelled, &mut progress).unwrap();
        assert_eq!(
            result
                .tree
                .children
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            vec!["large", "small"]
        );
    }

    #[test]
    fn skips_stat_and_non_file_errors_and_counts_reparse_as_leaf() {
        let fs = build_fs(
            "C:\\",
            FakeItem::dir(
                "C:",
                vec![
                    FakeItem::file("good.txt", 4),
                    FakeItem::stat_error("broken.bin"),
                    FakeItem::non_file("device.sys", 100),
                    FakeItem::reparse("junction"),
                ],
            ),
        );
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan("C:", &fs, &clock, 10, &is_cancelled, &mut progress).unwrap();
        assert_eq!(result.total_bytes, 4);
        assert_eq!(result.file_count, 1);
        assert_eq!(result.tree.children.len(), 0);
        assert_eq!(result.largest_files.len(), 1);
        assert_eq!(result.largest_files[0].name, "good.txt");
        assert_eq!(result.type_totals[0].size_bytes, 4);
    }

    #[test]
    fn root_read_error_returns_inaccessible_root_without_failing_scan() {
        let fs = build_fs(
            "C:\\",
            FakeItem::locked("C:", vec![FakeItem::file("secret.dat", 10)]),
        );
        let clock = FixedClock { now: 1 };
        let mut progress = no_progress();
        let is_cancelled = || false;
        let result = run_scan("C:", &fs, &clock, 10, &is_cancelled, &mut progress).unwrap();
        assert_eq!(result.inaccessible_directories, 1);
        assert!(result.tree.inaccessible);
        assert_eq!(result.tree.name, "C:");
        assert_eq!(result.tree.path, "C:\\");
        assert_eq!(result.total_bytes, 0);
        assert_eq!(result.file_count, 0);
        assert!(result.largest_files.is_empty());
    }

    #[test]
    fn reports_monotonic_progress_and_counters_matching_tree_result() {
        let fs = build_fs("C:\\", volume_fixture());
        let mut events = Vec::new();
        let is_cancelled = || false;
        let mut on_progress = |progress: ScanProgress| events.push(progress);
        let result = scan_tree(
            Path::new("C:\\"),
            &fs,
            ScanOptions {
                max_largest_files: DEFAULT_MAX_LARGEST_FILES,
                is_cancelled: &is_cancelled,
                on_progress: &mut on_progress,
            },
        )
        .unwrap();

        assert_eq!(result.tree.size_bytes, 980);
        assert_eq!(result.inaccessible_directories, 1);
        assert_eq!(result.scanned_entries, 12);
        assert_eq!(result.scanned_bytes, 980);
        assert!(!events.is_empty());
        assert!(events.windows(2).all(|pair| {
            pair[0].scanned_entries <= pair[1].scanned_entries
                && pair[0].scanned_bytes <= pair[1].scanned_bytes
                && pair[0].inaccessible_directories <= pair[1].inaccessible_directories
        }));
        let last = events.last().unwrap();
        assert_eq!(last.scanned_entries, result.scanned_entries);
        assert_eq!(last.scanned_bytes, result.scanned_bytes);
        assert_eq!(last.inaccessible_directories, 1);
    }

    #[test]
    fn checks_cancellation_and_stops_scan() {
        let fs = build_fs("C:\\", volume_fixture());
        let checks = Cell::new(0);
        let is_cancelled = || {
            let next = checks.get() + 1;
            checks.set(next);
            next > 2
        };
        let mut progress = no_progress();
        let error = scan_tree(
            Path::new("C:\\"),
            &fs,
            ScanOptions {
                max_largest_files: DEFAULT_MAX_LARGEST_FILES,
                is_cancelled: &is_cancelled,
                on_progress: &mut progress,
            },
        )
        .unwrap_err();
        assert_eq!(error, ScanError::Cancelled);
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn walks_real_temporary_directory_tree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("sub");
        fs::create_dir_all(root.join("dirA")).unwrap();
        let mut file = fs::File::create(root.join("dirA").join("file1.bin")).unwrap();
        file.write_all(&[0u8; 7]).unwrap();
        drop(file);
        fs::write(root.join("readme.txt"), [0u8; 5]).unwrap();
        fs::write(root.join("file2.dat"), [0u8; 3]).unwrap();

        let is_cancelled = || false;
        let mut progress = no_progress();
        let result = scan_tree(
            &root,
            &SystemScanFs,
            ScanOptions {
                max_largest_files: DEFAULT_MAX_LARGEST_FILES,
                is_cancelled: &is_cancelled,
                on_progress: &mut progress,
            },
        )
        .unwrap();

        assert_eq!(result.tree.name, "sub");
        assert_eq!(result.tree.size_bytes, 15);
        assert_eq!(result.tree.file_count, 3);
        assert_eq!(result.tree.files_bytes, 8);
        assert_eq!(result.tree.children.len(), 1);
        assert_eq!(result.tree.children[0].name, "dirA");
        assert_eq!(result.tree.children[0].size_bytes, 7);
        assert_eq!(result.inaccessible_directories, 0);
    }
}
