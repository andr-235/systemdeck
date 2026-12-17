use std::mem::size_of;

use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::monitoring::snapshot::{MemoryMetrics, SwapMetrics};
use crate::util::math::round_to_tenth;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    pub total: u64,
    pub available: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerformanceInfo {
    pub commit_total: u64,
    pub commit_limit: u64,
    pub physical_total: u64,
    pub physical_available: u64,
    pub page_size: u64,
}

/// Swap formula 1:1 with Electron's Win32_OperatingSystem fields:
/// total = PageSize * (CommitLimit - PhysicalTotal),
/// used = PageSize * (CommitTotal + PhysicalAvailable - PhysicalTotal).
pub fn compute_swap(info: &PerformanceInfo) -> Option<SwapMetrics> {
    let page = info.page_size as i128;
    let total = page * (info.commit_limit as i128 - info.physical_total as i128);
    let used = page
        * (info.commit_total as i128 + info.physical_available as i128
            - info.physical_total as i128);
    if total <= 0 || used < 0 {
        return None;
    }
    let total = u64::try_from(total).ok()?;
    let used = u64::try_from(used).ok()?;
    let percent = round_to_tenth((used as f64 / total as f64) * 100.0);
    Some(SwapMetrics {
        total,
        used,
        percent,
    })
}

pub fn compute_memory(status: Option<MemoryStatus>, swap: Option<SwapMetrics>) -> MemoryMetrics {
    let Some(status) = status.filter(|value| value.total > 0) else {
        return MemoryMetrics {
            total: None,
            used: None,
            available: None,
            percent: None,
            swap,
        };
    };
    let used = status.total.saturating_sub(status.available);
    let percent = round_to_tenth((used as f64 / status.total as f64) * 100.0);
    MemoryMetrics {
        total: Some(status.total),
        used: Some(used),
        available: Some(status.available),
        percent: Some(percent),
        swap,
    }
}

pub trait MemorySource: Send {
    fn read_status(&self) -> Option<MemoryStatus>;
    fn read_performance(&self) -> Option<PerformanceInfo>;
}

pub struct WindowsMemorySource;

impl MemorySource for WindowsMemorySource {
    fn read_status(&self) -> Option<MemoryStatus> {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some(MemoryStatus {
            total: status.ullTotalPhys,
            available: status.ullAvailPhys,
        })
    }

    fn read_performance(&self) -> Option<PerformanceInfo> {
        let mut info = PERFORMANCE_INFORMATION {
            cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        unsafe { GetPerformanceInfo(&mut info, info.cb) }.ok()?;
        Some(PerformanceInfo {
            commit_total: info.CommitTotal as u64,
            commit_limit: info.CommitLimit as u64,
            physical_total: info.PhysicalTotal as u64,
            physical_available: info.PhysicalAvailable as u64,
            page_size: info.PageSize as u64,
        })
    }
}

pub struct MemoryMonitor {
    source: Box<dyn MemorySource>,
}

impl MemoryMonitor {
    pub fn new() -> Self {
        Self::with_source(Box::new(WindowsMemorySource))
    }

    pub fn with_source(source: Box<dyn MemorySource>) -> Self {
        Self { source }
    }

    pub fn read(&self) -> MemoryMetrics {
        let status = self.source.read_status();
        let swap = self
            .source
            .read_performance()
            .and_then(|info| compute_swap(&info));
        compute_memory(status, swap)
    }
}

impl Default for MemoryMonitor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perf(
        commit_total: u64,
        commit_limit: u64,
        physical_total: u64,
        physical_available: u64,
    ) -> PerformanceInfo {
        PerformanceInfo {
            commit_total,
            commit_limit,
            physical_total,
            physical_available,
            page_size: 4096,
        }
    }

    #[test]
    fn swap_formula_matches_electron_parity() {
        let swap = compute_swap(&perf(600, 1000, 800, 350)).unwrap();
        // total = 4096 * (1000 - 800) = 819200; used = 4096 * (600 + 350 - 800) = 614400.
        assert_eq!(
            swap,
            SwapMetrics {
                total: 819_200,
                used: 614_400,
                percent: 75.0,
            }
        );
    }

    #[test]
    fn swap_is_unavailable_without_pagefile_or_negative_used() {
        assert_eq!(compute_swap(&perf(600, 800, 800, 350)), None);
        assert_eq!(compute_swap(&perf(100, 1000, 800, 100)), None);
        assert_eq!(compute_swap(&perf(500, 1000, 800, 200)), None);
    }

    #[test]
    fn memory_metrics_round_percent_and_clamp_used() {
        let metrics = compute_memory(
            Some(MemoryStatus {
                total: 1000,
                available: 405,
            }),
            None,
        );
        assert_eq!(
            metrics,
            MemoryMetrics {
                total: Some(1000),
                used: Some(595),
                available: Some(405),
                percent: Some(59.5),
                swap: None,
            }
        );

        let over_available = compute_memory(
            Some(MemoryStatus {
                total: 1000,
                available: 2000,
            }),
            None,
        );
        assert_eq!(over_available.used, Some(0));
        assert_eq!(over_available.percent, Some(0.0));
    }

    #[test]
    fn invalid_memory_status_is_all_unavailable_but_keeps_swap() {
        let swap = SwapMetrics {
            total: 819_200,
            used: 614_400,
            percent: 75.0,
        };
        let invalid = compute_memory(
            Some(MemoryStatus {
                total: 0,
                available: 0,
            }),
            Some(swap.clone()),
        );
        assert_eq!(
            invalid,
            MemoryMetrics {
                total: None,
                used: None,
                available: None,
                percent: None,
                swap: Some(swap),
            }
        );
        let missing = compute_memory(None, None);
        assert_eq!(
            missing,
            MemoryMetrics {
                total: None,
                used: None,
                available: None,
                percent: None,
                swap: None,
            }
        );
    }

    struct FakeMemorySource {
        status: Option<MemoryStatus>,
        performance: Option<PerformanceInfo>,
    }

    impl MemorySource for FakeMemorySource {
        fn read_status(&self) -> Option<MemoryStatus> {
            self.status
        }

        fn read_performance(&self) -> Option<PerformanceInfo> {
            self.performance
        }
    }

    #[test]
    fn monitor_combines_status_and_swap_from_source() {
        let monitor = MemoryMonitor::with_source(Box::new(FakeMemorySource {
            status: Some(MemoryStatus {
                total: 1000,
                available: 405,
            }),
            performance: Some(perf(600, 1000, 800, 350)),
        }));
        let metrics = monitor.read();
        assert_eq!(metrics.percent, Some(59.5));
        assert_eq!(metrics.swap.unwrap().percent, 75.0);
    }
}
