use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::ipc::result::codes;
use crate::monitoring::cache::MonitorSource;
use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource};
use crate::monitoring::gpu_info::GpuInfoAdapter;
use crate::monitoring::system_info::{SystemInfoMonitor, system_info_source};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::system::process_termination::ProcessBackend;
use crate::util::logger::{LogLevel, Logger};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn temp_dir(prefix: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("systemdeck-{prefix}-{}-{id}", std::process::id()))
}

pub fn temp_log_path(prefix: &str) -> PathBuf {
    temp_dir(prefix).join("systemdeck.log")
}

pub fn temp_logger(prefix: &str) -> (Arc<Logger>, PathBuf) {
    let path = temp_log_path(prefix);
    let logger = Arc::new(Logger::new(&path, LogLevel::Debug));
    (logger, path)
}

pub fn clone_io<T: Clone>(result: &std::io::Result<T>) -> std::io::Result<T> {
    match result {
        Ok(value) => Ok(value.clone()),
        Err(error) => match error.raw_os_error() {
            Some(code) => Err(std::io::Error::from_raw_os_error(code)),
            None => Err(std::io::Error::new(error.kind(), error.to_string())),
        },
    }
}

pub fn cpu_monitor() -> Arc<CpuInfoMonitor> {
    Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource)))
}

pub fn system_monitor(logger: Arc<Logger>) -> Arc<SystemInfoMonitor> {
    Arc::new(SystemInfoMonitor::new(Arc::new(system_info_source(
        Arc::new(WmiWorker::new()),
        logger,
    ))))
}

pub fn state_with_cpu_source(
    result: Result<crate::monitoring::cpu_info::CpuInfoResponse, String>,
) -> (crate::ipc::state::AppState, PathBuf) {
    let (logger, path) = temp_logger("cpu-info-ipc-test");
    let system = system_monitor(Arc::clone(&logger));
    let cpu = Arc::new(CpuInfoMonitor::new(Arc::new(FakeSource::<
        crate::monitoring::cpu_info::CpuInfoResponse,
    >::new(result))));
    (
        crate::ipc::state::AppState::with_monitors(logger, system, cpu),
        path,
    )
}

pub fn state_with_system_source(
    result: Result<crate::monitoring::system_info::SystemInfoResponse, String>,
) -> (crate::ipc::state::AppState, PathBuf) {
    let (logger, path) = temp_logger("system-info-ipc-test");
    let system = Arc::new(SystemInfoMonitor::new(Arc::new(FakeSource::<
        crate::monitoring::system_info::SystemInfoResponse,
    >::new(result))));
    let cpu = cpu_monitor();
    (
        crate::ipc::state::AppState::with_monitors(logger, system, cpu),
        path,
    )
}

pub struct FakeSource<T> {
    pub result: Result<T, String>,
}

impl<T> FakeSource<T> {
    pub fn new(result: Result<T, String>) -> Self {
        Self { result }
    }
}

impl<T: Clone + Send + Sync> MonitorSource<T> for FakeSource<T> {
    fn fetch(&self) -> Result<T, String> {
        self.result.clone()
    }
}

pub struct CountingSource<T> {
    pub calls: AtomicUsize,
    pub result: Result<T, String>,
}

impl<T> CountingSource<T> {
    pub fn new(result: Result<T, String>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            result,
        })
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl<T: Clone + Send + Sync> MonitorSource<T> for CountingSource<T> {
    fn fetch(&self) -> Result<T, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.clone()
    }
}

pub fn sample_gpu_adapter() -> GpuInfoAdapter {
    GpuInfoAdapter {
        name: "NVIDIA GeForce RTX 3060".to_owned(),
        vendor: Some("NVIDIA".to_owned()),
        dedicated_memory_bytes: Some(12_884_901_888),
        shared_memory_bytes: None,
        driver_version: Some("31.0.15.3699".to_owned()),
    }
}

pub fn error_json(code: &str, message: &str) -> String {
    format!(r#"{{"ok":false,"error":{{"code":"{code}","message":"{message}"}}}}"#)
}

pub fn internal_error_json() -> String {
    error_json(codes::INTERNAL, "Internal error")
}

pub fn rate_limited_json() -> String {
    error_json(codes::RATE_LIMITED, "Too many requests")
}

pub fn assert_safe_internal_error(json: &str) {
    assert_eq!(json, internal_error_json());
    assert!(!json.contains("stack"));
}

pub struct FakeProcessBackend {
    resolve: Result<Option<String>, String>,
    terminate: Result<(), String>,
    terminated: Mutex<Vec<u32>>,
}

impl FakeProcessBackend {
    pub fn new(resolve: Result<Option<String>, String>, terminate: Result<(), String>) -> Self {
        Self {
            resolve,
            terminate,
            terminated: Mutex::new(Vec::new()),
        }
    }

    pub fn terminated_pids(&self) -> Vec<u32> {
        self.terminated
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ProcessBackend for FakeProcessBackend {
    fn resolve_name(&self, _pid: u32) -> Result<Option<String>, String> {
        self.resolve.clone()
    }

    fn terminate(&self, pid: u32) -> Result<(), String> {
        self.terminated
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(pid);
        self.terminate.clone()
    }
}
