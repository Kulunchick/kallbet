//! What the forecaster reads from a raw HLTV page beyond the #36 record
//! (`hltv_research::parse`): a port of `kbml/hltv_html.py` (ml-forecaster
//! f9efe270), output in the same JSON shape so the feature engine reads it
//! as it reads the research archive.
//!
//! - `pre`: known before the Match: rank badges, lineups with stand-in and
//!   role markers, past-matches lists and streaks, head-to-head, the note
//!   (format, stage, coach substitutes).
//! - `post`: produced by the Match: CT/T side of every half score and
//!   per-player CT-only / T-only stats.
//! - `parse_ranking`: a weekly HLTV world ranking page.
//!
//! Never read: the VRS badge, any odds widget, relative `time-ago` texts.
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
static RANK_HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/ranking/teams/(\d{4})/([a-z]+)/(\d{1,2})/(\d+)").unwrap());
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/(?:team|player|matches)/(\d+)").unwrap());
static COACH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(\S+)\s+\((?:assistant\s+|head\s+)?coach\)\s+(?:substitutes|stands in for|replaces)\s+(\S+?)\.?$",
    )
    .unwrap()
});
static RANK_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#(\d+)").unwrap());
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("valid static CSS selector")
}

fn all<'a>(el: ElementRef<'a>, s: &str) -> Vec<ElementRef<'a>> {
    el.select(&sel(s)).collect()
}

fn id(href: Option<&str>) -> Option<i64> {
    ID.captures(href?)?.get(1)?.as_str().parse().ok()
}

/// lxml `text_content()` with whitespace collapsed, as `_text`.
fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// lxml `.text`: the text before the first child element.
fn own_text(el: ElementRef<'_>) -> String {
    el.children()
        .next()
        .and_then(|n| n.value().as_text().map(|t| t.to_string()))
        .unwrap_or_default()
}

fn has_class(el: ElementRef<'_>, class: &str) -> bool {
    el.value()
        .attr("class")
        .unwrap_or("")
        .split_whitespace()
        .any(|c| c == class)
}

fn num(s: &str) -> Value {
    let s: String = s
        .trim()
        .chars()
        .filter(|c| !matches!(c, '%' | '+'))
        .collect();
    s.trim().parse::<f64>().map_or(Value::Null, |v| json!(v))
}

fn int(s: &str) -> Option<i64> {
    s.parse().ok()
}

fn month(name: &str) -> Option<usize> {
    MONTHS.iter().position(|m| *m == name).map(|i| i + 1)
}

/// The pre-match and post-match sections of a match page.
pub fn parse_page(html: &str) -> Value {
    let doc = Html::parse_document(html);
    json!({"pre": pre(doc.root_element()), "post": post(doc.root_element())})
}

fn pre(doc: ElementRef<'_>) -> Value {
    let mut teams = vec![];
    let mut ranks = vec![];
    let mut lineups = vec![];
    let mut boxes = all(doc, ".lineups .lineup");
    if boxes.is_empty() {
        boxes = all(doc, ".lineups > div");
    }
    for b in boxes.into_iter().take(2) {
        let head = all(b, ".box-headline a");
        let first = head.first().copied();
        teams.push(json!({
            "id": first.and_then(|h| id(h.value().attr("href"))),
            "name": first.map(text),
        }));
        let mut rank = Value::Null;
        if let Some(badge) = all(b, ".teamRanking a.hltv-ranking").first() {
            let href = RANK_HREF.captures(badge.value().attr("href").unwrap_or(""));
            let shown = text(*badge);
            if let (Some(m), Some(r)) = (href, RANK_TEXT.captures(&shown))
                && let Some(mo) = month(&m[2])
            {
                rank = json!({
                    "rank": int(&r[1]),
                    "date": format!("{:04}-{:02}-{:02}", int(&m[1]).unwrap_or(0), mo, int(&m[3]).unwrap_or(0)),
                });
            }
        }
        ranks.push(rank);
        let mut players = vec![];
        for td in all(
            b,
            ".players td.player-image, .players td.player.player-image",
        ) {
            let Some(a) = all(td, "a[href^='/player/']").first().copied() else {
                continue;
            };
            let href = a.value().attr("href").unwrap_or("");
            let standin = all(td, ".lineup-standin");
            players.push(json!({
                "id": id(Some(href)),
                "nick": href.trim_end_matches('/').rsplit('/').next().unwrap_or(""),
                "standin": !standin.is_empty(),
                "replaced": standin.first().map(|s| s.value().attr("title").unwrap_or("")
                    .replace("Substituting for", "").trim().to_owned()),
                "igl": !all(td, ".role-pill--igl").is_empty(),
                "awp": !all(td, ".role-pill--awp").is_empty(),
            }));
        }
        lineups.push(Value::Array(players));
    }
    let mut past = Map::new();
    let mut streak = Map::new();
    for kind in ["team", "core"] {
        let grid = all(
            doc,
            &format!(".past-matches-grid[data-past-matches-{kind}]"),
        );
        let mut sides = vec![];
        let mut streaks = vec![];
        let boxes = grid
            .first()
            .map(|g| all(*g, ".past-matches-box"))
            .unwrap_or_default();
        for b in boxes.into_iter().take(2) {
            let mut rows = vec![];
            for tr in all(b, "table.past-matches-table tr") {
                let opp = all(tr, ".past-matches-teamname a");
                let score = all(tr, "td.past-matches-score a");
                let fmt = all(tr, "td.past-matches-map a");
                let (Some(opp), Some(score)) = (opp.first(), score.first()) else {
                    continue;
                };
                let s: Vec<i64> = DIGITS
                    .find_iter(&text(*score))
                    .filter_map(|m| int(m.as_str()))
                    .collect();
                rows.push(json!({
                    "mid": id(score.value().attr("href")),
                    "opp_id": id(opp.value().attr("href")),
                    "opp": text(*opp),
                    "won": has_class(*score, "won"),
                    "for": if s.len() == 2 { json!(s[0]) } else { Value::Null },
                    "against": if s.len() == 2 { json!(s[1]) } else { Value::Null },
                    "token": fmt.first().map(|f| text(*f)),
                }));
            }
            sides.push(Value::Array(rows));
            let n = all(b, ".past-matches-streak")
                .first()
                .and_then(|st| DIGITS.find(&text(*st)).and_then(|m| int(m.as_str())))
                .unwrap_or(0);
            streaks.push(json!(n));
        }
        past.insert(kind.into(), Value::Array(sides));
        streak.insert(kind.into(), Value::Array(streaks));
    }
    let mut h2h = Value::Null;
    if let Some(h) = all(doc, ".head-to-head").first() {
        let bold: Vec<String> = all(*h, ".bold").into_iter().map(text).collect();
        let nums: Vec<i64> = DIGITS
            .find_iter(&bold.join(" "))
            .filter_map(|m| int(m.as_str()))
            .collect();
        let mut rows = vec![];
        for tr in all(doc, ".head-to-head-listing tr.row") {
            let t = all(tr, "td.date [data-unix]");
            let (t1, t2) = (all(tr, "td.team1"), all(tr, "td.team2"));
            let res: Vec<i64> = all(tr, "td.result")
                .first()
                .map(|r| {
                    DIGITS
                        .find_iter(&text(*r))
                        .filter_map(|m| int(m.as_str()))
                        .collect()
                })
                .unwrap_or_default();
            let map = all(tr, "td.map .dynamic-map-name-full");
            let (Some(t), Some(t1), Some(t2), [s1, s2]) =
                (t.first(), t1.first(), t2.first(), &res[..])
            else {
                continue;
            };
            let Some(unix) = t.value().attr("data-unix").and_then(int) else {
                continue;
            };
            let team = |td: ElementRef<'_>| {
                all(td, "a")
                    .first()
                    .and_then(|a| id(a.value().attr("href")))
            };
            let players = |td: ElementRef<'_>| -> Vec<String> {
                td.value()
                    .attr("title")
                    .unwrap_or("")
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect()
            };
            rows.push(json!({
                "unix_ms": unix,
                "mid": all(tr, "td.date a").first().and_then(|a| id(a.value().attr("href"))),
                "team1": team(*t1),
                "team2": team(*t2),
                "players1": players(*t1),
                "players2": players(*t2),
                "winner1": has_class(*t1, "winner"),
                "winner2": has_class(*t2, "winner"),
                "map": map.first().map(|m| text(*m)),
                "s1": s1,
                "s2": s2,
            }));
        }
        h2h = json!({
            "summary": if nums.len() >= 3 { json!(nums[..3]) } else { Value::Null },
            "rows": rows,
        });
    }
    let mut notes = Value::Null;
    if let Some(note) = all(doc, ".veto-box .preformatted-text").first() {
        let content = note.text().collect::<String>();
        let lines: Vec<&str> = content
            .split([
                '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}',
                '\u{2029}',
            ])
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let stage: Vec<&str> = lines
            .iter()
            .filter(|l| l.starts_with('*') && !l.starts_with("**"))
            .map(|l| l[1..].trim())
            .collect();
        let coach: Vec<Value> = lines
            .iter()
            .filter(|l| l.starts_with("**"))
            .filter_map(|l| {
                let c = COACH.captures(l.trim_start_matches(['*', ' ']).trim())?;
                Some(json!({"coach": &c[1], "for": &c[2]}))
            })
            .collect();
        notes = json!({
            "format": lines.first().filter(|l| !l.starts_with('*')),
            "stage": stage,
            "coach_subs": coach,
        });
    }
    json!({
        "teams": teams, "ranks": ranks, "lineups": lineups, "past": past,
        "streak": streak, "h2h": h2h, "notes": notes,
    })
}

fn post(doc: ElementRef<'_>) -> Value {
    let mut halves = vec![];
    for mh in all(doc, ".mapholder") {
        let (Some(name), Some(hs)) = (
            all(mh, ".mapname").first().copied(),
            all(mh, ".results-center-half-score").first().copied(),
        ) else {
            continue;
        };
        let sided: Vec<(String, i64)> = all(hs, "span")
            .into_iter()
            .filter_map(|s| {
                let class = s.value().attr("class").unwrap_or("").to_owned();
                let t = own_text(s).trim().to_owned();
                let digits = !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
                (matches!(class.as_str(), "ct" | "t") && digits)
                    .then(|| (class, t.parse().unwrap_or(0)))
            })
            .collect();
        let mut h = Map::new();
        h.insert("map".into(), json!(text(name)));
        for k in ["a_ct", "a_t", "b_ct", "b_t", "a_ct_n", "a_t_n"] {
            h.insert(k.into(), json!(0));
        }
        let mut add = |k: String, v: i64| {
            let e = h.get_mut(&k).expect("known half key");
            *e = json!(e.as_i64().unwrap_or(0) + v);
        };
        let mut i = 0;
        while i + 1 < sided.len() {
            let ((ca, ra), (cb, rb)) = (&sided[i], &sided[i + 1]);
            i += 2;
            if ca == cb {
                continue;
            }
            add(format!("a_{ca}"), *ra);
            add(format!("b_{cb}"), *rb);
            add(format!("a_{ca}_n"), ra + rb);
        }
        if sided.len() >= 4 {
            halves.push(Value::Object(h));
        }
    }
    let mut sides = Map::new();
    if let Some(content) = all(doc, "#all-content").first() {
        for kind in ["ctstats", "tstats"] {
            for table in all(*content, &format!("table.{kind}")) {
                for tr in all(table, "tr").into_iter().skip(1) {
                    let Some(a) = all(tr, "td.players a[href^='/player/']").first().copied() else {
                        continue;
                    };
                    let Some(pid) = id(a.value().attr("href")) else {
                        continue;
                    };
                    let cell = |s: &str| all(tr, s).first().map_or(Value::Null, |v| num(&text(*v)));
                    let stats = json!({
                        "rating": cell("td.rating"),
                        "swing": cell("td.roundSwing"),
                        "eadr": cell("td.adr.eco-adjusted-data"),
                    });
                    sides
                        .entry(pid.to_string())
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                        .expect("object")
                        .insert(kind.trim_end_matches("stats").into(), stats);
                }
            }
        }
    }
    json!({"halves": halves, "sides": sides})
}

/// One team on a weekly world ranking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedTeam {
    pub rank: u32,
    pub team_id: i64,
    pub name: String,
    pub points: u32,
}

/// A weekly HLTV world ranking page: its date (`YYYY-MM-DD`, from the
/// canonical link) and the ranked teams in page order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankingPage {
    pub date: String,
    pub teams: Vec<RankedTeam>,
}

pub fn parse_ranking(html: &str) -> Result<RankingPage, String> {
    let doc = Html::parse_document(html);
    let root = doc.root_element();
    let href = all(root, "link[rel=canonical]")
        .first()
        .and_then(|l| l.value().attr("href"))
        .unwrap_or("")
        .to_owned();
    let parts: Vec<&str> = href
        .split("/ranking/teams/")
        .nth(1)
        .map(|p| p.split('/').collect())
        .unwrap_or_default();
    let (Some(year), Some(mo), Some(day)) = (
        parts.first().and_then(|y| int(y)),
        parts.get(1).and_then(|m| month(m)),
        parts.get(2).and_then(|d| int(d)),
    ) else {
        return Err("canonical is not a dated ranking page".into());
    };
    let mut teams = vec![];
    for t in all(root, ".ranked-team") {
        let pos = all(t, ".ranking-header .position");
        let name = all(t, ".teamLine .name");
        let pts = all(t, ".teamLine .points");
        let link = all(t, ".more a.moreLink")
            .into_iter()
            .find(|a| a.value().attr("href").unwrap_or("").starts_with("/team/"));
        let (Some(pos), Some(name), Some(pts), Some(link)) =
            (pos.first(), name.first(), pts.first(), link)
        else {
            return Err("incomplete ranked team".into());
        };
        let rank = text(*pos)
            .trim_start_matches('#')
            .parse()
            .map_err(|_| "bad rank")?;
        let points = text(*pts)
            .trim_start_matches('(')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .replace(',', "")
            .parse()
            .map_err(|_| "bad points")?;
        teams.push(RankedTeam {
            rank,
            team_id: id(link.value().attr("href")).ok_or("ranked team without id")?,
            name: text(*name),
            points,
        });
    }
    if teams.is_empty() {
        return Err("no ranked teams".into());
    }
    Ok(RankingPage {
        date: format!("{year:04}-{mo:02}-{day:02}"),
        teams,
    })
}

/// `_swap_pre`: the pre section seen from the other team.
pub fn swap_pre(pre: &Value) -> Value {
    let mut out = pre.clone();
    let rev2 = |v: &Value| match v.as_array() {
        Some(a) if a.len() == 2 => Value::Array(vec![a[1].clone(), a[0].clone()]),
        _ => v.clone(),
    };
    for k in ["teams", "ranks", "lineups"] {
        if let Some(v) = pre.get(k) {
            out[k] = rev2(v);
        }
    }
    for k in ["past", "streak"] {
        if let Some(m) = pre.get(k).and_then(Value::as_object) {
            out[k] = Value::Object(m.iter().map(|(k, v)| (k.clone(), rev2(v))).collect());
        }
    }
    if let Some(s) = pre["h2h"]["summary"].as_array()
        && s.len() == 3
    {
        out["h2h"]["summary"] = json!([s[2], s[1], s[0]]);
    }
    out
}

/// The `[[a],[b]]` id lists of the two lineups and their IGLs, as the
/// research record keeps them (`None` without two lineups).
pub fn lineup_ids(pre: &Value) -> (Value, Value) {
    match pre["lineups"].as_array() {
        Some(l) if l.len() == 2 => {
            let ids = |side: &Value, igl: bool| -> Value {
                side.as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| !igl || p["igl"].as_bool() == Some(true))
                    .map(|p| p["id"].clone())
                    .collect()
            };
            (
                json!([ids(&l[0], false), ids(&l[1], false)]),
                json!([ids(&l[0], true), ids(&l[1], true)]),
            )
        }
        _ => (Value::Null, Value::Null),
    }
}

/// The HLTV match ids a pre section links to (past matches and head-to-head):
/// targets for the incremental record collector.
pub fn linked_match_ids(pre: &Value) -> Vec<i64> {
    let mut ids: Vec<i64> = pre["past"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .flat_map(|sides| sides.as_array().into_iter().flatten())
        .flat_map(|rows| rows.as_array().into_iter().flatten())
        .chain(pre["h2h"]["rows"].as_array().into_iter().flatten())
        .filter_map(|r| r["mid"].as_i64())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The Match start a match page announces (`.timeAndEvent .time[data-unix]`),
/// in UTC microseconds; present before and after the Match.
pub fn started_at(html: &str) -> Option<i64> {
    let doc = Html::parse_document(html);
    let ms: i64 = doc
        .select(&sel(".timeAndEvent .time[data-unix]"))
        .next()?
        .value()
        .attr("data-unix")?
        .parse()
        .ok()?;
    Some(ms * 1000)
}

/// HLTV match ids linked from a listing page (`/matches`): `/matches/<id>/<slug>`.
pub fn listed_match_ids(html: &str) -> Vec<i64> {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"href="/matches/(\d+)/[^"]+""#).unwrap());
    let mut ids: Vec<i64> = LINK
        .captures_iter(html)
        .filter_map(|c| c[1].parse().ok())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}
