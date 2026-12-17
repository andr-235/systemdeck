use std::sync::mpsc;
use std::time::Duration;

pub const WORKER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerError {
    Timeout,
    Disconnected,
    Failed(String),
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
}
