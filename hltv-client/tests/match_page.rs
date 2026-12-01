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
        let parsed =
            parse_match_details(1, "https://www.hltv.org/matches/1/x", Utc::now(), &html).unwrap();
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
        // Derived from a real finished page; no real pre-Match page has been saved.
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
