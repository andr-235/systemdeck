use std::any::Any;
use std::collections::HashMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::storage::scan::{
    DEFAULT_MAX_LARGEST_FILES, ScanClock, ScanError, ScanFs, ScanProgress, ScanResult, run_scan,
};
use crate::util::logger::Logger;

pub const SAFE_SCAN_FAILED_MESSAGE: &str = "Не удалось выполнить сканирование";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum ScanProgressEvent {
    #[serde(rename = "scanning")]
    Scanning {
        #[serde(rename = "volumeId")]
        volume_id: String,
        #[serde(rename = "scannedEntries")]
        scanned_entries: u64,
        #[serde(rename = "scannedBytes")]
        scanned_bytes: u64,
        #[serde(rename = "inaccessibleDirectories")]
        inaccessible_directories: u64,
        #[serde(rename = "currentPath")]
        current_path: String,
    },
    #[serde(rename = "complete")]
    Complete {
        #[serde(rename = "volumeId")]
        volume_id: String,
    },
    #[serde(rename = "cancelled")]
    Cancelled {
        #[serde(rename = "volumeId")]
        volume_id: String,
    },
    #[serde(rename = "failed")]
    Failed {
        #[serde(rename = "volumeId")]
        volume_id: String,
        message: String,
    },
}

pub trait ScanEventSink: Send + Sync {
    fn send(&self, event: &ScanProgressEvent) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanOutcome {
    Complete(ScanResult),
    Cancelled,
    Failed(String),
}

struct ActiveScan {
    token: CancellationToken,
}

pub struct ScanManager {
    fs: Arc<dyn ScanFs>,
    sink: Arc<dyn ScanEventSink>,
    clock: Arc<dyn ScanClock>,
    logger: Arc<Logger>,
    throttle_ms: u64,
    cache: HashMap<String, ScanResult>,
    active: Option<ActiveScan>,
}

impl ScanManager {
    pub const DEFAULT_THROTTLE_MS: u64 = 100;

    pub fn new(
        fs: Arc<dyn ScanFs>,
        sink: Arc<dyn ScanEventSink>,
        clock: Arc<dyn ScanClock>,
        logger: Arc<Logger>,
    ) -> Self {
        Self::with_throttle_ms(fs, sink, clock, logger, Self::DEFAULT_THROTTLE_MS)
    }

    pub fn with_throttle_ms(
        fs: Arc<dyn ScanFs>,
        sink: Arc<dyn ScanEventSink>,
        clock: Arc<dyn ScanClock>,
        logger: Arc<Logger>,
        throttle_ms: u64,
    ) -> Self {
        Self {
            fs,
            sink,
            clock,
            logger,
            throttle_ms,
            cache: HashMap::new(),
            active: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn get_scan_result(&self, volume_id: &str) -> Option<ScanResult> {
        self.cache.get(volume_id).cloned()
    }

    pub fn start_scan(&mut self, volume_id: &str) -> Result<ScanJob, ScanError> {
        if self.active.is_some() {
            return Err(ScanError::AlreadyActive);
        }
        let token = CancellationToken::new();
        self.active = Some(ActiveScan {
            token: token.clone(),
        });
        Ok(ScanJob {
            volume_id: volume_id.to_owned(),
            token,
            fs: Arc::clone(&self.fs),
            sink: Arc::clone(&self.sink),
            clock: Arc::clone(&self.clock),
            logger: Arc::clone(&self.logger),
            throttle_ms: self.throttle_ms,
        })
    }

    pub fn cancel_scan(&mut self) -> Result<(), ScanError> {
        let active = self.active.as_ref().ok_or(ScanError::NotActive)?;
        active.token.cancel();
        Ok(())
    }

    pub fn finish_scan(&mut self, volume_id: &str, outcome: ScanOutcome) -> Result<(), ScanError> {
        let cancelling = self
            .active
            .as_ref()
            .is_some_and(|active| active.token.is_cancelled());
        self.active = None;
        // Отмена, пришедшая после окончания обхода, но до финализации, тоже даёт cancelled.
        let outcome = if cancelling {
            ScanOutcome::Cancelled
        } else {
            outcome
        };
        match outcome {
            ScanOutcome::Complete(result) => {
                self.cache.insert(volume_id.to_owned(), result);
                self.send_event(ScanProgressEvent::Complete {
                    volume_id: volume_id.to_owned(),
                });
                Ok(())
            }
            ScanOutcome::Cancelled => {
                self.send_event(ScanProgressEvent::Cancelled {
                    volume_id: volume_id.to_owned(),
                });
                Ok(())
            }
            ScanOutcome::Failed(detail) => {
                self.logger.error(
                    "storage",
                    "storage scan failed",
                    Some(&json!({ "volumeId": volume_id, "error": detail })),
                );
                self.send_event(ScanProgressEvent::Failed {
                    volume_id: volume_id.to_owned(),
                    message: SAFE_SCAN_FAILED_MESSAGE.to_owned(),
                });
                Err(ScanError::Failed(detail))
            }
        }
    }

    fn send_event(&self, event: ScanProgressEvent) {
        if let Err(error) = self.sink.send(&event) {
            self.logger.warn(
                "storage",
                "scan progress push failed",
                Some(&json!({ "error": error })),
            );
        }
    }
}

pub struct ScanJob {
    volume_id: String,
    token: CancellationToken,
    fs: Arc<dyn ScanFs>,
    sink: Arc<dyn ScanEventSink>,
    clock: Arc<dyn ScanClock>,
    logger: Arc<Logger>,
    throttle_ms: u64,
}

impl ScanJob {
    pub fn volume_id(&self) -> &str {
        &self.volume_id
    }

    pub fn cancellation_token(&self) -> CancellationToken {
        self.token.clone()
    }

    pub fn run(self) -> ScanOutcome {
        let Self {
            volume_id,
            token,
            fs,
            sink,
            clock,
            logger,
            throttle_ms,
        } = self;
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut last_progress_at: Option<u64> = None;
            let is_cancelled = || token.is_cancelled();
            let clock_ref = clock.as_ref();
            let mut on_progress = |progress: ScanProgress| {
                let now = clock_ref.monotonic_ms();
                if let Some(last) = last_progress_at
                    && now.saturating_sub(last) < throttle_ms
                {
                    return;
                }
                last_progress_at = Some(now);
                let event = ScanProgressEvent::Scanning {
                    volume_id: volume_id.clone(),
                    scanned_entries: progress.scanned_entries,
                    scanned_bytes: progress.scanned_bytes,
                    inaccessible_directories: progress.inaccessible_directories,
                    current_path: progress.current_path,
                };
                if let Err(error) = sink.send(&event) {
                    logger.warn(
                        "storage",
                        "scan progress push failed",
                        Some(&json!({ "volumeId": volume_id, "error": error })),
                    );
                }
            };
            run_scan(
                &volume_id,
                fs.as_ref(),
                clock_ref,
                DEFAULT_MAX_LARGEST_FILES,
                &is_cancelled,
                &mut on_progress,
            )
        }));
        match outcome {
            Ok(Ok(result)) => ScanOutcome::Complete(result),
            Ok(Err(ScanError::Cancelled)) => ScanOutcome::Cancelled,
            Ok(Err(error)) => ScanOutcome::Failed(error.to_string()),
            Err(payload) => ScanOutcome::Failed(panic_payload_message(payload)),
        }
    }
}

fn panic_payload_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "scan task panicked".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::scan::{ScanDirEntry, ScanEntryKind, ScanEntryMetadata};
    use crate::util::test_support;
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    struct FixedClock(u64);

    impl ScanClock for FixedClock {
        fn epoch_ms(&self) -> u64 {
            self.0
        }

        fn monotonic_ms(&self) -> u64 {
            self.0
        }
    }

    struct RecordingSink {
        events: Mutex<Vec<ScanProgressEvent>>,
        fail_scanning: AtomicBool,
        fail_all: AtomicBool,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                fail_scanning: AtomicBool::new(false),
                fail_all: AtomicBool::new(false),
            }
        }

        fn events(&self) -> Vec<ScanProgressEvent> {
            self.events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl ScanEventSink for RecordingSink {
        fn send(&self, event: &ScanProgressEvent) -> Result<(), String> {
            self.events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(event.clone());
            if self.fail_all.load(Ordering::SeqCst) {
                return Err("push failed".to_owned());
            }
            if self.fail_scanning.load(Ordering::SeqCst)
                && matches!(event, ScanProgressEvent::Scanning { .. })
            {
                return Err("scanning push failed".to_owned());
            }
            Ok(())
        }
    }

    fn file_entry(name: &str, size: u64) -> ScanDirEntry {
        ScanDirEntry {
            name: name.to_owned(),
            kind: ScanEntryKind::File,
            metadata: Some(ScanEntryMetadata {
                size_bytes: size,
                is_file: true,
            }),
        }
    }

    struct StaticFs {
        entries: Vec<ScanDirEntry>,
        panic_message: Option<&'static str>,
    }

    impl StaticFs {
        fn files(entries: Vec<ScanDirEntry>) -> Self {
            Self {
                entries,
                panic_message: None,
            }
        }

        fn exploding(message: &'static str) -> Self {
            Self {
                entries: vec![file_entry("crash.dat", 1)],
                panic_message: Some(message),
            }
        }
    }

    impl ScanFs for StaticFs {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<ScanDirEntry>> {
            if let Some(message) = self.panic_message {
                panic!("{message}");
            }
            if path == Path::new("X:\\") {
                Ok(self.entries.clone())
            } else {
                Ok(Vec::new())
            }
        }
    }

    struct SizeFs {
        size: Arc<AtomicU64>,
    }

    impl ScanFs for SizeFs {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<ScanDirEntry>> {
            if path == Path::new("X:\\") {
                Ok(vec![file_entry("a.bin", self.size.load(Ordering::SeqCst))])
            } else {
                Ok(Vec::new())
            }
        }
    }

    fn new_manager(
        fs: Arc<dyn ScanFs>,
        throttle_ms: u64,
    ) -> (ScanManager, Arc<RecordingSink>, PathBuf) {
        let (logger, path) = test_support::temp_logger("storage-manager-test");
        let sink = Arc::new(RecordingSink::new());
        let manager = ScanManager::with_throttle_ms(
            fs,
            sink.clone(),
            Arc::new(FixedClock(1_000)),
            logger,
            throttle_ms,
        );
        (manager, sink, path)
    }

    fn cleanup(path: &Path) {
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn run_to_finish(manager: &mut ScanManager, volume_id: &str) -> Result<(), ScanError> {
        let job = manager.start_scan(volume_id)?;
        let outcome = job.run();
        manager.finish_scan(volume_id, outcome)
    }

    #[test]
    fn default_throttle_is_100ms() {
        assert_eq!(ScanManager::DEFAULT_THROTTLE_MS, 100);
    }

    #[test]
    fn returns_none_before_scan_and_caches_completed_scan() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        assert!(manager.get_scan_result("X:").is_none());
        assert!(manager.get_scan_result("Y:").is_none());

        run_to_finish(&mut manager, "X:").unwrap();
        let result = manager.get_scan_result("X:").unwrap();
        assert_eq!(result.volume_id, "X:");
        assert_eq!(result.total_bytes, 10);
        assert_eq!(result.file_count, 1);
        assert!(manager.get_scan_result("Y:").is_none());
        assert!(!manager.is_active());

        let events = sink.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Scanning { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        cleanup(&path);
    }

    #[test]
    fn rejects_second_start_while_scan_is_active() {
        let (mut manager, _sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        let job = manager.start_scan("X:").unwrap();
        assert!(manager.is_active());
        assert!(matches!(
            manager.start_scan("Y"),
            Err(ScanError::AlreadyActive)
        ));
        manager.cancel_scan().unwrap();
        let outcome = job.run();
        assert_eq!(outcome, ScanOutcome::Cancelled);
        manager.finish_scan("X:", outcome).unwrap();
        cleanup(&path);
    }

    #[test]
    fn cancel_without_active_scan_returns_not_active() {
        let (mut manager, _sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        assert_eq!(manager.cancel_scan().unwrap_err(), ScanError::NotActive);
        run_to_finish(&mut manager, "X:").unwrap();
        assert_eq!(manager.cancel_scan().unwrap_err(), ScanError::NotActive);
        cleanup(&path);
    }

    #[test]
    fn cancellation_emits_cancelled_event_and_does_not_cache_result() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        let job = manager.start_scan("X:").unwrap();
        manager.cancel_scan().unwrap();
        let outcome = job.run();
        assert_eq!(outcome, ScanOutcome::Cancelled);
        manager.finish_scan("X:", outcome).unwrap();
        assert!(manager.get_scan_result("X:").is_none());
        let events = sink.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Cancelled { .. }))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        cleanup(&path);
    }

    #[test]
    fn cancel_after_walk_before_finish_still_emits_cancelled() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        let job = manager.start_scan("X:").unwrap();
        let outcome = job.run();
        manager.cancel_scan().unwrap();
        manager.finish_scan("X:", outcome).unwrap();
        assert!(manager.get_scan_result("X:").is_none());
        let events = sink.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Cancelled { .. }))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        cleanup(&path);
    }

    #[test]
    fn failed_scan_emits_safe_event_logs_redacted_detail_and_clears_active() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::exploding("boom token=topsecret")),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        let error = run_to_finish(&mut manager, "X:").unwrap_err();
        assert!(matches!(error, ScanError::Failed(ref detail) if detail.contains("boom")));
        assert!(!manager.is_active());
        assert_eq!(manager.cancel_scan().unwrap_err(), ScanError::NotActive);

        let events = sink.events();
        let failed = events
            .iter()
            .find_map(|event| match event {
                ScanProgressEvent::Failed { volume_id, message } => {
                    Some((volume_id.as_str(), message.as_str()))
                }
                _ => None,
            })
            .expect("failed event");
        assert_eq!(failed.0, "X:");
        assert_eq!(failed.1, SAFE_SCAN_FAILED_MESSAGE);
        assert!(!failed.1.contains("boom"));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );

        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("storage scan failed"));
        assert!(log.contains("token=[REDACTED]"));
        assert!(!log.contains("topsecret"));
        cleanup(&path);
    }

    #[test]
    fn replaces_cached_result_on_rescan_of_same_volume() {
        let size = Arc::new(AtomicU64::new(10));
        let (mut manager, sink, path) = new_manager(
            Arc::new(SizeFs {
                size: Arc::clone(&size),
            }),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        run_to_finish(&mut manager, "X:").unwrap();
        assert_eq!(manager.get_scan_result("X:").unwrap().total_bytes, 10);

        size.store(42, Ordering::SeqCst);
        run_to_finish(&mut manager, "X:").unwrap();
        assert_eq!(manager.get_scan_result("X:").unwrap().total_bytes, 42);
        let completes = sink
            .events()
            .iter()
            .filter(|event| matches!(event, ScanProgressEvent::Complete { .. }))
            .count();
        assert_eq!(completes, 2);
        cleanup(&path);
    }

    #[test]
    fn throttles_rapid_progress_but_always_sends_terminal_complete() {
        let entries = vec![
            file_entry("a.bin", 10),
            file_entry("b.bin", 10),
            file_entry("c.bin", 10),
        ];
        let (mut free, free_sink, free_path) =
            new_manager(Arc::new(StaticFs::files(entries.clone())), 0);
        run_to_finish(&mut free, "X:").unwrap();
        let free_scanning = free_sink
            .events()
            .iter()
            .filter(|event| matches!(event, ScanProgressEvent::Scanning { .. }))
            .count();
        assert!(free_scanning > 1);
        cleanup(&free_path);

        let (mut throttled, throttled_sink, throttled_path) = new_manager(
            Arc::new(StaticFs::files(entries)),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        run_to_finish(&mut throttled, "X:").unwrap();
        let throttled_events = throttled_sink.events();
        let scanning = throttled_events
            .iter()
            .filter(|event| matches!(event, ScanProgressEvent::Scanning { .. }))
            .count();
        assert_eq!(scanning, 1);
        assert!(
            throttled_events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        cleanup(&throttled_path);
    }

    #[test]
    fn running_push_failure_does_not_fail_scan_and_terminal_is_still_attempted() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        sink.fail_scanning.store(true, Ordering::SeqCst);
        run_to_finish(&mut manager, "X:").unwrap();
        assert_eq!(manager.get_scan_result("X:").unwrap().total_bytes, 10);
        let events = sink.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Scanning { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("scan progress push failed"));
        cleanup(&path);
    }

    #[test]
    fn terminal_push_failure_keeps_result_and_clears_active_scan() {
        let (mut manager, sink, path) = new_manager(
            Arc::new(StaticFs::files(vec![file_entry("a.bin", 10)])),
            ScanManager::DEFAULT_THROTTLE_MS,
        );
        sink.fail_all.store(true, Ordering::SeqCst);
        run_to_finish(&mut manager, "X:").unwrap();
        assert!(!manager.is_active());
        assert_eq!(manager.get_scan_result("X:").unwrap().total_bytes, 10);
        assert!(
            sink.events()
                .iter()
                .any(|event| matches!(event, ScanProgressEvent::Complete { .. }))
        );
        cleanup(&path);
    }
}
