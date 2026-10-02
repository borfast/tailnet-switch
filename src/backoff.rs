//! Exponential backoff for stream reconnects, capped at 60 seconds.

use std::time::Duration;

pub struct Backoff {
    current_secs: u64,
}

impl Backoff {
    pub fn new() -> Self {
        Backoff { current_secs: 0 }
    }

    /// Returns the next backoff duration: starts at 1s, doubles, caps at 60s.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Duration {
        self.current_secs = match self.current_secs {
            0 => 1,
            secs => (secs * 2).min(60),
        };
        Duration::from_secs(self.current_secs)
    }

    /// Resets the backoff so the next `next()` call returns 1 second again.
    pub fn reset(&mut self) {
        self.current_secs = 0;
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_sequence() {
        let mut backoff = Backoff::new();
        let expected = [1, 2, 4, 8, 16, 32, 60, 60];
        for secs in expected {
            assert_eq!(backoff.next(), Duration::from_secs(secs));
        }
    }

    #[test]
    fn backoff_reset() {
        let mut backoff = Backoff::new();
        backoff.next();
        backoff.next();
        backoff.reset();
        assert_eq!(backoff.next(), Duration::from_secs(1));
    }
}
