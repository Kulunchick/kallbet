//! "Where to pick": the forecaster's own view of the upcoming Matches, for
//! the operator (`kallbet-ai forecast`, `scripts/kallbet-picks.ps1`).
//!
//! For each PandaScore upcoming Match of the feature store
//! (`fs_upcoming_matches`, both teams known, start after the cutoff) it gives
//! P(team A wins) from the newest valid models ([`LiveForecaster`], loaded as
//! the live bot loads them) at cutoff = now, the pick, whether it is a near
//! coin flip, the most likely exact score ([`score`]) and the MVP suggestion
//! ([`mvp`]). The request is the Pick'em hook's ([`LiveForecaster::pairwise`]:
//! teams by `team_key`, no Match page) with the Event tier PandaScore lists
//! for the Match; when the forecaster cannot predict, the anchor (newest
//! market quote and Valve estimate in the store, blended as the live anchor)
//! decides and the reason is given.
//!
//! It reads only the feature store (`fs_*`, the Valve snapshots) and the model
//! files: never a Prediction of a League member or a bot.
pub mod cli;
pub mod mvp;
pub mod score;

use crate::adapters::debate;
use crate::adapters::feature_store::SqliteFeatureStore;
use crate::adapters::feature_store::collect::{self, PANDASCORE_UPCOMING};
use crate::adapters::feature_store::store::format_name;
use crate::forecaster::live::{Fallback, LiveForecaster};
use crate::forecaster_features::FeatureContext;
use crate::forecaster_features::store::{FeatureRequest, FeatureRows, FeatureStore, Timestamp};
use crate::{Dossier, Format, Instant, Match, Result, Signal, Team};
use serde::Serialize;
use sqlx::Row;

/// JSON schema name of [`Report`]; a breaking change bumps the number.
pub const SCHEMA: &str = "kallbet-forecast/1";
/// The catch-up rule's threshold: below it the pick is a near coin flip, where
/// a player behind the League leader may take the underdog.
pub const COIN_FLIP: f64 = 0.55;
const DAY: Timestamp = 86_400_000_000;

/// Which upcoming Matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// Starting within the next N days.
    Days(i64),
    /// Of the PandaScore serie(s) linked to this HLTV event id (the KallBet
    /// Event id), any start after the cutoff.
    Event(i64),
}

/// An upcoming Match as the store lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Upcoming {
    pub match_id: i64,
    pub serie_id: Option<i64>,
    /// The Event title of an earlier stored Match of the same serie.
    pub event: Option<String>,
    pub tier: Option<String>,
    pub teams: [String; 2],
    pub format: Option<Format>,
    pub scheduled_at: Timestamp,
    pub fetched_at: Timestamp,
}

/// The PandaScore series linked to an HLTV event: through its stored records
/// linked to finished Matches.
pub async fn series_of_event(store: &SqliteFeatureStore, event: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT m.serie_id FROM fs_hltv_records r JOIN fs_matches m ON m.match_id = r.match_id
         WHERE r.event_id = ? AND m.serie_id IS NOT NULL ORDER BY m.serie_id",
    )
    .bind(event)
    .fetch_all(store.pool())
    .await?)
}

/// The upcoming Matches of `window` starting after `cutoff`, soonest first;
/// a Match already stored as finished is left out.
pub async fn upcoming(
    store: &SqliteFeatureStore,
    window: Window,
    cutoff: Timestamp,
) -> Result<Vec<Upcoming>> {
    let series = match window {
        Window::Event(event) => {
            let series = series_of_event(store, event).await?;
            if series.is_empty() {
                return Err(format!(
                    "no stored HLTV record of event {event} is linked to a PandaScore Match yet, \
                     so its PandaScore serie is unknown; use --days"
                )
                .into());
            }
            Some(series)
        }
        Window::Days(_) => None,
    };
    let until = match window {
        Window::Days(days) => cutoff.saturating_add(days.saturating_mul(DAY)),
        Window::Event(_) => i64::MAX,
    };
    let rows = sqlx::query(
        "SELECT u.match_id, u.serie_id, u.tier, u.team_a, u.team_b, u.format, u.scheduled_at, u.fetched_at,
                (SELECT m.event FROM fs_matches m WHERE m.serie_id = u.serie_id AND m.event IS NOT NULL
                 ORDER BY m.cutoff DESC LIMIT 1) AS event
         FROM fs_upcoming_matches u
         WHERE u.scheduled_at > ?1 AND u.scheduled_at <= ?2
           AND NOT EXISTS (SELECT 1 FROM fs_matches f WHERE f.match_id = u.match_id)
         ORDER BY u.scheduled_at, u.match_id",
    )
    .bind(cutoff)
    .bind(until)
    .fetch_all(store.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| Upcoming {
            match_id: row.get("match_id"),
            serie_id: row.get("serie_id"),
            event: row.get("event"),
            tier: row.get("tier"),
            teams: [row.get("team_a"), row.get("team_b")],
            format: match row.get::<Option<String>, _>("format").as_deref() {
                Some("bo1") => Some(Format::Bo1),
                Some("bo3") => Some(Format::Bo3),
                Some("bo5") => Some(Format::Bo5),
                _ => None,
            },
            scheduled_at: row.get("scheduled_at"),
            fetched_at: row.get("fetched_at"),
        })
        .filter(|u| {
            series
                .as_ref()
                .is_none_or(|s| u.serie_id.is_some_and(|id| s.contains(&id)))
        })
        .collect())
}

/// Why the forecaster gave no probability.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FallbackOut {
    /// `missing_inputs`, `no_model_file`, `feature_order`, `invalid_model`.
    pub kind: &'static str,
    pub reason: String,
}

/// The suggested exact score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScoreOut {
    /// Maps won by team A and team B.
    pub team_a: u8,
    pub team_b: u8,
    /// The picked team's maps first, e.g. `2-0`.
    pub label: String,
    pub probability: f64,
}

/// One upcoming Match: the forecaster's view of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pick {
    pub pandascore_match_id: i64,
    pub event: Option<String>,
    pub tier: Option<String>,
    /// Scheduled start, RFC 3339 UTC.
    pub start: String,
    pub format: &'static str,
    /// False when PandaScore gave no format: the forecast assumes a Bo3.
    pub format_known: bool,
    pub team_a: String,
    pub team_b: String,
    /// P(team A wins the series), from `source`.
    pub p_team_a: Option<f64>,
    /// `forecaster`, `anchor` (the forecaster could not predict), or `none`.
    pub source: &'static str,
    pub pick: Option<String>,
    /// `a` or `b`.
    pub pick_side: Option<&'static str>,
    pub p_pick: Option<f64>,
    pub fallback: Option<FallbackOut>,
    /// max(p, 1 − p) < 0.55.
    pub near_coin_flip: Option<bool>,
    /// `None` for a Bo1, or without a probability.
    pub score: Option<ScoreOut>,
    /// On the picked team; `None` without a pick.
    pub mvp: Option<mvp::MvpSuggestion>,
    /// When PandaScore last listed the Match, RFC 3339 UTC.
    pub listed_at: String,
    /// The latest upcoming pass did not list it again (moved or cancelled?).
    pub stale: bool,
}

/// What `kallbet-ai forecast` prints as JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub schema: &'static str,
    /// The forecast instant, RFC 3339 UTC.
    pub cutoff: String,
    pub variant: &'static str,
    /// `variant/<model identities>`, or `variant/unavailable`.
    pub model: String,
    /// The training cutoff date(s) of the models in use.
    pub model_version: Option<String>,
    pub model_notes: Vec<String>,
    /// `{"days": N}` or `{"event": ID, "series": [...]}`.
    pub window: serde_json::Value,
    /// The latest PandaScore upcoming pass, RFC 3339 UTC.
    pub upcoming_listed_at: Option<String>,
    pub near_coin_flip_threshold: f64,
    pub matches: Vec<Pick>,
}

pub fn rfc3339(at: Timestamp) -> String {
    chrono::DateTime::from_timestamp_micros(at)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The live anchor from the request's own rows: the newest market quote and
/// Valve estimate, blended as `debate::base`.
fn anchor(own: &FeatureRows, request: &FeatureRequest, teams: &[String; 2]) -> Option<f64> {
    let market = own.market.last().map(|o| o.value);
    let signal = own.vrs.last().map(|o| Signal {
        map: score::map_probability(o.value.series_p, request.format),
        series: o.value.series_p,
    });
    debate::base(&Dossier {
        game: Match {
            event_id: 0,
            id: 0,
            team_a: Team {
                id: 0,
                name: teams[0].clone(),
            },
            team_b: Team {
                id: 0,
                name: teams[1].clone(),
            },
            format: request.format,
            scheduled_start: None,
        },
        signal,
        market,
        context: vec![],
    })
}

/// The view of every upcoming Match of `window` at `cutoff`.
pub async fn forecast(
    store: &SqliteFeatureStore,
    forecaster: &LiveForecaster,
    window: Window,
    cutoff: Instant,
) -> Result<Report> {
    let at = cutoff.timestamp_micros();
    let games = upcoming(store, window, at).await?;
    let requests: Vec<FeatureRequest> = games
        .iter()
        .map(|g| {
            let teams = [g.teams[0].as_str(), g.teams[1].as_str()];
            let mut request =
                forecaster.pairwise_request(teams, g.format.unwrap_or(Format::Bo3), cutoff);
            if g.tier.is_some() {
                request.tier = g.tier.clone();
            }
            request
        })
        .collect();
    let (context, own) = if requests.is_empty() {
        (None, vec![])
    } else {
        let batch = store.feature_batch(&requests).await?;
        (Some(FeatureContext::new(&batch.history, at)), batch.own)
    };
    let book = mvp::FormBook::load(store.pool(), at).await?;
    let listed = collect::state(store, PANDASCORE_UPCOMING)
        .await?
        .last_run_at;
    let mut matches = vec![];
    for ((game, request), own) in games.iter().zip(&requests).zip(&own) {
        let context = context
            .as_ref()
            .expect("a context for every non-empty batch");
        let forecast = forecaster.forecast_with(context, request, own);
        let (p, source, fallback) = match forecast {
            Ok(p) => (Some(p), "forecaster", None),
            Err(why) => {
                let p = anchor(own, request, &game.teams);
                (p, if p.is_some() { "anchor" } else { "none" }, Some(why))
            }
        };
        matches.push(pick(
            game,
            request.format,
            p,
            source,
            fallback,
            &book,
            listed,
        ));
    }
    let window = match window {
        Window::Days(days) => serde_json::json!({ "days": days }),
        Window::Event(event) => serde_json::json!({
            "event": event,
            "series": series_of_event(store, event).await?,
        }),
    };
    Ok(Report {
        schema: SCHEMA,
        cutoff: rfc3339(at),
        variant: forecaster.variant().label(),
        model: forecaster.identity(),
        model_version: forecaster.version(),
        model_notes: forecaster.notes(),
        window,
        upcoming_listed_at: listed.map(rfc3339),
        near_coin_flip_threshold: COIN_FLIP,
        matches,
    })
}

fn pick(
    game: &Upcoming,
    format: Format,
    p: Option<f64>,
    source: &'static str,
    fallback: Option<Fallback>,
    book: &mvp::FormBook,
    listed: Option<Timestamp>,
) -> Pick {
    let side = p.map(|p| if p >= 0.5 { 0 } else { 1 });
    let score = p.and_then(|p| score::suggest(p, format)).map(|s| {
        let (won, lost) = if side == Some(1) {
            (s.team_b, s.team_a)
        } else {
            (s.team_a, s.team_b)
        };
        ScoreOut {
            team_a: s.team_a,
            team_b: s.team_b,
            label: format!("{won}-{lost}"),
            probability: s.probability,
        }
    });
    Pick {
        pandascore_match_id: game.match_id,
        event: game.event.clone(),
        tier: game.tier.clone(),
        start: rfc3339(game.scheduled_at),
        format: format_name(format),
        format_known: game.format.is_some(),
        team_a: game.teams[0].clone(),
        team_b: game.teams[1].clone(),
        p_team_a: p,
        source,
        pick: side.map(|s| game.teams[s].clone()),
        pick_side: side.map(|s| ["a", "b"][s]),
        p_pick: p.map(|p| p.max(1.0 - p)),
        fallback: fallback.map(|f| FallbackOut {
            kind: f.kind(),
            reason: f.to_string(),
        }),
        near_coin_flip: p.map(|p| p.max(1.0 - p) < COIN_FLIP),
        score,
        mvp: side.map(|s| book.suggest(&game.teams[s])),
        listed_at: rfc3339(game.fetched_at),
        stale: listed.is_some_and(|l| game.fetched_at < l),
    }
}
