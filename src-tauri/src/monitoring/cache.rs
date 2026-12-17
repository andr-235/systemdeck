use std::sync::Mutex;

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
}

impl<T: Clone> Default for CachedSource<T> {
    fn default() -> Self {
        Self::new()
    }
}
