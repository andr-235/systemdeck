use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use wmi::WMIConnection;

use crate::monitoring::process::{
    ProcessEntry, ProcessRow, ProcessSnapshot, compare_process_entries, cpu_percent_delta,
    to_process_entry,
};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::monitoring::worker::{WorkerError, log_worker_error};
use crate::util::logger::Logger;

pub trait ProcessSource: Send + Sync {
    fn fetch(&self) -> Result<Vec<ProcessRow>, String>;
}

pub struct WindowsProcessSource {
    worker: Arc<WmiWorker>,
    logger: Arc<Logger>,
}

impl WindowsProcessSource {
    pub fn new(worker: Arc<WmiWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }
}

impl ProcessSource for WindowsProcessSource {
    fn fetch(&self) -> Result<Vec<ProcessRow>, String> {
        match self.worker.query(|connections| {
            let connection = connections.cimv2()?;
            fetch_process_rows(connection)
        }) {
            Ok(rows) => Ok(rows),
            Err(error) => map_process_error(error, &self.logger),
        }
    }
}

fn map_process_error(error: WorkerError, logger: &Logger) -> Result<Vec<ProcessRow>, String> {
    log_worker_error(
        logger,
        "wmi",
        "WMI process snapshot timed out",
        "WMI process snapshot failed",
        &error,
    );
    Err(error.detail())
}

fn fetch_process_rows(connection: &WMIConnection) -> Result<Vec<ProcessRow>, String> {
    let rows: Vec<ProcessRow> = connection
        .raw_query(
            "SELECT ProcessId, Name, ExecutablePath, WorkingSetSize, UserModeTime, \
             KernelModeTime, CommandLine, ThreadCount, CreationDate, ParentProcessId \
             FROM Win32_Process",
        )
        .map_err(|error| format!("WMI Win32_Process failed: {error}"))?;
    Ok(rows)
}

struct PreviousSample {
    rows: Vec<ProcessRow>,
    read_at_ms: u64,
}

/// Cached sampling (ADR 0012) with #71 normalization: one WMI fetch per tick,
/// CPU% from the previous sample, System Idle Process (PID 0) excluded, and a
/// failed fetch yields an empty snapshot without overwriting the previous sample.
pub struct ProcessMonitor {
    source: Arc<dyn ProcessSource>,
    logical_cores: u32,
    previous: Mutex<Option<PreviousSample>>,
}

impl ProcessMonitor {
    pub fn new(source: Arc<dyn ProcessSource>, logical_cores: u32) -> Self {
        Self {
            source,
            logical_cores,
            previous: Mutex::new(None),
        }
    }

    pub fn read(&self, now_ms: u64) -> ProcessSnapshot {
        let rows = match self.source.fetch() {
            Ok(rows) => rows,
            Err(_) => {
                return ProcessSnapshot {
                    timestamp: now_ms,
                    processes: Vec::new(),
                };
            }
        };
        let mut previous = self
            .previous
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entries = build_entries(previous.as_ref(), &rows, now_ms, self.logical_cores);
        *previous = Some(PreviousSample {
            rows,
            read_at_ms: now_ms,
        });
        ProcessSnapshot {
            timestamp: now_ms,
            processes: entries,
        }
    }
}

fn build_entries(
    previous: Option<&PreviousSample>,
    rows: &[ProcessRow],
    now_ms: u64,
    logical_cores: u32,
) -> Vec<ProcessEntry> {
    let prev_by_pid: HashMap<u32, &ProcessRow> = previous
        .map(|sample| {
            sample
                .rows
                .iter()
                .filter_map(|row| row.process_id.map(|pid| (pid, row)))
                .collect()
        })
        .unwrap_or_default();
    let elapsed_ms = previous
        .map(|sample| now_ms as i64 - sample.read_at_ms as i64)
        .unwrap_or(0);
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let pid = row.process_id.unwrap_or(0);
        if pid == 0 {
            continue;
        }
        let cpu_percent = previous.and_then(|_| {
            let prev_row = prev_by_pid.get(&pid)?;
            cpu_percent_delta(prev_row, row, elapsed_ms, logical_cores)
        });
        entries.push(to_process_entry(row, cpu_percent));
    }
    entries.sort_by(compare_process_entries);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::collections::VecDeque;
    use std::fs;

    struct FakeSource {
        results: Mutex<VecDeque<Result<Vec<ProcessRow>, String>>>,
    }

    impl FakeSource {
        fn new(results: Vec<Result<Vec<ProcessRow>, String>>) -> Arc<Self> {
            Arc::new(Self {
                results: Mutex::new(results.into()),
            })
        }
    }

    impl ProcessSource for FakeSource {
        fn fetch(&self) -> Result<Vec<ProcessRow>, String> {
            self.results
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front()
                .unwrap_or_else(|| Err("no scripted result".to_owned()))
        }
    }

    fn row(pid: u32, name: &str, user: u64, kernel: u64) -> ProcessRow {
        ProcessRow {
            process_id: Some(pid),
            name: Some(name.to_owned()),
            working_set_size: Some(1024),
            user_mode_time: Some(user),
            kernel_mode_time: Some(kernel),
            thread_count: Some(2),
            creation_date: Some("20250101123456.000000+060".to_owned()),
            parent_process_id: Some(1),
            ..ProcessRow::default()
        }
    }

    #[test]
    fn first_sample_reports_null_cpu_and_excludes_pid_zero() {
        let source = FakeSource::new(vec![Ok(vec![
            row(0, "System Idle Process", 100, 100),
            row(1, "chrome.exe", 100, 50),
        ])]);
        let monitor = ProcessMonitor::new(source, 8);
        let snapshot = monitor.read(1_000);
        assert_eq!(snapshot.timestamp, 1_000);
        assert_eq!(snapshot.processes.len(), 1);
        assert_eq!(snapshot.processes[0].pid, 1);
        assert_eq!(snapshot.processes[0].cpu_percent, None);
    }

    #[test]
    fn second_sample_computes_normalized_cpu_and_new_process_gets_null() {
        let source = FakeSource::new(vec![
            Ok(vec![row(1, "a.exe", 100, 50), row(2, "b.exe", 0, 0)]),
            Ok(vec![
                row(1, "a.exe", 500_100, 50),
                row(2, "b.exe", 0, 0),
                row(3, "new.exe", 10, 10),
            ]),
        ]);
        let monitor = ProcessMonitor::new(source, 1);
        assert_eq!(monitor.read(1_000).processes[0].cpu_percent, None);
        let second = monitor.read(6_000);
        let by_pid: HashMap<u32, &ProcessEntry> = second
            .processes
            .iter()
            .map(|entry| (entry.pid, entry))
            .collect();
        assert_eq!(by_pid[&1].cpu_percent, Some(1.0));
        assert_eq!(by_pid[&2].cpu_percent, Some(0.0));
        assert_eq!(by_pid[&3].cpu_percent, None);
    }

    #[test]
    fn zero_and_negative_elapsed_windows_yield_null() {
        let source = FakeSource::new(vec![
            Ok(vec![row(1, "a.exe", 100, 50)]),
            Ok(vec![row(1, "a.exe", 500_100, 50)]),
            Ok(vec![row(1, "a.exe", 900_100, 50)]),
        ]);
        let monitor = ProcessMonitor::new(source, 8);
        monitor.read(5_000);
        assert_eq!(monitor.read(5_000).processes[0].cpu_percent, None);
        assert_eq!(monitor.read(4_000).processes[0].cpu_percent, None);
    }

    #[test]
    fn reused_pid_with_other_creation_date_does_not_inherit_counters() {
        let source = FakeSource::new(vec![
            Ok(vec![row(1, "a.exe", 100, 50)]),
            Ok(vec![ProcessRow {
                creation_date: Some("20250101123457.000000+060".to_owned()),
                ..row(1, "b.exe", 500_100, 50)
            }]),
            Ok(vec![ProcessRow {
                creation_date: Some("20250101123457.000000+060".to_owned()),
                ..row(1, "b.exe", 900_100, 50)
            }]),
        ]);
        let monitor = ProcessMonitor::new(source, 8);
        monitor.read(1_000);
        let reused = monitor.read(6_000);
        assert_eq!(reused.processes[0].name, "b.exe");
        assert_eq!(reused.processes[0].cpu_percent, None);
        let next = monitor.read(11_000);
        assert!(next.processes[0].cpu_percent.is_some());
    }

    #[test]
    fn failed_fetch_returns_empty_snapshot_and_preserves_previous_sample() {
        let source = FakeSource::new(vec![
            Ok(vec![row(1, "a.exe", 100, 50)]),
            Err("WMI timeout".to_owned()),
            Ok(vec![row(1, "a.exe", 500_100, 50)]),
        ]);
        let monitor = ProcessMonitor::new(source, 1);
        monitor.read(1_000);
        let failed = monitor.read(6_000);
        assert_eq!(failed.timestamp, 6_000);
        assert!(failed.processes.is_empty());
        let recovered = monitor.read(11_000);
        assert_eq!(recovered.processes[0].cpu_percent, Some(0.5));
    }

    #[test]
    fn sorts_snapshot_by_cpu_desc_then_pid_asc_with_nulls_last() {
        let source = FakeSource::new(vec![
            Ok(vec![
                row(2, "b.exe", 0, 0),
                row(1, "a.exe", 0, 0),
                row(3, "c.exe", 0, 0),
            ]),
            Ok(vec![
                row(2, "b.exe", 500_100, 0),
                row(1, "a.exe", 500_100, 0),
                row(3, "c.exe", 10, 0),
            ]),
        ]);
        let monitor = ProcessMonitor::new(source, 1);
        monitor.read(1_000);
        let snapshot = monitor.read(6_000);
        assert_eq!(
            snapshot
                .processes
                .iter()
                .map(|entry| entry.pid)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn wmi_timeout_and_failure_are_logged() {
        let (logger, path) = test_support::temp_logger("process-source-error-test");
        assert_eq!(
            map_process_error(WorkerError::Timeout, &logger).unwrap_err(),
            "timed out after 5000 ms"
        );
        assert_eq!(
            map_process_error(WorkerError::Failed("access denied".to_owned()), &logger)
                .unwrap_err(),
            "access denied"
        );
        assert!(
            map_process_error(WorkerError::Disconnected, &logger)
                .unwrap_err()
                .contains("disconnected")
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI process snapshot timed out"));
        assert!(log.contains("timeoutMs"));
        assert!(log.contains("WMI process snapshot failed"));
        assert!(log.contains("access denied"));
        assert!(log.contains("worker disconnected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
