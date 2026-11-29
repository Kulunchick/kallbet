//! The daily request budget: a count per UTC day, charged before each HTTP
//! request (redirect hops included).

use chrono::{DateTime, Utc};

/// Default daily UTC HTTP request cap authorized by the operator.
pub const DEFAULT_DAILY_BUDGET: u32 = 400;

/// The budget's key: the UTC date, `YYYY-MM-DD`.
pub fn utc_day(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyBudget {
    pub limit: u32,
}

impl DailyBudget {
    /// One more request fits when fewer than `limit` were spent today.
    pub fn has_room(&self, spent_today: u32) -> bool {
        spent_today < self.limit
    }
}

impl Default for DailyBudget {
    fn default() -> Self {
        Self {
            limit: DEFAULT_DAILY_BUDGET,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn day_is_utc_and_room_is_strict() {
        let late = Utc.with_ymd_and_hms(2026, 11, 29, 23, 59, 59).unwrap();
        assert_eq!(utc_day(late), "2026-11-29");
        assert_eq!(utc_day(late + chrono::Duration::seconds(1)), "2026-11-30");
        let b = DailyBudget { limit: 2 };
        assert!(b.has_room(1));
        assert!(!b.has_room(2));
        assert!(!DailyBudget { limit: 0 }.has_room(0));
    }
}
