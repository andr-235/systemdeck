use serde_json::json;

use crate::cleaner::contracts::{
    CleanupCategory, CleanupItemResult, CleanupPreviewSource, PreviewSourceStatus,
};
use crate::cleaner::rules::{CleanupRule, is_recycle_volume_path};
use crate::ipc::result::{IpcError, codes};
use crate::util::logger::Logger;

pub const CLEAN_SHELL_UNAVAILABLE_MESSAGE: &str = "Не удалось получить состояние корзины";
pub const CLEAN_RECYCLE_DELETE_FAILED_MESSAGE: &str = "Не удалось очистить корзину";
pub const CLEAN_SIZE_UNVERIFIED_MESSAGE: &str =
    "Корзина очищена, но фактический размер не подтверждён";

/** Volume recycle-bin state measured by Shell; failure is never replaced by zero. */
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecycleVolumeState {
    Ok { size_bytes: u64, item_count: u64 },
    Unavailable(String),
}

/**
 * Boundary for the Windows Shell recycle-bin mechanism: volume list, measurement,
 * aggregated clear. Tests inject a fake; the real implementation uses a STA worker.
 */
pub trait RecycleShell: Send + Sync {
    fn list_volumes(&self) -> Result<Vec<String>, String>;
    fn query(&self, volume_root: &str) -> RecycleVolumeState;
    fn clear(&self, volume_root: &str) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycleCandidate {
    pub path: String,
    pub size_bytes: u64,
    pub category: CleanupCategory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecyclePreview {
    pub candidates: Vec<RecycleCandidate>,
    pub source: CleanupPreviewSource,
}

fn source(
    status: PreviewSourceStatus,
    candidate_count: u64,
    estimated_bytes: u64,
    reason: Option<String>,
) -> CleanupPreviewSource {
    CleanupPreviewSource {
        category: CleanupCategory::RecycleBin,
        status,
        reason,
        min_age_hours: None,
        candidate_count,
        estimated_bytes,
        inaccessible_directories: 0,
    }
}

fn volume_label(volume_root: &str) -> String {
    volume_root.chars().take(2).collect()
}

fn recycle_path_for(volume_root: &str) -> String {
    format!("{volume_root}$Recycle.Bin")
}

fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or(text)
        .chars()
        .take(200)
        .collect()
}

/** Preview only through Shell: one aggregate per queried volume; unknown size excluded. */
pub fn build_recycle_preview(
    shell: &dyn RecycleShell,
    rules: &[CleanupRule],
    logger: &Logger,
) -> RecyclePreview {
    if !rules
        .iter()
        .any(|rule| matches!(rule, CleanupRule::RecycleVolume))
    {
        return RecyclePreview {
            candidates: Vec::new(),
            source: source(
                PreviewSourceStatus::Unavailable,
                0,
                0,
                Some("Корзина не входит в выбранные правила очистки".to_owned()),
            ),
        };
    }
    let volumes = match shell.list_volumes() {
        Ok(volumes) => volumes,
        Err(error) => {
            logger.error(
                "cleaner",
                "recycle shell volume list failed",
                Some(&json!({ "error": error })),
            );
            return RecyclePreview {
                candidates: Vec::new(),
                source: source(
                    PreviewSourceStatus::Unavailable,
                    0,
                    0,
                    Some(format!("Корзина недоступна: {}", first_line(&error))),
                ),
            };
        }
    };
    if volumes.is_empty() {
        return RecyclePreview {
            candidates: Vec::new(),
            source: source(
                PreviewSourceStatus::Unavailable,
                0,
                0,
                Some("Shell не вернул фиксированные тома".to_owned()),
            ),
        };
    }
    let mut candidates = Vec::new();
    let mut failed_volumes = Vec::new();
    for volume_root in &volumes {
        match shell.query(volume_root) {
            RecycleVolumeState::Unavailable(reason) => {
                logger.warn(
                    "cleaner",
                    "recycle bin query failed",
                    Some(&json!({ "volumeRoot": volume_root, "error": reason })),
                );
                failed_volumes.push(volume_label(volume_root));
            }
            RecycleVolumeState::Ok {
                size_bytes,
                item_count,
            } => {
                if size_bytes == 0 && item_count == 0 {
                    continue;
                }
                candidates.push(RecycleCandidate {
                    path: recycle_path_for(volume_root),
                    size_bytes,
                    category: CleanupCategory::RecycleBin,
                });
            }
        }
    }
    if failed_volumes.len() == volumes.len() {
        return RecyclePreview {
            candidates: Vec::new(),
            source: source(
                PreviewSourceStatus::Unavailable,
                0,
                0,
                Some("Shell не смог запросить корзину ни одного тома".to_owned()),
            ),
        };
    }
    let estimated_bytes = candidates
        .iter()
        .map(|candidate| candidate.size_bytes)
        .sum();
    let count = candidates.len() as u64;
    if !failed_volumes.is_empty() {
        return RecyclePreview {
            candidates,
            source: source(
                PreviewSourceStatus::Partial,
                count,
                estimated_bytes,
                Some(format!(
                    "Часть томов не опрошена: {}",
                    failed_volumes.join(", ")
                )),
            ),
        };
    }
    RecyclePreview {
        candidates,
        source: source(
            if count == 0 {
                PreviewSourceStatus::Empty
            } else {
                PreviewSourceStatus::Ok
            },
            count,
            estimated_bytes,
            None,
        ),
    }
}

fn failed_item(path: &str, code: &str, message: &str) -> CleanupItemResult {
    CleanupItemResult::Failed {
        path: path.to_owned(),
        bytes_freed: 0,
        error: IpcError::new(code, message),
    }
}

/**
 * Aggregated volume clear: measure before, clear via Shell, measure after.
 * `bytesFreed` is the measured difference; the preview estimate is never used.
 */
pub fn clear_recycle_volume(
    path: &str,
    shell: &dyn RecycleShell,
    logger: &Logger,
) -> CleanupItemResult {
    if !is_recycle_volume_path(path) {
        return CleanupItemResult::Skipped {
            path: path.to_owned(),
            bytes_freed: 0,
            code: codes::CLEAN_OUTSIDE_RULES.to_owned(),
        };
    }
    let volume_root = format!(
        "{}:\\",
        path.chars().next().unwrap_or('C').to_ascii_uppercase()
    );
    let before = match shell.query(&volume_root) {
        RecycleVolumeState::Ok {
            size_bytes,
            item_count,
        } => (size_bytes, item_count),
        RecycleVolumeState::Unavailable(reason) => {
            logger.error(
                "cleaner",
                "recycle bin pre-clear query failed",
                Some(&json!({ "path": path, "error": reason })),
            );
            return failed_item(
                path,
                codes::CLEAN_SHELL_UNAVAILABLE,
                CLEAN_SHELL_UNAVAILABLE_MESSAGE,
            );
        }
    };
    if before.0 == 0 && before.1 == 0 {
        return CleanupItemResult::Skipped {
            path: path.to_owned(),
            bytes_freed: 0,
            code: codes::CLEAN_ENTRY_INVALID.to_owned(),
        };
    }
    if let Err(error) = shell.clear(&volume_root) {
        logger.error(
            "cleaner",
            "recycle bin clear failed",
            Some(&json!({ "path": path, "error": error })),
        );
        return failed_item(
            path,
            codes::CLEAN_DELETE_FAILED,
            CLEAN_RECYCLE_DELETE_FAILED_MESSAGE,
        );
    }
    let after = match shell.query(&volume_root) {
        RecycleVolumeState::Ok {
            size_bytes,
            item_count,
        } => (size_bytes, item_count),
        RecycleVolumeState::Unavailable(reason) => {
            logger.error(
                "cleaner",
                "recycle bin post-clear query failed",
                Some(&json!({ "path": path, "error": reason })),
            );
            return failed_item(
                path,
                codes::CLEAN_SIZE_UNVERIFIED,
                CLEAN_SIZE_UNVERIFIED_MESSAGE,
            );
        }
    };
    let _ = after.1;
    CleanupItemResult::Deleted {
        path: path.to_owned(),
        bytes_freed: before.0.saturating_sub(after.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::sync::Mutex;

    struct FakeShell {
        volumes: Result<Vec<String>, String>,
        queries: Mutex<Vec<RecycleVolumeState>>,
        clear: Result<(), String>,
        cleared: Mutex<Vec<String>>,
    }

    impl RecycleShell for FakeShell {
        fn list_volumes(&self) -> Result<Vec<String>, String> {
            self.volumes.clone()
        }

        fn query(&self, _volume_root: &str) -> RecycleVolumeState {
            let mut queries = self.queries.lock().unwrap();
            if queries.is_empty() {
                RecycleVolumeState::Unavailable("no query".to_owned())
            } else {
                queries.remove(0)
            }
        }

        fn clear(&self, volume_root: &str) -> Result<(), String> {
            self.cleared.lock().unwrap().push(volume_root.to_owned());
            self.clear.clone()
        }
    }

    fn shell(
        volumes: Result<Vec<String>, String>,
        queries: Vec<RecycleVolumeState>,
        clear: Result<(), String>,
    ) -> FakeShell {
        FakeShell {
            volumes,
            queries: Mutex::new(queries),
            clear,
            cleared: Mutex::new(Vec::new()),
        }
    }

    fn ok(size: u64, items: u64) -> RecycleVolumeState {
        RecycleVolumeState::Ok {
            size_bytes: size,
            item_count: items,
        }
    }

    fn assert_clear_failed(shell: &FakeShell, expected_code: &str, logger: &Logger) {
        assert!(matches!(
            clear_recycle_volume("C:\\$Recycle.Bin", shell, logger),
            CleanupItemResult::Failed { error, .. } if error.code == expected_code
        ));
    }

    fn with_logger<T>(prefix: &str, run: impl FnOnce(&Logger) -> T) -> T {
        let (logger, path) = test_support::temp_logger(prefix);
        let result = run(&logger);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        result
    }

    #[test]
    fn preview_aggregates_volumes_and_handles_partial_and_unavailable_cases() {
        with_logger("cleaner-recycle-preview", |logger| {
            let fake = shell(
                Ok(vec!["C:\\".to_owned(), "D:\\".to_owned()]),
                vec![ok(100, 2), ok(0, 0)],
                Ok(()),
            );
            let preview = build_recycle_preview(&fake, &[CleanupRule::RecycleVolume], logger);
            assert_eq!(preview.source.status, PreviewSourceStatus::Ok);
            assert_eq!(preview.source.candidate_count, 1);
            assert_eq!(preview.source.estimated_bytes, 100);
            assert_eq!(preview.candidates[0].path, "C:\\$Recycle.Bin");

            let partial = shell(
                Ok(vec!["C:\\".to_owned(), "D:\\".to_owned()]),
                vec![
                    ok(100, 2),
                    RecycleVolumeState::Unavailable("boom".to_owned()),
                ],
                Ok(()),
            );
            let preview = build_recycle_preview(&partial, &[CleanupRule::RecycleVolume], logger);
            assert_eq!(preview.source.status, PreviewSourceStatus::Partial);
            assert_eq!(
                preview.source.reason.as_deref(),
                Some("Часть томов не опрошена: D:")
            );

            let failed = shell(Err("no shell".to_owned()), Vec::new(), Ok(()));
            let preview = build_recycle_preview(&failed, &[CleanupRule::RecycleVolume], logger);
            assert_eq!(preview.source.status, PreviewSourceStatus::Unavailable);
            assert!(
                preview
                    .source
                    .reason
                    .unwrap()
                    .contains("Корзина недоступна")
            );

            let no_rule = build_recycle_preview(&failed, &[], logger);
            assert_eq!(no_rule.source.status, PreviewSourceStatus::Unavailable);
        });
    }

    #[test]
    fn clear_recycle_volume_covers_error_scenarios_and_measured_freed_bytes() {
        with_logger("cleaner-recycle-clear", |logger| {
            let fake = shell(Ok(Vec::new()), vec![ok(100, 2), ok(30, 1)], Ok(()));
            let result = clear_recycle_volume("C:\\$Recycle.Bin", &fake, logger);
            assert_eq!(
                result,
                CleanupItemResult::Deleted {
                    path: "C:\\$Recycle.Bin".to_owned(),
                    bytes_freed: 70
                }
            );
            assert_eq!(*fake.cleared.lock().unwrap(), vec!["C:\\".to_owned()]);

            let empty = shell(Ok(Vec::new()), vec![ok(0, 0)], Ok(()));
            assert_eq!(
                clear_recycle_volume("C:\\$Recycle.Bin", &empty, logger),
                CleanupItemResult::Skipped {
                    path: "C:\\$Recycle.Bin".to_owned(),
                    bytes_freed: 0,
                    code: codes::CLEAN_ENTRY_INVALID.to_owned()
                }
            );

            let unavailable_before = shell(
                Ok(Vec::new()),
                vec![RecycleVolumeState::Unavailable("no shell".to_owned())],
                Ok(()),
            );
            assert_clear_failed(&unavailable_before, codes::CLEAN_SHELL_UNAVAILABLE, logger);

            let clear_fails = shell(
                Ok(Vec::new()),
                vec![ok(100, 2)],
                Err("clear failed".to_owned()),
            );
            assert_clear_failed(&clear_fails, codes::CLEAN_DELETE_FAILED, logger);

            let unverified_after = shell(
                Ok(Vec::new()),
                vec![
                    ok(100, 2),
                    RecycleVolumeState::Unavailable("after failed".to_owned()),
                ],
                Ok(()),
            );
            assert_clear_failed(&unverified_after, codes::CLEAN_SIZE_UNVERIFIED, logger);

            assert!(matches!(
                clear_recycle_volume("C:\\$Recycle.Bin\\nested", &fake, logger),
                CleanupItemResult::Skipped { code, .. }
                    if code == codes::CLEAN_OUTSIDE_RULES
            ));
        });
    }
}
