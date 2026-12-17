use std::mem::size_of;

use windows::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation,
};
use windows::Win32::Foundation::STATUS_SUCCESS;
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION;

use crate::monitoring::snapshot::CpuLiveMetrics;
use crate::util::math::round_to_tenth;

// NtQuerySystemInformation reports times in 100 ns ticks; libuv exposes milliseconds.
const TICKS_PER_MILLISECOND: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTickCore {
    pub user: u64,
    pub nice: u64,
    pub sys: u64,
    pub idle: u64,
    pub irq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CpuSnapshot {
    pub cores: Vec<CpuTickCore>,
}

pub trait CpuSnapshotSource: Send {
    fn read(&self) -> Option<CpuSnapshot>;
}

pub struct WindowsCpuSnapshotSource;

impl CpuSnapshotSource for WindowsCpuSnapshotSource {
    fn read(&self) -> Option<CpuSnapshot> {
        read_cpu_snapshot().ok()
    }
}

pub fn read_cpu_snapshot() -> Result<CpuSnapshot, String> {
    // GetSystemInfo reports the current processor group, i.e. up to 64 logical CPUs
    // (documented limitation in ADR 0018).
    let processors = unsafe {
        let mut info = SYSTEM_INFO::default();
        GetSystemInfo(&mut info);
        info.dwNumberOfProcessors
    };
    if processors == 0 {
        return Err("GetSystemInfo reported 0 processors".to_owned());
    }
    let count = processors as usize;
    let mut buffer = vec![SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION::default(); count];
    let size = u32::try_from(count * size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>())
        .map_err(|_| "processor buffer too large".to_owned())?;
    let mut return_length = 0u32;
    let status = unsafe {
        NtQuerySystemInformation(
            SystemProcessorPerformanceInformation,
            buffer.as_mut_ptr().cast(),
            size,
            &mut return_length,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(format!(
            "NtQuerySystemInformation failed with status 0x{:08X}",
            status.0 as u32
        ));
    }
    let cores = buffer.into_iter().map(tick_core_from_entry).collect();
    Ok(CpuSnapshot { cores })
}

fn tick_core_from_entry(entry: SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION) -> CpuTickCore {
    let idle_ticks = u64::try_from(entry.IdleTime).unwrap_or(0);
    let kernel_ticks = u64::try_from(entry.KernelTime).unwrap_or(0);
    let user_ticks = u64::try_from(entry.UserTime).unwrap_or(0);
    CpuTickCore {
        user: user_ticks / TICKS_PER_MILLISECOND,
        nice: 0,
        sys: kernel_ticks.saturating_sub(idle_ticks) / TICKS_PER_MILLISECOND,
        idle: idle_ticks / TICKS_PER_MILLISECOND,
        irq: 0,
    }
}

pub struct CpuMonitor {
    source: Box<dyn CpuSnapshotSource>,
    previous: Option<CpuSnapshot>,
}

impl CpuMonitor {
    pub fn new() -> Self {
        Self::with_source(Box::new(WindowsCpuSnapshotSource))
    }

    pub fn with_source(source: Box<dyn CpuSnapshotSource>) -> Self {
        Self {
            source,
            previous: None,
        }
    }

    /// CPU Utilization is a delta between consecutive snapshots; the first tick and
    /// invalid deltas are `null` (Unavailable).
    pub fn get_live(&mut self) -> CpuLiveMetrics {
        let Some(current) = self.source.read() else {
            return CpuLiveMetrics {
                overall: None,
                per_core: Vec::new(),
            };
        };
        let Some(previous) = self.previous.take() else {
            let per_core = current.cores.iter().map(|_| None).collect();
            self.previous = Some(current);
            return CpuLiveMetrics {
                overall: None,
                per_core,
            };
        };

        let per_core_delta: Vec<Option<CpuTickCore>> = current
            .cores
            .iter()
            .enumerate()
            .map(|(index, core)| {
                previous
                    .cores
                    .get(index)
                    .and_then(|prev| tick_delta(*core, *prev))
            })
            .collect();
        let per_core = per_core_delta
            .iter()
            .map(|delta| delta.and_then(utilization_from_delta))
            .collect();

        let mut total_busy = 0.0;
        let mut total_all = 0.0;
        for delta in per_core_delta.iter().flatten() {
            total_busy += busy_total(*delta);
            total_all += core_total(*delta);
        }
        let overall = if total_all > 0.0 {
            Some(round_to_tenth((total_busy / total_all) * 100.0))
        } else {
            None
        };

        self.previous = Some(current);
        CpuLiveMetrics { overall, per_core }
    }
}

impl Default for CpuMonitor {
    fn default() -> Self {
        Self::new()
    }
}

fn tick_delta(current: CpuTickCore, previous: CpuTickCore) -> Option<CpuTickCore> {
    Some(CpuTickCore {
        user: current.user.checked_sub(previous.user)?,
        nice: current.nice.checked_sub(previous.nice)?,
        sys: current.sys.checked_sub(previous.sys)?,
        idle: current.idle.checked_sub(previous.idle)?,
        irq: current.irq.checked_sub(previous.irq)?,
    })
}

fn busy_total(core: CpuTickCore) -> f64 {
    core.user as f64 + core.nice as f64 + core.sys as f64 + core.irq as f64
}

fn core_total(core: CpuTickCore) -> f64 {
    busy_total(core) + core.idle as f64
}

fn utilization_from_delta(delta: CpuTickCore) -> Option<f64> {
    let total = core_total(delta);
    if total <= 0.0 {
        return None;
    }
    Some(round_to_tenth((busy_total(delta) / total) * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeCpuSource {
        snapshots: Mutex<VecDeque<Option<CpuSnapshot>>>,
    }

    impl FakeCpuSource {
        fn new(snapshots: Vec<Option<CpuSnapshot>>) -> Self {
            Self {
                snapshots: Mutex::new(snapshots.into()),
            }
        }
    }

    impl CpuSnapshotSource for FakeCpuSource {
        fn read(&self) -> Option<CpuSnapshot> {
            self.snapshots.lock().unwrap().pop_front().unwrap_or(None)
        }
    }

    fn core(user: u64, sys: u64, idle: u64) -> CpuTickCore {
        CpuTickCore {
            user,
            sys,
            idle,
            ..Default::default()
        }
    }

    fn snapshot(cores: Vec<CpuTickCore>) -> Option<CpuSnapshot> {
        Some(CpuSnapshot { cores })
    }

    fn warmup_tick(monitor: &mut CpuMonitor, cores: usize) -> CpuLiveMetrics {
        let first = monitor.get_live();
        assert_eq!(first.overall, None);
        assert_eq!(first.per_core, vec![None; cores]);
        first
    }

    #[test]
    fn maps_raw_nt_ticks_to_libuv_millisecond_semantics() {
        let entry = SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION {
            IdleTime: 20_000,
            KernelTime: 50_000,
            UserTime: 30_000,
            ..Default::default()
        };
        let mapped = tick_core_from_entry(entry);
        assert_eq!(
            mapped,
            CpuTickCore {
                user: 3,
                nice: 0,
                sys: 3,
                idle: 2,
                irq: 0,
            }
        );

        let inverted = SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION {
            IdleTime: 50_000,
            KernelTime: 20_000,
            UserTime: -10,
            ..Default::default()
        };
        let clamped = tick_core_from_entry(inverted);
        assert_eq!(clamped.sys, 0);
        assert_eq!(clamped.user, 0);
    }

    #[test]
    fn first_tick_is_unavailable_then_delta_computes_per_core_and_overall() {
        let mut monitor = CpuMonitor::with_source(Box::new(FakeCpuSource::new(vec![
            snapshot(vec![core(0, 0, 0), core(0, 0, 0)]),
            snapshot(vec![core(50, 0, 50), core(0, 0, 100)]),
            snapshot(vec![core(65, 0, 65), core(0, 0, 100)]),
        ])));

        let _first = warmup_tick(&mut monitor, 2);

        let second = monitor.get_live();
        assert_eq!(second.per_core, vec![Some(50.0), Some(0.0)]);
        assert_eq!(second.overall, Some(25.0));

        let third = monitor.get_live();
        assert_eq!(third.per_core, vec![Some(50.0), None]);
        assert_eq!(third.overall, Some(50.0));
    }

    #[test]
    fn invalid_negative_delta_is_null_and_excluded_from_overall() {
        let mut monitor = CpuMonitor::with_source(Box::new(FakeCpuSource::new(vec![
            snapshot(vec![core(100, 0, 0), core(0, 0, 0)]),
            snapshot(vec![core(90, 0, 10), core(25, 0, 75)]),
        ])));

        let _first = warmup_tick(&mut monitor, 2);

        let second = monitor.get_live();
        assert_eq!(second.per_core, vec![None, Some(25.0)]);
        assert_eq!(second.overall, Some(25.0));
    }

    #[test]
    fn zero_total_delta_is_unavailable_and_missing_previous_core_is_null() {
        let mut monitor = CpuMonitor::with_source(Box::new(FakeCpuSource::new(vec![
            snapshot(vec![core(0, 0, 0)]),
            snapshot(vec![core(0, 0, 0), core(0, 0, 10)]),
        ])));

        let _first = monitor.get_live();
        let second = monitor.get_live();
        assert_eq!(second.per_core, vec![None, None]);
        assert_eq!(second.overall, None);
    }

    #[test]
    fn source_failure_returns_unavailable_without_dropping_previous_snapshot() {
        let mut monitor = CpuMonitor::with_source(Box::new(FakeCpuSource::new(vec![
            snapshot(vec![core(0, 0, 0)]),
            None,
            snapshot(vec![core(25, 0, 75)]),
        ])));

        let _first = monitor.get_live();
        let failed = monitor.get_live();
        assert_eq!(failed.overall, None);
        assert!(failed.per_core.is_empty());

        let next = monitor.get_live();
        assert_eq!(next.per_core, vec![Some(25.0)]);
        assert_eq!(next.overall, Some(25.0));
    }
}
