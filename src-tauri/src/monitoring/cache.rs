use std::sync::{Arc, Mutex};

pub trait MonitorSource<T>: Send + Sync {
    fn fetch(&self) -> Result<T, String>;
}

pub struct CachedSource<T> {
    cache: Mutex<Option<T>>,
}

impl<T: Clone> CachedSource<T> {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(None),
        }
    }

    pub fn get_or_fetch<F>(&self, fetch: F) -> Result<T, String>
    where
        F: FnOnce() -> Result<T, String>,
    {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.as_ref() {
            return Ok(cached.clone());
        }
        let info = fetch()?;
        *cache = Some(info.clone());
        Ok(info)
    }

    pub fn get_or_probe<F>(&self, probe: F) -> T
    where
        F: FnOnce() -> T,
    {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.as_ref() {
            return cached.clone();
        }
        let value = probe();
        *cache = Some(value.clone());
        value
    }
}

impl<T: Clone> Default for CachedSource<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct CachedMonitor<T> {
    source: Arc<dyn MonitorSource<T>>,
    cache: CachedSource<T>,
}

impl<T: Clone> CachedMonitor<T> {
    pub fn new(source: Arc<dyn MonitorSource<T>>) -> Self {
        Self {
            source,
            cache: CachedSource::new(),
        }
    }

    pub fn get_info(&self) -> Result<T, String> {
        self.cache.get_or_fetch(|| self.source.fetch())
    }
}

pub struct ReadMonitor<T> {
    source: Arc<dyn MonitorSource<T>>,
}

impl<T: Default> ReadMonitor<T> {
    pub fn new(source: Arc<dyn MonitorSource<T>>) -> Self {
        Self { source }
    }

    pub fn read(&self) -> T {
        self.source.fetch().unwrap_or_default()
    }
}

pub struct ProbeMonitor<T> {
    source: Arc<dyn MonitorSource<T>>,
    cache: CachedSource<T>,
}

impl<T: Clone + Default> ProbeMonitor<T> {
    pub fn new(source: Arc<dyn MonitorSource<T>>) -> Self {
        Self {
            source,
            cache: CachedSource::new(),
        }
    }

    pub fn probe(&self) -> T {
        self.cache
            .get_or_probe(|| self.source.fetch().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeSource {
        calls: AtomicUsize,
        fail_first: bool,
        always_fail: bool,
    }

    impl MonitorSource<u32> for FakeSource {
        fn fetch(&self) -> Result<u32, String> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.always_fail || (self.fail_first && call == 1) {
                return Err("unavailable".to_owned());
            }
            Ok(42)
        }
    }

    fn source(fail_first: bool, always_fail: bool) -> Arc<FakeSource> {
        Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            fail_first,
            always_fail,
        })
    }

    #[test]
    fn cached_monitor_caches_first_successful_fetch_and_does_not_cache_errors() {
        let retrying = source(true, false);
        let monitor = CachedMonitor::new(retrying.clone());
        assert_eq!(monitor.get_info().unwrap_err(), "unavailable");
        assert_eq!(monitor.get_info().unwrap(), 42);
        assert_eq!(monitor.get_info().unwrap(), 42);
        assert_eq!(retrying.calls.load(Ordering::SeqCst), 2);

        let ok = source(false, false);
        let cached = CachedMonitor::new(ok.clone());
        assert_eq!(cached.get_info().unwrap(), 42);
        assert_eq!(cached.get_info().unwrap(), 42);
        assert_eq!(ok.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn probe_monitor_caches_success_and_error() {
        let ok = source(false, false);
        let monitor = ProbeMonitor::new(ok.clone());
        assert_eq!(monitor.probe(), 42);
        assert_eq!(monitor.probe(), 42);
        assert_eq!(ok.calls.load(Ordering::SeqCst), 1);

        let failing = source(false, true);
        let failed = ProbeMonitor::new(failing.clone());
        assert_eq!(failed.probe(), 0);
        assert_eq!(failed.probe(), 0);
        assert_eq!(failing.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn read_monitor_returns_default_on_source_error() {
        let monitor = ReadMonitor::new(source(false, true));
        assert_eq!(monitor.read(), 0);
        let ok = ReadMonitor::new(source(false, false));
        assert_eq!(ok.read(), 42);
    }
}
