use std::sync::{Arc, Mutex};

use crate::ipc::rate_limit::{RATE_LIMIT_MAX_REQUESTS, RATE_LIMIT_WINDOW_MS, RateLimiter};
use crate::monitoring::collector::LiveCollector;
use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource, system_logical_cores};
use crate::monitoring::gpu_info::{GpuInfoMonitor, WindowsGpuInfoSource};
use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::process_monitor::{ProcessMonitor, WindowsProcessSource};
use crate::monitoring::system_info::{SystemInfoMonitor, WindowsSystemInfoSource};
use crate::monitoring::temperature::{TemperatureMonitor, WindowsTemperatureSource};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::system::process_termination::{ProcessTerminator, WindowsProcessBackend};
use crate::util::logger::Logger;

struct Monitors {
    system_info: Arc<SystemInfoMonitor>,
    cpu_info: Arc<CpuInfoMonitor>,
    gpu_info: Arc<GpuInfoMonitor>,
    temperature: Arc<TemperatureMonitor>,
    process_monitor: Arc<ProcessMonitor>,
    process_terminator: Arc<ProcessTerminator>,
}

pub struct AppState {
    logger: Arc<Logger>,
    rate_limiter: Mutex<RateLimiter>,
    system_info_monitor: Arc<SystemInfoMonitor>,
    cpu_info_monitor: Arc<CpuInfoMonitor>,
    gpu_info_monitor: Arc<GpuInfoMonitor>,
    temperature_monitor: Arc<TemperatureMonitor>,
    process_monitor: Arc<ProcessMonitor>,
    process_terminator: Arc<ProcessTerminator>,
    pdh_worker: Arc<PdhWorker>,
}

impl AppState {
    pub fn new(logger: Arc<Logger>) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let (gpu_info, temperature) = Self::windows_gpu_monitors(&wmi_worker, &logger);
        let (process_monitor, process_terminator) = Self::process_services(&wmi_worker, &logger);
        let monitors = Monitors {
            system_info: Arc::new(SystemInfoMonitor::new(Arc::new(
                WindowsSystemInfoSource::new(wmi_worker, Arc::clone(&logger)),
            ))),
            cpu_info: Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource))),
            gpu_info,
            temperature,
            process_monitor,
            process_terminator,
        };
        Self::assemble(logger, monitors, Arc::new(PdhWorker::new()))
    }

    pub fn with_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
    ) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let (gpu_info, temperature) = Self::windows_gpu_monitors(&wmi_worker, &logger);
        let (process_monitor, process_terminator) = Self::process_services(&wmi_worker, &logger);
        let monitors = Monitors {
            system_info: system_info_monitor,
            cpu_info: cpu_info_monitor,
            gpu_info,
            temperature,
            process_monitor,
            process_terminator,
        };
        Self::assemble(logger, monitors, Arc::new(PdhWorker::new()))
    }

    pub fn with_all_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
        gpu_info_monitor: Arc<GpuInfoMonitor>,
        temperature_monitor: Arc<TemperatureMonitor>,
    ) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let (process_monitor, process_terminator) = Self::process_services(&wmi_worker, &logger);
        let monitors = Monitors {
            system_info: system_info_monitor,
            cpu_info: cpu_info_monitor,
            gpu_info: gpu_info_monitor,
            temperature: temperature_monitor,
            process_monitor,
            process_terminator,
        };
        Self::assemble(logger, monitors, Arc::new(PdhWorker::new()))
    }

    pub fn with_process_terminator(mut self, terminator: Arc<ProcessTerminator>) -> Self {
        self.process_terminator = terminator;
        self
    }

    fn windows_gpu_monitors(
        wmi_worker: &Arc<WmiWorker>,
        logger: &Arc<Logger>,
    ) -> (Arc<GpuInfoMonitor>, Arc<TemperatureMonitor>) {
        let gpu_info = Arc::new(GpuInfoMonitor::new(Arc::new(WindowsGpuInfoSource::new(
            Arc::clone(wmi_worker),
            Arc::clone(logger),
        ))));
        let temperature = Arc::new(TemperatureMonitor::new(Arc::new(
            WindowsTemperatureSource::new(Arc::clone(wmi_worker), Arc::clone(logger)),
        )));
        (gpu_info, temperature)
    }

    fn process_services(
        wmi_worker: &Arc<WmiWorker>,
        logger: &Arc<Logger>,
    ) -> (Arc<ProcessMonitor>, Arc<ProcessTerminator>) {
        let monitor = Arc::new(ProcessMonitor::new(
            Arc::new(WindowsProcessSource::new(
                Arc::clone(wmi_worker),
                Arc::clone(logger),
            )),
            system_logical_cores(),
        ));
        let terminator = Arc::new(ProcessTerminator::new(
            Arc::new(WindowsProcessBackend::new(Arc::clone(wmi_worker))),
            Arc::clone(logger),
        ));
        (monitor, terminator)
    }

    fn assemble(logger: Arc<Logger>, monitors: Monitors, pdh_worker: Arc<PdhWorker>) -> Self {
        Self {
            logger,
            rate_limiter: Mutex::new(RateLimiter::new(
                RATE_LIMIT_MAX_REQUESTS,
                RATE_LIMIT_WINDOW_MS,
            )),
            system_info_monitor: monitors.system_info,
            cpu_info_monitor: monitors.cpu_info,
            gpu_info_monitor: monitors.gpu_info,
            temperature_monitor: monitors.temperature,
            process_monitor: monitors.process_monitor,
            process_terminator: monitors.process_terminator,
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

    pub fn process_monitor_arc(&self) -> Arc<ProcessMonitor> {
        Arc::clone(&self.process_monitor)
    }

    pub fn process_terminator(&self) -> &ProcessTerminator {
        &self.process_terminator
    }

    pub fn live_collector(&self) -> LiveCollector {
        LiveCollector::with_shared(
            Arc::clone(&self.logger),
            Arc::clone(&self.pdh_worker),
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
