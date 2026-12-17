use std::collections::BTreeMap;
use std::sync::Arc;

use crate::monitoring::pdh_worker::{PdhSample, PdhWorker};
use crate::monitoring::snapshot::GpuUtilizationEntry;
use crate::monitoring::worker::{WorkerError, log_worker_error};
use crate::util::logger::Logger;
use crate::util::math::round_to_tenth;

const LUID_MARKER: &str = "luid_";
const PHYS_MARKER: &str = "_phys_0";

/// Parity with Electron `/luid_(0x…)_(0x…)_phys_0/`: key is the lowercased
/// `first_second` LUID pair; virtualized and malformed instances do not match.
pub fn luid_key_of(instance_name: Option<&str>) -> Option<String> {
    let name = instance_name?;
    let mut offset = 0usize;
    while let Some(found) = name[offset..].find(LUID_MARKER) {
        let start = offset + found + LUID_MARKER.len();
        if let Some(key) = parse_luid_at(&name[start..]) {
            return Some(key);
        }
        offset = start;
    }
    None
}

fn parse_luid_at(rest: &str) -> Option<String> {
    let first_hex = rest.strip_prefix("0x")?;
    let (first, after_first) = split_hex(first_hex);
    if first.is_empty() {
        return None;
    }
    let second_part = after_first.strip_prefix('_')?.strip_prefix("0x")?;
    let (second, after_second) = split_hex(second_part);
    if second.is_empty() || !after_second.starts_with(PHYS_MARKER) {
        return None;
    }
    Some(format!(
        "{}_{}",
        first.to_ascii_lowercase(),
        second.to_ascii_lowercase()
    ))
}

fn split_hex(text: &str) -> (&str, &str) {
    let end = text
        .find(|ch: char| !ch.is_ascii_hexdigit())
        .unwrap_or(text.len());
    text.split_at(end)
}

pub fn unavailable_gpu_util() -> Vec<GpuUtilizationEntry> {
    vec![GpuUtilizationEntry { utilization: None }]
}

/// Parity with Electron `aggregateGpuUtilSamples`: max per physical adapter
/// LUID, sorted by LUID key, rounded to 0.1; no matches means Unavailable.
pub fn aggregate_gpu_util_samples(samples: &[PdhSample]) -> Vec<GpuUtilizationEntry> {
    let mut by_luid: BTreeMap<String, f64> = BTreeMap::new();
    for sample in samples {
        let Some(key) = luid_key_of(sample.instance_name.as_deref()) else {
            continue;
        };
        let value = sample
            .value
            .filter(|value| value.is_finite())
            .unwrap_or(0.0);
        let entry = by_luid.entry(key).or_insert(0.0);
        if value > *entry {
            *entry = value;
        }
    }
    if by_luid.is_empty() {
        return unavailable_gpu_util();
    }
    by_luid
        .into_values()
        .map(|value| GpuUtilizationEntry {
            utilization: Some(round_to_tenth(value)),
        })
        .collect()
}

pub trait GpuUtilSource: Send + Sync {
    fn read(&self) -> Result<Vec<GpuUtilizationEntry>, String>;
}

pub struct PdhGpuUtilSource {
    worker: Arc<PdhWorker>,
    logger: Arc<Logger>,
}

impl PdhGpuUtilSource {
    pub fn new(worker: Arc<PdhWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }
}

impl GpuUtilSource for PdhGpuUtilSource {
    fn read(&self) -> Result<Vec<GpuUtilizationEntry>, String> {
        match self.worker.read_gpu() {
            Ok(samples) => Ok(aggregate_gpu_util_samples(&samples)),
            Err(error) => map_gpu_util_error(error, &self.logger),
        }
    }
}

fn map_gpu_util_error(
    error: WorkerError,
    logger: &Logger,
) -> Result<Vec<GpuUtilizationEntry>, String> {
    log_worker_error(
        logger,
        "pdh",
        "PDH GPU utilization read timed out",
        "PDH GPU utilization read failed",
        &error,
    );
    if error == WorkerError::Timeout {
        Ok(unavailable_gpu_util())
    } else {
        Err(error.detail())
    }
}

pub struct GpuLiveMonitor {
    source: Arc<dyn GpuUtilSource>,
    warmed: bool,
}

impl GpuLiveMonitor {
    pub fn new(source: Arc<dyn GpuUtilSource>) -> Self {
        Self {
            source,
            warmed: false,
        }
    }

    /// Parity with Electron `GpuMonitor.getLive()`: first tick is warmup (`null`),
    /// source failure degrades to Unavailable without failing the snapshot tick.
    pub fn read(&mut self) -> Vec<GpuUtilizationEntry> {
        let current = match self.source.read() {
            Ok(entries) => entries,
            Err(_) => unavailable_gpu_util(),
        };
        if !self.warmed {
            self.warmed = true;
            return current
                .iter()
                .map(|_| GpuUtilizationEntry { utilization: None })
                .collect();
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;

    struct FakeGpuUtilSource {
        result: Result<Vec<GpuUtilizationEntry>, String>,
    }

    impl GpuUtilSource for FakeGpuUtilSource {
        fn read(&self) -> Result<Vec<GpuUtilizationEntry>, String> {
            self.result.clone()
        }
    }

    fn sample(instance_name: Option<&str>, value: Option<f64>) -> PdhSample {
        PdhSample {
            instance_name: instance_name.map(str::to_owned),
            value,
        }
    }

    #[test]
    fn extracts_luid_keys_like_electron_regex() {
        assert_eq!(
            luid_key_of(Some(
                "pid_123_luid_0x00000000_0x0000582F_phys_0_eng_0_engtype_3D"
            )),
            Some("00000000_0000582f".to_owned())
        );
        assert_eq!(
            luid_key_of(Some(
                "pid_9_luid_0x00000000_0x0000582F_virtualized_0_eng_0_engtype_3D"
            )),
            None
        );
        assert_eq!(luid_key_of(Some("garbage")), None);
        assert_eq!(luid_key_of(None), None);
        assert_eq!(
            luid_key_of(Some("junk_luid_0xA_0xB_phys_0_eng_0")),
            Some("a_b".to_owned())
        );
    }

    #[test]
    fn aggregates_per_luid_max_sorted_and_rounded() {
        let result = aggregate_gpu_util_samples(&[
            sample(
                Some("pid_123_luid_0x00000000_0x0000582F_phys_0_eng_0_engtype_3D"),
                Some(40.0),
            ),
            sample(
                Some("pid_123_luid_0x00000000_0x0000582F_phys_0_eng_1_engtype_Compute"),
                Some(70.34),
            ),
            sample(
                Some("pid_9_luid_0x00000000_0x00007896_phys_0_eng_0_engtype_3D"),
                Some(12.34),
            ),
            sample(
                Some("pid_9_luid_0x00000000_0x00007896_phys_0_eng_2_engtype_Copy"),
                Some(15.678),
            ),
            sample(
                Some("pid_9_luid_0x00000000_0x0000582F_virtualized_0_eng_0_engtype_3D"),
                Some(99.0),
            ),
            sample(Some("garbage"), Some(42.0)),
        ]);
        assert_eq!(
            result,
            vec![
                GpuUtilizationEntry {
                    utilization: Some(70.3)
                },
                GpuUtilizationEntry {
                    utilization: Some(15.7)
                },
            ]
        );
    }

    #[test]
    fn no_matching_engines_returns_unavailable_entry() {
        assert_eq!(
            aggregate_gpu_util_samples(&[]),
            vec![GpuUtilizationEntry { utilization: None }]
        );
        assert_eq!(
            aggregate_gpu_util_samples(&[sample(
                Some("luid_0x00000000_0x0000582F_virtualized_0"),
                Some(10.0)
            )]),
            vec![GpuUtilizationEntry { utilization: None }]
        );
    }

    #[test]
    fn treats_non_finite_values_as_zero() {
        let result = aggregate_gpu_util_samples(&[
            sample(
                Some("pid_1_luid_0x00000000_0x0000582F_phys_0_eng_0_engtype_3D"),
                None,
            ),
            sample(
                Some("pid_1_luid_0x00000000_0x0000582F_phys_0_eng_1_engtype_Copy"),
                Some(f64::NAN),
            ),
            sample(
                Some("pid_1_luid_0x00000000_0x0000582F_phys_0_eng_2_engtype_3D"),
                Some(100.0),
            ),
        ]);
        assert_eq!(
            result,
            vec![GpuUtilizationEntry {
                utilization: Some(100.0)
            }]
        );
        let negative = aggregate_gpu_util_samples(&[sample(
            Some("pid_1_luid_0x00000000_0x0000582F_phys_0_eng_0_engtype_3D"),
            Some(-5.0),
        )]);
        assert_eq!(
            negative,
            vec![GpuUtilizationEntry {
                utilization: Some(0.0)
            }]
        );
    }

    #[test]
    fn live_monitor_warms_up_and_falls_back_on_error() {
        let mut monitor = GpuLiveMonitor::new(Arc::new(FakeGpuUtilSource {
            result: Ok(vec![GpuUtilizationEntry {
                utilization: Some(55.5),
            }]),
        }));
        assert_eq!(
            monitor.read(),
            vec![GpuUtilizationEntry { utilization: None }]
        );
        assert_eq!(
            monitor.read(),
            vec![GpuUtilizationEntry {
                utilization: Some(55.5)
            }]
        );

        let mut failing = GpuLiveMonitor::new(Arc::new(FakeGpuUtilSource {
            result: Err("pdh failed".to_owned()),
        }));
        assert_eq!(
            failing.read(),
            vec![GpuUtilizationEntry { utilization: None }]
        );
        assert_eq!(
            failing.read(),
            vec![GpuUtilizationEntry { utilization: None }]
        );
    }

    #[test]
    fn gpu_util_error_maps_to_unavailable_and_logs_failures() {
        let (logger, path) = test_support::temp_logger("gpu-util-error-test");
        assert_eq!(
            map_gpu_util_error(WorkerError::Timeout, &logger).unwrap(),
            vec![GpuUtilizationEntry { utilization: None }]
        );
        assert_eq!(
            map_gpu_util_error(WorkerError::Failed("no counter".to_owned()), &logger).unwrap_err(),
            "no counter"
        );
        assert!(
            map_gpu_util_error(WorkerError::Disconnected, &logger)
                .unwrap_err()
                .contains("disconnected")
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("PDH GPU utilization read timed out"));
        assert!(log.contains("timeoutMs"));
        assert!(log.contains("PDH GPU utilization read failed"));
        assert!(log.contains("no counter"));
        assert!(log.contains("worker disconnected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
