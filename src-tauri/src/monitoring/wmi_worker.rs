use std::any::Any;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use wmi::WMIConnection;

use crate::monitoring::worker::{WORKER_TIMEOUT, WorkerError, receive_with_timeout};

#[derive(Default)]
pub struct WmiConnections {
    cimv2: Option<Result<WMIConnection, String>>,
    root_wmi: Option<Result<WMIConnection, String>>,
}

impl WmiConnections {
    pub fn cimv2(&mut self) -> Result<&WMIConnection, String> {
        match self
            .cimv2
            .get_or_insert_with(|| WMIConnection::new().map_err(connection_error))
        {
            Ok(connection) => Ok(connection),
            Err(error) => Err(error.clone()),
        }
    }

    pub fn root_wmi(&mut self) -> Result<&WMIConnection, String> {
        match self.root_wmi.get_or_insert_with(|| {
            WMIConnection::with_namespace_path("ROOT\\WMI").map_err(connection_error)
        }) {
            Ok(connection) => Ok(connection),
            Err(error) => Err(error.clone()),
        }
    }
}

fn connection_error(error: wmi::WMIError) -> String {
    format!("WMI connection failed: {error}")
}

type BoxedJob = Box<dyn FnOnce(&mut WmiConnections) -> Result<Box<dyn Any + Send>, String> + Send>;
type ReplySender = mpsc::Sender<Result<Box<dyn Any + Send>, String>>;
type QueuedJob = (BoxedJob, ReplySender);

/// Owns COM and every `WMIConnection` on a dedicated thread, so a hung WMI call
/// blocks only this worker and never the live tick or Tauri commands directly.
pub struct WmiWorker {
    sender: Mutex<Option<mpsc::Sender<QueuedJob>>>,
}

impl WmiWorker {
    pub fn new() -> Self {
        Self {
            sender: Mutex::new(None),
        }
    }

    pub fn query<T, F>(&self, job: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WmiConnections) -> Result<T, String> + Send + 'static,
    {
        self.query_with_timeout(job, WORKER_TIMEOUT)
    }

    pub fn query_with_timeout<T, F>(&self, job: F, timeout: Duration) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut WmiConnections) -> Result<T, String> + Send + 'static,
    {
        let sender = self.sender().map_err(WorkerError::Failed)?;
        let (reply_sender, reply_receiver) = mpsc::channel();
        let wrapped: BoxedJob = Box::new(move |connections| {
            job(connections).map(|value| Box::new(value) as Box<dyn Any + Send>)
        });
        sender
            .send((wrapped, reply_sender))
            .map_err(|_| WorkerError::Failed("WMI worker unavailable".to_owned()))?;
        let boxed = receive_with_timeout(&reply_receiver, timeout)?;
        boxed
            .downcast::<T>()
            .map(|value| *value)
            .map_err(|_| WorkerError::Failed("WMI worker returned unexpected type".to_owned()))
    }

    fn sender(&self) -> Result<mpsc::Sender<QueuedJob>, String> {
        let mut sender = self
            .sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = sender.as_ref() {
            return Ok(existing.clone());
        }
        let (job_sender, job_receiver) = mpsc::channel::<QueuedJob>();
        std::thread::Builder::new()
            .name("wmi-worker".to_owned())
            .spawn(move || wmi_worker_loop(job_receiver))
            .map_err(|error| format!("spawn WMI worker: {error}"))?;
        *sender = Some(job_sender.clone());
        Ok(job_sender)
    }
}

impl Default for WmiWorker {
    fn default() -> Self {
        Self::new()
    }
}

fn wmi_worker_loop(receiver: mpsc::Receiver<QueuedJob>) {
    let mut connections = WmiConnections::default();
    while let Ok((job, reply)) = receiver.recv() {
        let _ = reply.send(job(&mut connections));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
