-- Ticket #75 (spec #67): the live forecaster's predictions, scored when the
-- Match finishes. One row per (bot, Match, model version): a later tick that
-- forecasts the same Match again (Draft, then PreLock) replaces the unscored
-- row, and a scored row never changes.
CREATE TABLE forecast_log (
    id INTEGER PRIMARY KEY,
    bot TEXT NOT NULL,
    match_id INTEGER NOT NULL,
    event_id INTEGER NOT NULL,
    team_a_id INTEGER NOT NULL,
    team_b_id INTEGER NOT NULL,
    -- lgbm-ext | logreg-ext | ensemble
    variant TEXT NOT NULL,
    -- the model's training cutoff (`YYYY-MM-DD`, or `a / b` for an ensemble);
    -- `unavailable` when no model loaded
    model_version TEXT NOT NULL,
    -- P(team A wins) the bot decided from: the forecaster's, or the anchor's
    -- when `fallback_reason` is set
    p REAL NOT NULL,
    pick_team_id INTEGER,
    -- missing_inputs | no_model_file | feature_order | invalid_model
    fallback_reason TEXT,
    fallback_detail TEXT,
    -- the anchor's P(team A wins) at the same instant, when it had one
    anchor_p REAL,
    forecasted_at TEXT NOT NULL,
    -- NULL until the Match finished: win_a | win_b | void
    outcome TEXT,
    scored_at TEXT,
    UNIQUE (bot, match_id, model_version)
);
CREATE INDEX forecast_log_unscored ON forecast_log(bot) WHERE outcome IS NULL;

-- When the monitoring report was last pushed and the daily summary sent.
CREATE TABLE monitor_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
