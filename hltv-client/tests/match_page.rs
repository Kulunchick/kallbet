use chrono::Utc;
use flate2::read::GzDecoder;
use hltv_client::match_page::{ParseError, parse_match_details};
use std::io::Read;

fn page(bytes: &[u8]) -> String {
    let mut html = String::new();
    GzDecoder::new(bytes).read_to_string(&mut html).unwrap();
    html
}

#[test]
fn real_finished_pages_and_derived_upcoming_page() {
    for (html, maps) in [
        (
            page(include_bytes!(
                "fixtures/match/hltv-match-2394898-vitality-vs-fut.html.gz"
            )),
            3,
        ),
        (
            page(include_bytes!(
                "fixtures/match/hltv-match-2394774-heroic-vs-sharks.html.gz"
            )),
            1,
        ),
    ] {
        let url = "https://www.hltv.org/matches/1/x";
        let fetched_at = Utc::now();
        let parsed = parse_match_details(1, url, fetched_at, &html).unwrap();
        // Exercise HTML normalized and serialized through a DOM. This does
        // not run the page's scripts.
        let dom = scraper::Html::parse_document(&html).html();
        assert_eq!(parse_match_details(1, url, fetched_at, &dom).unwrap(), parsed);
        assert_eq!(parsed.lineups.len(), 2);
        assert!(parsed.lineups.iter().all(|team| {
            team.players.len() == 5
                && team
                    .players
                    .iter()
                    .all(|p| p.player_id > 0 && !p.nickname.is_empty())
        }));
        if maps == 3 {
            assert!(parsed.lineups.iter().any(|team| {
                team.team_id == 9565
                    && team
                        .players
                        .iter()
                        .any(|p| p.player_id == 11893 && p.nickname == "ZywOo")
            }));
        }
        let totals = parsed.series_totals.unwrap();
        assert_eq!(totals.len(), 10);
        if maps == 3 {
            let zywoo = totals.iter().find(|p| p.player_id == 11893).unwrap();
            assert_eq!(
                (
                    zywoo.team_id,
                    zywoo.nickname.as_str(),
                    zywoo.rating,
                    zywoo.rating_version.as_str(),
                    zywoo.maps_played
                ),
                (9565, "ZywOo", 1.71, "3.0", 3)
            );
        }
        assert!(
            totals
                .iter()
                .all(|p| p.maps_played == maps && !p.rating_version.is_empty())
        );
        // Statistics can be absent even when the linked lineup markup is present.
        let upcoming = html.replace("all-content", "none-content");
        let parsed =
            parse_match_details(1, "https://www.hltv.org/matches/1/x", Utc::now(), &upcoming)
                .unwrap();
        assert_eq!(parsed.lineups.len(), 2);
        assert!(parsed.series_totals.is_none());
        let missing_lineups = html.replace("class=\"lineups\"", "class=\"renamed-lineups\"");
        assert!(matches!(
            parse_match_details(
                1,
                "https://www.hltv.org/matches/1/x",
                Utc::now(),
                &missing_lineups
            ),
            Err(ParseError::InvalidMarkup(_))
        ));
        let broken = html.replace("teamsBox", "renamedTeamsBox");
        assert!(matches!(
            parse_match_details(1, "https://www.hltv.org/matches/1/x", Utc::now(), &broken),
            Err(ParseError::InvalidMarkup(_))
        ));
    }
}

#[test]
fn real_pre_match_pages_have_ordered_lineups() {
    for (id, slug, bytes, expected) in [
        (
            2400756,
            "falcons-vs-100-thieves",
            include_bytes!("fixtures/match/hltv-match-2400756.html.gz").as_slice(),
            [
                (
                    11283,
                    [
                        (429, "karrigan"),
                        (3741, "NiKo"),
                        (19230, "m0NESY"),
                        (12018, "TeSeS"),
                        (24177, "kyousuke"),
                    ],
                ),
                (
                    8474,
                    [
                        (22695, "sirah"),
                        (8183, "rain"),
                        (7592, "device"),
                        (21816, "Gizmy"),
                        (23397, "poiii"),
                    ],
                ),
            ],
        ),
        (
            2400757,
            "betboom-vs-nemiga",
            include_bytes!("fixtures/match/hltv-match-2400757.html.gz").as_slice(),
            [
                (
                    12394,
                    [
                        (11840, "Boombl4"),
                        (15662, "zorte"),
                        (18506, "S1ren"),
                        (20357, "d1Ledez"),
                        (21667, "Magnojez"),
                    ],
                ),
                (
                    7969,
                    [
                        (19920, "KaiR0N-"),
                        (20387, "Xant3r"),
                        (22864, "robo"),
                        (23317, "khaN"),
                        (23319, "syph0"),
                    ],
                ),
            ],
        ),
        (
            2400760,
            "vitality-vs-g2",
            include_bytes!("fixtures/match/hltv-match-2400760.html.gz").as_slice(),
            [
                (
                    9565,
                    [
                        (7322, "apEX"),
                        (11816, "ropz"),
                        (11893, "ZywOo"),
                        (16693, "flameZ"),
                        (18462, "mezii"),
                    ],
                ),
                (
                    5995,
                    [
                        (20425, "r1nkle"),
                        (21062, "MATYS"),
                        (3972, "huNter-"),
                        (9436, "NertZ"),
                        (20447, "HeavyGod"),
                    ],
                ),
            ],
        ),
    ] {
        let url = format!("https://www.hltv.org/matches/{id}/{slug}-pgl-major-singapore-2026");
        let parsed = parse_match_details(id, &url, Utc::now(), &page(bytes))
            .unwrap_or_else(|error| panic!("Match {id}: {error}"));
        assert!(parsed.series_totals.is_none(), "Match {id}");
        assert_eq!(parsed.lineups.len(), expected.len(), "Match {id}");
        for (team, (team_id, players)) in parsed.lineups.iter().zip(expected) {
            assert_eq!(team.team_id, team_id, "Match {id}");
            let actual: Vec<_> = team
                .players
                .iter()
                .map(|p| (p.player_id, p.nickname.as_str()))
                .collect();
            assert_eq!(actual, players, "Match {id}, team {team_id}");
        }
    }
}

#[test]
fn lineups_can_be_unannounced_but_an_incomplete_lineup_is_invalid() {
    let header = r#"
        <div class="teamsBox">
            <div class="team1-gradient"><a href="/team/1/a"><span class="teamName">Team A</span></a></div>
            <div class="team2-gradient"><a href="/team/2/b"><span class="teamName">Team B</span></a></div>
        </div>
        <div class="timeAndEvent"><div class="time" data-unix="1796184000000"></div></div>
    "#;
    let url = "https://www.hltv.org/matches/1/x";
    let empty = parse_match_details(1, url, Utc::now(), header).unwrap();
    assert!(empty.lineups.is_empty());
    assert!(empty.series_totals.is_none());

    let broken = format!(r#"{header}<div class="lineups"><div class="lineup"></div></div>"#);
    assert!(matches!(
        parse_match_details(1, url, Utc::now(), &broken),
        Err(ParseError::InvalidMarkup(_))
    ));
}
