use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::time::sleep;

use crate::monitoring::process::ProcessSnapshot;
use crate::monitoring::process_monitor::ProcessMonitor;
use crate::util::logger::Logger;
use crate::util::time::now_epoch_ms;

pub const PROCESS_SNAPSHOT_CHANNEL: &str = "systemdeck:push:process:snapshot";
const MAIN_WINDOW_LABEL: &str = "main";
const PROCESS_INTERVAL_MS: u64 = 5_000;

struct ProcessControl {
    generation: u64,
    subscribed: bool,
}

struct ProcessRuntimeInner {
    monitor: Arc<ProcessMonitor>,
    logger: Arc<Logger>,
    control: Mutex<ProcessControl>,
    read_lock: Mutex<()>,
}

#[derive(Clone)]
pub struct ProcessRuntime {
    inner: Arc<ProcessRuntimeInner>,
}

impl ProcessRuntime {
    pub fn new(monitor: Arc<ProcessMonitor>, logger: Arc<Logger>) -> Self {
        Self {
            inner: Arc::new(ProcessRuntimeInner {
                monitor,
                logger,
                control: Mutex::new(ProcessControl {
                    generation: 0,
                    subscribed: false,
                }),
                read_lock: Mutex::new(()),
            }),
        }
    }

    pub fn start(&self, app: AppHandle) {
        let generation = self.begin();
        let runtime = self.clone();
        tauri::async_runtime::spawn(async move {
            run_process_loop(app, runtime, generation).await;
        });
    }

    pub fn stop(&self) {
        self.end();
    }

    fn begin(&self) -> u64 {
        let mut control = self.lock_control();
        control.generation = control.generation.wrapping_add(1);
        control.subscribed = true;
        control.generation
    }

    fn end(&self) {
        let mut control = self.lock_control();
        control.subscribed = false;
        control.generation = control.generation.wrapping_add(1);
    }

    fn is_current(&self, generation: u64) -> bool {
        let control = self.lock_control();
        control.subscribed && control.generation == generation
    }

    fn lock_control(&self) -> MutexGuard<'_, ProcessControl> {
        self.inner
            .control
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn read_if_current(&self, generation: u64) -> Option<ProcessSnapshot> {
        let _guard = self
            .inner
            .read_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.is_current(generation) {
            return None;
        }
        Some(self.inner.monitor.read(now_epoch_ms()))
    }
}

async fn run_process_loop(app: AppHandle, runtime: ProcessRuntime, generation: u64) {
    loop {
        if !runtime.is_current(generation) {
            break;
        }
        let read_runtime = runtime.clone();
        let snapshot = match tauri::async_runtime::spawn_blocking(move || {
            read_runtime.read_if_current(generation)
        })
        .await
        {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => break,
            Err(error) => {
                runtime.inner.logger.error(
                    "process",
                    "process snapshot task failed",
                    Some(&json!({ "error": error.to_string() })),
                );
                sleep(Duration::from_millis(PROCESS_INTERVAL_MS)).await;
                continue;
            }
        };
        if !runtime.is_current(generation) {
            break;
        }
        if let Err(error) = app.emit_to(MAIN_WINDOW_LABEL, PROCESS_SNAPSHOT_CHANNEL, &snapshot) {
            runtime.inner.logger.error(
                "process",
                "process snapshot push failed",
                Some(&json!({ "error": error.to_string() })),
            );
        }
        sleep(Duration::from_millis(PROCESS_INTERVAL_MS)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::cache::MonitorSource;
    use crate::monitoring::process::ProcessRow;
    use crate::util::test_support;
    use std::fs;

    struct EmptySource;

    impl MonitorSource<Vec<ProcessRow>> for EmptySource {
        fn fetch(&self) -> Result<Vec<ProcessRow>, String> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn channel_name_mirrors_shared_push_contract() {
        assert_eq!(PROCESS_SNAPSHOT_CHANNEL, "systemdeck:push:process:snapshot");
        assert_eq!(PROCESS_INTERVAL_MS, 5_000);
    }

    #[test]
    fn generation_stops_old_loops_on_stop_and_restart() {
        let (logger, path) = test_support::temp_logger("process-runtime-test");
        let monitor = Arc::new(ProcessMonitor::new(Arc::new(EmptySource), 1));
        let runtime = ProcessRuntime::new(monitor, Arc::clone(&logger));
        assert!(!runtime.is_current(0));

        let first = runtime.begin();
        assert!(runtime.is_current(first));
        runtime.end();
        assert!(!runtime.is_current(first));

        let second = runtime.begin();
        assert_ne!(second, first);
        assert!(runtime.is_current(second));
        runtime.stop();
        assert!(!runtime.is_current(second));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
