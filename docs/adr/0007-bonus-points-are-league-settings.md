# Exact Score and MVP Pick Points are League settings, not multiplied by Stage Points

_Amends spec #77 (story 27 and the scoring decision). Operator decision, 2026-12-02._

Spec #77 made a correct Exact Score and a correct MVP Pick one Point each, times the Stage's Points (`league_stage_points`, ticket #10). In PGL Major Stage 3 the League set 2 Points per Match, so a fully correct Prediction showed "+6" (2 + 2 + 2). The operator wanted "+4": the Stage's Points for the winner pick, and a fixed value for each optional part, chosen by the League.

So each League has two settings, **Exact Score Points** and **MVP Pick Points**: whole numbers from 0 to 10, default 1 each. A correct Exact Score earns exactly the Exact Score Points, a correct MVP Pick exactly the MVP Pick Points, on every Stage. The Stage's Points multiply the winner pick only. 0 turns that part's Points off; the part can still be predicted and is still judged (✓/✗, Leaderboard counts).

## Consequences

- `domain::scoring::PointValues { winner, exact_score, mvp }` is what each correct part is worth on a Match; `Judgement::points(values)` and `ScoredMatch.points` carry it, built by `LeagueMatches::point_values(stage)`. Every reader (Match card `my_points`, Leaderboard, `GET /api/leagues` `my_points`, the daily digest) goes through it.
- Bonus Points still count in Playoff Points on a Playoffs Match. `percent_correct` stays about winner picks.
- Points are still computed on every read, never stored: changing a setting recalculates every Match at once, retroactively, as Stage Points do. Every League existing before the change keeps 1 and 1, so only Leagues with Stage Points other than 1 see their totals change on deploy.
- Storage: `league_bonus_points` (migration `9900`), one row per League once set, cascading with the League; no row means 1 and 1.
- API: `exact_score_points` and `mvp_points` in `GET /api/leagues/{id}`; `PUT /api/leagues/{id}/bonus-points` `{"exact_score_points", "mvp_points"}` (both required, 0..10, else 422 `bonus_points_invalid`). Gated exactly like `PUT .../stage-points`: the creator only (403 for others, 404 for non-Members), and, like it, allowed on an archived League.
