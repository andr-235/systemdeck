use std::sync::{Arc, Mutex};

use crate::ipc::rate_limit::{RATE_LIMIT_MAX_REQUESTS, RATE_LIMIT_WINDOW_MS, RateLimiter};
use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource};
use crate::monitoring::system_info::{SystemInfoMonitor, WindowsSystemInfoSource};
use crate::util::logger::Logger;

pub struct AppState {
    logger: Arc<Logger>,
    rate_limiter: Mutex<RateLimiter>,
    system_info_monitor: Arc<SystemInfoMonitor>,
    cpu_info_monitor: Arc<CpuInfoMonitor>,
}

impl AppState {
    pub fn new(logger: Arc<Logger>) -> Self {
        let system_info_monitor = Arc::new(SystemInfoMonitor::new(Arc::new(
            WindowsSystemInfoSource::new(Arc::clone(&logger)),
        )));
        let cpu_info_monitor = Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource)));
        Self::with_monitors(logger, system_info_monitor, cpu_info_monitor)
    }

    pub fn with_monitors(
        logger: Arc<Logger>,
        system_info_monitor: Arc<SystemInfoMonitor>,
        cpu_info_monitor: Arc<CpuInfoMonitor>,
    ) -> Self {
        Self {
            logger,
            rate_limiter: Mutex::new(RateLimiter::new(
                RATE_LIMIT_MAX_REQUESTS,
                RATE_LIMIT_WINDOW_MS,
            )),
            system_info_monitor,
            cpu_info_monitor,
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
