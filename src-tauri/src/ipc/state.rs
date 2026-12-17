use std::sync::{Arc, Mutex};

use crate::ipc::rate_limit::{RATE_LIMIT_MAX_REQUESTS, RATE_LIMIT_WINDOW_MS, RateLimiter};
use crate::monitoring::cache::CachedMonitor;
use crate::monitoring::collector::LiveCollector;
use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource, system_logical_cores};
use crate::monitoring::gpu_info::{GpuInfoMonitor, gpu_info_source};
use crate::monitoring::pdh_worker::PdhWorker;
use crate::monitoring::process_monitor::{ProcessMonitor, process_source};
use crate::monitoring::system_info::{SystemInfoMonitor, system_info_source};
use crate::monitoring::temperature::{TemperatureMonitor, temperature_source};
use crate::monitoring::wmi_worker::WmiWorker;
use crate::system::process_termination::{ProcessTerminator, WindowsProcessBackend};
use crate::util::logger::Logger;

struct Services {
    system_info: Arc<SystemInfoMonitor>,
    cpu_info: Arc<CpuInfoMonitor>,
    gpu_info: Arc<GpuInfoMonitor>,
    temperature: Arc<TemperatureMonitor>,
    process_monitor: Arc<ProcessMonitor>,
    process_terminator: Arc<ProcessTerminator>,
}

impl Services {
    fn new(logger: &Arc<Logger>) -> Self {
        let wmi_worker = Arc::new(WmiWorker::new());
        let process_monitor = Arc::new(ProcessMonitor::new(
            Arc::new(process_source(Arc::clone(&wmi_worker), Arc::clone(logger))),
            system_logical_cores(),
        ));
        let process_terminator = Arc::new(ProcessTerminator::new(
            Arc::new(WindowsProcessBackend::new(Arc::clone(&wmi_worker))),
            Arc::clone(logger),
        ));
        Self {
            system_info: Arc::new(CachedMonitor::new(Arc::new(system_info_source(
                Arc::clone(&wmi_worker),
                Arc::clone(logger),
            )))),
            cpu_info: Arc::new(CachedMonitor::new(Arc::new(WindowsCpuInfoSource))),
            gpu_info: Arc::new(CachedMonitor::new(Arc::new(gpu_info_source(
                Arc::clone(&wmi_worker),
                Arc::clone(logger),
            )))),
            temperature: Arc::new(TemperatureMonitor::new(Arc::new(temperature_source(
                wmi_worker,
                Arc::clone(logger),
            )))),
            process_monitor,
            process_terminator,
        }
    }
}

pub struct AppState {
    logger: Arc<Logger>,
    rate_limiter: Mutex<RateLimiter>,
    services: Services,
    pdh_worker: Arc<PdhWorker>,
}

macro_rules! service_accessors {
    ($($name:ident => $field:ident : $ty:ty),* $(,)?) => {
        $(
            pub fn $name(&self) -> Arc<$ty> {
                Arc::clone(&self.services.$field)
            }
        )*
    };
}

impl AppState {
    pub fn new(logger: Arc<Logger>) -> Self {
        let services = Services::new(&logger);
        Self::assemble(logger, services, Arc::new(PdhWorker::new()))
    }

    pub fn with_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
    ) -> Self {
        let mut services = Services::new(&logger);
        services.system_info = system_info_monitor;
        services.cpu_info = cpu_info_monitor;
        Self::assemble(logger, services, Arc::new(PdhWorker::new()))
    }

    pub fn with_all_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
        gpu_info_monitor: Arc<GpuInfoMonitor>,
        temperature_monitor: Arc<TemperatureMonitor>,
    ) -> Self {
        let mut services = Services::new(&logger);
        services.system_info = system_info_monitor;
        services.cpu_info = cpu_info_monitor;
        services.gpu_info = gpu_info_monitor;
        services.temperature = temperature_monitor;
        Self::assemble(logger, services, Arc::new(PdhWorker::new()))
    }

    pub fn with_process_terminator(mut self, terminator: Arc<ProcessTerminator>) -> Self {
        self.services.process_terminator = terminator;
        self
    }

    fn assemble(logger: Arc<Logger>, services: Services, pdh_worker: Arc<PdhWorker>) -> Self {
        Self {
            logger,
            rate_limiter: Mutex::new(RateLimiter::new(
                RATE_LIMIT_MAX_REQUESTS,
                RATE_LIMIT_WINDOW_MS,
            )),
            services,
            pdh_worker,
        }
    }

    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    pub fn logger_arc(&self) -> Arc<Logger> {
        Arc::clone(&self.logger)
    }

    service_accessors! {
        system_info_monitor_arc => system_info: SystemInfoMonitor,
        cpu_info_monitor_arc => cpu_info: CpuInfoMonitor,
        gpu_info_monitor_arc => gpu_info: GpuInfoMonitor,
        temperature_monitor_arc => temperature: TemperatureMonitor,
        process_monitor_arc => process_monitor: ProcessMonitor,
    }

    pub fn process_terminator(&self) -> &ProcessTerminator {
        &self.services.process_terminator
    }

    pub fn live_collector(&self) -> LiveCollector {
        LiveCollector::with_shared(
            Arc::clone(&self.logger),
            Arc::clone(&self.pdh_worker),
            Arc::clone(&self.services.temperature),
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
