use crate::*;
use serde::{Deserialize, Serialize};

#[async_trait::async_trait]
pub trait PickemStep: Send + Sync {
    /// `forecast`: the bot's forecaster, when it opted into the forecaster
    /// Pick'em (#74); `None` for every other bot.
    #[allow(clippy::too_many_arguments)]
    async fn tick(
        &self,
        platform: &dyn LeaguePlatform,
        token: &str,
        bot: &BotProfile,
        league: i64,
        now: Instant,
        audit: &Audit,
        forecast: Option<crate::adapters::pickem::PickemForecast<'_>>,
    ) -> Result<Vec<StageFailure>>;
}

/// A Stage whose Pick'em step failed; the step went on with the next Stage.
/// (A `TemporalLeakError` is not one: it ends the step.)
#[derive(Debug)]
pub struct StageFailure {
    pub stage: u8,
    pub error: Box<dyn std::error::Error + Send + Sync>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairwiseProbability {
    pub first: i64,
    pub second: i64,
    pub map: f64,
}

/// Injectable uniform random source for Monte-Carlo Stage simulation.
pub trait RandomSource: Send {
    fn next_u64(&mut self) -> u64;

    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

/// Deterministic Xoshiro256++ PRNG initialised from a 64-bit seed via SplitMix64.
#[derive(Clone, Debug)]
pub struct SeededRng {
    state: [u64; 4],
}

impl SeededRng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut next_splitmix = || {
            z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        };
        Self {
            state: [
                next_splitmix(),
                next_splitmix(),
                next_splitmix(),
                next_splitmix(),
            ],
        }
    }
}

impl RandomSource for SeededRng {
    fn next_u64(&mut self) -> u64 {
        let result = self.state[0]
            .wrapping_add(self.state[3])
            .rotate_left(23)
            .wrapping_add(self.state[0]);
        let t = self.state[1] << 17;
        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }
}

/// P(`first` beats `second`) in a series of `format` (#74): the forecaster's
/// probability, or the anchor's in its place (`anchor`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeriesProbability {
    pub first: i64,
    pub second: i64,
    pub format: Format,
    pub p: f64,
    pub anchor: bool,
}

/// What a forecaster Pick'em maximises over the 3-0 / 0-3 / advance slots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickemStrategy {
    /// Strategy B: the simulated chance of at least five correct picks.
    #[default]
    AtLeastFive,
    /// Strategy A: the simulated expected number of correct picks.
    ExpectedPoints,
}

/// How a forecaster Pick'em is solved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForecastPlan {
    pub strategy: PickemStrategy,
    pub runs: usize,
}

/// What the simulation gave for the submitted Swiss slip.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SwissForecast {
    pub strategy: PickemStrategy,
    pub runs: usize,
    pub expected_points: f64,
    pub p_at_least_five: f64,
}

/// A solved Pick'em: the payload, and for a forecaster Swiss Stage what the
/// simulation says of it.
#[derive(Clone, Debug, PartialEq)]
pub struct SolvedPickem {
    pub payload: serde_json::Value,
    pub forecast: Option<SwissForecast>,
}

/// #28 implements the deterministic solver and its League-level scheduling adapter.
pub trait PickemSolver: Send + Sync {
    fn solve(
        &self,
        stage: &AsOf<serde_json::Value>,
        ratings: &[AsOf<PairwiseProbability>],
        cutoff: Instant,
    ) -> Result<Option<serde_json::Value>>;

    /// A Pick'em from the forecaster's series probabilities (#74). `ratings`
    /// (the anchor's) still give the seed order. A solver without a forecaster
    /// path answers as `solve`.
    fn solve_forecast(
        &self,
        stage: &AsOf<serde_json::Value>,
        ratings: &[AsOf<PairwiseProbability>],
        series: &[AsOf<SeriesProbability>],
        plan: ForecastPlan,
        cutoff: Instant,
    ) -> Result<Option<SolvedPickem>> {
        let _ = (series, plan);
        Ok(self
            .solve(stage, ratings, cutoff)?
            .map(|payload| SolvedPickem {
                payload,
                forecast: None,
            }))
    }
}
