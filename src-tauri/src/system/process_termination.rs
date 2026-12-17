use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use wmi::WMIConnection;

use crate::monitoring::wmi_worker::WmiWorker;
use crate::system::process_protection::classify_protected_process_name;
use crate::util::logger::Logger;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminationError {
    InvalidPid,
    NotFound,
    Protected,
    Backend(String),
}

/// Validates the IPC payload: `pid` must be a positive integer that fits a Windows PID.
pub fn validate_pid(request: Option<&Value>) -> Result<u32, TerminationError> {
    let object = request
        .and_then(Value::as_object)
        .ok_or(TerminationError::InvalidPid)?;
    let value = object.get("pid").ok_or(TerminationError::InvalidPid)?;
    let pid = value.as_i64().ok_or(TerminationError::InvalidPid)?;
    if pid <= 0 || pid > i64::from(u32::MAX) {
        return Err(TerminationError::InvalidPid);
    }
    Ok(pid as u32)
}

pub trait ProcessBackend: Send + Sync {
    fn resolve_name(&self, pid: u32) -> Result<Option<String>, String>;
    fn terminate(&self, pid: u32) -> Result<(), String>;
}

pub struct ProcessTerminator {
    backend: Arc<dyn ProcessBackend>,
    logger: Arc<Logger>,
}

impl ProcessTerminator {
    pub fn new(backend: Arc<dyn ProcessBackend>, logger: Arc<Logger>) -> Self {
        Self { backend, logger }
    }

    pub fn terminate(&self, request: Option<&Value>) -> Result<(), TerminationError> {
        let pid = match validate_pid(request) {
            Ok(pid) => pid,
            Err(error) => {
                self.logger
                    .warn("process", "process termination aborted: invalid pid", None);
                return Err(error);
            }
        };
        self.terminate_pid(pid)
    }

    pub fn terminate_pid(&self, pid: u32) -> Result<(), TerminationError> {
        let name = match self.backend.resolve_name(pid) {
            Ok(Some(name)) => name,
            Ok(None) => {
                self.logger.warn(
                    "process",
                    "process termination aborted: not found",
                    Some(&json!({ "pid": pid })),
                );
                return Err(TerminationError::NotFound);
            }
            Err(detail) => {
                self.logger.error(
                    "process",
                    "process name lookup failed",
                    Some(&json!({ "pid": pid, "error": detail })),
                );
                return Err(TerminationError::Backend(detail));
            }
        };
        if classify_protected_process_name(Some(&name)) {
            self.logger.warn(
                "process",
                "process termination aborted: protected",
                Some(&json!({ "pid": pid, "name": name })),
            );
            return Err(TerminationError::Protected);
        }
        if let Err(detail) = self.backend.terminate(pid) {
            self.logger.error(
                "process",
                "process termination failed",
                Some(&json!({ "pid": pid, "name": name, "error": detail })),
            );
            return Err(TerminationError::Backend(detail));
        }
        self.logger.info(
            "process",
            "process terminated",
            Some(&json!({ "pid": pid, "name": name })),
        );
        Ok(())
    }
}

pub struct WindowsProcessBackend {
    worker: Arc<WmiWorker>,
}

impl WindowsProcessBackend {
    pub fn new(worker: Arc<WmiWorker>) -> Self {
        Self { worker }
    }
}

impl ProcessBackend for WindowsProcessBackend {
    fn resolve_name(&self, pid: u32) -> Result<Option<String>, String> {
        self.worker
            .query(move |connections| {
                let connection = connections.cimv2()?;
                resolve_process_name(connection, pid)
            })
            .map_err(|error| error.detail())
    }

    fn terminate(&self, pid: u32) -> Result<(), String> {
        terminate_process_win32(pid)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessNameRow {
    name: Option<String>,
}

fn resolve_process_name(connection: &WMIConnection, pid: u32) -> Result<Option<String>, String> {
    let query = format!("SELECT Name FROM Win32_Process WHERE ProcessId = {pid}");
    let rows: Vec<ProcessNameRow> = connection
        .raw_query(query)
        .map_err(|error| format!("WMI Win32_Process lookup failed: {error}"))?;
    Ok(rows.into_iter().next().and_then(|row| row.name))
}

fn terminate_process_win32(pid: u32) -> Result<(), String> {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|error| format!("OpenProcess failed: {error}"))?;
        let result = TerminateProcess(handle, 1)
            .map_err(|error| format!("TerminateProcess failed: {error}"));
        let _ = CloseHandle(handle);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;
    use std::sync::Mutex;

    struct FakeBackend {
        resolve: Result<Option<String>, String>,
        terminate: Result<(), String>,
        terminated: Mutex<Vec<u32>>,
    }

    impl FakeBackend {
        fn new(resolve: Result<Option<String>, String>, terminate: Result<(), String>) -> Self {
            Self {
                resolve,
                terminate,
                terminated: Mutex::new(Vec::new()),
            }
        }

        fn terminated_pids(&self) -> Vec<u32> {
            self.terminated
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl ProcessBackend for FakeBackend {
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

    fn terminator(
        prefix: &str,
        backend: Arc<FakeBackend>,
    ) -> (ProcessTerminator, std::path::PathBuf) {
        let (logger, path) = test_support::temp_logger(prefix);
        (ProcessTerminator::new(backend, Arc::clone(&logger)), path)
    }

    #[test]
    fn validates_pid_as_positive_integer() {
        assert_eq!(validate_pid(Some(&json!({ "pid": 4242 }))), Ok(4242));
        for payload in [
            json!({ "pid": 0 }),
            json!({ "pid": -1 }),
            json!({ "pid": 1.5 }),
            json!({ "pid": "4242" }),
            json!({}),
            json!(null),
            json!([]),
        ] {
            assert_eq!(
                validate_pid(Some(&payload)),
                Err(TerminationError::InvalidPid),
                "{payload}"
            );
        }
        assert_eq!(validate_pid(None), Err(TerminationError::InvalidPid));
    }

    #[test]
    fn terminates_valid_process_and_logs_info() {
        let backend = Arc::new(FakeBackend::new(Ok(Some("chrome.exe".to_owned())), Ok(())));
        let (terminator, path) = terminator("terminate-success-test", Arc::clone(&backend));
        assert_eq!(terminator.terminate(Some(&json!({ "pid": 4242 }))), Ok(()));
        assert_eq!(backend.terminated_pids(), vec![4242]);
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process terminated"));
        assert!(log.contains("\"name\":\"chrome.exe\""));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn refuses_protected_process_and_never_terminates() {
        let backend = Arc::new(FakeBackend::new(Ok(Some("lsass.exe".to_owned())), Ok(())));
        let (terminator, path) = terminator("terminate-protected-test", Arc::clone(&backend));
        assert_eq!(
            terminator.terminate_pid(4242),
            Err(TerminationError::Protected)
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination aborted: protected"));
        assert!(log.contains("\"name\":\"lsass.exe\""));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn refuses_unknown_pid_with_not_found() {
        let backend = Arc::new(FakeBackend::new(Ok(None), Ok(())));
        let (terminator, path) = terminator("terminate-not-found-test", Arc::clone(&backend));
        assert_eq!(
            terminator.terminate_pid(4242),
            Err(TerminationError::NotFound)
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination aborted: not found"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn maps_win32_failure_and_logs_full_detail() {
        let backend = Arc::new(FakeBackend::new(
            Ok(Some("chrome.exe".to_owned())),
            Err("Отказано в доступе".to_owned()),
        ));
        let (terminator, path) = terminator("terminate-failure-test", Arc::clone(&backend));
        assert_eq!(
            terminator.terminate_pid(4242),
            Err(TerminationError::Backend("Отказано в доступе".to_owned()))
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination failed"));
        assert!(log.contains("Отказано в доступе"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn maps_name_lookup_failure_and_logs_detail() {
        let backend = Arc::new(FakeBackend::new(
            Err("WMI Win32_Process lookup failed: access denied".to_owned()),
            Ok(()),
        ));
        let (terminator, path) = terminator("terminate-lookup-failure-test", Arc::clone(&backend));
        assert_eq!(
            terminator.terminate_pid(4242),
            Err(TerminationError::Backend(
                "WMI Win32_Process lookup failed: access denied".to_owned()
            ))
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process name lookup failed"));
        assert!(log.contains("access denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn logs_invalid_pid_attempt() {
        let backend = Arc::new(FakeBackend::new(Ok(Some("chrome.exe".to_owned())), Ok(())));
        let (terminator, path) = terminator("terminate-invalid-pid-test", Arc::clone(&backend));
        assert_eq!(
            terminator.terminate(Some(&json!({ "pid": 0 }))),
            Err(TerminationError::InvalidPid)
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination aborted: invalid pid"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
