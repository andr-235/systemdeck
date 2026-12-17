pub use crate::util::time::Clock as CleanerClock;
pub use crate::util::time::SystemClock as SystemCleanerClock;

pub trait CleanerIdGenerator: Send + Sync {
    fn next_id(&self) -> String;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UuidGenerator;

impl CleanerIdGenerator for UuidGenerator {
    fn next_id(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
}
