use std::collections::{HashMap, VecDeque};

pub const RATE_LIMIT_MAX_REQUESTS: usize = 20;
pub const RATE_LIMIT_WINDOW_MS: u64 = 1000;

#[derive(Debug)]
pub struct RateLimiter {
    max_requests: usize,
    window_ms: u64,
    hits: HashMap<String, VecDeque<u64>>,
}

impl RateLimiter {
    pub fn new(max_requests: usize, window_ms: u64) -> Self {
        Self {
            max_requests,
            window_ms,
            hits: HashMap::new(),
        }
    }

    pub fn allow(&mut self, command: &str, now_ms: u64) -> bool {
        let window_ms = self.window_ms;
        let hits = self.hits.entry(command.to_owned()).or_default();
        while let Some(&timestamp) = hits.front() {
            if now_ms.saturating_sub(timestamp) < window_ms {
                break;
            }
            hits.pop_front();
        }
        hits.push_back(now_ms);
        hits.len() <= self.max_requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_allows_twenty_requests_per_second_per_command() {
        let mut limiter = RateLimiter::new(20, 1000);
        for _ in 0..20 {
            assert!(limiter.allow("ping", 0));
        }
        assert!(!limiter.allow("ping", 500));
        assert!(limiter.allow("cpu_info", 500));
        assert!(limiter.allow("ping", 1000));
    }
}
