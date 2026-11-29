//! Pacing: a minimum interval between two requests of one connection, and at
//! most `concurrency` connections (aggregate rate `concurrency / interval`).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::time::Duration;

/// Default spacing between two requests of one connection.
pub const DEFAULT_MIN_INTERVAL_SECS: u64 = 9;
/// The smallest spacing allowed for requests to the real HLTV.
pub const REMOTE_MIN_INTERVAL_SECS: u64 = 4;
/// Default number of concurrent connections.
pub const DEFAULT_CONCURRENCY: usize = 1;

/// How the guard waits. Tests record the waits instead of sleeping.
#[async_trait]
pub trait Pause: Send + Sync {
    async fn sleep(&self, duration: Duration);
}

pub struct TokioPause;

#[async_trait]
impl Pause for TokioPause {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// How long a connection whose last request started at `last` must wait at
/// `now`; `None` when it may send at once.
pub fn wait_before_next(
    last: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    min_interval: Duration,
) -> Option<Duration> {
    let elapsed = (now - last?).to_std().unwrap_or(Duration::ZERO);
    (elapsed < min_interval).then(|| min_interval - elapsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn waits_only_inside_the_interval() {
        let t0 = Utc.with_ymd_and_hms(2026, 11, 29, 12, 0, 0).unwrap();
        let nine = Duration::from_secs(9);
        assert_eq!(wait_before_next(None, t0, nine), None);
        assert_eq!(wait_before_next(Some(t0), t0, nine), Some(nine));
        assert_eq!(
            wait_before_next(Some(t0), t0 + chrono::Duration::seconds(4), nine),
            Some(Duration::from_secs(5))
        );
        assert_eq!(wait_before_next(Some(t0), t0 + chrono::Duration::seconds(9), nine), None);
        // A clock that went backwards waits the full interval, never less.
        assert_eq!(
            wait_before_next(Some(t0), t0 - chrono::Duration::seconds(5), nine),
            Some(nine)
        );
    }
}
