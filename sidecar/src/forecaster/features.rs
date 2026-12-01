//! The feature order each forecaster expects, as the research code builds it
//! (`kbml.features.SETS`: `p3_all` for lgbm-ext, `p3_rw` for logreg-ext).
//!
//! These lists are the one source of feature names and order: the feature
//! computation (`crate::forecaster_features::{P3_RW, P3_ALL}`) takes its
//! column names from them, and a model file whose feature order or
//! antisymmetric flags differ from them is refused at load, so a reordered
//! model cannot read the wrong columns silently.

/// A feature column: its name, and whether swapping the two teams negates it
/// (antisymmetric, `anti` in the research code) or leaves it unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feature {
    pub name: &'static str,
    pub antisymmetric: bool,
}

const fn anti(name: &'static str) -> Feature {
    Feature {
        name,
        antisymmetric: true,
    }
}

const fn plain(name: &'static str) -> Feature {
    Feature {
        name,
        antisymmetric: false,
    }
}

/// The names of `features`, in order (usable in a `const`).
pub const fn feature_names<const N: usize>(features: &[Feature; N]) -> [&'static str; N] {
    let mut names = [""; N];
    let mut i = 0;
    while i < N {
        names[i] = features[i].name;
        i += 1;
    }
    names
}

/// lgbm-ext (`p3_all`).
pub const LGBM_EXT_FEATURES: [Feature; 87] = [
    anti("logit_anchor"),
    anti("logit_market"),
    plain("has_market"),
    anti("logit_vrs"),
    plain("has_vrs"),
    anti("vrs_points_diff"),
    anti("elo_diff"),
    anti("elo_logit"),
    plain("elo_n_min"),
    anti("map_elo_diff"),
    anti("map_elo_series_logit"),
    anti("map_pool_diff"),
    plain("map_pool_n"),
    anti("form10_diff"),
    anti("round_diff15"),
    anti("h2h_share"),
    plain("h2h_n"),
    anti("rest_diff"),
    anti("load7_diff"),
    plain("is_lan"),
    anti("venue_form_diff"),
    plain("bo1"),
    plain("bo3"),
    plain("bo5"),
    anti("rank_diff"),
    anti("rank_log_ratio"),
    anti("rank_mom28_diff"),
    anti("rank_mom84_diff"),
    plain("has_rank"),
    anti("owf_diff"),
    anti("top20_diff"),
    anti("pm_team_share"),
    anti("pm_team_last5"),
    anti("pm_team_streak"),
    anti("pm_team_margin"),
    anti("pm_core_share"),
    anti("pm_core_last5"),
    anti("pm_core_streak"),
    anti("pm_core_margin"),
    plain("pm_n_min"),
    plain("has_past"),
    anti("hh_share"),
    anti("hh_weighted"),
    plain("hh_n"),
    anti("pl_rating_diff"),
    anti("pl_swing_diff"),
    anti("pl_eadr_diff"),
    anti("pl_min_diff"),
    anti("pl_spread_diff"),
    plain("pl_cover_min"),
    anti("mp_edge"),
    anti("mp_series_logit"),
    anti("mp_depth_diff"),
    anti("mp_player_edge"),
    plain("mp_vetoes_min"),
    anti("ct_rate_diff"),
    anti("t_rate_diff"),
    anti("ct_rating_diff"),
    anti("t_rating_diff"),
    anti("standin_diff"),
    anti("coach_sub_diff"),
    plain("any_standin"),
    anti("shared_diff"),
    anti("tenure_diff"),
    anti("igl_diff"),
    anti("igl_same_diff"),
    plain("st_elim"),
    plain("st_adv"),
    plain("st_decider"),
    plain("st_playoff"),
    plain("st_final"),
    plain("has_stage"),
    anti("elim_x_anchor"),
    anti("playoff_x_anchor"),
    anti("bo1_x_anchor"),
    anti("bo5_x_anchor"),
    anti("rw_log_ratio"),
    anti("rw_rank_diff"),
    anti("rw_points_log_ratio"),
    anti("rw_unranked_diff"),
    plain("rw_has_page"),
    plain("tier_s"),
    plain("tier_a"),
    plain("tier_b"),
    plain("tier_c"),
    anti("tier_bc_x_anchor"),
    anti("tier_c_x_anchor"),
];

/// logreg-ext (`p3_rw`).
pub const LOGREG_EXT_FEATURES: [Feature; 35] = [
    anti("logit_anchor"),
    anti("logit_market"),
    plain("has_market"),
    anti("logit_vrs"),
    plain("has_vrs"),
    anti("vrs_points_diff"),
    anti("elo_diff"),
    anti("elo_logit"),
    plain("elo_n_min"),
    anti("map_elo_diff"),
    anti("map_elo_series_logit"),
    anti("map_pool_diff"),
    plain("map_pool_n"),
    anti("form10_diff"),
    anti("round_diff15"),
    anti("h2h_share"),
    plain("h2h_n"),
    anti("rest_diff"),
    anti("load7_diff"),
    plain("is_lan"),
    anti("venue_form_diff"),
    plain("bo1"),
    plain("bo3"),
    plain("bo5"),
    anti("rw_log_ratio"),
    anti("rw_rank_diff"),
    anti("rw_points_log_ratio"),
    anti("rw_unranked_diff"),
    plain("rw_has_page"),
    plain("tier_s"),
    plain("tier_a"),
    plain("tier_b"),
    plain("tier_c"),
    anti("tier_bc_x_anchor"),
    anti("tier_c_x_anchor"),
];
