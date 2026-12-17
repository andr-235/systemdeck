use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuLiveMetrics {
    pub overall: Option<f64>,
    pub per_core: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwapMetrics {
    pub total: u64,
    pub used: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemoryMetrics {
    pub total: Option<u64>,
    pub used: Option<u64>,
    pub available: Option<u64>,
    pub percent: Option<f64>,
    pub swap: Option<SwapMetrics>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskVolumeMetrics {
    pub id: String,
    pub name: Option<String>,
    pub file_system: Option<String>,
    pub total: u64,
    pub used: Option<u64>,
    pub free: Option<u64>,
    pub percent: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInterfaceMetrics {
    pub id: String,
    pub name: String,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GpuUtilizationEntry {
    pub utilization: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemperatureEntry {
    pub sensor: String,
    pub value_c: f64,
}

/// Mirror of Shared `LiveSnapshot` (ADR 0021). Sections not yet populated by the
/// Monitoring slice stay present as empty vectors.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveSnapshot {
    pub timestamp: u64,
    pub cpu: CpuLiveMetrics,
    pub memory: MemoryMetrics,
    pub disks: Vec<DiskVolumeMetrics>,
    pub network: Vec<NetworkInterfaceMetrics>,
    pub gpu: Vec<GpuUtilizationEntry>,
    pub temperatures: Vec<TemperatureEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_snapshot(timestamp: u64, cpu: CpuLiveMetrics, memory: MemoryMetrics) -> LiveSnapshot {
        LiveSnapshot {
            timestamp,
            cpu,
            memory,
            disks: Vec::new(),
            network: Vec::new(),
            gpu: Vec::new(),
            temperatures: Vec::new(),
        }
    }

    #[test]
    fn live_snapshot_mirrors_shared_contract_json() {
        let snapshot = base_snapshot(
            1_700_000_000_000,
            CpuLiveMetrics {
                overall: Some(12.5),
                per_core: vec![Some(10.0), Some(33.3), None],
            },
            MemoryMetrics {
                total: Some(1000),
                used: Some(405),
                available: Some(595),
                percent: Some(40.5),
                swap: Some(SwapMetrics {
                    total: 200,
                    used: 51,
                    percent: 25.5,
                }),
            },
        );
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1700000000000,"cpu":{"overall":12.5,"perCore":[10.0,33.3,null]},"memory":{"total":1000,"used":405,"available":595,"percent":40.5,"swap":{"total":200,"used":51,"percent":25.5}},"disks":[],"network":[],"gpu":[],"temperatures":[]}"#
        );
    }

    #[test]
    fn unavailable_values_serialize_as_explicit_nulls() {
        let snapshot = base_snapshot(
            1,
            CpuLiveMetrics {
                overall: None,
                per_core: vec![None],
            },
            MemoryMetrics {
                total: None,
                used: None,
                available: None,
                percent: None,
                swap: None,
            },
        );
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1,"cpu":{"overall":null,"perCore":[null]},"memory":{"total":null,"used":null,"available":null,"percent":null,"swap":null},"disks":[],"network":[],"gpu":[],"temperatures":[]}"#
        );
    }

    #[test]
    fn live_snapshot_section_mirrors_shared_camel_case_fields() {
        let snapshot = LiveSnapshot {
            disks: vec![DiskVolumeMetrics {
                id: "C:".to_owned(),
                name: Some("System".to_owned()),
                file_system: Some("NTFS".to_owned()),
                total: 100,
                used: Some(40),
                free: Some(60),
                percent: Some(40.0),
            }],
            network: vec![NetworkInterfaceMetrics {
                id: "Ethernet".to_owned(),
                name: "Ethernet".to_owned(),
                rx_bytes_per_sec: 1.5,
                tx_bytes_per_sec: 2.0,
            }],
            gpu: vec![GpuUtilizationEntry {
                utilization: Some(12.3),
            }],
            temperatures: vec![TemperatureEntry {
                sensor: "thermal-zone".to_owned(),
                value_c: 45.0,
            }],
            ..base_snapshot(
                1,
                CpuLiveMetrics {
                    overall: None,
                    per_core: Vec::new(),
                },
                MemoryMetrics {
                    total: None,
                    used: None,
                    available: None,
                    percent: None,
                    swap: None,
                },
            )
        };
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1,"cpu":{"overall":null,"perCore":[]},"memory":{"total":null,"used":null,"available":null,"percent":null,"swap":null},"disks":[{"id":"C:","name":"System","fileSystem":"NTFS","total":100,"used":40,"free":60,"percent":40.0}],"network":[{"id":"Ethernet","name":"Ethernet","rxBytesPerSec":1.5,"txBytesPerSec":2.0}],"gpu":[{"utilization":12.3}],"temperatures":[{"sensor":"thermal-zone","valueC":45.0}]}"#
        );
    }
}
