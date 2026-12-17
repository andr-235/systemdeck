use std::sync::Arc;

use serde::Deserialize;
use wmi::WMIConnection;

use crate::monitoring::cache::ProbeMonitor;
use crate::monitoring::snapshot::TemperatureEntry;
use crate::monitoring::wmi_worker::{WmiNamespace, WmiQuerySource, WmiWorker};
use crate::util::logger::Logger;

pub type TemperatureMonitor = ProbeMonitor<Vec<TemperatureEntry>>;
pub type WindowsTemperatureSource = WmiQuerySource<Vec<TemperatureEntry>>;

impl ProbeMonitor<Vec<TemperatureEntry>> {
    /// Lazy fallback when the live tick runs before the startup probe finished.
    pub fn get_live(&self) -> Vec<TemperatureEntry> {
        self.probe()
    }
}

pub fn temperature_source(
    worker: Arc<WmiWorker>,
    logger: Arc<Logger>,
) -> WindowsTemperatureSource {
    WmiQuerySource::new(
        worker,
        logger,
        WmiNamespace::RootWmi,
        fetch_thermal_zones,
        Some(Vec::new),
        "WMI temperature probe timed out",
        "WMI temperature probe failed",
    )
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
    fn temperature_entry_mirrors_shared_contract_json() {
        assert_eq!(
            serde_json::to_string(&entry()).unwrap(),
            r#"{"sensor":"Thermal Zone","valueC":27.0}"#
        );
    }
}
