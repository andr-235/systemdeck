use std::sync::{Arc, Mutex};

use serde::Deserialize;
use wmi::WMIConnection;

use crate::monitoring::snapshot::TemperatureEntry;
use crate::monitoring::wmi_worker::WmiWorker;
use crate::monitoring::worker::{WorkerError, log_worker_error};
use crate::util::logger::Logger;

pub trait TemperatureSource: Send + Sync {
    fn fetch(&self) -> Result<Vec<TemperatureEntry>, String>;
}

pub struct TemperatureMonitor {
    source: Arc<dyn TemperatureSource>,
    cache: Mutex<Option<Vec<TemperatureEntry>>>,
}

impl TemperatureMonitor {
    pub fn new(source: Arc<dyn TemperatureSource>) -> Self {
        Self {
            source,
            cache: Mutex::new(None),
        }
    }

    /// Eager probe at startup, cached for the session (including empty results).
    pub fn probe(&self) -> Vec<TemperatureEntry> {
        if let Some(cached) = self.cached() {
            return cached;
        }
        let entries = self.source.fetch().unwrap_or_default();
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.as_ref() {
            return cached.clone();
        }
        *cache = Some(entries.clone());
        entries
    }

    /// Lazy fallback when the live tick runs before the startup probe finished.
    pub fn get_live(&self) -> Vec<TemperatureEntry> {
        self.probe()
    }

    fn cached(&self) -> Option<Vec<TemperatureEntry>> {
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.clone()
    }
}

pub struct WindowsTemperatureSource {
    worker: Arc<WmiWorker>,
    logger: Arc<Logger>,
}

impl WindowsTemperatureSource {
    pub fn new(worker: Arc<WmiWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }
}

impl TemperatureSource for WindowsTemperatureSource {
    fn fetch(&self) -> Result<Vec<TemperatureEntry>, String> {
        match self.worker.query(|connections| {
            let connection = connections.root_wmi()?;
            fetch_thermal_zones(connection)
        }) {
            Ok(entries) => Ok(entries),
            Err(error) => map_temperature_error(error, &self.logger),
        }
    }
}

fn map_temperature_error(
    error: WorkerError,
    logger: &Logger,
) -> Result<Vec<TemperatureEntry>, String> {
    log_worker_error(
        logger,
        "wmi",
        "WMI temperature probe timed out",
        "WMI temperature probe failed",
        &error,
    );
    if error == WorkerError::Timeout {
        Ok(Vec::new())
    } else {
        Err(error.detail())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ThermalZoneRow {
    #[serde(default)]
    name: Option<String>,
    current_temperature: Option<u32>,
}

fn fetch_thermal_zones(connection: &WMIConnection) -> Result<Vec<TemperatureEntry>, String> {
    // MSAcpi_ThermalZoneTemperature has no Name property (only CurrentTemperature
    // and InstanceName); the sensor name therefore falls back to "thermal-zone".
    let rows: Vec<ThermalZoneRow> = connection
        .raw_query("SELECT CurrentTemperature FROM MSAcpi_ThermalZoneTemperature")
        .map_err(|error| format!("WMI MSAcpi_ThermalZoneTemperature failed: {error}"))?;
    Ok(map_thermal_zones(&rows))
}

/// MSAcpi_ThermalZoneTemperature reports tenths of Kelvin:
/// Celsius = round((tenthsKelvin − 2732) / 10), parity with Electron.
pub fn temperature_entry(
    sensor: Option<&str>,
    tenths_kelvin: Option<f64>,
) -> Option<TemperatureEntry> {
    let tenths = tenths_kelvin.filter(|value| value.is_finite())?;
    let value_c = ((tenths - 2732.0) / 10.0).round();
    Some(TemperatureEntry {
        sensor: sensor
            .map(str::to_owned)
            .unwrap_or_else(|| "thermal-zone".to_owned()),
        value_c,
    })
}

fn map_thermal_zones(rows: &[ThermalZoneRow]) -> Vec<TemperatureEntry> {
    rows.iter()
        .filter_map(|row| {
            temperature_entry(row.name.as_deref(), row.current_temperature.map(f64::from))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeSource {
        calls: AtomicUsize,
        result: Result<Vec<TemperatureEntry>, String>,
    }

    impl TemperatureSource for FakeSource {
        fn fetch(&self) -> Result<Vec<TemperatureEntry>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }
    }

    fn entry() -> TemperatureEntry {
        TemperatureEntry {
            sensor: "Thermal Zone".to_owned(),
            value_c: 27.0,
        }
    }

    #[test]
    fn converts_tenths_kelvin_to_celsius_with_fallbacks() {
        assert_eq!(
            temperature_entry(Some("Thermal Zone"), Some(3005.0)),
            Some(entry())
        );
        assert_eq!(
            temperature_entry(Some("Thermal Zone"), Some(2982.0)),
            Some(TemperatureEntry {
                sensor: "Thermal Zone".to_owned(),
                value_c: 25.0,
            })
        );
        assert_eq!(
            temperature_entry(None, Some(2732.0)),
            Some(TemperatureEntry {
                sensor: "thermal-zone".to_owned(),
                value_c: 0.0,
            })
        );
        assert_eq!(
            temperature_entry(None, Some(2722.0)),
            Some(TemperatureEntry {
                sensor: "thermal-zone".to_owned(),
                value_c: -1.0,
            })
        );
        assert_eq!(temperature_entry(Some("x"), None), None);
        assert_eq!(temperature_entry(Some("x"), Some(f64::NAN)), None);
        assert_eq!(temperature_entry(Some("x"), Some(f64::INFINITY)), None);
    }

    #[test]
    fn maps_thermal_zone_rows_skipping_missing_values() {
        let rows = vec![
            ThermalZoneRow {
                name: Some("Thermal Zone".to_owned()),
                current_temperature: Some(3005),
            },
            ThermalZoneRow {
                name: Some("Zone B".to_owned()),
                current_temperature: None,
            },
            ThermalZoneRow {
                name: None,
                current_temperature: Some(2982),
            },
        ];
        assert_eq!(
            map_thermal_zones(&rows),
            vec![
                entry(),
                TemperatureEntry {
                    sensor: "thermal-zone".to_owned(),
                    value_c: 25.0,
                },
            ]
        );
    }

    #[test]
    fn monitor_probes_once_and_caches_success_or_error() {
        let source = Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            result: Ok(vec![entry()]),
        });
        let monitor = TemperatureMonitor::new(source.clone());
        assert_eq!(monitor.probe(), vec![entry()]);
        assert_eq!(monitor.get_live(), vec![entry()]);
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);

        let failing = Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            result: Err("WMI MSAcpi_ThermalZoneTemperature failed: access denied".to_owned()),
        });
        let failing_monitor = TemperatureMonitor::new(failing.clone());
        assert!(failing_monitor.get_live().is_empty());
        assert!(failing_monitor.probe().is_empty());
        assert_eq!(failing.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn timeout_returns_unavailable_value_and_logs() {
        let (logger, path) = test_support::temp_logger("temperature-timeout-test");
        let result = map_temperature_error(WorkerError::Timeout, &logger).unwrap();
        assert!(result.is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI temperature probe timed out"));
        assert!(log.contains("timeoutMs"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn failed_source_logs_and_returns_error_for_monitor_fallback() {
        let (logger, path) = test_support::temp_logger("temperature-error-test");
        assert_eq!(
            map_temperature_error(WorkerError::Failed("access denied".to_owned()), &logger)
                .unwrap_err(),
            "access denied"
        );
        assert!(
            map_temperature_error(WorkerError::Disconnected, &logger)
                .unwrap_err()
                .contains("disconnected")
        );
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI temperature probe failed"));
        assert!(log.contains("access denied"));
        assert!(log.contains("worker disconnected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn temperature_entry_mirrors_shared_contract_json() {
        assert_eq!(
            serde_json::to_string(&entry()).unwrap(),
            r#"{"sensor":"Thermal Zone","valueC":27.0}"#
        );
    }
}
