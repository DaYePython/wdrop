use std::collections::HashMap;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60);
const REQUESTS: usize = 60;
const EXPORTS: usize = 10;

#[derive(Clone, Copy)]
struct Entry {
    time: Instant,
    exporting: bool,
}

#[derive(Default)]
pub(crate) struct RateLimiter {
    entries: HashMap<String, Vec<Entry>>,
}

impl RateLimiter {
    pub fn retry_after(&mut self, key: &str, exporting: bool, now: Instant) -> Option<u64> {
        let current = |entry: &Entry| now.saturating_duration_since(entry.time) < WINDOW;
        self.entries
            .retain(|_, values| values.last().is_some_and(current));
        let recent = self.entries.entry(key.to_owned()).or_default();
        recent.retain(current);
        if recent.len() >= REQUESTS {
            return recent
                .first()
                .map(|oldest| seconds_until(oldest.time + WINDOW, now));
        }
        if exporting {
            let exports: Vec<_> = recent
                .iter()
                .filter(|entry| entry.exporting)
                .copied()
                .collect();
            if exports.len() >= EXPORTS {
                return exports
                    .first()
                    .map(|oldest| seconds_until(oldest.time + WINDOW, now));
            }
        }
        recent.push(Entry {
            time: now,
            exporting,
        });
        None
    }
}

fn seconds_until(deadline: Instant, now: Instant) -> u64 {
    deadline
        .checked_duration_since(now)
        .map_or(1, |duration| duration.as_secs() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_agent_limits_expire_and_do_not_block_another_agent() {
        let mut limiter = RateLimiter::default();
        let base = Instant::now();

        for _ in 0..10 {
            assert_eq!(limiter.retry_after("agent-a", true, base), None);
        }
        // 11th export within 60s hits the 10-export cap
        assert!(limiter.retry_after("agent-a", true, base).is_some());
        // Non-export requests for agent-a still succeed up to 60 total
        for _ in 10..60 {
            assert_eq!(limiter.retry_after("agent-a", false, base), None);
        }
        // 61st total request for agent-a is rate-limited
        assert_eq!(limiter.retry_after("agent-a", false, base), Some(61));
        assert_eq!(
            limiter.retry_after("agent-a", false, base + Duration::from_millis(1500)),
            Some(59)
        );
        // Another agent is unaffected
        assert_eq!(limiter.retry_after("agent-b", true, base), None);
        assert_eq!(
            limiter.retry_after("agent-a", true, base + Duration::from_secs(60)),
            None
        );
    }
}
