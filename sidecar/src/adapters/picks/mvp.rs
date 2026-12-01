//! The MVP suggestion: the player with the best point-in-time form on the
//! predicted winner (research `SCORE_MVP.md` (b′), branch
//! `Kulunchick/ml-score-mvp`: MVP = highest series rating; the rule "best
//! prior-rated player on the predicted winner" hits 24.8% top-1 and 50.1%
//! top-3, the fitted model 26.0% / 52.9%).
//!
//! As the research (`kbml/mvp.py`):
//! - *candidates*: the team's five in its previous HLTV record visible
//!   before the cutoff (no five there: no lineup data);
//! - *form*: the decayed series rating, every earlier series of the player
//!   weighted `0.5^(age days / 120)` (age from the series start to the
//!   cutoff), shrunk to a prior of 1.0 with weight 2; the date-stable decayed
//!   ADR (prior 75, weight 2) breaks ties, then the lower player id;
//! - *visibility*: a record is read once its linked Match finished
//!   (`finished_at`), an unlinked one 12 h after its start.
//!
//! Only HLTV match records of the feature store are read.
use crate::forecaster_features::store::Timestamp;
use crate::team_names::team_key;
use serde::Serialize;
use serde_json::Value;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;

pub const HALF_LIFE_DAYS: f64 = 120.0;
const DAY: f64 = 86_400_000_000.0;
/// When an HLTV record not linked to a finished Match counts as known.
pub const UNLINKED_FINISH: Timestamp = 12 * 3_600_000_000;
const PRIOR_WEIGHT: f64 = 2.0;
const RATING_PRIOR: f64 = 1.0;
const ADR_PRIOR: f64 = 75.0;
/// How many players the suggestion lists.
pub const TOP: usize = 3;

/// One player's series statistics in a record.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerStats {
    pub player_id: i64,
    pub nickname: Option<String>,
    pub rating: Option<f64>,
    pub adr: Option<f64>,
}

/// One team of a record: its `team_key` and players.
#[derive(Debug, Clone, PartialEq)]
pub struct TeamStats {
    pub key: String,
    pub players: Vec<PlayerStats>,
}

/// An HLTV match record as the MVP form reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordStats {
    pub hltv_match_id: i64,
    pub started_at: Timestamp,
    /// From when the record may be read.
    pub visible_from: Timestamp,
    pub teams: [TeamStats; 2],
}

/// A candidate's point-in-time form.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlayerForm {
    pub player_id: i64,
    /// The newest nickname the records give, else `#<id>`.
    pub nickname: String,
    /// Decayed series rating.
    pub rating: f64,
    /// Decayed series ADR (the tie-break).
    pub adr: f64,
    /// Earlier series of the player that the form reads.
    pub series: usize,
}

/// The suggestion for one team.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MvpSuggestion {
    /// The predicted winner it is for.
    pub team: String,
    /// `ok`, or `no_lineup_data` when the store has no five for the team.
    pub status: &'static str,
    /// The HLTV record the five come from, and its start.
    pub lineup_hltv_match_id: Option<i64>,
    pub lineup_started_at: Option<Timestamp>,
    /// The best [`TOP`] candidates, best first (the suggestion is the first).
    pub top: Vec<PlayerForm>,
}

/// The records visible at one cutoff, with each player's appearances.
pub struct FormBook {
    cutoff: Timestamp,
    records: Vec<RecordStats>,
    /// Player id -> (index in `records`, index of the team) of every appearance.
    appearances: HashMap<i64, Vec<(usize, usize)>>,
}

impl FormBook {
    /// The book of `records` as of `cutoff`: only records visible strictly
    /// before it, oldest first.
    pub fn new(records: Vec<RecordStats>, cutoff: Timestamp) -> Self {
        let mut records: Vec<_> = records
            .into_iter()
            .filter(|r| r.visible_from < cutoff)
            .collect();
        records.sort_by_key(|r| (r.visible_from, r.hltv_match_id));
        let mut appearances: HashMap<i64, Vec<(usize, usize)>> = HashMap::new();
        for (i, r) in records.iter().enumerate() {
            for (side, team) in r.teams.iter().enumerate() {
                for p in &team.players {
                    appearances.entry(p.player_id).or_default().push((i, side));
                }
            }
        }
        Self {
            cutoff,
            records,
            appearances,
        }
    }

    /// Reads the HLTV records of the feature store visible before `cutoff`.
    pub async fn load(db: &SqlitePool, cutoff: Timestamp) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT hltv_match_id, team_a_key, team_b_key, team_a_id, team_b_id, started_at,
                    coalesce(finished_at, started_at + ?1) AS visible_from,
                    json_extract(details, '$.overall') AS overall
             FROM fs_hltv_records
             WHERE coalesce(finished_at, started_at + ?1) < ?2",
        )
        .bind(UNLINKED_FINISH)
        .bind(cutoff)
        .fetch_all(db)
        .await?;
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let overall: Option<String> = row.get("overall");
            let Some(overall) = overall.and_then(|o| serde_json::from_str::<Value>(&o).ok()) else {
                continue;
            };
            let keys: [String; 2] = [row.get("team_a_key"), row.get("team_b_key")];
            let ids: [Option<i64>; 2] = [row.get("team_a_id"), row.get("team_b_id")];
            records.push(RecordStats {
                hltv_match_id: row.get("hltv_match_id"),
                started_at: row.get("started_at"),
                visible_from: row.get("visible_from"),
                teams: sides(&overall, &keys, &ids),
            });
        }
        Ok(Self::new(records, cutoff))
    }

    /// Whether `player_id` appears in at least one visible record with a
    /// finite series rating.
    pub fn has_form(&self, player_id: i64) -> bool {
        self.appearances.get(&player_id).is_some_and(|seen| {
            seen.iter().any(|&(i, side)| {
                self.records[i].teams[side]
                    .players
                    .iter()
                    .any(|p| p.player_id == player_id && p.rating.is_some_and(f64::is_finite))
            })
        })
    }

    /// The best-form player among `player_ids`, or `None` when none of them
    /// has visible form.
    pub fn best_of(&self, player_ids: &[i64]) -> Option<PlayerForm> {
        player_ids
            .iter()
            .copied()
            .filter(|&id| self.has_form(id))
            .map(|id| self.form(id))
            .max_by(|a, b| {
                a.rating
                    .total_cmp(&b.rating)
                    .then(a.adr.total_cmp(&b.adr))
                    .then(b.player_id.cmp(&a.player_id))
            })
    }

    /// The team's five in its newest visible record, ranked by form; `None`
    /// when the team has no record, or that record does not list five.
    pub fn lineup(&self, key: &str) -> Option<(&RecordStats, Vec<PlayerForm>)> {
        let (record, side) = self.records.iter().rev().find_map(|r| {
            r.teams
                .iter()
                .position(|t| t.key == key)
                .map(|side| (r, side))
        })?;
        let players = &record.teams[side].players;
        if players.len() != 5 {
            return None;
        }
        let mut ranked: Vec<_> = players.iter().map(|p| self.form(p.player_id)).collect();
        ranked.sort_by(|a, b| {
            b.rating
                .total_cmp(&a.rating)
                .then(b.adr.total_cmp(&a.adr))
                .then(a.player_id.cmp(&b.player_id))
        });
        Some((record, ranked))
    }

    /// The player's decayed rating and ADR at the cutoff.
    pub fn form(&self, player_id: i64) -> PlayerForm {
        let mut rating = (0.0, 0.0);
        let mut adr = (0.0, 0.0);
        let mut nickname = None;
        let empty = vec![];
        let seen = self.appearances.get(&player_id).unwrap_or(&empty);
        for &(i, side) in seen {
            let r = &self.records[i];
            let Some(p) = r.teams[side]
                .players
                .iter()
                .find(|p| p.player_id == player_id)
            else {
                continue;
            };
            let age = (self.cutoff - r.started_at).max(0) as f64 / DAY;
            let w = 0.5_f64.powf(age / HALF_LIFE_DAYS);
            if let Some(x) = p.rating.filter(|x| x.is_finite()) {
                rating.0 += w * x;
                rating.1 += w;
            }
            if let Some(x) = p.adr.filter(|x| x.is_finite()) {
                adr.0 += w * x;
                adr.1 += w;
            }
            if p.nickname.is_some() {
                nickname = p.nickname.clone();
            }
        }
        let decayed = |(sum, weight): (f64, f64), prior: f64| {
            (sum + PRIOR_WEIGHT * prior) / (weight + PRIOR_WEIGHT)
        };
        PlayerForm {
            player_id,
            nickname: nickname.unwrap_or_else(|| format!("#{player_id}")),
            rating: decayed(rating, RATING_PRIOR),
            adr: decayed(adr, ADR_PRIOR),
            series: seen.len(),
        }
    }

    /// The suggestion for `team` (its display name) by `team_key`.
    pub fn suggest(&self, team: &str) -> MvpSuggestion {
        match self.lineup(&team_key(team)) {
            Some((record, ranked)) => MvpSuggestion {
                team: team.to_owned(),
                status: "ok",
                lineup_hltv_match_id: Some(record.hltv_match_id),
                lineup_started_at: Some(record.started_at),
                top: ranked.into_iter().take(TOP).collect(),
            },
            None => MvpSuggestion {
                team: team.to_owned(),
                status: "no_lineup_data",
                lineup_hltv_match_id: None,
                lineup_started_at: None,
                top: vec![],
            },
        }
    }
}

/// The record's two teams from its overall statistics (`details.overall`),
/// in record order: matched by HLTV team id, else by name key, else by
/// position.
fn sides(overall: &Value, keys: &[String; 2], ids: &[Option<i64>; 2]) -> [TeamStats; 2] {
    let mut out = [0, 1].map(|i| TeamStats {
        key: keys[i].clone(),
        players: vec![],
    });
    let teams = overall.as_array().cloned().unwrap_or_default();
    for (position, t) in teams.iter().enumerate().take(2) {
        let id = t["team_id"].as_i64();
        let key = t["team_name"].as_str().map(team_key);
        let side = (0..2)
            .find(|&i| id.is_some() && id == ids[i])
            .or_else(|| (0..2).find(|&i| key.as_deref() == Some(keys[i].as_str())))
            .unwrap_or(position);
        out[side].players = t["players"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                Some(PlayerStats {
                    player_id: p["player_id"].as_i64()?,
                    nickname: p["nickname"].as_str().map(str::to_owned),
                    rating: p["rating"].as_f64(),
                    adr: p["adr"].as_f64(),
                })
            })
            .collect();
    }
    out
}
