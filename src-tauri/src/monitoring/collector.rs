use std::sync::Arc;

use crate::monitoring::cpu::CpuMonitor;
use crate::monitoring::disk::{DiskMonitor, WindowsDiskVolumeSource};
use crate::monitoring::gpu::{GpuLiveMonitor, PdhGpuUtilSource};
use crate::monitoring::memory::MemoryMonitor;
use crate::monitoring::network::{NetworkMonitor, PdhNetworkSource};
use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::snapshot::LiveSnapshot;
use crate::monitoring::temperature::{TemperatureMonitor, WindowsTemperatureSource};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::util::logger::{Logger, global_logger};

pub struct LiveCollector {
    cpu: CpuMonitor,
    memory: MemoryMonitor,
    disks: DiskMonitor,
    network: NetworkMonitor,
    gpu: GpuLiveMonitor,
    temperatures: Arc<TemperatureMonitor>,
}

impl LiveCollector {
    pub fn new() -> Self {
        let logger = global_logger();
        let pdh_worker = Arc::new(PdhWorker::new());
        let temperatures = Arc::new(TemperatureMonitor::new(Arc::new(
            WindowsTemperatureSource::new(Arc::new(WmiWorker::new()), Arc::clone(&logger)),
        )));
        Self::with_shared(logger, pdh_worker, temperatures)
    }

    pub fn with_shared(
        logger: Arc<Logger>,
        pdh_worker: Arc<PdhWorker>,
        temperatures: Arc<TemperatureMonitor>,
    ) -> Self {
        Self::with_monitors(
            DiskMonitor::new(Arc::new(WindowsDiskVolumeSource)),
            NetworkMonitor::new(Arc::new(PdhNetworkSource::new(
                Arc::clone(&pdh_worker),
                Arc::clone(&logger),
            ))),
            GpuLiveMonitor::new(Arc::new(PdhGpuUtilSource::new(pdh_worker, logger))),
            temperatures,
        )
    }

    pub fn with_monitors(
        disks: DiskMonitor,
        network: NetworkMonitor,
        gpu: GpuLiveMonitor,
        temperatures: Arc<TemperatureMonitor>,
    ) -> Self {
        Self {
            cpu: CpuMonitor::new(),
            memory: MemoryMonitor::new(),
            disks,
            network,
            gpu,
            temperatures,
        }
    }

    pub fn collect(&mut self, timestamp: u64) -> LiveSnapshot {
        LiveSnapshot {
            timestamp,
            cpu: self.cpu.get_live(),
            memory: self.memory.read(),
            disks: self.disks.read(),
            network: self.network.read(),
            gpu: self.gpu.read(),
            temperatures: self.temperatures.get_live(),
        }
    }
}

impl Default for LiveCollector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::disk::DiskVolumeSource;
    use crate::monitoring::gpu::{GpuUtilSource, unavailable_gpu_util};
    use crate::monitoring::network::NetworkSource;
    use crate::monitoring::snapshot::{
        DiskVolumeMetrics, GpuUtilizationEntry, NetworkInterfaceMetrics, TemperatureEntry,
    };
    use crate::monitoring::temperature::TemperatureSource;

    struct FixedDiskSource(Result<Vec<DiskVolumeMetrics>, String>);

    impl DiskVolumeSource for FixedDiskSource {
        fn read(&self) -> Result<Vec<DiskVolumeMetrics>, String> {
            self.0.clone()
        }
    }

    struct FixedNetworkSource(Result<Vec<NetworkInterfaceMetrics>, String>);

    impl NetworkSource for FixedNetworkSource {
        fn read(&self) -> Result<Vec<NetworkInterfaceMetrics>, String> {
            self.0.clone()
        }
    }

    struct FixedGpuSource(Result<Vec<GpuUtilizationEntry>, String>);

    impl GpuUtilSource for FixedGpuSource {
        fn read(&self) -> Result<Vec<GpuUtilizationEntry>, String> {
            self.0.clone()
        }
    }

    struct FixedTemperatureSource(Result<Vec<TemperatureEntry>, String>);

    impl TemperatureSource for FixedTemperatureSource {
        fn fetch(&self) -> Result<Vec<TemperatureEntry>, String> {
            self.0.clone()
        }
    }

    fn disk() -> DiskVolumeMetrics {
        DiskVolumeMetrics {
            id: "C:".to_owned(),
            name: Some("System".to_owned()),
            file_system: Some("NTFS".to_owned()),
            total: 1000,
            used: Some(400),
            free: Some(600),
            percent: Some(40.0),
        }
    }

    fn network() -> NetworkInterfaceMetrics {
        NetworkInterfaceMetrics {
            id: "Ethernet".to_owned(),
            name: "Ethernet".to_owned(),
            rx_bytes_per_sec: 10.0,
            tx_bytes_per_sec: 20.0,
        }
    }

    fn temperature() -> TemperatureEntry {
        TemperatureEntry {
            sensor: "Thermal Zone".to_owned(),
            value_c: 45.0,
        }
    }

    fn collector(
        disks: Result<Vec<DiskVolumeMetrics>, String>,
        network: Result<Vec<NetworkInterfaceMetrics>, String>,
        gpu: Result<Vec<GpuUtilizationEntry>, String>,
        temperatures: Result<Vec<TemperatureEntry>, String>,
    ) -> LiveCollector {
        LiveCollector::with_monitors(
            DiskMonitor::new(Arc::new(FixedDiskSource(disks))),
            NetworkMonitor::new(Arc::new(FixedNetworkSource(network))),
            GpuLiveMonitor::new(Arc::new(FixedGpuSource(gpu))),
            Arc::new(TemperatureMonitor::new(Arc::new(FixedTemperatureSource(
                temperatures,
            )))),
        )
    }

    #[test]
    fn live_collector_fills_all_monitoring_sections_each_tick() {
        let mut live = collector(
            Ok(vec![disk()]),
            Ok(vec![network()]),
            Ok(vec![GpuUtilizationEntry {
                utilization: Some(33.3),
            }]),
            Ok(vec![temperature()]),
        );
        let first = live.collect(111);
        assert_eq!(first.timestamp, 111);
        assert_eq!(first.disks, vec![disk()]);
        assert_eq!(first.network, vec![network()]);
        assert_eq!(first.gpu, vec![GpuUtilizationEntry { utilization: None }]);
        assert_eq!(first.temperatures, vec![temperature()]);

        let second = live.collect(222);
        assert_eq!(second.timestamp, 222);
        assert_eq!(
            second.gpu,
            vec![GpuUtilizationEntry {
                utilization: Some(33.3)
            }]
        );
    }

    #[test]
    fn section_failures_degrade_without_failing_the_tick() {
        let mut live = collector(
            Err("disk failed".to_owned()),
            Err("network failed".to_owned()),
            Err("gpu failed".to_owned()),
            Err("temperature failed".to_owned()),
        );
        let snapshot = live.collect(1);
        assert_eq!(snapshot.timestamp, 1);
        assert!(snapshot.disks.is_empty());
        assert!(snapshot.network.is_empty());
        assert_eq!(snapshot.gpu, unavailable_gpu_util());
        assert!(snapshot.temperatures.is_empty());
        let second = live.collect(2);
        assert_eq!(second.gpu, unavailable_gpu_util());
    }
}
