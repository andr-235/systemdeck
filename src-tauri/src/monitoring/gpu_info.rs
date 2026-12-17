use std::sync::Arc;

use serde::{Deserialize, Serialize};
use wmi::WMIConnection;

use crate::monitoring::cache::CachedMonitor;
use crate::monitoring::wmi_worker::{WmiNamespace, WmiQuerySource, WmiWorker};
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

pub type GpuInfoMonitor = CachedMonitor<GpuInfoResponse>;
pub type WindowsGpuInfoSource = WmiQuerySource<GpuInfoResponse>;

pub fn gpu_info_source(worker: Arc<WmiWorker>, logger: Arc<Logger>) -> WindowsGpuInfoSource {
    WmiQuerySource::new(
        worker,
        logger,
        WmiNamespace::Cimv2,
        fetch_video_controllers,
        Some(|| GpuInfoResponse {
            adapters: Vec::new(),
        }),
        "WMI GPU info timed out",
        "WMI GPU info failed",
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VideoControllerRow {
    name: Option<String>,
    adapter_compatibility: Option<String>,
    adapter_ram: Option<u64>,
    driver_version: Option<String>,
}

fn fetch_video_controllers(connection: &WMIConnection) -> Result<GpuInfoResponse, String> {
    let rows: Vec<VideoControllerRow> = connection
        .raw_query(
            "SELECT Name, AdapterCompatibility, AdapterRAM, DriverVersion \
             FROM Win32_VideoController",
        )
        .map_err(|error| format!("WMI Win32_VideoController failed: {error}"))?;
    Ok(GpuInfoResponse {
        adapters: map_video_controllers(&rows),
    })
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
