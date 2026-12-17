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

/// Mirror of Shared `LiveSnapshot` (ADR 0021). Sections not yet populated by the
/// Monitoring slice stay present as empty arrays.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveSnapshot {
    pub timestamp: u64,
    pub cpu: CpuLiveMetrics,
    pub memory: MemoryMetrics,
    pub disks: Vec<serde_json::Value>,
    pub network: Vec<serde_json::Value>,
    pub gpu: Vec<serde_json::Value>,
    pub temperatures: Vec<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_snapshot_mirrors_shared_contract_json() {
        let snapshot = LiveSnapshot {
            timestamp: 1_700_000_000_000,
            cpu: CpuLiveMetrics {
                overall: Some(12.5),
                per_core: vec![Some(10.0), Some(33.3), None],
            },
            memory: MemoryMetrics {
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
            disks: Vec::new(),
            network: Vec::new(),
            gpu: Vec::new(),
            temperatures: Vec::new(),
        };
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1700000000000,"cpu":{"overall":12.5,"perCore":[10.0,33.3,null]},"memory":{"total":1000,"used":405,"available":595,"percent":40.5,"swap":{"total":200,"used":51,"percent":25.5}},"disks":[],"network":[],"gpu":[],"temperatures":[]}"#
        );
    }

    #[test]
    fn unavailable_values_serialize_as_explicit_nulls() {
        let snapshot = LiveSnapshot {
            timestamp: 1,
            cpu: CpuLiveMetrics {
                overall: None,
                per_core: vec![None],
            },
            memory: MemoryMetrics {
                total: None,
                used: None,
                available: None,
                percent: None,
                swap: None,
            },
            disks: Vec::new(),
            network: Vec::new(),
            gpu: Vec::new(),
            temperatures: Vec::new(),
        };
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1,"cpu":{"overall":null,"perCore":[null]},"memory":{"total":null,"used":null,"available":null,"percent":null,"swap":null},"disks":[],"network":[],"gpu":[],"temperatures":[]}"#
        );
    }
}
