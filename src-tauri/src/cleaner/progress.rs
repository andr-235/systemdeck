use std::sync::Arc;

use serde_json::json;

use crate::cleaner::clock::CleanerClock;
use crate::cleaner::contracts::{
    CleanupPhase, CleanupProgressEvent, CleanupReport, CleanupTerminalStatus,
};
use crate::util::logger::Logger;

pub trait CleanupEventSink: Send + Sync {
    fn send(&self, event: &CleanupProgressEvent) -> Result<(), String>;
}

/** Throttles running events by monotonic time; terminal events are always sent. */
pub struct CleanupProgressEmitter {
    sink: Arc<dyn CleanupEventSink>,
    clock: Arc<dyn CleanerClock>,
    logger: Arc<Logger>,
    throttle_ms: u64,
    last_running_at: Option<u64>,
}

impl CleanupProgressEmitter {
    pub const DEFAULT_THROTTLE_MS: u64 = 100;

    pub fn new(
        sink: Arc<dyn CleanupEventSink>,
        clock: Arc<dyn CleanerClock>,
        logger: Arc<Logger>,
        throttle_ms: u64,
    ) -> Self {
        Self {
            sink,
            clock,
            logger,
            throttle_ms,
            last_running_at: None,
        }
    }

    fn send(&self, event: &CleanupProgressEvent) {
        if let Err(error) = self.sink.send(event) {
            self.logger.warn(
                "cleaner",
                "cleaner progress push failed",
                Some(&json!({ "error": error })),
            );
        }
    }

    pub fn emit_running(
        &mut self,
        operation_id: &str,
        session_id: &str,
        phase: CleanupPhase,
        processed: u64,
        total: u64,
        freed_bytes: u64,
    ) {
        let now = self.clock.monotonic_ms();
        if let Some(last) = self.last_running_at
            && now.saturating_sub(last) < self.throttle_ms
        {
            return;
        }
        self.last_running_at = Some(now);
        self.send(&CleanupProgressEvent::Running {
            operation_id: operation_id.to_owned(),
            session_id: session_id.to_owned(),
            phase,
            timestamp: self.clock.epoch_ms(),
            processed,
            total,
            freed_bytes,
        });
    }

    pub fn emit_terminal(
        &self,
        operation_id: &str,
        session_id: &str,
        status: CleanupTerminalStatus,
        report: CleanupReport,
    ) {
        macro_rules! terminal_event {
            ($variant:ident) => {
                CleanupProgressEvent::$variant {
                    operation_id: operation_id.to_owned(),
                    session_id: session_id.to_owned(),
                    timestamp: self.clock.epoch_ms(),
                    report,
                }
            };
        }
        let event = match status {
            CleanupTerminalStatus::Completed => terminal_event!(Completed),
            CleanupTerminalStatus::Cancelled => terminal_event!(Cancelled),
            CleanupTerminalStatus::Failed => terminal_event!(Failed),
        };
        self.send(&event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::report::build_cleanup_report;
    use crate::cleaner::test_support::RecordingSink;
    use crate::util::test_support;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct StepClock(AtomicU64);

    impl CleanerClock for StepClock {
        fn epoch_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }

        fn monotonic_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn throttles_running_by_100ms_and_always_sends_terminal_even_on_push_failure() {
        let clock = Arc::new(StepClock(AtomicU64::new(1_000)));
        let sink = RecordingSink::new(false);
        let (logger, path) = test_support::temp_logger("cleaner-progress-test");
        let mut emitter = CleanupProgressEmitter::new(
            sink.clone(),
            clock.clone(),
            logger,
            CleanupProgressEmitter::DEFAULT_THROTTLE_MS,
        );
        emitter.emit_running("op", "s", CleanupPhase::Validating, 0, 2, 0);
        clock.0.store(1_050, Ordering::SeqCst);
        emitter.emit_running("op", "s", CleanupPhase::Deleting, 1, 2, 10);
        clock.0.store(1_099, Ordering::SeqCst);
        emitter.emit_running("op", "s", CleanupPhase::Deleting, 1, 2, 10);
        clock.0.store(1_100, Ordering::SeqCst);
        emitter.emit_running("op", "s", CleanupPhase::Deleting, 2, 2, 20);
        assert_eq!(sink.events().len(), 2);

        sink.set_fail(true);
        emitter.emit_terminal(
            "op",
            "s",
            CleanupTerminalStatus::Completed,
            build_cleanup_report(Vec::new()),
        );
        let events = sink.events();
        assert_eq!(events.len(), 3);
        assert!(matches!(events[2], CleanupProgressEvent::Completed { .. }));
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("cleaner progress push failed"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
