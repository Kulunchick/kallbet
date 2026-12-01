use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub type Instant = DateTime<Utc>;
pub type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;
/// How long before its Scheduled Start a Match Hard Locks (GLOSSARY.md): the
/// last moment a Bot User may write its Prediction, and every cutoff's cap.
pub const HARD_LOCK_LEAD: chrono::Duration = chrono::Duration::minutes(15);
/// How long before its Scheduled Start the PreLock pass opens (T-25..15).
pub const PRE_LOCK_LEAD: chrono::Duration = chrono::Duration::minutes(25);
/// A Match's Hard Lock by the schedule (an earlier actual start or a
/// cancellation locks it too; the server enforces those).
pub fn hard_lock(scheduled_start: Instant) -> Instant {
    scheduled_start - HARD_LOCK_LEAD
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Bo1,
    Bo3,
    Bo5,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Team {
    pub id: i64,
    pub name: String,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Match {
    pub event_id: i64,
    pub id: i64,
    pub team_a: Team,
    pub team_b: Team,
    pub format: Format,
    pub scheduled_start: Option<Instant>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Signal {
    pub map: f64,
    pub series: f64,
}
#[derive(Clone, Serialize)]
pub struct Dossier {
    pub game: Match,
    pub signal: Option<Signal>,
    pub market: Option<f64>,
    pub context: Vec<Value>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Tier {
    Draft,
    PreLock,
}
impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Draft => "Draft",
            Self::PreLock => "PreLock",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct MatchLineups {
    pub team_a: Vec<i64>,
    pub team_b: Vec<i64>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Prediction {
    pub team_id: i64,
    #[serde(default)]
    pub score: Option<Score>,
    #[serde(default)]
    pub mvp_player_id: Option<i64>,
    pub rationale: Value,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Score {
    pub team_a: u8,
    pub team_b: u8,
}
