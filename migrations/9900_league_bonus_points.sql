-- League settings (ADR-0007, operator decision 2026-12-02): what a correct
-- Exact Score and a correct MVP Pick are worth. The Stage's Points
-- (league_stage_points, 1000) do not multiply them. A League without a row
-- uses 1 and 1, as a Stage without a league_stage_points row uses 1, so every
-- League from before this migration keeps 1 and 1.
CREATE TABLE league_bonus_points (
    league_id INTEGER PRIMARY KEY REFERENCES leagues(id) ON DELETE CASCADE,
    exact_score_points INTEGER NOT NULL CHECK (exact_score_points BETWEEN 0 AND 10),
    mvp_points INTEGER NOT NULL CHECK (mvp_points BETWEEN 0 AND 10)
);
