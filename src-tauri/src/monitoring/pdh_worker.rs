use std::any::Any;
use std::mem::size_of;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_NO_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

use crate::monitoring::worker::{WORKER_TIMEOUT, WorkerError, receive_with_timeout};

#[derive(Debug, Clone, PartialEq)]
pub struct PdhSample {
    pub instance_name: Option<String>,
    pub value: Option<f64>,
}

struct CounterSet {
    query: PDH_HQUERY,
    counters: Vec<PDH_HCOUNTER>,
}

impl Drop for CounterSet {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

#[derive(Default)]
struct PdhState {
    network: Option<Result<CounterSet, String>>,
    gpu: Option<Result<CounterSet, String>>,
}

impl PdhState {
    fn read_network(&mut self) -> Result<(Vec<PdhSample>, Vec<PdhSample>), String> {
        let set = match self.network.get_or_insert_with(open_network_query) {
            Ok(set) => set,
            Err(error) => return Err(error.clone()),
        };
        let Some(mut arrays) = collect_counter_set(set)? else {
            return Ok((Vec::new(), Vec::new()));
        };
        let sent = arrays.pop().unwrap_or_default();
        let received = arrays.pop().unwrap_or_default();
        Ok((received, sent))
    }

    fn read_gpu(&mut self) -> Result<Vec<PdhSample>, String> {
        let set = match self.gpu.get_or_insert_with(open_gpu_query) {
            Ok(set) => set,
            Err(error) => return Err(error.clone()),
        };
        let Some(mut arrays) = collect_counter_set(set)? else {
            return Ok(Vec::new());
        };
        Ok(arrays.pop().unwrap_or_default())
    }
}

fn open_network_query() -> Result<CounterSet, String> {
    open_counter_set(&[
        w!("\\Network Interface(*)\\Bytes Received/sec"),
        w!("\\Network Interface(*)\\Bytes Sent/sec"),
    ])
}

fn open_gpu_query() -> Result<CounterSet, String> {
    open_counter_set(&[w!("\\GPU Engine(*)\\Utilization Percentage")])
}

fn open_counter_set(paths: &[PCWSTR]) -> Result<CounterSet, String> {
    let mut query = PDH_HQUERY::default();
    let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
    if status != 0 {
        return Err(format!("PdhOpenQueryW failed: 0x{status:08X}"));
    }
    let mut counters = Vec::with_capacity(paths.len());
    for path in paths {
        let mut counter = PDH_HCOUNTER::default();
        let status = unsafe { PdhAddEnglishCounterW(query, *path, 0, &mut counter) };
        if status != 0 {
            unsafe { PdhCloseQuery(query) };
            return Err(format!("PdhAddEnglishCounterW failed: 0x{status:08X}"));
        }
        counters.push(counter);
    }
    // Double collect at creation so rate counters already have two samples
    // and the first rendered tick reports real rates (#99, ADR 0018).
    for _ in 0..2 {
        if let Err(error) = collect_query(query) {
            unsafe { PdhCloseQuery(query) };
            return Err(error);
        }
    }
    Ok(CounterSet { query, counters })
}

fn collect_query(query: PDH_HQUERY) -> Result<bool, String> {
    let status = unsafe { PdhCollectQueryData(query) };
    if status == 0 {
        Ok(true)
    } else if status == PDH_NO_DATA {
        Ok(false)
    } else {
        Err(format!("PdhCollectQueryData failed: 0x{status:08X}"))
    }
}

fn collect_counter_set(set: &CounterSet) -> Result<Option<Vec<Vec<PdhSample>>>, String> {
    if !collect_query(set.query)? {
        return Ok(None);
    }
    let mut arrays = Vec::with_capacity(set.counters.len());
    for counter in &set.counters {
        arrays.push(read_counter_samples(*counter)?);
    }
    Ok(Some(arrays))
}

fn read_counter_samples(counter: PDH_HCOUNTER) -> Result<Vec<PdhSample>, String> {
    let mut buffer_size = 0u32;
    let mut item_count = 0u32;
    let mut status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buffer_size,
            &mut item_count,
            None,
        )
    };
    if status == PDH_NO_DATA {
        return Ok(Vec::new());
    }
    if status != PDH_MORE_DATA && status != 0 {
        return Err(format!(
            "PdhGetFormattedCounterArrayW failed: 0x{status:08X}"
        ));
    }
    if item_count == 0 || buffer_size == 0 {
        return Ok(Vec::new());
    }
    let item_size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    let capacity = (buffer_size as usize)
        .div_ceil(item_size)
        .max(item_count as usize);
    let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); capacity];
    let mut buffer_size = (capacity * item_size) as u32;
    let mut item_count = 0u32;
    status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buffer_size,
            &mut item_count,
            Some(items.as_mut_ptr()),
        )
    };
    if status == PDH_NO_DATA {
        return Ok(Vec::new());
    }
    if status != 0 {
        return Err(format!(
            "PdhGetFormattedCounterArrayW failed: 0x{status:08X}"
        ));
    }
    let count = (item_count as usize).min(items.len());
    Ok(items[..count].iter().map(sample_from_item).collect())
}

fn sample_from_item(item: &PDH_FMT_COUNTERVALUE_ITEM_W) -> PdhSample {
    let instance_name = if item.szName.is_null() {
        None
    } else {
        unsafe { item.szName.to_string().ok() }
    };
    let status = item.FmtValue.CStatus;
    let value = if status == PDH_CSTATUS_VALID_DATA || status == PDH_CSTATUS_NEW_DATA {
        Some(unsafe { item.FmtValue.Anonymous.doubleValue })
    } else {
        None
    };
    PdhSample {
        instance_name,
        value,
    }
}

type BoxedJob = Box<dyn FnOnce(&mut PdhState) -> Result<Box<dyn Any + Send>, String> + Send>;
type ReplySender = mpsc::Sender<Result<Box<dyn Any + Send>, String>>;
type QueuedJob = (BoxedJob, ReplySender);

/// Owns the persistent PDH queries for network and GPU on a dedicated thread.
/// A hung PDH call blocks only this worker, never the live tick directly.
pub struct PdhWorker {
    sender: Mutex<Option<mpsc::Sender<QueuedJob>>>,
}

impl PdhWorker {
    pub fn new() -> Self {
        Self {
            sender: Mutex::new(None),
        }
    }

    fn query<T, F>(&self, job: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut PdhState) -> Result<T, String> + Send + 'static,
    {
        self.query_with_timeout(job, WORKER_TIMEOUT)
    }

    fn query_with_timeout<T, F>(&self, job: F, timeout: Duration) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&mut PdhState) -> Result<T, String> + Send + 'static,
    {
        let sender = self.sender().map_err(WorkerError::Failed)?;
        let (reply_sender, reply_receiver) = mpsc::channel();
        let wrapped: BoxedJob =
            Box::new(move |state| job(state).map(|value| Box::new(value) as Box<dyn Any + Send>));
        sender
            .send((wrapped, reply_sender))
            .map_err(|_| WorkerError::Failed("PDH worker unavailable".to_owned()))?;
        let boxed = receive_with_timeout(&reply_receiver, timeout)?;
        boxed
            .downcast::<T>()
            .map(|value| *value)
            .map_err(|_| WorkerError::Failed("PDH worker returned unexpected type".to_owned()))
    }

    pub fn read_network(&self) -> Result<(Vec<PdhSample>, Vec<PdhSample>), WorkerError> {
        self.query(PdhState::read_network)
    }

    pub fn read_gpu(&self) -> Result<Vec<PdhSample>, WorkerError> {
        self.query(PdhState::read_gpu)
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
            .name("pdh-worker".to_owned())
            .spawn(move || pdh_worker_loop(job_receiver))
            .map_err(|error| format!("spawn PDH worker: {error}"))?;
        *sender = Some(job_sender.clone());
        Ok(job_sender)
    }
}

impl Default for PdhWorker {
    fn default() -> Self {
        Self::new()
    }
}

fn pdh_worker_loop(receiver: mpsc::Receiver<QueuedJob>) {
    let mut state = PdhState::default();
    while let Ok((job, reply)) = receiver.recv() {
        let _ = reply.send(job(&mut state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Performance::{
        PDH_CSTATUS_INVALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_0,
    };
    use windows::core::PWSTR;

    #[test]
    fn timeout_returns_worker_error_without_waiting_for_job() {
        let worker = PdhWorker::new();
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
        let worker = PdhWorker::new();
        let result = worker.query::<u32, _>(|_| Err("PDH unavailable".to_owned()));
        assert_eq!(
            result,
            Err(WorkerError::Failed("PDH unavailable".to_owned()))
        );
    }

    #[test]
    fn maps_valid_and_invalid_counter_items() {
        let mut name: Vec<u16> = "Ethernet\0".encode_utf16().collect();
        let valid = PDH_FMT_COUNTERVALUE_ITEM_W {
            szName: PWSTR(name.as_mut_ptr()),
            FmtValue: PDH_FMT_COUNTERVALUE {
                CStatus: PDH_CSTATUS_VALID_DATA,
                Anonymous: PDH_FMT_COUNTERVALUE_0 { doubleValue: 12.5 },
            },
        };
        assert_eq!(
            sample_from_item(&valid),
            PdhSample {
                instance_name: Some("Ethernet".to_owned()),
                value: Some(12.5),
            }
        );

        let new_data = PDH_FMT_COUNTERVALUE_ITEM_W {
            szName: PWSTR::null(),
            FmtValue: PDH_FMT_COUNTERVALUE {
                CStatus: PDH_CSTATUS_NEW_DATA,
                Anonymous: PDH_FMT_COUNTERVALUE_0 { doubleValue: 0.0 },
            },
        };
        assert_eq!(
            sample_from_item(&new_data),
            PdhSample {
                instance_name: None,
                value: Some(0.0),
            }
        );

        let invalid = PDH_FMT_COUNTERVALUE_ITEM_W {
            szName: PWSTR::null(),
            FmtValue: PDH_FMT_COUNTERVALUE {
                CStatus: PDH_CSTATUS_INVALID_DATA,
                Anonymous: PDH_FMT_COUNTERVALUE_0 { doubleValue: 99.0 },
            },
        };
        assert_eq!(
            sample_from_item(&invalid),
            PdhSample {
                instance_name: None,
                value: None,
            }
        );
    }
}
