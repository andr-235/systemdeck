use wmi::WMIConnection;

use crate::monitoring::worker::{Worker, ensure_open};

#[derive(Default)]
pub struct WmiConnections {
    cimv2: Option<WMIConnection>,
    root_wmi: Option<WMIConnection>,
}

impl WmiConnections {
    pub fn cimv2(&mut self) -> Result<&WMIConnection, String> {
        ensure_open(&mut self.cimv2, || {
            WMIConnection::new().map_err(connection_error)
        })
    }

    pub fn root_wmi(&mut self) -> Result<&WMIConnection, String> {
        ensure_open(&mut self.root_wmi, || {
            WMIConnection::with_namespace_path("ROOT\\WMI").map_err(connection_error)
        })
    }
}

fn connection_error(error: wmi::WMIError) -> String {
    format!("WMI connection failed: {error}")
}

pub type WmiWorker = Worker<WmiConnections>;

impl Worker<WmiConnections> {
    pub fn new() -> Self {
        Self::with_name("WMI")
    }
}

impl Default for Worker<WmiConnections> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::worker::WorkerError;
    use std::time::Duration;

    #[test]
    fn timeout_returns_worker_error_without_waiting_for_job() {
        let worker = WmiWorker::new();
        let started = std::time::Instant::now();
        let result = worker.query_with_timeout(
            |_| {
                std::thread::sleep(Duration::from_millis(120));
                Ok(1u32)
            },
            Duration::from_millis(10),
        );
        assert_eq!(result, Err(WorkerError::Timeout));
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn propagates_job_failure() {
        let worker = WmiWorker::new();
        let result = worker.query::<u32, _>(|_| Err("WMI query failed: access denied".to_owned()));
        assert_eq!(
            result,
            Err(WorkerError::Failed(
                "WMI query failed: access denied".to_owned()
            ))
        );
    }
}
