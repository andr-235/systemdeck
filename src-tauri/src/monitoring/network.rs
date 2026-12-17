use std::sync::Arc;

use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::snapshot::NetworkInterfaceMetrics;
use crate::monitoring::worker::{WorkerError, log_worker_error};
use crate::util::logger::Logger;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkCounterKind {
    Received,
    Sent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetworkCounterRow {
    pub kind: NetworkCounterKind,
    pub instance_name: Option<String>,
    pub value: Option<f64>,
}

/// Parity with Electron `aggregateNetworkCounters`: union rx/tx by PDH
/// instance, non-finite values count as 0, adapters with zero total activity
/// are hidden, insertion order is preserved.
pub fn aggregate_network_counters(rows: &[NetworkCounterRow]) -> Vec<NetworkInterfaceMetrics> {
    struct NetworkActivity {
        id: String,
        rx_bytes_per_sec: f64,
        tx_bytes_per_sec: f64,
    }

    let mut entries: Vec<NetworkActivity> = Vec::new();
    for row in rows {
        let Some(name) = row.instance_name.as_deref().filter(|name| !name.is_empty()) else {
            continue;
        };
        let value = match row.value {
            Some(value) if value.is_finite() => value,
            _ => 0.0,
        };
        let index = match entries.iter().position(|entry| entry.id == name) {
            Some(index) => index,
            None => {
                entries.push(NetworkActivity {
                    id: name.to_owned(),
                    rx_bytes_per_sec: 0.0,
                    tx_bytes_per_sec: 0.0,
                });
                entries.len() - 1
            }
        };
        match row.kind {
            NetworkCounterKind::Received => entries[index].rx_bytes_per_sec = value,
            NetworkCounterKind::Sent => entries[index].tx_bytes_per_sec = value,
        }
    }
    entries
        .into_iter()
        .filter(|entry| !(entry.rx_bytes_per_sec <= 0.0 && entry.tx_bytes_per_sec <= 0.0))
        .map(|entry| NetworkInterfaceMetrics {
            id: entry.id.clone(),
            name: entry.id,
            rx_bytes_per_sec: entry.rx_bytes_per_sec,
            tx_bytes_per_sec: entry.tx_bytes_per_sec,
        })
        .collect()
}

pub trait NetworkSource: Send + Sync {
    fn read(&self) -> Result<Vec<NetworkInterfaceMetrics>, String>;
}

pub struct NetworkMonitor {
    source: Arc<dyn NetworkSource>,
}

impl NetworkMonitor {
    pub fn new(source: Arc<dyn NetworkSource>) -> Self {
        Self { source }
    }

    pub fn read(&self) -> Vec<NetworkInterfaceMetrics> {
        self.source.read().unwrap_or_default()
    }
}

pub struct PdhNetworkSource {
    worker: Arc<PdhWorker>,
    logger: Arc<Logger>,
}

impl PdhNetworkSource {
    pub fn new(worker: Arc<PdhWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }
}

impl NetworkSource for PdhNetworkSource {
    fn read(&self) -> Result<Vec<NetworkInterfaceMetrics>, String> {
        match self.worker.read_network() {
            Ok((received, sent)) => {
                let mut rows = Vec::with_capacity(received.len() + sent.len());
                for sample in received {
                    rows.push(NetworkCounterRow {
                        kind: NetworkCounterKind::Received,
                        instance_name: sample.instance_name,
                        value: sample.value,
                    });
                }
                for sample in sent {
                    rows.push(NetworkCounterRow {
                        kind: NetworkCounterKind::Sent,
                        instance_name: sample.instance_name,
                        value: sample.value,
                    });
                }
                Ok(aggregate_network_counters(&rows))
            }
            Err(error) => map_network_error(error, &self.logger),
        }
    }
}

fn map_network_error(
    error: WorkerError,
    logger: &Logger,
) -> Result<Vec<NetworkInterfaceMetrics>, String> {
    log_worker_error(
        logger,
        "pdh",
        "PDH network read timed out",
        "PDH network read failed",
        &error,
    );
    if error == WorkerError::Timeout {
        Ok(Vec::new())
    } else {
        Err(error.detail())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;

    struct FakeSource {
        result: Result<Vec<NetworkInterfaceMetrics>, String>,
    }

    impl NetworkSource for FakeSource {
        fn read(&self) -> Result<Vec<NetworkInterfaceMetrics>, String> {
            self.result.clone()
        }
    }

    fn active() -> Vec<NetworkInterfaceMetrics> {
        vec![NetworkInterfaceMetrics {
            id: "Ethernet".to_owned(),
            name: "Ethernet".to_owned(),
            rx_bytes_per_sec: 1024.0,
            tx_bytes_per_sec: 2048.0,
        }]
    }

    fn row(kind: NetworkCounterKind, name: Option<&str>, value: Option<f64>) -> NetworkCounterRow {
        NetworkCounterRow {
            kind,
            instance_name: name.map(str::to_owned),
            value,
        }
    }

    #[test]
    fn aggregates_rx_tx_by_instance_and_hides_zero_activity() {
        let result = aggregate_network_counters(&[
            row(NetworkCounterKind::Received, Some("Ethernet"), Some(512.0)),
            row(NetworkCounterKind::Sent, Some("Ethernet"), Some(128.0)),
            row(NetworkCounterKind::Received, Some("Virtual"), Some(0.0)),
            row(NetworkCounterKind::Sent, Some("Virtual"), Some(0.0)),
            row(NetworkCounterKind::Received, None, Some(99.0)),
        ]);
        assert_eq!(
            result,
            vec![NetworkInterfaceMetrics {
                id: "Ethernet".to_owned(),
                name: "Ethernet".to_owned(),
                rx_bytes_per_sec: 512.0,
                tx_bytes_per_sec: 128.0,
            }]
        );
    }

    #[test]
    fn treats_non_finite_values_as_zero_and_returns_empty_without_data() {
        assert!(aggregate_network_counters(&[]).is_empty());
        assert!(
            aggregate_network_counters(&[
                row(NetworkCounterKind::Received, Some("Ethernet"), None),
                row(NetworkCounterKind::Sent, Some("Ethernet"), Some(f64::NAN)),
            ])
            .is_empty()
        );
        let result = aggregate_network_counters(&[
            row(
                NetworkCounterKind::Received,
                Some("Ethernet"),
                Some(f64::INFINITY),
            ),
            row(NetworkCounterKind::Sent, Some("Ethernet"), Some(1.0)),
        ]);
        assert_eq!(result[0].rx_bytes_per_sec, 0.0);
        assert_eq!(result[0].tx_bytes_per_sec, 1.0);
    }

    #[test]
    fn monitor_returns_source_value_and_falls_back_to_empty_on_error() {
        let monitor = NetworkMonitor::new(Arc::new(FakeSource {
            result: Ok(active()),
        }));
        assert_eq!(monitor.read(), active());

        let failing = NetworkMonitor::new(Arc::new(FakeSource {
            result: Err("pdh failed".to_owned()),
        }));
        assert!(failing.read().is_empty());
    }

    #[test]
    fn network_metrics_mirror_shared_contract_json() {
        assert_eq!(
            serde_json::to_string(&active()[0]).unwrap(),
            r#"{"id":"Ethernet","name":"Ethernet","rxBytesPerSec":1024.0,"txBytesPerSec":2048.0}"#
        );
    }

    #[test]
    fn timeout_returns_unavailable_value_and_logs() {
        let (logger, path) = test_support::temp_logger("network-timeout-test");
        let result = map_network_error(WorkerError::Timeout, &logger).unwrap();
        assert!(result.is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("PDH network read timed out"));
        assert!(log.contains("timeoutMs"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn disconnect_and_failure_log_and_return_errors() {
        let (logger, path) = test_support::temp_logger("network-error-test");
        assert!(
            map_network_error(WorkerError::Disconnected, &logger)
                .unwrap_err()
                .contains("disconnected")
        );
        assert_eq!(
            map_network_error(WorkerError::Failed("access denied".to_owned()), &logger)
                .unwrap_err(),
            "access denied"
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("PDH network read failed"));
        assert!(log.contains("access denied"));
        assert!(log.contains("worker disconnected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
