use std::sync::{Arc, Mutex};

use crate::ipc::rate_limit::{RATE_LIMIT_MAX_REQUESTS, RATE_LIMIT_WINDOW_MS, RateLimiter};
use crate::monitoring::collector::LiveCollector;
use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource};
use crate::monitoring::disk::{DiskMonitor, WindowsDiskVolumeSource};
use crate::monitoring::gpu::{
    GpuInfoMonitor, GpuLiveMonitor, PdhGpuUtilSource, WindowsGpuInfoSource,
};
use crate::monitoring::network::{NetworkMonitor, PdhNetworkSource};
use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::system_info::{SystemInfoMonitor, WindowsSystemInfoSource};
use crate::monitoring::temperature::{TemperatureMonitor, WindowsTemperatureSource};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::util::logger::Logger;

pub struct AppState {
    logger: Arc<Logger>,
    rate_limiter: Mutex<RateLimiter>,
    system_info_monitor: Arc<SystemInfoMonitor>,
    cpu_info_monitor: Arc<CpuInfoMonitor>,
    gpu_info_monitor: Arc<GpuInfoMonitor>,
    temperature_monitor: Arc<TemperatureMonitor>,
    pdh_worker: Arc<PdhWorker>,
}

impl AppState {
    pub fn new(logger: Arc<Logger>) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let system_info_monitor = Arc::new(SystemInfoMonitor::new(Arc::new(
            WindowsSystemInfoSource::new(Arc::clone(&wmi_worker), Arc::clone(&logger)),
        )));
        let gpu_info_monitor = Arc::new(GpuInfoMonitor::new(Arc::new(WindowsGpuInfoSource::new(
            Arc::clone(&wmi_worker),
            Arc::clone(&logger),
        ))));
        let temperature_monitor = Arc::new(TemperatureMonitor::new(Arc::new(
            WindowsTemperatureSource::new(wmi_worker, Arc::clone(&logger)),
        )));
        let cpu_info_monitor = Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource)));
        Self::assemble(
            logger,
            system_info_monitor,
            cpu_info_monitor,
            gpu_info_monitor,
            temperature_monitor,
            Arc::new(PdhWorker::new()),
        )
    }

    pub fn with_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
    ) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let gpu_info_monitor = Arc::new(GpuInfoMonitor::new(Arc::new(WindowsGpuInfoSource::new(
            Arc::clone(&wmi_worker),
            Arc::clone(&logger),
        ))));
        let temperature_monitor = Arc::new(TemperatureMonitor::new(Arc::new(
            WindowsTemperatureSource::new(wmi_worker, Arc::clone(&logger)),
        )));
        Self::assemble(
            logger,
            system_info_monitor,
            cpu_info_monitor,
            gpu_info_monitor,
            temperature_monitor,
            Arc::new(PdhWorker::new()),
        )
    }

    pub fn with_all_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
        gpu_info_monitor: Arc<GpuInfoMonitor>,
        temperature_monitor: Arc<TemperatureMonitor>,
    ) -> Self {
        Self::assemble(
            logger,
            system_info_monitor,
            cpu_info_monitor,
            gpu_info_monitor,
            temperature_monitor,
            Arc::new(PdhWorker::new()),
        )
    }

    fn assemble(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
        gpu_info_monitor: Arc<GpuInfoMonitor>,
        temperature_monitor: Arc<TemperatureMonitor>,
        pdh_worker: Arc<PdhWorker>,
    ) -> Self {
        Self {
            logger,
            rate_limiter: Mutex::new(RateLimiter::new(
                RATE_LIMIT_MAX_REQUESTS,
                RATE_LIMIT_WINDOW_MS,
            )),
            system_info_monitor,
            cpu_info_monitor,
            gpu_info_monitor,
            temperature_monitor,
            pdh_worker,
        }
    }

    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    pub fn logger_arc(&self) -> Arc<Logger> {
        Arc::clone(&self.logger)
    }

    pub fn system_info_monitor(&self) -> &SystemInfoMonitor {
        &self.system_info_monitor
    }

    pub fn system_info_monitor_arc(&self) -> Arc<SystemInfoMonitor> {
        Arc::clone(&self.system_info_monitor)
    }

    pub fn cpu_info_monitor(&self) -> &CpuInfoMonitor {
        &self.cpu_info_monitor
    }

    pub fn cpu_info_monitor_arc(&self) -> Arc<CpuInfoMonitor> {
        Arc::clone(&self.cpu_info_monitor)
    }

    pub fn gpu_info_monitor(&self) -> &GpuInfoMonitor {
        &self.gpu_info_monitor
    }

    pub fn gpu_info_monitor_arc(&self) -> Arc<GpuInfoMonitor> {
        Arc::clone(&self.gpu_info_monitor)
    }

    pub fn temperature_monitor_arc(&self) -> Arc<TemperatureMonitor> {
        Arc::clone(&self.temperature_monitor)
    }

    pub fn live_collector(&self) -> LiveCollector {
        let logger = Arc::clone(&self.logger);
        let pdh_worker = Arc::clone(&self.pdh_worker);
        LiveCollector::with_monitors(
            DiskMonitor::new(Arc::new(WindowsDiskVolumeSource)),
            NetworkMonitor::new(Arc::new(PdhNetworkSource::new(
                Arc::clone(&pdh_worker),
                Arc::clone(&logger),
            ))),
            GpuLiveMonitor::new(Arc::new(PdhGpuUtilSource::new(pdh_worker, logger))),
            Arc::clone(&self.temperature_monitor),
        )
    }

    pub(crate) fn allow_request(&self, command: &str) -> bool {
        let mut limiter = self
            .rate_limiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        limiter.allow(command, system_now_ms())
    }
}

fn system_now_ms() -> u64 {
    crate::util::time::now_epoch_ms()
}
