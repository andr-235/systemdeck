use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::cleaner::candidates::{DeletionVerdict, is_deletion_allowed};
use crate::cleaner::clock::{CleanerClock, CleanerIdGenerator};
use crate::cleaner::contracts::{
    CleanerPreviewResponse, CleanupCategory, CleanupPhase, CleanupPreviewCandidate, CleanupReport,
    CleanupTerminalStatus,
};
use crate::cleaner::deleter::{CleanerDeleteFs, RunCleanupDeps, run_cleanup};
use crate::cleaner::errors::{self, CleanerError};
use crate::cleaner::preview::{
    CleanupPreview, PreviewOptions, build_cleanup_preview, resolve_cleanup_rules,
};
use crate::cleaner::preview_session::{CLEANUP_SESSION_TTL_MS, PreviewSessionStore};
use crate::cleaner::progress::{CleanupEventSink, CleanupProgressEmitter};
use crate::cleaner::recycle_bin::RecycleShell;
use crate::cleaner::report::build_cleanup_report;
use crate::cleaner::rules::CleanupRule;
use crate::cleaner::system_roots::{Env, process_env};
use crate::cleaner::walker::CleanerFs;
use crate::ipc::result::codes;
use crate::util::logger::Logger;
use crate::util::panic::payload_message;

const INVALID_CATEGORIES_MESSAGE: &str = "Ожидается непустой список идентификаторов категорий";

#[derive(Debug, Clone)]
pub struct CleanerManagerConfig {
    pub throttle_ms: u64,
    pub session_ttl_ms: u64,
    pub env: Env,
    pub active_log: Option<PathBuf>,
}

impl CleanerManagerConfig {
    pub fn from_process_env(active_log: Option<PathBuf>) -> Self {
        Self {
            throttle_ms: CleanupProgressEmitter::DEFAULT_THROTTLE_MS,
            session_ttl_ms: CLEANUP_SESSION_TTL_MS,
            env: process_env(),
            active_log,
        }
    }
}

struct ActiveOperation {
    operation_id: String,
    session_id: String,
    total: u64,
    token: CancellationToken,
}

pub struct CleanerManager {
    sessions: PreviewSessionStore,
    sink: Arc<dyn CleanupEventSink>,
    preview_fs: Arc<dyn CleanerFs>,
    delete_fs: Arc<dyn CleanerDeleteFs>,
    recycle_shell: Arc<dyn RecycleShell>,
    clock: Arc<dyn CleanerClock>,
    id_generator: Arc<dyn CleanerIdGenerator>,
    logger: Arc<Logger>,
    config: CleanerManagerConfig,
    active: Option<ActiveOperation>,
    /** Reserve for a starting delete closes the gap before active is installed. */
    starting: bool,
}

pub struct PreviewJob {
    categories: Vec<CleanupCategory>,
    fs: Arc<dyn CleanerFs>,
    env: Env,
    active_log: Option<PathBuf>,
    recycle_shell: Arc<dyn RecycleShell>,
    clock: Arc<dyn CleanerClock>,
    logger: Arc<Logger>,
}

impl PreviewJob {
    pub fn run(self) -> CleanupPreview {
        let options = PreviewOptions {
            now_ms: self.clock.epoch_ms(),
            env: &self.env,
            active_log: self.active_log.as_deref(),
            recycle_shell: self.recycle_shell.as_ref(),
            logger: self.logger.as_ref(),
        };
        build_cleanup_preview(&self.categories, self.fs.as_ref(), &options)
    }
}

pub struct DeleteReservation {
    session_id: String,
    selected: Vec<CleanupPreviewCandidate>,
    fs: Arc<dyn CleanerFs>,
    env: Env,
    active_log: Option<PathBuf>,
}

impl DeleteReservation {
    /** Re-resolve rules and revalidate every selected candidate before deleting. */
    pub fn prepare(self) -> Result<PreparedDelete, CleanerError> {
        let resolved =
            resolve_cleanup_rules(self.fs.as_ref(), &self.env, self.active_log.as_deref());
        for candidate in &self.selected {
            if let DeletionVerdict::Denied { code } = is_deletion_allowed(
                &candidate.path,
                &resolved.rules,
                &self.env,
                self.active_log.as_deref(),
            ) {
                return Err(errors::rejected_selection(&code));
            }
        }
        Ok(PreparedDelete {
            session_id: self.session_id,
            selected: self.selected,
            rules: resolved.rules,
        })
    }
}

pub struct PreparedDelete {
    session_id: String,
    selected: Vec<CleanupPreviewCandidate>,
    rules: Vec<CleanupRule>,
}

pub enum DeleteOutcome {
    Done {
        items: Vec<crate::cleaner::contracts::CleanupItemResult>,
    },
    Failed {
        items: Vec<crate::cleaner::contracts::CleanupItemResult>,
        detail: String,
    },
}

pub struct DeleteJob {
    operation_id: String,
    session_id: String,
    selected: Vec<CleanupPreviewCandidate>,
    rules: Vec<CleanupRule>,
    delete_fs: Arc<dyn CleanerDeleteFs>,
    recycle_shell: Arc<dyn RecycleShell>,
    env: Env,
    active_log: Option<PathBuf>,
    logger: Arc<Logger>,
    clock: Arc<dyn CleanerClock>,
    sink: Arc<dyn CleanupEventSink>,
    token: CancellationToken,
    throttle_ms: u64,
    total: u64,
}

impl DeleteJob {
    pub fn run(self) -> DeleteOutcome {
        let DeleteJob {
            operation_id,
            session_id,
            selected,
            rules,
            delete_fs,
            recycle_shell,
            env,
            active_log,
            logger,
            clock,
            sink,
            token,
            throttle_ms,
            total,
        } = self;
        let mut emitter = CleanupProgressEmitter::new(
            Arc::clone(&sink),
            Arc::clone(&clock),
            Arc::clone(&logger),
            throttle_ms,
        );
        emitter.emit_running(
            &operation_id,
            &session_id,
            CleanupPhase::Validating,
            0,
            total,
            0,
        );
        let mut partial_items = Vec::new();
        let is_cancelled = || token.is_cancelled();
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut on_item = |item: &crate::cleaner::contracts::CleanupItemResult,
                               processed: u64,
                               freed: u64| {
                partial_items.push(item.clone());
                emitter.emit_running(
                    &operation_id,
                    &session_id,
                    CleanupPhase::Deleting,
                    processed,
                    total,
                    freed,
                );
            };
            let mut deps = RunCleanupDeps {
                is_cancelled: &is_cancelled,
                fs: delete_fs.as_ref(),
                rules: &rules,
                recycle_shell: recycle_shell.as_ref(),
                env: &env,
                active_log: active_log.as_deref(),
                logger: logger.as_ref(),
                on_item: &mut on_item,
            };
            run_cleanup(&selected, &mut deps)
        }));
        match outcome {
            Ok(items) => DeleteOutcome::Done { items },
            Err(payload) => DeleteOutcome::Failed {
                items: partial_items,
                detail: payload_message(payload, "cleaner delete task panicked"),
            },
        }
    }
}

pub struct CleanerManagerDeps {
    pub preview_fs: Arc<dyn CleanerFs>,
    pub delete_fs: Arc<dyn CleanerDeleteFs>,
    pub recycle_shell: Arc<dyn RecycleShell>,
    pub clock: Arc<dyn CleanerClock>,
    pub id_generator: Arc<dyn CleanerIdGenerator>,
    pub sink: Arc<dyn CleanupEventSink>,
    pub logger: Arc<Logger>,
    pub config: CleanerManagerConfig,
}

impl CleanerManager {
    pub fn new(deps: CleanerManagerDeps) -> Self {
        let sessions = PreviewSessionStore::new(
            Arc::clone(&deps.clock),
            Arc::clone(&deps.id_generator),
            deps.config.session_ttl_ms,
        );
        Self {
            sessions,
            sink: deps.sink,
            preview_fs: deps.preview_fs,
            delete_fs: deps.delete_fs,
            recycle_shell: deps.recycle_shell,
            clock: deps.clock,
            id_generator: deps.id_generator,
            logger: deps.logger,
            config: deps.config,
            active: None,
            starting: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some() || self.starting
    }

    pub fn is_starting(&self) -> bool {
        self.starting
    }

    fn assert_no_active(&self) -> Result<(), CleanerError> {
        if self.is_active() {
            Err(errors::already_active())
        } else {
            Ok(())
        }
    }

    fn normalize_categories(
        categories: Vec<CleanupCategory>,
    ) -> Result<Vec<CleanupCategory>, CleanerError> {
        let mut seen = std::collections::HashSet::new();
        let unique: Vec<CleanupCategory> = categories
            .into_iter()
            .filter(|category| seen.insert(*category))
            .collect();
        if unique.is_empty() {
            return Err(CleanerError::new(
                codes::VALIDATION_FAILED,
                INVALID_CATEGORIES_MESSAGE,
            ));
        }
        Ok(unique)
    }

    /** Preview by categories; rejected while a deletion is active or starting (REQ-005). */
    pub fn begin_preview(
        &mut self,
        categories: Vec<CleanupCategory>,
    ) -> Result<PreviewJob, CleanerError> {
        self.assert_no_active()?;
        let categories = Self::normalize_categories(categories)?;
        Ok(PreviewJob {
            categories,
            fs: Arc::clone(&self.preview_fs),
            env: self.config.env.clone(),
            active_log: self.config.active_log.clone(),
            recycle_shell: Arc::clone(&self.recycle_shell),
            clock: Arc::clone(&self.clock),
            logger: Arc::clone(&self.logger),
        })
    }

    /** Re-check no active deletion before creating the preview session. */
    pub fn finish_preview(
        &mut self,
        preview: CleanupPreview,
    ) -> Result<CleanerPreviewResponse, CleanerError> {
        self.assert_no_active()?;
        Ok(self.sessions.create(preview.candidates, preview.sources))
    }

    /** Start deletion: only sessionId + candidate IDs; reserve is set synchronously. */
    pub fn begin_delete(
        &mut self,
        session_id: &str,
        candidate_ids: &[String],
    ) -> Result<DeleteReservation, CleanerError> {
        self.assert_no_active()?;
        let selected = self.sessions.resolve_selected(session_id, candidate_ids)?;
        self.starting = true;
        Ok(DeleteReservation {
            session_id: session_id.to_owned(),
            selected,
            fs: Arc::clone(&self.preview_fs),
            env: self.config.env.clone(),
            active_log: self.config.active_log.clone(),
        })
    }

    /** Install the active operation or clear the reserve on preparation error. */
    pub fn complete_delete_reservation(
        &mut self,
        prepared: Result<PreparedDelete, CleanerError>,
    ) -> Result<(String, DeleteJob), CleanerError> {
        self.starting = false;
        let prepared = prepared?;
        let operation_id = self.id_generator.next_id();
        let token = CancellationToken::new();
        let total = prepared.selected.len() as u64;
        let job = DeleteJob {
            operation_id: operation_id.clone(),
            session_id: prepared.session_id.clone(),
            selected: prepared.selected,
            rules: prepared.rules,
            delete_fs: Arc::clone(&self.delete_fs),
            recycle_shell: Arc::clone(&self.recycle_shell),
            env: self.config.env.clone(),
            active_log: self.config.active_log.clone(),
            logger: Arc::clone(&self.logger),
            clock: Arc::clone(&self.clock),
            sink: Arc::clone(&self.sink),
            token: token.clone(),
            throttle_ms: self.config.throttle_ms,
            total,
        };
        self.active = Some(ActiveOperation {
            operation_id: operation_id.clone(),
            session_id: prepared.session_id,
            total,
            token,
        });
        Ok((operation_id, job))
    }

    /** Idempotent cancel: foreign/finished operation ID is a safe no-op. */
    pub fn cancel(&mut self, operation_id: &str) {
        if let Some(active) = self.active.as_ref()
            && active.operation_id == operation_id
        {
            active.token.cancel();
            self.logger.info(
                "cleaner",
                "cleaner cancellation requested",
                Some(&json!({ "operationId": operation_id })),
            );
        }
    }

    /** Finish operation: emit terminal event (always attempted) and clear active. */
    pub fn finish_delete_operation(&mut self, operation_id: &str, outcome: DeleteOutcome) {
        let Some((session_id, total)) = self.active.as_ref().and_then(|active| {
            (active.operation_id == operation_id).then(|| (active.session_id.clone(), active.total))
        }) else {
            return;
        };
        let (items, failed_detail) = match outcome {
            DeleteOutcome::Done { items } => (items, None),
            DeleteOutcome::Failed { items, detail } => (items, Some(detail)),
        };
        if let Some(detail) = &failed_detail {
            self.logger.error(
                "cleaner",
                "cleaner operation failed",
                Some(&json!({ "operationId": operation_id, "error": detail })),
            );
        }
        let processed = items.len() as u64;
        let status = if failed_detail.is_some() {
            CleanupTerminalStatus::Failed
        } else if processed < total {
            CleanupTerminalStatus::Cancelled
        } else {
            CleanupTerminalStatus::Completed
        };
        let report: CleanupReport = build_cleanup_report(items);
        let emitter = CleanupProgressEmitter::new(
            Arc::clone(&self.sink),
            Arc::clone(&self.clock),
            Arc::clone(&self.logger),
            self.config.throttle_ms,
        );
        emitter.emit_terminal(operation_id, &session_id, status, report);
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.operation_id == operation_id)
        {
            self.active = None;
        }
    }

    pub fn failed_delete_outcome(detail: impl Into<String>) -> DeleteOutcome {
        DeleteOutcome::Failed {
            items: Vec::new(),
            detail: detail.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::contracts::CleanupProgressEvent;
    use crate::cleaner::test_support::{EmptyRecycleShell, RecordingSink};
    use crate::cleaner::walker::{CleanerDirEntry, CleanerFileStat};
    use crate::util::test_support;
    use std::collections::HashMap;
    use std::io;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    const LOCAL: &str = "C:\\Users\\alice\\AppData\\Local";
    const TEMP_ROOT: &str = "C:\\Users\\alice\\AppData\\Local\\Temp";
    const A_PATH: &str = "C:\\Users\\alice\\AppData\\Local\\Temp\\a.tmp";
    const B_PATH: &str = "C:\\Users\\alice\\AppData\\Local\\Temp\\b.tmp";
    const PREVIEW_MTIME: f64 = 1_000.0;
    const NOW_MS: u64 = 1_700_000_000_000;

    struct LogGuard(PathBuf);

    impl Drop for LogGuard {
        fn drop(&mut self) {
            if let Some(parent) = self.0.parent() {
                let _ = std::fs::remove_dir_all(parent);
            }
        }
    }

    struct TestClock {
        epoch: AtomicU64,
        monotonic: AtomicU64,
    }

    impl TestClock {
        fn new(epoch: u64) -> Arc<Self> {
            Arc::new(Self {
                epoch: AtomicU64::new(epoch),
                monotonic: AtomicU64::new(0),
            })
        }

        fn set_epoch(&self, epoch: u64) {
            self.epoch.store(epoch, Ordering::SeqCst);
        }
    }

    impl CleanerClock for TestClock {
        fn epoch_ms(&self) -> u64 {
            self.epoch.load(Ordering::SeqCst)
        }

        fn monotonic_ms(&self) -> u64 {
            self.monotonic.load(Ordering::SeqCst)
        }
    }

    struct SeqIds(AtomicU64);

    impl CleanerIdGenerator for SeqIds {
        fn next_id(&self) -> String {
            format!("id{}", self.0.fetch_add(1, Ordering::SeqCst))
        }
    }

    struct ManagerFs {
        dirs: HashMap<String, io::Result<Vec<CleanerDirEntry>>>,
        stats: HashMap<String, io::Result<CleanerFileStat>>,
        delete_stats: Mutex<HashMap<String, CleanerFileStat>>,
        remove_errors: Mutex<HashMap<String, i32>>,
        removals: Mutex<Vec<String>>,
    }

    impl ManagerFs {
        fn fixture() -> Arc<Self> {
            let file = |name: &str| CleanerDirEntry {
                name: name.to_owned(),
                is_directory: false,
                is_file: true,
                is_symlink: false,
                is_reparse_point: false,
            };
            let stat = |size: u64| CleanerFileStat {
                size_bytes: size,
                mtime_ms: PREVIEW_MTIME,
                is_file: true,
                is_reparse_point: false,
            };
            Arc::new(Self {
                dirs: HashMap::from([(
                    TEMP_ROOT.to_owned(),
                    Ok(vec![file("a.tmp"), file("b.tmp")]),
                )]),
                stats: HashMap::from([
                    (A_PATH.to_owned(), Ok(stat(10))),
                    (B_PATH.to_owned(), Ok(stat(20))),
                ]),
                delete_stats: Mutex::new(HashMap::from([
                    (A_PATH.to_owned(), stat(10)),
                    (B_PATH.to_owned(), stat(20)),
                ])),
                remove_errors: Mutex::new(HashMap::new()),
                removals: Mutex::new(Vec::new()),
            })
        }

        fn removed(&self) -> Vec<String> {
            self.removals
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl CleanerFs for ManagerFs {
        fn read_dir(&self, path: &str) -> io::Result<Vec<CleanerDirEntry>> {
            match self.dirs.get(path) {
                Some(result) => test_support::clone_io(result),
                None => Err(io::Error::from_raw_os_error(2)),
            }
        }

        fn stat(&self, path: &str) -> io::Result<CleanerFileStat> {
            match self.stats.get(path) {
                Some(result) => test_support::clone_io(result),
                None => Err(io::Error::from_raw_os_error(2)),
            }
        }
    }

    impl CleanerDeleteFs for ManagerFs {
        fn lstat(&self, path: &str) -> io::Result<CleanerFileStat> {
            match self
                .delete_stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(path)
            {
                Some(meta) => Ok(meta.clone()),
                None => Err(io::Error::from_raw_os_error(2)),
            }
        }

        fn remove_file(&self, path: &str) -> io::Result<()> {
            if let Some(code) = self
                .remove_errors
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(path)
            {
                return Err(io::Error::from_raw_os_error(*code));
            }
            self.removals
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(path.to_owned());
            self.delete_stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(path);
            Ok(())
        }
    }

    struct Harness {
        manager: CleanerManager,
        sink: Arc<RecordingSink>,
        clock: Arc<TestClock>,
        fs: Arc<ManagerFs>,
        log_path: PathBuf,
        _guard: LogGuard,
    }

    fn harness_with(fs: Arc<ManagerFs>, throttle_ms: u64, fail_sink: bool) -> Harness {
        let (logger, log_path) = test_support::temp_logger("cleaner-manager");
        let guard = LogGuard(log_path.clone());
        let clock = TestClock::new(NOW_MS);
        let sink = RecordingSink::new(fail_sink);
        let config = CleanerManagerConfig {
            throttle_ms,
            session_ttl_ms: CLEANUP_SESSION_TTL_MS,
            env: HashMap::from([
                ("LOCALAPPDATA".to_owned(), LOCAL.to_owned()),
                ("WINDIR".to_owned(), "C:\\Windows".to_owned()),
            ]),
            active_log: None,
        };
        let preview_fs = Arc::clone(&fs) as Arc<dyn CleanerFs>;
        let delete_fs = Arc::clone(&fs) as Arc<dyn CleanerDeleteFs>;
        let cleaner_clock = Arc::clone(&clock) as Arc<dyn CleanerClock>;
        let event_sink = Arc::clone(&sink) as Arc<dyn CleanupEventSink>;
        let manager = CleanerManager::new(CleanerManagerDeps {
            preview_fs,
            delete_fs,
            recycle_shell: Arc::new(EmptyRecycleShell),
            clock: cleaner_clock,
            id_generator: Arc::new(SeqIds(AtomicU64::new(0))),
            sink: event_sink,
            logger,
            config,
        });
        Harness {
            manager,
            sink,
            clock,
            fs,
            log_path,
            _guard: guard,
        }
    }

    fn preview_user_temp(manager: &mut CleanerManager) -> CleanerPreviewResponse {
        let job = manager
            .begin_preview(vec![CleanupCategory::UserTemp])
            .unwrap();
        manager.finish_preview(job.run()).unwrap()
    }

    fn candidate_ids(preview: &CleanerPreviewResponse) -> Vec<String> {
        preview
            .candidates
            .iter()
            .map(|candidate| candidate.id.clone())
            .collect()
    }

    fn start_delete(
        manager: &mut CleanerManager,
        session_id: &str,
        ids: &[String],
    ) -> (String, DeleteJob) {
        let reservation = manager.begin_delete(session_id, ids).unwrap();
        manager
            .complete_delete_reservation(reservation.prepare())
            .unwrap()
    }

    fn setup(fail_sink: bool, throttle_ms: u64) -> (Harness, CleanerPreviewResponse, Vec<String>) {
        let mut h = harness_with(ManagerFs::fixture(), throttle_ms, fail_sink);
        let preview = preview_user_temp(&mut h.manager);
        let ids = candidate_ids(&preview);
        (h, preview, ids)
    }

    fn setup_started(fail_sink: bool) -> (Harness, String, DeleteJob) {
        let (mut h, preview, ids) = setup(fail_sink, 0);
        let (operation_id, job) = start_delete(&mut h.manager, &preview.session_id, &ids);
        (h, operation_id, job)
    }

    fn assert_active_rejections(h: &mut Harness, preview: &CleanerPreviewResponse, ids: &[String]) {
        assert_eq!(
            h.manager
                .begin_preview(vec![CleanupCategory::UserTemp])
                .err()
                .unwrap()
                .code,
            codes::CLEAN_ALREADY_ACTIVE
        );
        assert_eq!(
            h.manager
                .begin_delete(&preview.session_id, ids)
                .err()
                .unwrap()
                .code,
            codes::CLEAN_ALREADY_ACTIVE
        );
    }

    fn candidate(path: &str, size: u64) -> CleanupPreviewCandidate {
        CleanupPreviewCandidate {
            id: format!("session:{path}"),
            path: path.to_owned(),
            size_bytes: size,
            category: CleanupCategory::UserTemp,
            mtime_ms: Some(PREVIEW_MTIME),
            browser: None,
            profile: None,
            cache_kind: None,
        }
    }

    #[test]
    fn completed_operation_emits_running_and_terminal_with_report() {
        let (mut h, preview, ids) = setup(false, 0);
        assert_eq!(preview.session_id, "id0");
        assert_eq!(preview.expires_at, NOW_MS + CLEANUP_SESSION_TTL_MS);
        assert_eq!(preview.candidates.len(), 2);
        assert_eq!(preview.candidates[0].id, "id0:id1");
        assert_eq!(preview.candidates[1].id, "id0:id2");

        let reservation = h.manager.begin_delete(&preview.session_id, &ids).unwrap();
        assert!(h.manager.is_active());
        assert!(h.manager.is_starting());
        let (operation_id, job) = h
            .manager
            .complete_delete_reservation(reservation.prepare())
            .unwrap();
        assert_eq!(operation_id, "id3");
        assert!(h.manager.is_active());
        assert!(!h.manager.is_starting());

        let outcome = job.run();
        h.manager.finish_delete_operation(&operation_id, outcome);
        assert!(!h.manager.is_active());

        let mut removed = h.fs.removed();
        removed.sort();
        assert_eq!(removed, vec![A_PATH.to_owned(), B_PATH.to_owned()]);

        let events = h.sink.events();
        assert_eq!(events.len(), 4);
        match &events[0] {
            CleanupProgressEvent::Running {
                operation_id: op,
                session_id,
                phase,
                processed,
                total,
                freed_bytes,
                timestamp,
            } => {
                assert_eq!(op, "id3");
                assert_eq!(session_id, "id0");
                assert_eq!(*phase, CleanupPhase::Validating);
                assert_eq!((*processed, *total, *freed_bytes), (0, 2, 0));
                assert_eq!(*timestamp, NOW_MS);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match &events[2] {
            CleanupProgressEvent::Running {
                phase,
                processed,
                total,
                freed_bytes,
                ..
            } => {
                assert_eq!(*phase, CleanupPhase::Deleting);
                assert_eq!((*processed, *total, *freed_bytes), (2, 2, 30));
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match &events[3] {
            CleanupProgressEvent::Completed {
                operation_id: op,
                session_id,
                report,
                ..
            } => {
                assert_eq!(op, "id3");
                assert_eq!(session_id, "id0");
                assert_eq!(report.total, 2);
                assert_eq!(report.deleted, 2);
                assert_eq!(report.skipped, 0);
                assert_eq!(report.failed, 0);
                assert_eq!(report.freed_bytes, 30);
                assert_eq!(report.items.len(), 2);
            }
            other => panic!("unexpected terminal event: {other:?}"),
        }
    }

    #[test]
    fn starting_reserve_and_active_operation_reject_preview_and_delete() {
        let (mut h, preview, ids) = setup(false, 0);

        let _reservation = h.manager.begin_delete(&preview.session_id, &ids).unwrap();
        assert!(h.manager.is_starting());
        assert_active_rejections(&mut h, &preview, &ids);
        assert_eq!(
            h.manager
                .finish_preview(CleanupPreview {
                    candidates: Vec::new(),
                    sources: Vec::new(),
                })
                .unwrap_err()
                .code,
            codes::CLEAN_ALREADY_ACTIVE
        );

        let error = h
            .manager
            .complete_delete_reservation(Err(errors::rejected_selection(
                codes::CLEAN_OUTSIDE_RULES,
            )))
            .err()
            .unwrap();
        assert_eq!(error.code, codes::CLEAN_OUTSIDE_RULES);
        assert!(!h.manager.is_starting());
        assert!(!h.manager.is_active());

        let (operation_id, _job) = start_delete(&mut h.manager, &preview.session_id, &ids);
        assert!(h.manager.is_active());
        assert_active_rejections(&mut h, &preview, &ids);

        h.manager
            .finish_delete_operation("foreign-op", DeleteOutcome::Done { items: vec![] });
        assert!(h.manager.is_active());
        h.manager
            .finish_delete_operation(&operation_id, DeleteOutcome::Done { items: vec![] });
        assert!(!h.manager.is_active());
        let events = h.sink.events();
        assert!(matches!(
            events.last(),
            Some(CleanupProgressEvent::Cancelled { report, .. })
                if report.total == 0 && report.items.is_empty()
        ));
    }

    #[test]
    fn cancel_is_idempotent_and_terminal_cancelled_keeps_partial_report() {
        let (mut h, operation_id, job) = setup_started(false);

        h.manager.cancel("foreign-operation");
        h.manager.cancel(&operation_id);
        h.manager.cancel(&operation_id);
        let outcome = job.run();
        h.manager.finish_delete_operation(&operation_id, outcome);
        h.manager.cancel(&operation_id);

        assert!(!h.manager.is_active());
        assert!(h.fs.removed().is_empty());
        let events = h.sink.events();
        assert!(matches!(
            events.last(),
            Some(CleanupProgressEvent::Cancelled {
                operation_id: op,
                report,
                ..
            }) if op == "id3"
                && report.total == 0
                && report.deleted == 0
                && report.freed_bytes == 0
        ));
    }

    #[test]
    fn validates_session_selection_ttl_and_duplicate_candidate_ids() {
        let (mut h, preview, _) = setup(false, 0);
        let first_id = preview.candidates[0].id.clone();

        for (session_id, ids, expected) in [
            (
                "foreign",
                vec![first_id.clone()],
                codes::CLEAN_SESSION_NOT_FOUND,
            ),
            (
                preview.session_id.as_str(),
                vec![],
                codes::CLEAN_EMPTY_SELECTION,
            ),
            (
                preview.session_id.as_str(),
                vec!["missing".to_owned()],
                codes::CLEAN_UNKNOWN_CANDIDATE,
            ),
        ] {
            let error = h.manager.begin_delete(session_id, &ids).err().unwrap();
            assert_eq!(error.code, expected);
            assert!(!h.manager.is_active());
        }

        let (operation_id, job) = start_delete(
            &mut h.manager,
            &preview.session_id,
            &[first_id.clone(), first_id.clone()],
        );
        h.manager.finish_delete_operation(&operation_id, job.run());
        assert_eq!(h.fs.removed(), vec![A_PATH.to_owned()]);
        let report = match h.sink.events().last() {
            Some(CleanupProgressEvent::Completed { report, .. }) => report.clone(),
            other => panic!("unexpected terminal: {other:?}"),
        };
        assert_eq!(report.total, 1);
        assert_eq!(report.deleted, 1);

        let second = preview_user_temp(&mut h.manager);
        h.clock.set_epoch(second.expires_at);
        let error = h
            .manager
            .begin_delete(&second.session_id, &[second.candidates[0].id.clone()])
            .err()
            .unwrap();
        assert_eq!(error.code, codes::CLEAN_SESSION_NOT_FOUND);
        assert!(!h.manager.is_active());
    }

    #[test]
    fn delete_preparation_revalidates_protected_and_outside_rule_paths() {
        let fs = ManagerFs::fixture();
        let env = HashMap::from([
            ("LOCALAPPDATA".to_owned(), LOCAL.to_owned()),
            ("WINDIR".to_owned(), "C:\\Windows".to_owned()),
        ]);
        for (path, expected) in [
            (
                "C:\\Windows\\System32\\drivers\\etc\\hosts",
                codes::CLEAN_PROTECTED_PATH,
            ),
            ("C:\\Other\\outside.tmp", codes::CLEAN_OUTSIDE_RULES),
        ] {
            let reservation = DeleteReservation {
                session_id: "session".to_owned(),
                selected: vec![candidate(path, 10)],
                fs: Arc::clone(&fs) as Arc<dyn CleanerFs>,
                env: env.clone(),
                active_log: None,
            };
            let Err(error) = reservation.prepare() else {
                panic!("expected deletion denial for {path}");
            };
            assert_eq!(error.code, expected);
        }
    }

    #[test]
    fn failing_sink_does_not_break_operation_and_terminal_is_still_recorded() {
        let (mut h, operation_id, job) = setup_started(true);
        let outcome = job.run();
        h.manager.finish_delete_operation(&operation_id, outcome);

        assert!(!h.manager.is_active());
        assert_eq!(h.fs.removed().len(), 2);
        let events = h.sink.events();
        assert!(matches!(
            events.last(),
            Some(CleanupProgressEvent::Completed { report, .. })
                if report.deleted == 2 && report.freed_bytes == 30
        ));
        let log = std::fs::read_to_string(&h.log_path).unwrap();
        assert!(log.contains("cleaner progress push failed"));
    }

    #[test]
    fn failed_outcome_emits_failed_terminal_and_redacts_logged_detail() {
        let (mut h, operation_id, _job) = setup_started(false);
        h.manager.finish_delete_operation(
            &operation_id,
            CleanerManager::failed_delete_outcome("io detail token=topsecret"),
        );

        assert!(!h.manager.is_active());
        let events = h.sink.events();
        match events.last() {
            Some(CleanupProgressEvent::Failed {
                operation_id: op,
                report,
                ..
            }) => {
                assert_eq!(op, "id3");
                assert_eq!(report.total, 0);
                assert_eq!(report.failed, 0);
            }
            other => panic!("unexpected terminal: {other:?}"),
        }
        let serialized = serde_json::to_string(&events).unwrap();
        assert!(!serialized.contains("topsecret"));
        let log = std::fs::read_to_string(&h.log_path).unwrap();
        assert!(log.contains("cleaner operation failed"));
        assert!(log.contains("token=[REDACTED]"));
        assert!(!log.contains("topsecret"));
    }
}
