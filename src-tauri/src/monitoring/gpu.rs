use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;
use wmi::WMIConnection;

use crate::monitoring::cache::CachedSource;
use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::snapshot::GpuUtilizationEntry;
use crate::monitoring::wmi_worker::WmiWorker;
use crate::monitoring::worker::{WORKER_TIMEOUT, WorkerError};
use crate::util::logger::Logger;
use crate::util::math::{non_empty, round_to_tenth};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfoAdapter {
    pub name: String,
    pub vendor: Option<String>,
    pub dedicated_memory_bytes: Option<u64>,
    pub shared_memory_bytes: Option<u64>,
    pub driver_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GpuInfoResponse {
    pub adapters: Vec<GpuInfoAdapter>,
}

pub trait GpuInfoSource: Send + Sync {
    fn fetch(&self) -> Result<Vec<GpuInfoAdapter>, String>;
}

pub struct GpuInfoMonitor {
    source: Arc<dyn GpuInfoSource>,
    cache: CachedSource<Vec<GpuInfoAdapter>>,
}

impl GpuInfoMonitor {
    pub fn new(source: Arc<dyn GpuInfoSource>) -> Self {
        Self {
            source,
            cache: CachedSource::new(),
        }
    }

    pub fn get_info(&self) -> Result<GpuInfoResponse, String> {
        let adapters = self.cache.get_or_fetch(|| self.source.fetch())?;
        Ok(GpuInfoResponse { adapters })
    }
}

pub struct WindowsGpuInfoSource {
    worker: Arc<WmiWorker>,
    logger: Arc<Logger>,
}

impl WindowsGpuInfoSource {
    pub fn new(worker: Arc<WmiWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }
}

impl GpuInfoSource for WindowsGpuInfoSource {
    fn fetch(&self) -> Result<Vec<GpuInfoAdapter>, String> {
        match self.worker.query(|connections| {
            let connection = connections.cimv2()?;
            fetch_video_controllers(connection)
        }) {
            Ok(adapters) => Ok(adapters),
            Err(error) => map_gpu_info_error(error, &self.logger),
        }
    }
}

fn map_gpu_info_error(error: WorkerError, logger: &Logger) -> Result<Vec<GpuInfoAdapter>, String> {
    match error {
        WorkerError::Timeout => {
            logger.error(
                "wmi",
                "WMI GPU info timed out",
                Some(&json!({ "timeoutMs": WORKER_TIMEOUT.as_millis() as u64 })),
            );
        }
        WorkerError::Disconnected => {
            logger.error(
                "wmi",
                "WMI GPU info failed",
                Some(&json!({ "error": "WMI worker disconnected" })),
            );
        }
        WorkerError::Failed(detail) => {
            logger.error(
                "wmi",
                "WMI GPU info failed",
                Some(&json!({ "error": detail })),
            );
        }
    }
    Ok(Vec::new())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VideoControllerRow {
    name: Option<String>,
    adapter_compatibility: Option<String>,
    adapter_ram: Option<u64>,
    driver_version: Option<String>,
}

fn fetch_video_controllers(connection: &WMIConnection) -> Result<Vec<GpuInfoAdapter>, String> {
    let rows: Vec<VideoControllerRow> = connection
        .raw_query(
            "SELECT Name, AdapterCompatibility, AdapterRAM, DriverVersion \
             FROM Win32_VideoController",
        )
        .map_err(|error| format!("WMI Win32_VideoController failed: {error}"))?;
    Ok(map_video_controllers(&rows))
}

fn map_video_controllers(rows: &[VideoControllerRow]) -> Vec<GpuInfoAdapter> {
    rows.iter()
        .map(|row| GpuInfoAdapter {
            name: row.name.clone().unwrap_or_else(|| "Unknown GPU".to_owned()),
            vendor: non_empty(row.adapter_compatibility.as_deref()),
            dedicated_memory_bytes: row.adapter_ram,
            shared_memory_bytes: None,
            driver_version: non_empty(row.driver_version.as_deref()),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuEngineSample {
    pub instance_name: Option<String>,
    pub value: Option<f64>,
}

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
pub fn aggregate_gpu_util_samples(samples: &[GpuEngineSample]) -> Vec<GpuUtilizationEntry> {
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
            Ok(samples) => {
                let samples: Vec<GpuEngineSample> = samples
                    .into_iter()
                    .map(|sample| GpuEngineSample {
                        instance_name: sample.instance_name,
                        value: sample.value,
                    })
                    .collect();
                Ok(aggregate_gpu_util_samples(&samples))
            }
            Err(error) => map_gpu_util_error(error, &self.logger),
        }
    }
}

fn map_gpu_util_error(
    error: WorkerError,
    logger: &Logger,
) -> Result<Vec<GpuUtilizationEntry>, String> {
    match error {
        WorkerError::Timeout => {
            logger.error(
                "pdh",
                "PDH GPU utilization read timed out",
                Some(&json!({ "timeoutMs": WORKER_TIMEOUT.as_millis() as u64 })),
            );
            Ok(unavailable_gpu_util())
        }
        WorkerError::Disconnected => Err("PDH worker disconnected".to_owned()),
        WorkerError::Failed(detail) => Err(detail),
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeGpuInfoSource {
        calls: AtomicUsize,
        result: Result<Vec<GpuInfoAdapter>, String>,
    }

    impl GpuInfoSource for FakeGpuInfoSource {
        fn fetch(&self) -> Result<Vec<GpuInfoAdapter>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }
    }

    struct FakeGpuUtilSource {
        result: Result<Vec<GpuUtilizationEntry>, String>,
    }

    impl GpuUtilSource for FakeGpuUtilSource {
        fn read(&self) -> Result<Vec<GpuUtilizationEntry>, String> {
            self.result.clone()
        }
    }

    fn adapter() -> GpuInfoAdapter {
        GpuInfoAdapter {
            name: "NVIDIA GeForce RTX 3060".to_owned(),
            vendor: Some("NVIDIA".to_owned()),
            dedicated_memory_bytes: Some(12_884_901_888),
            shared_memory_bytes: None,
            driver_version: Some("31.0.15.3699".to_owned()),
        }
    }

    fn sample(instance_name: Option<&str>, value: Option<f64>) -> GpuEngineSample {
        GpuEngineSample {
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
    fn maps_video_controller_rows_with_fallbacks() {
        let rows = vec![
            VideoControllerRow {
                name: None,
                adapter_compatibility: Some("  ".to_owned()),
                adapter_ram: Some(4_294_967_295),
                driver_version: Some("31.0".to_owned()),
            },
            VideoControllerRow {
                name: Some("Adapter B".to_owned()),
                adapter_compatibility: Some("Vendor B".to_owned()),
                adapter_ram: None,
                driver_version: Some(String::new()),
            },
        ];
        assert_eq!(
            map_video_controllers(&rows),
            vec![
                GpuInfoAdapter {
                    name: "Unknown GPU".to_owned(),
                    vendor: None,
                    dedicated_memory_bytes: Some(4_294_967_295),
                    shared_memory_bytes: None,
                    driver_version: Some("31.0".to_owned()),
                },
                GpuInfoAdapter {
                    name: "Adapter B".to_owned(),
                    vendor: Some("Vendor B".to_owned()),
                    dedicated_memory_bytes: None,
                    shared_memory_bytes: None,
                    driver_version: None,
                },
            ]
        );
    }

    #[test]
    fn info_monitor_caches_first_result_for_the_session() {
        let source = Arc::new(FakeGpuInfoSource {
            calls: AtomicUsize::new(0),
            result: Ok(vec![adapter()]),
        });
        let monitor = GpuInfoMonitor::new(source.clone());
        assert_eq!(
            monitor.get_info().unwrap(),
            GpuInfoResponse {
                adapters: vec![adapter()]
            }
        );
        assert_eq!(
            monitor.get_info().unwrap(),
            GpuInfoResponse {
                adapters: vec![adapter()]
            }
        );
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);

        let empty_source = Arc::new(FakeGpuInfoSource {
            calls: AtomicUsize::new(0),
            result: Ok(Vec::new()),
        });
        let empty_monitor = GpuInfoMonitor::new(empty_source.clone());
        assert_eq!(
            empty_monitor.get_info().unwrap(),
            GpuInfoResponse {
                adapters: Vec::new()
            }
        );
        let _ = empty_monitor.get_info().unwrap();
        assert_eq!(empty_source.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn info_errors_are_logged_and_return_empty_adapters() {
        let (logger, path) = test_support::temp_logger("gpu-info-error-test");
        assert_eq!(
            map_gpu_info_error(WorkerError::Timeout, &logger).unwrap(),
            Vec::new()
        );
        assert_eq!(
            map_gpu_info_error(
                WorkerError::Failed("WMI Win32_VideoController failed: access denied".to_owned()),
                &logger,
            )
            .unwrap(),
            Vec::new()
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI GPU info timed out"));
        assert!(log.contains("timeoutMs"));
        assert!(log.contains("WMI GPU info failed"));
        assert!(log.contains("access denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn gpu_util_error_maps_to_unavailable_and_timeout_logs() {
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
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn gpu_info_response_mirrors_shared_contract_json() {
        assert_eq!(
            serde_json::to_string(&GpuInfoResponse {
                adapters: vec![adapter()]
            })
            .unwrap(),
            r#"{"adapters":[{"name":"NVIDIA GeForce RTX 3060","vendor":"NVIDIA","dedicatedMemoryBytes":12884901888,"sharedMemoryBytes":null,"driverVersion":"31.0.15.3699"}]}"#
        );
    }
}
