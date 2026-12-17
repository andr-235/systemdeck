use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::time::sleep;

use crate::ipc::result::IpcResult;
use crate::ipc::wrapper::{AppState, HandlerError, with_safe_handler};
use crate::monitoring::collector::LiveCollector;
use crate::monitoring::live_scheduler::{LiveScheduler, TickPlan, parse_subscribe_interval_ms};
use crate::util::logger::Logger;
use crate::util::time::now_epoch_ms;

pub const LIVE_SNAPSHOT_CHANNEL: &str = "systemdeck:push:live:snapshot";
const MAIN_WINDOW_LABEL: &str = "main";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveSubscribeResponse {
    pub interval_ms: u64,
}

struct LiveRuntimeInner {
    scheduler: Mutex<LiveScheduler>,
    collector: Mutex<LiveCollector>,
}

#[derive(Clone)]
pub struct LiveRuntime {
    inner: Arc<LiveRuntimeInner>,
}

impl LiveRuntime {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(LiveRuntimeInner {
                scheduler: Mutex::new(LiveScheduler::new()),
                collector: Mutex::new(LiveCollector::new()),
            }),
        }
    }

    fn lock_scheduler(&self) -> MutexGuard<'_, LiveScheduler> {
        self.inner
            .scheduler
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_collector(&self) -> MutexGuard<'_, LiveCollector> {
        self.inner
            .collector
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn subscribe(&self, interval_ms: u64) -> (u64, u64) {
        let mut scheduler = self.lock_scheduler();
        let clamped = scheduler.subscribe(interval_ms);
        (clamped, scheduler.generation())
    }

    fn unsubscribe(&self) {
        self.lock_scheduler().unsubscribe();
    }
}

impl Default for LiveRuntime {
    fn default() -> Self {
        Self::new()
    }
}

fn subscribe_runtime(
    runtime: &LiveRuntime,
    request: Option<&Value>,
) -> Result<(u64, u64), HandlerError> {
    let interval_ms = parse_subscribe_interval_ms(request)
        .map_err(|message| HandlerError::validation(message))?;
    Ok(runtime.subscribe(interval_ms))
}

fn spawn_live_loop(app: AppHandle, runtime: LiveRuntime, generation: u64, logger: Arc<Logger>) {
    tauri::async_runtime::spawn(async move {
        run_live_loop(app, runtime, generation, logger).await;
    });
}

async fn run_live_loop(app: AppHandle, runtime: LiveRuntime, generation: u64, logger: Arc<Logger>) {
    loop {
        // Prototype #85: hide/show emit no WindowEvent and visibilityState stays
        // visible, so visibility is polled in Main on every tick.
        let visible = match app.get_webview_window(MAIN_WINDOW_LABEL) {
            Some(window) => {
                window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
            }
            None => break,
        };
        let now = now_epoch_ms();
        let plan = runtime
            .lock_scheduler()
            .plan_tick_for(generation, now, visible);
        match plan {
            TickPlan::Stop => break,
            TickPlan::Wait(wait_ms) => {
                sleep(Duration::from_millis(wait_ms.max(1))).await;
            }
            TickPlan::Emit { generation } => {
                let snapshot = {
                    let mut collector = runtime.lock_collector();
                    collector.collect(now_epoch_ms())
                };
                // Hold the scheduler lock through emit so unsubscribe/resubscribe
                // cannot return before an already-started emit completes.
                let mut scheduler = runtime.lock_scheduler();
                if scheduler.finish_tick_for(generation)
                    && let Err(error) =
                        app.emit_to(MAIN_WINDOW_LABEL, LIVE_SNAPSHOT_CHANNEL, &snapshot)
                {
                    logger.error(
                        "live",
                        "live push failed",
                        Some(&json!({ "error": error.to_string() })),
                    );
                }
                drop(scheduler);
            }
        }
    }
}

#[tauri::command]
pub fn live_subscribe(
    app: AppHandle,
    state: State<'_, AppState>,
    runtime: State<'_, LiveRuntime>,
    request: Option<Value>,
) -> IpcResult<LiveSubscribeResponse> {
    let state = state.inner();
    let runtime_handle = runtime.inner().clone();
    with_safe_handler("live_subscribe", state, || {
        let (interval_ms, generation) = subscribe_runtime(&runtime_handle, request.as_ref())?;
        spawn_live_loop(
            app.clone(),
            runtime_handle.clone(),
            generation,
            state.logger_arc(),
        );
        Ok(LiveSubscribeResponse { interval_ms })
    })
}

#[tauri::command]
pub fn live_unsubscribe(
    state: State<'_, AppState>,
    runtime: State<'_, LiveRuntime>,
) -> IpcResult<()> {
    let state = state.inner();
    let runtime_handle = runtime.inner().clone();
    with_safe_handler("live_unsubscribe", state, || {
        runtime_handle.unsubscribe();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::{codes, ok};
    use serde_json::json;

    #[test]
    fn push_channel_and_subscribe_response_mirror_shared_contract() {
        assert_eq!(LIVE_SNAPSHOT_CHANNEL, "systemdeck:push:live:snapshot");
        assert_eq!(
            serde_json::to_string(&ok(LiveSubscribeResponse { interval_ms: 500 })).unwrap(),
            r#"{"ok":true,"data":{"intervalMs":500}}"#
        );
    }

    #[test]
    fn subscribe_runtime_returns_validation_failed_for_wrong_type() {
        let runtime = LiveRuntime::new();
        let err = subscribe_runtime(&runtime, Some(&json!({ "intervalMs": "fast" }))).unwrap_err();
        let HandlerError::Ipc(error) = err else {
            panic!("expected ipc validation error");
        };
        assert_eq!(error.code, codes::VALIDATION_FAILED);

        let (interval_ms, generation) =
            subscribe_runtime(&runtime, Some(&json!({ "intervalMs": 100 }))).unwrap();
        assert_eq!(interval_ms, 500);
        assert_eq!(generation, 1);

        let (replaced, next_generation) =
            subscribe_runtime(&runtime, Some(&json!({ "intervalMs": 9000 }))).unwrap();
        assert_eq!(replaced, 5000);
        assert_eq!(next_generation, 2);
        assert_eq!(runtime.lock_scheduler().interval_ms(), 5000);

        runtime.unsubscribe();
        assert!(!runtime.lock_scheduler().is_subscribed());
    }
}
