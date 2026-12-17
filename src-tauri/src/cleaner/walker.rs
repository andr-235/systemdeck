use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::cleaner::paths::join_cleaner_path;

/** Single FILETIME -> epoch-ms conversion shared by preview stat and delete lstat. */
pub fn filetime_to_epoch_ms(filetime: u64) -> f64 {
    const EPOCH_DIFF_MS: f64 = 11_644_473_600_000.0;
    filetime as f64 / 10_000.0 - EPOCH_DIFF_MS
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanerDirEntry {
    pub name: String,
    pub is_directory: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub is_reparse_point: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanerFileStat {
    pub size_bytes: u64,
    pub mtime_ms: f64,
    pub is_file: bool,
    pub is_reparse_point: bool,
}

/** Filesystem boundary for Cleaner (fake in tests, mirror of Electron CleanerFs). */
pub trait CleanerFs: Send + Sync {
    fn read_dir(&self, path: &str) -> io::Result<Vec<CleanerDirEntry>>;
    fn stat(&self, path: &str) -> io::Result<CleanerFileStat>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCleanerFs;

impl CleanerFs for SystemCleanerFs {
    fn read_dir(&self, path: &str) -> io::Result<Vec<CleanerDirEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(Path::new(path))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let (is_directory, is_file, is_symlink, is_reparse_point) = match entry.metadata() {
                Ok(meta) => {
                    let attributes = meta.file_attributes();
                    let reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
                    (meta.is_dir(), meta.is_file(), reparse, reparse)
                }
                Err(_) => (false, false, false, false),
            };
            entries.push(CleanerDirEntry {
                name,
                is_directory,
                is_file,
                is_symlink,
                is_reparse_point,
            });
        }
        Ok(entries)
    }

    fn stat(&self, path: &str) -> io::Result<CleanerFileStat> {
        let meta = std::fs::symlink_metadata(Path::new(path))?;
        let is_reparse_point = meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
        Ok(CleanerFileStat {
            size_bytes: meta.len(),
            mtime_ms: filetime_to_epoch_ms(meta.last_write_time()),
            is_file: meta.is_file(),
            is_reparse_point,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawCleanupEntry {
    pub path: String,
    pub size_bytes: u64,
    pub mtime_ms: Option<f64>,
    pub is_symlink: bool,
    pub inaccessible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnavailableRoot {
    pub root: String,
    pub code: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollectResult {
    pub entries: Vec<RawCleanupEntry>,
    pub inaccessible_dirs: Vec<String>,
    pub unavailable_roots: Vec<UnavailableRoot>,
}

pub fn error_code(error: &io::Error) -> Option<i32> {
    error.raw_os_error()
}

pub fn is_missing_code(code: Option<i32>) -> bool {
    matches!(code, Some(2 | 3 | 267))
}

fn walk_root(dir_path: &str, fs: &dyn CleanerFs, result: &mut CollectResult, is_root: bool) {
    let children = match fs.read_dir(dir_path) {
        Ok(children) => children,
        Err(error) => {
            if is_root {
                result.unavailable_roots.push(UnavailableRoot {
                    root: dir_path.to_owned(),
                    code: error_code(&error),
                });
            } else {
                result.inaccessible_dirs.push(dir_path.to_owned());
            }
            return;
        }
    };
    for entry in children {
        if entry.is_symlink || entry.is_reparse_point {
            continue;
        }
        let full = join_cleaner_path(dir_path, &entry.name);
        if entry.is_directory {
            walk_root(&full, fs, result, false);
        } else {
            match fs.stat(&full) {
                Ok(info) if info.is_file && !info.is_reparse_point => {
                    result.entries.push(RawCleanupEntry {
                        path: full,
                        size_bytes: info.size_bytes,
                        mtime_ms: Some(info.mtime_ms),
                        is_symlink: false,
                        inaccessible: false,
                    });
                }
                _ => {
                    result.entries.push(RawCleanupEntry {
                        path: full,
                        size_bytes: 0,
                        mtime_ms: None,
                        is_symlink: false,
                        inaccessible: true,
                    });
                }
            }
        }
    }
}

/** Walk only allow roots; reparse points are never traversed into. */
pub fn collect_cleanup_candidates(roots: &[String], fs: &dyn CleanerFs) -> CollectResult {
    let mut result = CollectResult::default();
    for root in roots {
        walk_root(root, fs, &mut result, true);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::{FakeCleanerFs as FakeFs, dir, file};
    use std::collections::HashMap;
    use std::fs;

    #[test]
    fn walks_roots_marks_inaccessible_and_skips_reparse_points() {
        let fs = FakeFs {
            dirs: HashMap::from([
                (
                    "C:\\Temp".to_owned(),
                    Ok(vec![
                        file("a.tmp"),
                        dir("sub"),
                        CleanerDirEntry {
                            name: "link".to_owned(),
                            is_directory: true,
                            is_file: false,
                            is_symlink: true,
                            is_reparse_point: true,
                        },
                    ]),
                ),
                (
                    "C:\\Temp\\sub".to_owned(),
                    Err(io::Error::from_raw_os_error(5)),
                ),
            ]),
            stats: HashMap::from([(
                "C:\\Temp\\a.tmp".to_owned(),
                Ok(CleanerFileStat {
                    size_bytes: 12,
                    mtime_ms: 100.0,
                    is_file: true,
                    is_reparse_point: false,
                }),
            )]),
        };
        let collected = collect_cleanup_candidates(&["C:\\Temp".to_owned()], &fs);
        assert_eq!(collected.entries.len(), 1);
        assert_eq!(collected.entries[0].path, "C:\\Temp\\a.tmp");
        assert_eq!(
            collected.inaccessible_dirs,
            vec!["C:\\Temp\\sub".to_owned()]
        );
        assert!(collected.unavailable_roots.is_empty());

        let missing = collect_cleanup_candidates(&["D:\\Missing".to_owned()], &fs);
        assert_eq!(missing.unavailable_roots.len(), 1);
        assert_eq!(missing.unavailable_roots[0].code, Some(2));
    }

    #[test]
    fn system_fs_reads_real_temp_file_with_shared_mtime_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.tmp");
        fs::write(&path, b"hello").unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let collected = collect_cleanup_candidates(&[root], &SystemCleanerFs);
        assert_eq!(collected.unavailable_roots, Vec::new());
        assert_eq!(collected.entries.len(), 1);
        assert_eq!(collected.entries[0].size_bytes, 5);
        assert!(collected.entries[0].mtime_ms.unwrap() > 0.0);
    }
}
