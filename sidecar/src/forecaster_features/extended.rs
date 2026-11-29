use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use serde_json::Value;

use crate::Format;

use super::store::{FeatureRequest, FeatureRows, HltvRecord};
use super::{DAY, P3_RW, logit, p3_rw, page, series_probability};

const EXTRA: &[&str] = &[
    "rank_diff",
    "rank_log_ratio",
    "rank_mom28_diff",
    "rank_mom84_diff",
    "has_rank",
    "owf_diff",
    "top20_diff",
    "pm_team_share",
    "pm_team_last5",
    "pm_team_streak",
    "pm_team_margin",
    "pm_core_share",
    "pm_core_last5",
    "pm_core_streak",
    "pm_core_margin",
    "pm_n_min",
    "has_past",
    "hh_share",
    "hh_weighted",
    "hh_n",
    "pl_rating_diff",
    "pl_swing_diff",
    "pl_eadr_diff",
    "pl_min_diff",
    "pl_spread_diff",
    "pl_cover_min",
    "mp_edge",
    "mp_series_logit",
    "mp_depth_diff",
    "mp_player_edge",
    "mp_vetoes_min",
    "ct_rate_diff",
    "t_rate_diff",
    "ct_rating_diff",
    "t_rating_diff",
    "standin_diff",
    "coach_sub_diff",
    "any_standin",
    "shared_diff",
    "tenure_diff",
    "igl_diff",
    "igl_same_diff",
    "st_elim",
    "st_adv",
    "st_decider",
    "st_playoff",
    "st_final",
    "has_stage",
    "elim_x_anchor",
    "playoff_x_anchor",
    "bo1_x_anchor",
    "bo5_x_anchor",
];

const BASELINE_LEN: usize = 24;
pub static P3_ALL: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| [&P3_RW[..BASELINE_LEN], EXTRA, &P3_RW[BASELINE_LEN..]].concat());

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}

fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or_default()
}

fn diff<const N: usize>(a: [f64; N], b: [f64; N]) -> [f64; N] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn overlap<T: Eq + std::hash::Hash>(a: &HashSet<T>, b: &HashSet<T>) -> usize {
    a.intersection(b).count()
}

fn ranks(rows: &FeatureRows, keys: [&str; 2], cutoff: i64) -> [f64; 7] {
    let mut badges = HashMap::<&str, Vec<(i64, u32)>>::new();
    for row in rows.rank_badges.iter().filter(|r| r.observed_at < cutoff) {
        badges
            .entry(&row.value.0)
            .or_default()
            .push((row.observed_at, row.value.1));
    }
    for team in badges.values_mut() {
        // Python takes the lowest of multiple ranks for the same timestamp.
        team.sort_unstable_by_key(|&(at, rank)| (at, std::cmp::Reverse(rank)));
    }
    let rank = |key: &str, at: i64| {
        let team = badges.get(key)?;
        let index = team.partition_point(|&(observed, _)| observed < at);
        let &(observed, value) = team.get(index.checked_sub(1)?)?;
        (at - observed <= 35 * DAY).then_some(f64::from(value.min(150)))
    };
    let [a, b] = keys.map(|key| rank(key, cutoff));
    let [ra, rb] = [a, b].map(|x| x.unwrap_or(150.0));
    let momentum = |days| {
        let [ma, mb] = [0, 1].map(|side| {
            rank(keys[side], cutoff - days * DAY)
                .zip([a, b][side])
                .map_or(0.0, |(back, now)| back - now)
        });
        (ma - mb) / 10.0
    };
    let mut results: Vec<_> = rows
        .results
        .iter()
        .filter(|r| r.finished_at < cutoff)
        .collect();
    results.sort_by_key(|r| (r.finished_at, r.match_id));
    let [oa, ob] = keys.map(|key| {
        let mut recent = Vec::new();
        let mut top = Vec::new();
        for r in results.iter().rev() {
            let Some(side) = r.teams.iter().position(|team| team == key) else {
                continue;
            };
            let opponent = rank(&r.teams[1 - side], r.cutoff.min(cutoff)).unwrap_or(150.0);
            let won = f64::from(r.a_won == (side == 0));
            if recent.len() < 15 {
                recent.push((won, 1.0 / (1.0 + opponent).log2()));
            }
            if top.len() < 10 && opponent <= 20.0 {
                top.push(won);
            }
            if recent.len() == 15 && top.len() == 10 {
                break;
            }
        }
        [
            (recent.iter().rev().map(|(x, w)| x * w).sum::<f64>() + 0.5)
                / (recent.iter().rev().map(|(_, w)| w).sum::<f64>() + 1.0),
            (top.iter().sum::<f64>() + 1.0) / (top.len() as f64 + 2.0),
        ]
    });
    [
        (rb - ra) / 10.0,
        rb.ln() - ra.ln(),
        momentum(28),
        momentum(84),
        f64::from(a.is_some() && b.is_some()),
        oa[0] - ob[0],
        oa[1] - ob[1],
    ]
}

fn past(pre: &Value) -> [f64; 10] {
    let mut out = [0.0; 10];
    if array(&pre["past"]["team"]).len() != 2 {
        return out;
    }
    let mut n = usize::MAX;
    for (group, kind) in ["team", "core"].into_iter().enumerate() {
        let [a, b] = array(&pre["past"][kind]) else {
            continue;
        };
        let stats = |rows: &[Value]| {
            let w = |rows: &[Value]| rows.iter().filter(|r| yes(&r["won"])).count() as f64;
            let last5 = &rows[..rows.len().min(5)];
            let streak = rows.iter().take_while(|r| yes(&r["won"])).count().min(10);
            let margins: Vec<_> = rows
                .iter()
                .filter(|r| !r["for"].is_null())
                .map(|r| {
                    if matches!(text(&r["token"]), "bo3" | "bo5") {
                        num(&r["for"]) - num(&r["against"])
                    } else {
                        2.0 * f64::from(yes(&r["won"])) - 1.0
                    }
                })
                .collect();
            [
                (w(rows) + 2.0) / (rows.len() as f64 + 4.0),
                (w(last5) + 1.0) / (last5.len() as f64 + 2.0),
                streak as f64 / 5.0,
                margins.iter().sum::<f64>() / (margins.len() as f64 + 2.0),
            ]
        };
        out[4 * group..4 * group + 4].copy_from_slice(&diff(stats(array(a)), stats(array(b))));
        n = n.min(array(a).len()).min(array(b).len());
    }
    out[8] = (n as f64).ln_1p();
    out[9] = 1.0;
    out
}

fn h2h(pre: &Value, lineups: Option<[&[Value]; 2]>, cutoff: i64, team: Option<i64>) -> [f64; 3] {
    let Some(lineups) = lineups else {
        return [0.0; 3];
    };
    let nick = lineups.map(|side| {
        side.iter()
            .map(|p| text(&p["nick"]).to_lowercase())
            .collect()
    });
    let (mut won, mut n, mut sw, mut swin) = (0.0, 0.0, 0.0, 0.0);
    for row in array(&pre["h2h"]["rows"]) {
        let Some(t) = row["unix_ms"].as_i64().and_then(|t| t.checked_mul(1000)) else {
            continue;
        };
        if t >= cutoff || !(yes(&row["winner1"]) || yes(&row["winner2"])) {
            continue;
        }
        let p1 = array(&row["players1"])
            .iter()
            .map(|p| text(p).to_lowercase())
            .collect();
        let p2 = array(&row["players2"])
            .iter()
            .map(|p| text(p).to_lowercase())
            .collect();
        let first = if row["team1"].as_i64() == team {
            true
        } else if row["team2"].as_i64() == team {
            false
        } else {
            let (o1, o2) = (overlap(&p1, &nick[0]), overlap(&p2, &nick[0]));
            if o1 == o2 {
                continue;
            }
            o1 > o2
        };
        let w = f64::from(yes(&row[if first { "winner1" } else { "winner2" }]));
        let (pa, pb) = if first { (&p1, &p2) } else { (&p2, &p1) };
        let weight = decay(cutoff, t, 180.0)
            * (0.2 + overlap(pa, &nick[0]) as f64 / 5.0 * overlap(pb, &nick[1]) as f64 / 5.0);
        n += 1.0;
        won += w;
        sw += weight;
        swin += weight * w;
    }
    [
        (won + 1.0) / (n + 2.0) - 0.5,
        (swin + 0.5) / (sw + 1.0) - 0.5,
        n.ln_1p(),
    ]
}

fn decay(cutoff: i64, time: i64, half_life: f64) -> f64 {
    0.5_f64.powf((cutoff - time).max(0) as f64 / DAY as f64 / half_life)
}

fn decayed(
    entries: impl Iterator<Item = (i64, Option<f64>)>,
    cutoff: i64,
    prior: f64,
    half_life: f64,
) -> (f64, f64) {
    let (sx, sw) = entries
        .filter_map(|(t, v)| v.map(|v| (decay(cutoff, t, half_life), v)))
        .fold((0.0, 0.0), |(sx, sw), (w, v)| (sx + w * v, sw + w));
    ((sx + 2.0 * prior) / (sw + 2.0), sw)
}

type PlayerStats = (i64, [Option<f64>; 3]);
type SideStats = (i64, [Option<f64>; 2]);
type Series = Vec<(i64, Option<f64>)>;
type Veto<'a> = [HashSet<&'a str>; 2];
type Roster = (i64, HashSet<i64>, HashSet<i64>);

#[derive(Default)]
struct History<'a> {
    overall: HashMap<i64, Vec<PlayerStats>>,
    veto: HashMap<&'a str, Vec<Veto<'a>>>,
    seen: BTreeMap<&'a str, i64>,
    map_results: HashMap<(&'a str, &'a str), Series>,
    map_players: HashMap<(i64, &'a str), Series>,
    halves: HashMap<&'a str, Vec<[f64; 4]>>,
    sides: HashMap<i64, Vec<SideStats>>,
    roster: HashMap<&'a str, Vec<Roster>>,
}

fn tail<T>(data: &[T], count: usize) -> &[T] {
    &data[data.len().saturating_sub(count)..]
}

impl<'a> History<'a> {
    fn add(&mut self, record: &'a HltvRecord) {
        let data = &record.details;
        let time = data["started_at"].as_i64().unwrap_or(record.finished_at);
        let teams = record.teams.each_ref().map(String::as_str);
        let overall = array(&data["overall"]);
        for team in overall {
            for p in array(&team["players"]) {
                if let Some(id) = p["player_id"].as_i64() {
                    let values = ["rating", "swing_pct", "eadr"].map(|k| p[k].as_f64());
                    self.overall.entry(id).or_default().push((time, values));
                }
            }
        }
        let mut veto: [Veto<'_>; 2] = Default::default();
        for step in array(&data["veto"]) {
            let map = text(&step["map_name"]);
            if !map.is_empty() {
                self.seen
                    .entry(map)
                    .and_modify(|t| *t = (*t).max(time))
                    .or_insert(time);
            }
            let key = crate::team_names::team_key(text(&step["team"]));
            let side = teams.iter().position(|t| **t == key).or_else(|| {
                overall
                    .iter()
                    .take(2)
                    .rposition(|t| crate::team_names::team_key(text(&t["team_name"])) == key)
            });
            let action = match text(&step["action"]) {
                "removed" => 0,
                "picked" => 1,
                _ => continue,
            };
            if let Some(side) = side {
                veto[side][action].insert(map);
            }
        }
        if !array(&data["veto"]).is_empty() {
            for (team, veto) in teams.into_iter().zip(veto) {
                self.veto.entry(team).or_default().push(veto);
            }
        }
        for map in &record.maps {
            let name = map.name.as_str();
            self.seen
                .entry(name)
                .and_modify(|t| *t = (*t).max(time))
                .or_insert(time);
            for (side, team) in teams.into_iter().enumerate() {
                let win = f64::from(map.a_won == (side == 0));
                self.map_results
                    .entry((team, name))
                    .or_default()
                    .push((time, Some(win)));
            }
        }
        for map in array(&data["per_map"]) {
            let name = text(&map["map_name"]);
            for team in array(&map["teams"]) {
                for p in array(&team["players"]) {
                    if let (Some(id), Some(rating)) =
                        (p["player_id"].as_i64(), p["rating"].as_f64())
                    {
                        self.map_players
                            .entry((id, name))
                            .or_default()
                            .push((time, Some(rating)));
                    }
                }
            }
        }
        for half in array(&data["halves"]) {
            self.halves
                .entry(teams[0])
                .or_default()
                .push(["a_ct", "a_ct_n", "a_t", "a_t_n"].map(|k| num(&half[k])));
            self.halves
                .entry(teams[1])
                .or_default()
                .push(["b_ct", "a_t_n", "b_t", "a_ct_n"].map(|k| num(&half[k])));
        }
        if let Some(sides) = data["sides"].as_object() {
            for (id, stats) in sides {
                if let Ok(id) = id.parse() {
                    self.sides
                        .entry(id)
                        .or_default()
                        .push((time, ["ct", "t"].map(|k| stats[k]["rating"].as_f64())));
                }
            }
        }
        if let ([a, b], [ia, ib]) = (array(&data["lineups"]), array(&data["igl"])) {
            for (team, (lineup, igl)) in teams.into_iter().zip([(a, ia), (b, ib)]) {
                let ids = |v: &Value| array(v).iter().filter_map(Value::as_i64).collect();
                self.roster
                    .entry(team)
                    .or_default()
                    .push((time, ids(lineup), ids(igl)));
            }
        }
    }

    fn players(&self, lineups: Option<[&[Value]; 2]>, cutoff: i64) -> [f64; 6] {
        let Some([a, b]) = lineups.filter(|l| l.iter().all(|x| !x.is_empty())) else {
            return [0.0; 6];
        };
        let stats = |lineup: &[Value]| {
            let mut values = [Vec::new(), Vec::new(), Vec::new()];
            let mut coverage = 0;
            for p in lineup {
                let history = self
                    .overall
                    .get(&p["id"].as_i64().unwrap_or_default())
                    .map_or(&[][..], Vec::as_slice);
                coverage += usize::from(!history.is_empty());
                for (i, prior) in [1.0, 0.0, 75.0].into_iter().enumerate() {
                    let entries = tail(history, 40).iter().map(|(t, x)| (*t, x[i]));
                    values[i].push(decayed(entries, cutoff, prior, 120.0).0);
                }
            }
            let [rating, swing, eadr] = values.each_ref().map(|v| mean(v));
            let min = values[0].iter().copied().fold(f64::INFINITY, f64::min);
            let max = values[0].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            [
                rating,
                swing,
                eadr,
                min,
                max - rating,
                coverage as f64 / lineup.len() as f64,
            ]
        };
        let a = stats(a);
        let b = stats(b);
        let d = diff(a, b);
        [
            d[0] * 10.0,
            d[1],
            d[2] / 10.0,
            d[3] * 10.0,
            d[4] * 10.0,
            a[5].min(b[5]),
        ]
    }

    fn map_pool(
        &self,
        keys: [&str; 2],
        lineups: Option<[&[Value]; 2]>,
        request: &FeatureRequest,
    ) -> [f64; 5] {
        let cutoff = request.cutoff;
        let mut total = 0.0;
        let (mut edge, mut pbar, mut depth, mut player) = (0.0, 0.0, 0.0, 0.0);
        let vetoes = keys.map(|key| tail(self.veto.get(key).map_or(&[], Vec::as_slice), 25));
        for (&map, _) in self.seen.iter().filter(|(_, t)| cutoff - **t <= 120 * DAY) {
            let share = |v: &[Veto<'_>], action: usize| {
                (v.iter().filter(|x| x[action].contains(map)).count() as f64 + 0.3)
                    / (v.len() as f64 + 2.0)
            };
            let w = (1.0 - share(vetoes[0], 0))
                * (1.0 - share(vetoes[1], 0))
                * (1.0 + share(vetoes[0], 1) + share(vetoes[1], 1));
            let [(a, na), (b, nb)] = keys.map(|key| {
                let entries = self
                    .map_results
                    .get(&(key, map))
                    .map_or(&[][..], Vec::as_slice);
                decayed(tail(entries, 25).iter().copied(), cutoff, 0.5, 180.0)
            });
            total += w;
            edge += w * (a - b);
            pbar += w * (a * (1.0 - b) / (a * (1.0 - b) + b * (1.0 - a)));
            depth += f64::from(a > 0.55 && na >= 2.0) - f64::from(b > 0.55 && nb >= 2.0);
            if let Some([a, b]) = lineups.filter(|s| s.iter().all(|l| !l.is_empty())) {
                let rating = |lineup: &[Value]| {
                    lineup
                        .iter()
                        .map(|p| {
                            let id = p["id"].as_i64().unwrap_or_default();
                            let entries = self
                                .map_players
                                .get(&(id, map))
                                .map_or(&[][..], Vec::as_slice);
                            decayed(tail(entries, 15).iter().copied(), cutoff, 1.0, 120.0).0
                        })
                        .sum::<f64>()
                        / lineup.len() as f64
                };
                player += w * (rating(a) - rating(b));
            }
        }
        if total == 0.0 {
            return [0.0; 5];
        }
        [
            10.0 * edge / total,
            logit(series_probability(
                (pbar / total).clamp(1e-4, 1.0 - 1e-4),
                request.format,
            )),
            depth,
            10.0 * player / total,
            (vetoes[0].len().min(vetoes[1].len()) as f64).ln_1p(),
        ]
    }

    fn sides(&self, keys: [&str; 2], lineups: Option<[&[Value]; 2]>, cutoff: i64) -> [f64; 4] {
        let [a, b] = keys.map(|key| {
            let halves = tail(self.halves.get(key).map_or(&[][..], Vec::as_slice), 40);
            [0, 2].map(|i| {
                (halves.iter().map(|h| h[i]).sum::<f64>() + 5.0)
                    / (halves.iter().map(|h| h[i + 1]).sum::<f64>() + 10.0)
            })
        });
        let rating =
            lineups
                .filter(|s| s.iter().all(|l| !l.is_empty()))
                .map_or([0.0; 2], |[a, b]| {
                    let stats = |lineup: &[Value]| {
                        [0, 1].map(|i| {
                            lineup
                                .iter()
                                .map(|p| {
                                    let id = p["id"].as_i64().unwrap_or_default();
                                    let entries =
                                        self.sides.get(&id).map_or(&[][..], Vec::as_slice);
                                    decayed(
                                        tail(entries, 30).iter().map(|(t, x)| (*t, x[i])),
                                        cutoff,
                                        1.0,
                                        120.0,
                                    )
                                    .0
                                })
                                .sum::<f64>()
                                / lineup.len() as f64
                        })
                    };
                    diff(stats(a), stats(b))
                });
        [
            (a[0] - b[0]) * 10.0,
            (a[1] - b[1]) * 10.0,
            rating[0] * 10.0,
            rating[1] * 10.0,
        ]
    }

    fn roster(&self, keys: [&str; 2], lineups: Option<[&[Value]; 2]>, cutoff: i64) -> [f64; 4] {
        let Some(lineups) = lineups else {
            return [0.0; 4];
        };
        let [a, b] = [0, 1].map(|side| {
            let players = lineups[side]
                .iter()
                .filter_map(|p| p["id"].as_i64())
                .collect();
            let igl: HashSet<_> = lineups[side]
                .iter()
                .filter(|p| yes(&p["igl"]))
                .filter_map(|p| p["id"].as_i64())
                .collect();
            let history = tail(
                self.roster.get(keys[side]).map_or(&[][..], Vec::as_slice),
                60,
            );
            let tenure = history
                .iter()
                .filter(|(t, ids, _)| cutoff - t <= 180 * DAY && overlap(&players, ids) >= 4)
                .count();
            let (shared, same) = history.last().map_or((0, false), |(_, last, last_igl)| {
                (overlap(&players, last), !igl.is_disjoint(last_igl))
            });
            [
                shared as f64,
                (tenure as f64).ln_1p(),
                f64::from(!igl.is_empty()),
                f64::from(same),
            ]
        });
        diff(a, b)
    }
}

fn standin(pre: &Value, lineups: Option<[&[Value]; 2]>) -> [f64; 3] {
    let Some(lineups) = lineups else {
        return [0.0; 3];
    };
    let [a, b] = lineups.map(|l| l.iter().filter(|p| yes(&p["standin"])).count() as f64);
    let [ca, cb] = lineups.map(|l| {
        array(&pre["notes"]["coach_subs"])
            .iter()
            .filter(|sub| {
                let coach = text(&sub["coach"]).to_lowercase();
                l.iter().any(|p| text(&p["nick"]).to_lowercase() == coach)
            })
            .count() as f64
    });
    [a - b, ca - cb, f64::from(a + b > 0.0)]
}

fn stakes(pre: &Value, format: Format, anchor: f64) -> [f64; 10] {
    static RECORD: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(\d)\s*-\s*(\d)\s+record").unwrap());
    static PARENS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\((\d)\s*-\s*(\d)\)").unwrap());
    let stage = array(&pre["notes"]["stage"])
        .iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let record = RECORD.captures(&stage).or_else(|| PARENS.captures(&stage));
    let wins = record.as_ref().is_some_and(|r| &r[1] == "2");
    let losses = record.as_ref().is_some_and(|r| &r[2] == "2");
    let elim = losses || stage.contains("elim") || stage.contains("lower bracket");
    let adv = wins || stage.contains("advances") || stage.contains("qualifies");
    let decider = (wins && losses) || stage.contains("decider");
    let playoff = ["final", "semi", "quarter", "playoff"]
        .iter()
        .any(|w| stage.contains(w));
    [
        f64::from(elim),
        f64::from(adv),
        f64::from(decider),
        f64::from(playoff),
        f64::from(stage.contains("grand final")),
        f64::from(!stage.is_empty()),
        f64::from(elim) * anchor,
        f64::from(playoff) * anchor,
        f64::from(format == Format::Bo1) * anchor,
        f64::from(format == Format::Bo5) * anchor,
    ]
}

pub fn p3_all(request: &FeatureRequest, rows: &FeatureRows) -> Vec<f64> {
    let mut out = p3_rw(request, rows);
    let tail = out.split_off(BASELINE_LEN);
    let keys = request.teams.each_ref().map(String::as_str);
    let facts = page(request, rows);
    let pre = facts.map_or(&Value::Null, |p| &p.details);
    let lineups = match array(&pre["lineups"]) {
        [a, b] => Some([array(a), array(b)]),
        _ => None,
    };
    let cutoff = request.cutoff;
    let mut records: Vec<_> = rows
        .hltv
        .iter()
        .filter(|r| r.finished_at < cutoff)
        .collect();
    records.sort_by_key(|r| (r.finished_at, r.match_id));
    let mut history = History::default();
    for record in records {
        history.add(record);
    }
    out.extend(ranks(rows, keys, cutoff));
    out.extend(past(pre));
    out.extend(h2h(pre, lineups, cutoff, facts.map(|p| p.team_ids[0])));
    out.extend(history.players(lineups, cutoff));
    out.extend(history.map_pool(keys, lineups, request));
    out.extend(history.sides(keys, lineups, cutoff));
    out.extend(standin(pre, lineups));
    out.extend(history.roster(keys, lineups, cutoff));
    out.extend(stakes(pre, request.format, out[0]));
    out.extend(tail);
    out
}
