-- Ticket #69 follow-up (spec #67): PandaScore's upcoming Matches, for the
-- Event tier of a live Match (its tournament's tier) before any of its
-- results exist. Times are UTC microseconds, as in 6900_feature_store.sql.
-- finished_at stays NULL here: a finished Match is in fs_matches. Rows are
-- never read as history, only for the tier.
CREATE TABLE fs_upcoming_matches (
    match_id INTEGER PRIMARY KEY,           -- PandaScore Match id
    tournament_id INTEGER,
    serie_id INTEGER,
    tier TEXT,                              -- PandaScore tournament tier, lowercase
    team_a TEXT NOT NULL,
    team_a_key TEXT NOT NULL,               -- team_names::team_key
    team_b TEXT NOT NULL,
    team_b_key TEXT NOT NULL,
    format TEXT,
    scheduled_at INTEGER NOT NULL,
    finished_at INTEGER,
    fetched_at INTEGER NOT NULL
);
CREATE INDEX fs_upcoming_matches_pair ON fs_upcoming_matches(team_a_key, team_b_key);
