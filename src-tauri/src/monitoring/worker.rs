use std::any::Any;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use serde_json::json;

use crate::util::logger::Logger;

pub const WORKER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerError {
    Timeout,
    Disconnected,
    Failed(String),
}

impl WorkerError {
    pub fn detail(&self) -> String {
        match self {
            Self::Timeout => format!("timed out after {} ms", WORKER_TIMEOUT.as_millis()),
            Self::Disconnected => "worker disconnected".to_owned(),
            Self::Failed(detail) => detail.clone(),
        }
    }
}

pub fn log_worker_error(
    logger: &Logger,
    source: &str,
    timeout_message: &str,
    failure_message: &str,
    error: &WorkerError,
) {
    let (message, meta) = match error {
        WorkerError::Timeout => (
            timeout_message,
            json!({ "timeoutMs": WORKER_TIMEOUT.as_millis() as u64 }),
        ),
        WorkerError::Disconnected => (failure_message, json!({ "error": "worker disconnected" })),
        WorkerError::Failed(detail) => (failure_message, json!({ "error": detail })),
    };
    logger.error(source, message, Some(&meta));
}

pub fn receive_with_timeout<T>(
    receiver: &mpsc::Receiver<Result<T, String>>,
    timeout: Duration,
) -> Result<T, WorkerError> {
    match receiver.recv_timeout(timeout) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(detail)) => Err(WorkerError::Failed(detail)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(WorkerError::Timeout),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(WorkerError::Disconnected),
    }
}

/// Lazily opens a thread-bound resource without caching failures, so a transient
/// error can recover on the next call.
pub fn ensure_open<T>(
    slot: &mut Option<T>,
    open: impl FnOnce() -> Result<T, String>,
) -> Result<&T, String> {
    if slot.is_none() {
        *slot = Some(open()?);
    }
    slot.as_ref()
        .ok_or_else(|| "resource unavailable after open".to_owned())
}

type BoxedJob<S> = Box<dyn FnOnce(&mut S) -> Result<Box<dyn Any + Send>, String> + Send>;
type ReplySender = mpsc::Sender<Result<Box<dyn Any + Send>, String>>;
type QueuedJob<S> = (BoxedJob<S>, ReplySender);

/// Runs blocking jobs that own thread-bound state on one dedicated thread.
/// A hung job blocks only this worker, never callers directly.
pub struct Worker<S> {
    name: &'static str,
    sender: Mutex<Option<mpsc::Sender<QueuedJob<S>>>>,
}

impl<S: Default + 'static> Worker<S> {
    pub fn with_name(name: &'static str) -> Self {
        Self {
            name,
            sender: Mutex::new(None),
        }
    }

    pub fn query<T, F>(&self, job: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut S) -> Result<T, String> + Send + 'static,
    {
        self.query_with_timeout(job, WORKER_TIMEOUT)
    }

    pub fn query_with_timeout<T, F>(&self, job: F, timeout: Duration) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut S) -> Result<T, String> + Send + 'static,
    {
        let sender = self.sender().map_err(WorkerError::Failed)?;
        let (reply_sender, reply_receiver) = mpsc::channel();
        let wrapped: BoxedJob<S> =
            Box::new(move |state| job(state).map(|value| Box::new(value) as Box<dyn Any + Send>));
        sender
            .send((wrapped, reply_sender))
            .map_err(|_| WorkerError::Failed(format!("{} worker unavailable", self.name)))?;
        let boxed = receive_with_timeout(&reply_receiver, timeout)?;
        boxed.downcast::<T>().map(|value| *value).map_err(|_| {
            WorkerError::Failed(format!("{} worker returned unexpected type", self.name))
        })
    }

    fn sender(&self) -> Result<mpsc::Sender<QueuedJob<S>>, String> {
        let mut sender = self
            .sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = sender.as_ref() {
            return Ok(existing.clone());
        }
        let (job_sender, job_receiver) = mpsc::channel::<QueuedJob<S>>();
        let thread_name = format!("{}-worker", self.name.to_ascii_lowercase());
        std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || worker_loop(job_receiver))
            .map_err(|error| format!("spawn {} worker: {error}", self.name))?;
        *sender = Some(job_sender.clone());
        Ok(job_sender)
    }
}

fn worker_loop<S: Default + 'static>(receiver: mpsc::Receiver<QueuedJob<S>>) {
    let mut state = S::default();
    while let Ok((job, reply)) = receiver.recv() {
        let _ = reply.send(job(&mut state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_success_failure_timeout_and_disconnect() {
        let (tx, rx) = mpsc::channel();
        tx.send(Ok::<u32, String>(7)).unwrap();
        assert_eq!(receive_with_timeout(&rx, Duration::from_millis(50)), Ok(7));

        let (tx, rx) = mpsc::channel();
        tx.send(Err::<u32, String>("denied".to_owned())).unwrap();
        assert_eq!(
            receive_with_timeout(&rx, Duration::from_millis(50)),
            Err(WorkerError::Failed("denied".to_owned()))
        );

        let (_tx, rx) = mpsc::channel::<Result<u32, String>>();
        assert_eq!(
            receive_with_timeout(&rx, Duration::from_millis(10)),
            Err(WorkerError::Timeout)
        );
        drop(_tx);
        assert_eq!(
            receive_with_timeout(&rx, Duration::from_millis(10)),
            Err(WorkerError::Disconnected)
        );
    }

    #[test]
    fn ensure_open_retries_after_failed_open_and_keeps_success() {
        let mut slot: Option<u32> = None;
        assert_eq!(
            ensure_open(&mut slot, || Err("transient".to_owned())).unwrap_err(),
            "transient"
        );
        assert!(slot.is_none());
        assert_eq!(*ensure_open(&mut slot, || Ok(7)).unwrap(), 7);
        assert_eq!(*ensure_open(&mut slot, || Ok(9)).unwrap(), 7);
    }

    #[test]
    fn worker_preserves_state_and_reports_worker_name_on_failure() {
        let worker = Worker::<u32>::with_name("TEST");
        let result = worker.query(|state| {
            *state += 1;
            Ok(*state)
        });
        assert_eq!(result, Ok(1));
        let next = worker.query(|state| {
            *state += 1;
            Ok(*state)
        });
        assert_eq!(next, Ok(2));
        assert!(
            worker
                .query(|_| Err::<u32, _>("denied".to_owned()))
                .unwrap_err()
                .detail()
                .contains("denied")
        );
    }
}
