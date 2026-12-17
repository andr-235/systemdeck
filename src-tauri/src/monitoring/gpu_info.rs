use std::sync::Arc;

use serde::{Deserialize, Serialize};
use wmi::WMIConnection;

use crate::monitoring::cache::CachedSource;
use crate::monitoring::wmi_worker::WmiWorker;
use crate::monitoring::worker::{WorkerError, log_worker_error};
use crate::util::logger::Logger;
use crate::util::math::non_empty;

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
    log_worker_error(
        logger,
        "wmi",
        "WMI GPU info timed out",
        "WMI GPU info failed",
        &error,
    );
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
            name: non_empty(row.name.as_deref()).unwrap_or_else(|| "Unknown GPU".to_owned()),
            vendor: non_empty(row.adapter_compatibility.as_deref()),
            dedicated_memory_bytes: row.adapter_ram,
            shared_memory_bytes: None,
            driver_version: non_empty(row.driver_version.as_deref()),
        })
        .collect()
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

    fn adapter() -> GpuInfoAdapter {
        GpuInfoAdapter {
            name: "NVIDIA GeForce RTX 3060".to_owned(),
            vendor: Some("NVIDIA".to_owned()),
            dedicated_memory_bytes: Some(12_884_901_888),
            shared_memory_bytes: None,
            driver_version: Some("31.0.15.3699".to_owned()),
        }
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
            VideoControllerRow {
                name: Some("   ".to_owned()),
                adapter_compatibility: None,
                adapter_ram: None,
                driver_version: None,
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
                GpuInfoAdapter {
                    name: "Unknown GPU".to_owned(),
                    vendor: None,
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
        assert_eq!(
            map_gpu_info_error(WorkerError::Disconnected, &logger).unwrap(),
            Vec::new()
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI GPU info timed out"));
        assert!(log.contains("timeoutMs"));
        assert!(log.contains("WMI GPU info failed"));
        assert!(log.contains("access denied"));
        assert!(log.contains("worker disconnected"));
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
