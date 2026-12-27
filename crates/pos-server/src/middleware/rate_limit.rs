use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_BUCKETS: usize = 4096;

#[derive(Debug)]
struct WindowEntry {
    count: u32,
    reset_at: Instant,
}

/// Thread-safe fixed-window in-memory rate limiter.
#[derive(Debug, Default)]
pub struct RateLimiter {
    buckets: Mutex<HashMap<String, WindowEntry>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Increments the counter for `(bucket, key)`.
    /// Returns `Err(retry_after_secs)` if `max_requests` within `window_secs` is exceeded.
    pub fn check(
        &self,
        bucket: &str,
        key: &str,
        max_requests: u32,
        window_secs: u64,
    ) -> Result<(), u64> {
        let now = Instant::now();
        let window = Duration::from_secs(window_secs);
        let compound = format!("{bucket}:{key}");

        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if guard.len() >= MAX_BUCKETS {
            guard.retain(|_, entry| entry.reset_at > now);
        }

        match guard.get_mut(&compound) {
            Some(entry) if entry.reset_at > now => {
                if entry.count >= max_requests {
                    let retry_after = entry
                        .reset_at
                        .saturating_duration_since(now)
                        .as_secs()
                        .max(1);
                    return Err(retry_after);
                }
                entry.count += 1;
                Ok(())
            }
            _ => {
                guard.insert(
                    compound,
                    WindowEntry {
                        count: 1,
                        reset_at: now + window,
                    },
                );
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_fixed_window_limit() {
        let limiter = RateLimiter::new();
        assert!(limiter.check("login", "127.0.0.1", 2, 60).is_ok());
        assert!(limiter.check("login", "127.0.0.1", 2, 60).is_ok());
        assert!(limiter.check("login", "127.0.0.1", 2, 60).is_err());
        assert!(limiter.check("login", "10.0.0.1", 2, 60).is_ok());
    }
}
