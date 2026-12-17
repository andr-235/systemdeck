use crate::monitoring::cpu::CpuMonitor;
use crate::monitoring::memory::MemoryMonitor;
use crate::monitoring::snapshot::LiveSnapshot;

pub struct LiveCollector {
    cpu: CpuMonitor,
    memory: MemoryMonitor,
}

impl LiveCollector {
    pub fn new() -> Self {
        Self {
            cpu: CpuMonitor::new(),
            memory: MemoryMonitor::new(),
        }
    }

    pub fn collect(&mut self, timestamp: u64) -> LiveSnapshot {
        LiveSnapshot {
            timestamp,
            cpu: self.cpu.get_live(),
            memory: self.memory.read(),
            disks: Vec::new(),
            network: Vec::new(),
            gpu: Vec::new(),
            temperatures: Vec::new(),
        }
    }
}

impl Default for LiveCollector {
    fn default() -> Self {
        Self::new()
    }
}
