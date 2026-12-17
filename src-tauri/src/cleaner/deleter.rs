use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use serde_json::json;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::cleaner::candidates::{DeletionVerdict, is_deletion_allowed};
use crate::cleaner::contracts::{CleanupItemResult, CleanupPreviewCandidate};
use crate::cleaner::recycle_bin::{RecycleShell, clear_recycle_volume};
use crate::cleaner::rules::{CleanupRule, find_cleanup_rule};
use crate::cleaner::system_roots::Env;
use crate::cleaner::walker::{CleanerFileStat, filetime_to_epoch_ms};
use crate::ipc::result::{IpcError, codes};
use crate::util::logger::Logger;

pub const CLEAN_DELETE_FAILED_MESSAGE: &str = "Не удалось удалить элемент";

/** Filesystem boundary for deletion (fake in tests, std::fs in Main). */
pub trait CleanerDeleteFs: Send + Sync {
    fn lstat(&self, path: &str) -> io::Result<CleanerFileStat>;
    fn remove_file(&self, path: &str) -> io::Result<()>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCleanerDeleteFs;

impl CleanerDeleteFs for SystemCleanerDeleteFs {
    fn lstat(&self, path: &str) -> io::Result<CleanerFileStat> {
        let meta = std::fs::symlink_metadata(Path::new(path))?;
        Ok(CleanerFileStat {
            size_bytes: meta.len(),
            mtime_ms: filetime_to_epoch_ms(meta.last_write_time()),
            is_file: meta.is_file(),
            is_reparse_point: meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
        })
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        std::fs::remove_file(Path::new(path))
    }
}

pub struct RunCleanupDeps<'a> {
    pub is_cancelled: &'a dyn Fn() -> bool,
    pub fs: &'a dyn CleanerDeleteFs,
    pub rules: &'a [CleanupRule],
    pub recycle_shell: &'a dyn RecycleShell,
    pub env: &'a Env,
    pub active_log: Option<&'a Path>,
    pub logger: &'a Logger,
    pub on_item: &'a mut dyn FnMut(&CleanupItemResult, u64, u64),
}

fn matches_preview(candidate: &CleanupPreviewCandidate, info: &CleanerFileStat) -> bool {
    if info.size_bytes != candidate.size_bytes {
        return false;
    }
    candidate
        .mtime_ms
        .is_none_or(|mtime| info.mtime_ms == mtime)
}

fn skipped(path: &str, code: &str) -> CleanupItemResult {
    CleanupItemResult::Skipped {
        path: path.to_owned(),
        bytes_freed: 0,
        code: code.to_owned(),
    }
}

fn delete_one(
    candidate: &CleanupPreviewCandidate,
    fs: &dyn CleanerDeleteFs,
    rules: &[CleanupRule],
    shell: &dyn RecycleShell,
    env: &Env,
    active_log: Option<&Path>,
    logger: &Logger,
) -> CleanupItemResult {
    let path = &candidate.path;
    if let DeletionVerdict::Denied { code } = is_deletion_allowed(path, rules, env, active_log) {
        return skipped(path, &code);
    }
    if matches!(
        find_cleanup_rule(path, rules),
        Some(CleanupRule::RecycleVolume)
    ) {
        return clear_recycle_volume(path, shell, logger);
    }
    let info = match fs.lstat(path) {
        Ok(info) => info,
        Err(error) => {
            logger.warn(
                "cleaner",
                "cleaner delete lstat failed",
                Some(&json!({ "path": path, "error": error.to_string() })),
            );
            return skipped(path, codes::CLEAN_ENTRY_INVALID);
        }
    };
    if info.is_reparse_point || !info.is_file || !matches_preview(candidate, &info) {
        return skipped(path, codes::CLEAN_ENTRY_INVALID);
    }
    if let Err(error) = fs.remove_file(path) {
        if matches!(error.raw_os_error(), Some(32 | 33)) {
            return skipped(path, codes::CLEAN_FILE_IN_USE);
        }
        logger.error(
            "cleaner",
            "cleaner remove_file failed",
            Some(&json!({ "path": path, "error": error.to_string() })),
        );
        return CleanupItemResult::Failed {
            path: path.clone(),
            bytes_freed: 0,
            error: IpcError::new(codes::CLEAN_DELETE_FAILED, CLEAN_DELETE_FAILED_MESSAGE),
        };
    }
    CleanupItemResult::Deleted {
        path: path.clone(),
        bytes_freed: info.size_bytes,
    }
}

/** Delete strictly the selected candidates with per-item revalidation (SEC-002). */
pub fn run_cleanup(
    selected: &[CleanupPreviewCandidate],
    deps: &mut RunCleanupDeps<'_>,
) -> Vec<CleanupItemResult> {
    let mut items = Vec::new();
    let mut freed_bytes = 0u64;
    for candidate in selected {
        if (deps.is_cancelled)() {
            break;
        }
        let item = delete_one(
            candidate,
            deps.fs,
            deps.rules,
            deps.recycle_shell,
            deps.env,
            deps.active_log,
            deps.logger,
        );
        if let CleanupItemResult::Deleted { bytes_freed, .. } = &item {
            freed_bytes += bytes_freed;
        }
        items.push(item);
        let processed = items.len() as u64;
        let last = items.last().expect("just pushed item");
        (deps.on_item)(last, processed, freed_bytes);
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::contracts::CleanupCategory;
    use crate::cleaner::rules::{CleanupFileRule, FilePattern};
    use crate::cleaner::test_support::EmptyRecycleShell;
    use crate::util::test_support;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakeDeleteFs {
        stats: Mutex<HashMap<String, io::Result<CleanerFileStat>>>,
        removals: Mutex<Vec<String>>,
        remove_errors: Mutex<HashMap<String, i32>>,
    }

    impl FakeDeleteFs {
        fn new() -> Self {
            Self {
                stats: Mutex::new(HashMap::new()),
                removals: Mutex::new(Vec::new()),
                remove_errors: Mutex::new(HashMap::new()),
            }
        }

        fn with_file(self, path: &str, size: u64, mtime: f64) -> Self {
            self.stats.lock().unwrap().insert(
                path.to_owned(),
                Ok(CleanerFileStat {
                    size_bytes: size,
                    mtime_ms: mtime,
                    is_file: true,
                    is_reparse_point: false,
                }),
            );
            self
        }

        fn with_remove_error(self, path: &str, raw_os_error: i32) -> Self {
            self.remove_errors
                .lock()
                .unwrap()
                .insert(path.to_owned(), raw_os_error);
            self
        }
    }

    impl CleanerDeleteFs for FakeDeleteFs {
        fn lstat(&self, path: &str) -> io::Result<CleanerFileStat> {
            match self.stats.lock().unwrap().get(path) {
                Some(Ok(meta)) => Ok(meta.clone()),
                Some(Err(error)) => Err(io::Error::from_raw_os_error(
                    error.raw_os_error().unwrap_or(2),
                )),
                None => Err(io::Error::from_raw_os_error(2)),
            }
        }

        fn remove_file(&self, path: &str) -> io::Result<()> {
            if let Some(code) = self.remove_errors.lock().unwrap().get(path) {
                return Err(io::Error::from_raw_os_error(*code));
            }
            self.removals.lock().unwrap().push(path.to_owned());
            self.stats.lock().unwrap().remove(path);
            Ok(())
        }
    }

    fn env() -> Env {
        HashMap::from([("WINDIR".to_owned(), "C:\\Windows".to_owned())])
    }

    fn rules() -> Vec<CleanupRule> {
        vec![CleanupRule::File(CleanupFileRule {
            category: CleanupCategory::UserTemp,
            allow_root: "C:\\Temp".to_owned(),
            pattern: Some(FilePattern::Temp),
            min_age_hours: None,
            browser: None,
            profile: None,
            cache_kind: None,
        })]
    }

    fn candidate(path: &str, size: u64, mtime: Option<f64>) -> CleanupPreviewCandidate {
        CleanupPreviewCandidate {
            id: format!("id:{path}"),
            path: path.to_owned(),
            size_bytes: size,
            category: CleanupCategory::UserTemp,
            mtime_ms: mtime,
            browser: None,
            profile: None,
            cache_kind: None,
        }
    }

    fn run(
        fs: &FakeDeleteFs,
        selected: &[CleanupPreviewCandidate],
        logger: &Logger,
        cancelled_every: Option<usize>,
    ) -> Vec<CleanupItemResult> {
        let checked = AtomicU64::new(0);
        let is_cancelled = || {
            let call = checked.fetch_add(1, Ordering::SeqCst);
            cancelled_every.is_some_and(|limit| call as usize >= limit)
        };
        let rules = rules();
        let env = env();
        let mut callbacks = Vec::new();
        let mut on_item = |item: &CleanupItemResult, processed: u64, freed: u64| {
            callbacks.push((item.clone(), processed, freed));
        };
        let mut deps = RunCleanupDeps {
            is_cancelled: &is_cancelled,
            fs,
            rules: &rules,
            recycle_shell: &EmptyRecycleShell,
            env: &env,
            active_log: None,
            logger,
            on_item: &mut on_item,
        };
        let result = run_cleanup(selected, &mut deps);
        assert_eq!(callbacks.len(), result.len());
        result
    }

    #[test]
    fn deletes_matching_files_and_reports_freed_bytes() {
        let (logger, path) = test_support::temp_logger("cleaner-deleter-ok");
        let fs = FakeDeleteFs::new().with_file("C:\\Temp\\a.tmp", 10, 500.0);
        let selected = vec![candidate("C:\\Temp\\a.tmp", 10, Some(500.0))];
        let items = run(&fs, &selected, &logger, None);
        assert_eq!(
            items,
            vec![CleanupItemResult::Deleted {
                path: "C:\\Temp\\a.tmp".to_owned(),
                bytes_freed: 10
            }]
        );
        assert_eq!(
            *fs.removals.lock().unwrap(),
            vec!["C:\\Temp\\a.tmp".to_owned()]
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn maps_changed_reparse_in_use_and_generic_failures() {
        let (logger, path) = test_support::temp_logger("cleaner-deleter-errors");
        let fs = FakeDeleteFs::new()
            .with_file("C:\\Temp\\changed.tmp", 11, 500.0)
            .with_file("C:\\Temp\\busy.tmp", 10, 500.0)
            .with_remove_error("C:\\Temp\\busy.tmp", 32)
            .with_file("C:\\Temp\\locked.tmp", 10, 500.0)
            .with_remove_error("C:\\Temp\\locked.tmp", 33)
            .with_file("C:\\Temp\\denied.tmp", 10, 500.0)
            .with_remove_error("C:\\Temp\\denied.tmp", 5);
        fs.stats.lock().unwrap().insert(
            "C:\\Temp\\link.tmp".to_owned(),
            Ok(CleanerFileStat {
                size_bytes: 10,
                mtime_ms: 500.0,
                is_file: true,
                is_reparse_point: true,
            }),
        );
        let selected = vec![
            candidate("C:\\Temp\\changed.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\missing.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\link.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\busy.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\locked.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\denied.tmp", 10, Some(500.0)),
            candidate("C:\\Other\\outside.tmp", 10, Some(500.0)),
        ];
        let items = run(&fs, &selected, &logger, None);
        assert!(
            matches!(&items[0], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_ENTRY_INVALID)
        );
        assert!(
            matches!(&items[1], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_ENTRY_INVALID)
        );
        assert!(
            matches!(&items[2], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_ENTRY_INVALID)
        );
        assert!(
            matches!(&items[3], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_FILE_IN_USE)
        );
        assert!(
            matches!(&items[4], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_FILE_IN_USE)
        );
        assert!(
            matches!(&items[5], CleanupItemResult::Failed { error, .. } if error.code == codes::CLEAN_DELETE_FAILED && !error.message.contains("denied"))
        );
        assert!(
            matches!(&items[6], CleanupItemResult::Skipped { code, .. } if code == codes::CLEAN_OUTSIDE_RULES)
        );

        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("cleaner remove_file failed"));
        assert!(log.contains("cleaner delete lstat failed"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stops_between_candidates_when_cancelled() {
        let (logger, path) = test_support::temp_logger("cleaner-deleter-cancel");
        let fs = FakeDeleteFs::new()
            .with_file("C:\\Temp\\a.tmp", 10, 500.0)
            .with_file("C:\\Temp\\b.tmp", 10, 500.0);
        let selected = vec![
            candidate("C:\\Temp\\a.tmp", 10, Some(500.0)),
            candidate("C:\\Temp\\b.tmp", 10, Some(500.0)),
        ];
        let items = run(&fs, &selected, &logger, Some(1));
        assert_eq!(items.len(), 1);
        assert_eq!(
            *fs.removals.lock().unwrap(),
            vec!["C:\\Temp\\a.tmp".to_owned()]
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
