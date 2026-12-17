use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::cleaner::contracts::CleanupProgressEvent;
use crate::cleaner::progress::CleanupEventSink;
use crate::cleaner::recycle_bin::{RecycleShell, RecycleVolumeState};
use crate::cleaner::system_roots::Env;
use crate::cleaner::walker::{CleanerDirEntry, CleanerFileStat, CleanerFs};

pub fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

pub struct EmptyRecycleShell;

impl RecycleShell for EmptyRecycleShell {
    fn list_volumes(&self) -> Result<Vec<String>, String> {
        Ok(vec!["C:\\".to_owned()])
    }

    fn query(&self, _volume_root: &str) -> RecycleVolumeState {
        RecycleVolumeState::Ok {
            size_bytes: 0,
            item_count: 0,
        }
    }

    fn clear(&self, _volume_root: &str) -> Result<(), String> {
        Ok(())
    }
}

pub struct FakeCleanerFs {
    pub dirs: HashMap<String, io::Result<Vec<CleanerDirEntry>>>,
    pub stats: HashMap<String, io::Result<CleanerFileStat>>,
}

impl CleanerFs for FakeCleanerFs {
    fn read_dir(&self, path: &str) -> io::Result<Vec<CleanerDirEntry>> {
        match self.dirs.get(path) {
            Some(result) => crate::util::test_support::clone_io(result),
            None => Err(io::Error::from_raw_os_error(2)),
        }
    }

    fn stat(&self, path: &str) -> io::Result<CleanerFileStat> {
        match self.stats.get(path) {
            Some(result) => crate::util::test_support::clone_io(result),
            None => Err(io::Error::from_raw_os_error(2)),
        }
    }
}

pub fn dir(name: &str) -> CleanerDirEntry {
    CleanerDirEntry {
        name: name.to_owned(),
        is_directory: true,
        is_file: false,
        is_symlink: false,
        is_reparse_point: false,
    }
}

pub fn file(name: &str) -> CleanerDirEntry {
    CleanerDirEntry {
        name: name.to_owned(),
        is_directory: false,
        is_file: true,
        is_symlink: false,
        is_reparse_point: false,
    }
}

pub fn stat(size: u64, mtime_ms: f64) -> CleanerFileStat {
    CleanerFileStat {
        size_bytes: size,
        mtime_ms,
        is_file: true,
        is_reparse_point: false,
    }
}

pub struct RecordingSink {
    events: Mutex<Vec<CleanupProgressEvent>>,
    fail: AtomicBool,
}

impl RecordingSink {
    pub fn new(fail: bool) -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
            fail: AtomicBool::new(fail),
        })
    }

    pub fn events(&self) -> Vec<CleanupProgressEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }
}

impl CleanupEventSink for RecordingSink {
    fn send(&self, event: &CleanupProgressEvent) -> Result<(), String> {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        events.push(event.clone());
        if self.fail.load(Ordering::SeqCst) {
            Err("push failed".to_owned())
        } else {
            Ok(())
        }
    }
}
