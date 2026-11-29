//! Pick'em with the calibrated forecaster (#74, spec #67), opt-in per bot.
//!
//! The Pick'em step asks the bot's [`LiveForecaster::pairwise`] for every
//! pairing of the 16 Swiss teams at the Stage cutoff, in each format the
//! Stage is played in (Bo1 for the opening and middle rounds, Bo3 for the
//! advancement and elimination Matches, or Bo3 throughout, as the Stage view
//! says). A pairing the forecaster cannot predict takes the anchor's
//! probability (the default profile's: opening market line or Valve rating)
//! and is marked. The solver then simulates the Stage 200,000 times on every
//! CPU core with the default path's pairing rules (Buchholz, seed, Valve's
//! rematch-avoiding tables; seeds from the anchor, as in the research) and
//! picks the slip by strategy B: the highest simulated chance of at least
//! five correct picks, by `kbml.pickem_check.search` (best-improving swaps of
//! two teams' roles, from the expected-points slip and two random ones, first
//! on half the runs, then on all of them).
//!
//! When no pairing has a forecast (no model file, no feature store, ...), the
//! Pick'em is the default profile's, and the Rationale says why.

use super::swiss::{
    OUT_OTHER, SeriesMatrix, SwissSetup, format_index, optimal_swiss_assignment, payload,
    series_win_prob,
};
use crate::forecaster::live::{Fallback, FeatureSource, LiveForecaster};
use crate::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const TEAMS: usize = 16;
/// Correct picks the strategy B slip aims for.
pub const TARGET: u8 = 5;
pub const DEFAULT_RUNS: usize = 200_000;
/// Runs per random stream: the outcome of a run depends on the seed and its
/// chunk only, so the result is the same on any number of threads.
const CHUNK: usize = 4_096;

/// A bot's opt-in (`pickem_forecast` in the sidecar config, by bot key; the
/// bot must run the `Forecaster` policy).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickemForecastConfig {
    #[serde(default)]
    pub strategy: PickemStrategy,
    #[serde(default = "default_runs")]
    pub runs: usize,
}

fn default_runs() -> usize {
    DEFAULT_RUNS
}

impl Default for PickemForecastConfig {
    fn default() -> Self {
        Self {
            strategy: PickemStrategy::default(),
            runs: DEFAULT_RUNS,
        }
    }
}

impl PickemForecastConfig {
    pub fn check(&self) -> Result<()> {
        if !(1_000..=2_000_000).contains(&self.runs) {
            return Err(format!("pickem_forecast runs {} is not in 1000..=2000000", self.runs).into());
        }
        Ok(())
    }

    pub fn plan(&self) -> ForecastPlan {
        ForecastPlan {
            strategy: self.strategy,
            runs: self.runs,
        }
    }
}

/// What the Pick'em step gets for a bot that opted in.
#[derive(Clone, Copy)]
pub struct PickemForecast<'a> {
    pub forecaster: &'a LiveForecaster,
    pub store: &'a dyn FeatureSource,
    pub config: PickemForecastConfig,
}

/// The pairwise probabilities of a Stage: every pairing in every format it is
/// played in, the forecaster's or (marked) the anchor's.
#[derive(Clone, Debug)]
pub struct StageMatrix {
    pub cells: Vec<SeriesProbability>,
    /// Pairings (of 120) with at least one format from the anchor.
    pub anchored: Vec<[i64; 2]>,
    pub pairs: usize,
    /// Why, each distinct reason once, in the order met.
    pub reasons: Vec<Fallback>,
}

impl StageMatrix {
    /// Whether the forecaster gave any probability at all.
    pub fn forecasted(&self) -> bool {
        self.cells.iter().any(|c| !c.anchor)
    }
}

/// Threads that compute forecasts: each holds its own copy of the history.
const FORECAST_THREADS: usize = 4;

/// P(a beats b) in `format` for every pairing of `teams` as
/// [`LiveForecaster::pairwise`] gives it at `cutoff` (its request, the
/// store's rows, `forecast_rows`); `anchor_map(a, b)` (the anchor's map
/// probability) where the forecaster has none.
///
/// By the [`FeatureStore`](crate::forecaster_features::store::FeatureStore)
/// contract the history prefix (results, HLTV records, ranking weeks, rank
/// badges) depends on the cutoff alone, which all 240 requests share; only
/// the market, VRS and page rows are the request's. So one history is kept,
/// each request's own rows are swapped into a copy of it, and the forecasts
/// are computed on [`FORECAST_THREADS`] threads (a copy each: the history is
/// hundreds of MB of parsed rows, so one copy per core would not fit).
pub async fn build_matrix(
    forecaster: &LiveForecaster,
    store: &dyn FeatureSource,
    teams: &[Team],
    formats: &[Format],
    anchor_map: &(dyn Fn(i64, i64) -> f64 + Sync),
    cutoff: Instant,
) -> StageMatrix {
    use crate::forecaster_features::store::FeatureRows;
    let mut teams = teams.to_vec();
    teams.sort_by_key(|t| t.id);
    let mut wanted = Vec::new();
    for i in 0..teams.len() {
        for j in (i + 1)..teams.len() {
            for &format in formats {
                wanted.push((i, j, format));
            }
        }
    }
    let requests: Vec<_> = wanted
        .iter()
        .map(|&(i, j, format)| forecaster.pairwise_request([&teams[i].name, &teams[j].name], format, cutoff))
        .collect();

    // The request's own rows, or why there are none.
    type Own = (
        Vec<crate::forecaster_features::store::Observation<f64>>,
        Vec<crate::forecaster_features::store::Observation<crate::forecaster_features::store::VrsEstimate>>,
        Vec<crate::forecaster_features::store::Observation<crate::forecaster_features::store::PageFacts>>,
    );
    let mut history: Option<FeatureRows> = None;
    let mut own: Vec<std::result::Result<Own, Fallback>> = Vec::with_capacity(requests.len());
    for request in &requests {
        if let Some(why) = forecaster.unavailable() {
            own.push(Err(why.clone()));
            continue;
        }
        match store.rows(request).await {
            Ok(mut rows) => {
                let parts = (
                    std::mem::take(&mut rows.market),
                    std::mem::take(&mut rows.vrs),
                    std::mem::take(&mut rows.pages),
                );
                if history.is_none() {
                    history = Some(rows);
                }
                own.push(Ok(parts));
            }
            Err(e) => own.push(Err(Fallback::MissingInputs(format!("feature store: {e}")))),
        }
    }

    let mut forecasts: Vec<Option<crate::forecaster::live::Forecast>> = vec![None; requests.len()];
    let mut work: Vec<(usize, Own)> = Vec::new();
    for (k, got) in own.into_iter().enumerate() {
        match got {
            Ok(parts) => work.push((k, parts)),
            Err(why) => forecasts[k] = Some(Err(why)),
        }
    }
    if let Some(history) = &history {
        let lanes = FORECAST_THREADS.min(threads()).max(1);
        let mut shares: Vec<Vec<(usize, Own)>> = (0..lanes).map(|_| Vec::new()).collect();
        for (n, item) in work.into_iter().enumerate() {
            shares[n % lanes].push(item);
        }
        let requests = &requests;
        let done: Vec<Vec<(usize, crate::forecaster::live::Forecast)>> = cpu_bound(|| std::thread::scope(|scope| {
            let handles: Vec<_> = shares
                .into_iter()
                .map(|share| {
                    scope.spawn(move || {
                        let mut rows = history.clone();
                        share
                            .into_iter()
                            .map(|(k, (market, vrs, pages))| {
                                rows.market = market;
                                rows.vrs = vrs;
                                rows.pages = pages;
                                (k, forecaster.forecast_rows(&requests[k], &rows))
                            })
                            .collect()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("a forecast thread panicked"))
                .collect()
        }));
        for (k, forecast) in done.into_iter().flatten() {
            forecasts[k] = Some(forecast);
        }
    }
    let forecasts = forecasts.into_iter().map(|f| f.expect("every request has a forecast or a reason"));

    let mut cells = Vec::with_capacity(wanted.len());
    let mut anchored: Vec<[i64; 2]> = Vec::new();
    let mut reasons: Vec<Fallback> = Vec::new();
    for (&(i, j, format), forecast) in wanted.iter().zip(forecasts) {
        let (a, b) = (&teams[i], &teams[j]);
        let (p, anchor) = match forecast {
            Ok(p) => (p, false),
            Err(why) => {
                if !reasons.contains(&why) {
                    reasons.push(why);
                }
                (series_win_prob(format, anchor_map(a.id, b.id)), true)
            }
        };
        if anchor && anchored.last() != Some(&[a.id, b.id]) {
            anchored.push([a.id, b.id]);
        }
        cells.push(SeriesProbability {
            first: a.id,
            second: b.id,
            format,
            p,
            anchor,
        });
    }
    StageMatrix {
        cells,
        anchored,
        pairs: teams.len() * teams.len().saturating_sub(1) / 2,
        reasons,
    }
}

/// The formats a Swiss Stage view is played in, Bo1 first (`None` when it is
/// not a 16-team Swiss Stage).
pub fn stage_formats(
    stage: &Value,
    ratings: &[AsOf<PairwiseProbability>],
    cutoff: Instant,
) -> Result<Option<Vec<Format>>> {
    Ok(SwissSetup::from_stage(stage, ratings, cutoff)?.map(|s| s.formats_used()))
}

/// Simulated finishes of a Swiss Stage (`kbml.pickem_check`'s codes per team:
/// 0 = 3-0, 1 = 0-3, 2 = 3-1 or 3-2, 3 = eliminated otherwise), teams in the
/// Stage view's order.
pub struct SwissOutcomes {
    pub team_ids: [i64; TEAMS],
    pub outcomes: Vec<[u8; TEAMS]>,
}

impl SwissOutcomes {
    /// P(3-0), P(0-3), P(advance with a loss) per team.
    pub fn marginals(&self) -> [[f64; TEAMS]; 3] {
        marginals(&self.outcomes)
    }
}

fn marginals(outcomes: &[[u8; TEAMS]]) -> [[f64; TEAMS]; 3] {
    let mut counts = [[0_u64; TEAMS]; 3];
    for run in outcomes {
        for (t, &o) in run.iter().enumerate() {
            if o != OUT_OTHER {
                counts[o as usize][t] += 1;
            }
        }
    }
    let inv = 1.0 / outcomes.len().max(1) as f64;
    counts.map(|c| c.map(|n| n as f64 * inv))
}

fn series_matrix(
    setup: &SwissSetup,
    series: &[AsOf<SeriesProbability>],
    cutoff: Instant,
) -> Result<SeriesMatrix> {
    let mut probs = SeriesMatrix::from_map(&setup.map_prob);
    for cell in series {
        let c = cell.at(cutoff)?;
        if let (Some(a), Some(b)) = (setup.index_of(c.first), setup.index_of(c.second))
            && a != b
        {
            let p = c.p.clamp(0.0, 1.0);
            probs.0[format_index(c.format)][a][b] = p;
            probs.0[format_index(c.format)][b][a] = 1.0 - p;
        }
    }
    Ok(probs)
}

/// Runs CPU-bound work (the matrix's forecasts, the 200k-run simulation) off
/// the async workers when the runtime has several (`block_in_place` is
/// refused on a current-thread runtime, where it simply runs).
pub(crate) fn cpu_bound<T>(work: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        _ => work(),
    }
}

fn chunk_rng(seed: u64, chunk: usize) -> SeededRng {
    SeededRng::new(seed ^ (chunk as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

fn simulate_many(setup: &SwissSetup, probs: &SeriesMatrix, runs: usize, seed: u64) -> Vec<[u8; TEAMS]> {
    let mut out = vec![[OUT_OTHER; TEAMS]; runs];
    let threads = threads();
    // Each thread's chunks of runs, by chunk index.
    type Lane<'a> = Vec<(usize, &'a mut [[u8; TEAMS]])>;
    let mut lanes: Vec<Lane<'_>> = (0..threads).map(|_| Vec::new()).collect();
    for (k, chunk) in out.chunks_mut(CHUNK).enumerate() {
        lanes[k % threads].push((k, chunk));
    }
    std::thread::scope(|scope| {
        for lane in lanes {
            scope.spawn(move || {
                for (k, chunk) in lane {
                    let mut rng = chunk_rng(seed, k);
                    for run in chunk.iter_mut() {
                        *run = setup.simulate(probs, &mut rng);
                    }
                }
            });
        }
    });
    out
}

/// `runs` simulated Stages of `stage` with the series probabilities
/// `series` (the anchor's `ratings` elsewhere and for the seed order), on
/// every core; the same for a given `seed` on any number of threads.
pub fn simulate_swiss(
    stage: &AsOf<Value>,
    ratings: &[AsOf<PairwiseProbability>],
    series: &[AsOf<SeriesProbability>],
    runs: usize,
    seed: u64,
    cutoff: Instant,
) -> Result<Option<SwissOutcomes>> {
    let stage = stage.at(cutoff)?;
    let Some(setup) = SwissSetup::from_stage(stage, ratings, cutoff)? else {
        return Ok(None);
    };
    let probs = series_matrix(&setup, series, cutoff)?;
    Ok(Some(SwissOutcomes {
        team_ids: setup.team_ids,
        outcomes: simulate_many(&setup, &probs, runs.max(1), seed),
    }))
}

/// Roles per team: 0 = 3-0, 1 = 0-3, 2 = advance, 3 = unpicked.
pub type Roles = [u8; TEAMS];
const UNPICKED: u8 = 3;

/// The slip with the most expected correct picks (strategy A).
fn expected_points_slip(outcomes: &[[u8; TEAMS]]) -> Roles {
    let [p30, p03, padv] = marginals(outcomes);
    let (three_nil, zero_three, advance) = optimal_swiss_assignment(&p30, &p03, &padv);
    let mut roles = [UNPICKED; TEAMS];
    for (role, picks) in [three_nil, zero_three, advance].into_iter().enumerate() {
        for t in picks {
            roles[t] = role as u8;
        }
    }
    roles
}

fn scores(outcomes: &[[u8; TEAMS]], roles: &Roles, into: &mut Vec<u8>) {
    into.clear();
    into.extend(outcomes.iter().map(|run| {
        (0..TEAMS)
            .filter(|&t| roles[t] != UNPICKED && run[t] == roles[t])
            .count() as u8
    }));
}

fn bits(n: usize, f: impl Fn(usize) -> bool) -> Vec<u64> {
    let mut out = vec![0_u64; n.div_ceil(64)];
    for r in (0..n).filter(|&r| f(r)) {
        out[r / 64] |= 1 << (r % 64);
    }
    out
}

/// The slip with the most runs scoring at least [`TARGET`], by
/// best-improving swaps of two teams' roles from each start (a port of
/// `kbml.pickem_check.search`). A swap changes a run's score by -2 to +2, so
/// only runs scoring 3 to 6 can cross the threshold; every move raises the
/// count, so the search ends.
fn search(outcomes: &[[u8; TEAMS]], starts: &[Roles]) -> Roles {
    let n = outcomes.len();
    let words = n.div_ceil(64);
    let zero = vec![0_u64; words];
    let hits: Vec<[Vec<u64>; 3]> = (0..TEAMS)
        .map(|t| std::array::from_fn(|k| bits(n, |r| outcomes[r][t] == k as u8)))
        .collect();
    let hit = |t: usize, k: u8| -> &[u64] {
        if k == UNPICKED { &zero } else { &hits[t][k as usize] }
    };
    let mut visited = HashSet::new();
    let mut best: Option<(usize, Roles)> = None;
    let mut score = Vec::with_capacity(n);
    for &initial in starts {
        let mut roles = initial;
        while visited.insert(roles) {
            scores(outcomes, &roles, &mut score);
            let value = score.iter().filter(|&&s| s >= TARGET).count();
            if best.is_none_or(|(v, _)| value > v) {
                best = Some((value, roles));
            }
            let [s3, s4, s5, s6] = [3, 4, 5, 6].map(|k| bits(n, |r| score[r] == k));
            let (mut gain, mut chosen) = (0_i64, None);
            for a in 0..TEAMS {
                for b in (a + 1)..TEAMS {
                    let (i, j) = (roles[a], roles[b]);
                    if i == j {
                        continue;
                    }
                    let (add_a, add_b, rem_a, rem_b) = (hit(a, j), hit(b, i), hit(a, i), hit(b, j));
                    let mut delta = 0_i64;
                    for w in 0..words {
                        let up = (add_a[w] & !rem_b[w]) | (add_b[w] & !rem_a[w]);
                        let down = (rem_a[w] & !add_b[w]) | (rem_b[w] & !add_a[w]);
                        let better = (s3[w] & add_a[w] & add_b[w]) | (s4[w] & up);
                        let worse = (s6[w] & rem_a[w] & rem_b[w]) | (s5[w] & down);
                        delta += i64::from(better.count_ones()) - i64::from(worse.count_ones());
                    }
                    if delta > gain {
                        gain = delta;
                        chosen = Some((a, b));
                    }
                }
            }
            let Some((a, b)) = chosen else { break };
            roles.swap(a, b);
        }
    }
    best.map_or(starts[0], |(_, roles)| roles)
}

fn permuted(roles: &Roles, rng: &mut dyn RandomSource) -> Roles {
    let mut out = *roles;
    for i in (1..TEAMS).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        out.swap(i, j);
    }
    out
}

/// The slip of `strategy` on simulated outcomes, as
/// `kbml.pickem_check.evaluate_strategy` chooses it.
pub fn choose_slip(outcomes: &[[u8; TEAMS]], strategy: PickemStrategy, seed: u64) -> Roles {
    let all = expected_points_slip(outcomes);
    if strategy == PickemStrategy::ExpectedPoints {
        return all;
    }
    let small = &outcomes[..outcomes.len() / 2];
    let a_small = expected_points_slip(small);
    let mut rng = SeededRng::new(seed ^ 0x5eed_0074);
    let starts = [permuted(&a_small, &mut rng), permuted(&a_small, &mut rng)];
    let b_small = search(small, &[a_small, starts[0], starts[1]]);
    search(outcomes, &[b_small, all, starts[0], starts[1]])
}

/// Mean correct picks and the share of runs with at least [`TARGET`].
pub fn slip_value(outcomes: &[[u8; TEAMS]], roles: &Roles) -> (f64, f64) {
    let mut score = Vec::new();
    scores(outcomes, roles, &mut score);
    let n = score.len().max(1) as f64;
    let total: u64 = score.iter().map(|&s| u64::from(s)).sum();
    let hit = score.iter().filter(|&&s| s >= TARGET).count();
    (total as f64 / n, hit as f64 / n)
}

/// The forecaster path of the solver: simulate, choose the slip, pay it out
/// as a Pick'em payload.
pub(crate) fn solve_swiss_forecast(
    stage: &AsOf<Value>,
    ratings: &[AsOf<PairwiseProbability>],
    series: &[AsOf<SeriesProbability>],
    plan: ForecastPlan,
    cutoff: Instant,
    seed: u64,
) -> Result<Option<SolvedPickem>> {
    let started = std::time::Instant::now();
    let Some(sim) = simulate_swiss(stage, ratings, series, plan.runs, seed, cutoff)? else {
        return Ok(None);
    };
    let simulated = started.elapsed();
    let roles = choose_slip(&sim.outcomes, plan.strategy, seed);
    let (expected_points, p_at_least_five) = slip_value(&sim.outcomes, &roles);
    let [p30, p03, padv] = sim.marginals();
    let picks: [Vec<usize>; 3] =
        std::array::from_fn(|role| (0..TEAMS).filter(|&t| roles[t] == role as u8).collect());
    tracing::info!(
        runs = plan.runs,
        threads = threads(),
        simulate_ms = simulated.as_millis() as u64,
        total_ms = started.elapsed().as_millis() as u64,
        "forecaster Pick'em solved"
    );
    Ok(Some(SolvedPickem {
        payload: payload(&sim.team_ids, [&p30, &p03, &padv], picks),
        forecast: Some(SwissForecast {
            strategy: plan.strategy,
            runs: plan.runs,
            expected_points,
            p_at_least_five,
        }),
    }))
}

fn percent(p: f64) -> [String; 2] {
    let s = format!("{:.1}%", p * 100.0);
    let comma = s.replace('.', ",");
    [s, comma]
}

/// The Rationale of a forecaster Pick'em (en, ru, uk), kept in the audit
/// beside the payload.
pub fn rationale(
    forecaster: &LiveForecaster,
    matrix: &StageMatrix,
    forecast: Option<&SwissForecast>,
) -> Value {
    let label = forecaster.label();
    let (k, n) = (matrix.anchored.len(), matrix.pairs);
    let reasons_en: Vec<String> = matrix.reasons.iter().map(ToString::to_string).collect();
    let fact = json!({
        "forecaster": forecaster.identity,
        "pairs": n,
        "anchor_pairs": k,
        "anchored": matrix.anchored,
        "fallback": reasons_en,
    });
    let summary = match forecast {
        Some(f) => {
            let [p5, p5c] = percent(f.p_at_least_five);
            let exp = format!("{:.2}", f.expected_points);
            let expc = exp.replace('.', ",");
            let runs = f.runs;
            let (goal_en, goal_ru, goal_uk) = match f.strategy {
                PickemStrategy::AtLeastFive => (
                    "the highest chance of at least 5 correct picks",
                    "максимальный шанс угадать не меньше 5",
                    "найбільший шанс вгадати щонайменше 5",
                ),
                PickemStrategy::ExpectedPoints => (
                    "the most correct picks on average",
                    "наибольшее среднее число угаданных",
                    "найбільшу середню кількість вгаданих",
                ),
            };
            let anchor_en = match (k, reasons_en.first()) {
                (0, _) | (_, None) => "No pairing fell back to the anchor.".to_owned(),
                (k, Some(why)) => format!("{k} of {n} pairings fell back to the anchor ({why})."),
            };
            json!({
                "en": format!("Pick'em from the calibrated forecaster {label}: the slip with {goal_en} over {runs} simulated Stages (P(≥5 correct) {p5}, {exp} correct expected). {anchor_en}"),
                "ru": format!("Pick'em по калиброванному прогнозу {label}: выбор с расчётом на {goal_ru} по {runs} симуляциям Стадии (P(≥5 верных) {p5c}, в среднем {expc} верных). Базовая оценка вместо прогноза: {k} из {n} пар."),
                "uk": format!("Pick'em за каліброваним прогнозом {label}: вибір з розрахунком на {goal_uk} за {runs} симуляціями Стадії (P(≥5 правильних) {p5c}, у середньому {expc} правильних). Базова оцінка замість прогнозу: {k} з {n} пар."),
            })
        }
        None => {
            let (en, ru, uk) = match matrix.reasons.first() {
                Some(why) => {
                    let [en, ru, uk] = why.localized();
                    (format!("{en}: {}", why.detail()), ru.to_owned(), uk.to_owned())
                }
                None => ("no pairing".to_owned(), "нет пар".to_owned(), "немає пар".to_owned()),
            };
            json!({
                "en": format!("No forecast from {label} ({en}): all {n} pairings fell back to the anchor, and the Pick'em is the default profile's."),
                "ru": format!("Нет прогноза {label} ({ru}): все {n} пар по базовой оценке, Pick'em как у профиля по умолчанию."),
                "uk": format!("Немає прогнозу {label} ({uk}): усі {n} пар за базовою оцінкою, Pick'em як у профілю за замовчуванням."),
            })
        }
    };
    let mut out = json!({ "summary": summary });
    if let Some(f) = forecast {
        out["strategy"] = json!(f.strategy);
        out["runs"] = json!(f.runs);
        out["p_at_least_five"] = json!(f.p_at_least_five);
        out["expected_points"] = json!(f.expected_points);
    }
    if let (Some(o), Some(fact)) = (out.as_object_mut(), fact.as_object()) {
        o.extend(fact.clone());
    }
    out
}

/// A digest of the matrix for the refresh rule: a changed forecast is a
/// changed input.
pub(crate) fn matrix_digest(matrix: &StageMatrix) -> String {
    let mut quantised: Vec<(i64, i64, usize, i64, bool)> = matrix
        .cells
        .iter()
        .map(|c| {
            (
                c.first,
                c.second,
                format_index(c.format),
                (c.p.clamp(0.0, 1.0) * 1_000_000.0).round() as i64,
                c.anchor,
            )
        })
        .collect();
    quantised.sort_unstable();
    crate::digest(json!(quantised).to_string().as_bytes())
}

/// The anchor's map probability for a pairing from the step's ratings (0.5
/// when unrated).
pub(crate) fn anchor_lookup(
    ratings: &[AsOf<PairwiseProbability>],
    cutoff: Instant,
) -> Result<HashMap<(i64, i64), f64>> {
    let mut out = HashMap::new();
    for rating in ratings {
        let r = rating.at(cutoff)?;
        out.insert((r.first, r.second), r.map);
        out.insert((r.second, r.first), 1.0 - r.map);
    }
    Ok(out)
}
