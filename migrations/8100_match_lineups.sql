CREATE TABLE players (
    id INTEGER PRIMARY KEY,
    nickname TEXT NOT NULL
);

CREATE TABLE match_lineups (
    match_id INTEGER NOT NULL REFERENCES matches (id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams (id),
    player_id INTEGER NOT NULL REFERENCES players (id),
    position INTEGER NOT NULL,
    PRIMARY KEY (match_id, player_id)
);

CREATE TABLE match_detail_polls (
    match_id INTEGER PRIMARY KEY REFERENCES matches (id) ON DELETE CASCADE,
    lineups_polled_at TEXT,
    lineups_polled_after_lock INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE hltv_stops (
    id INTEGER PRIMARY KEY,
    stopped_at TEXT NOT NULL,
    url TEXT NOT NULL,
    status INTEGER NOT NULL,
    reason TEXT NOT NULL,
    body_sha256 TEXT NOT NULL,
    cleared_at TEXT
);

CREATE TABLE hltv_daily_requests (
    day TEXT PRIMARY KEY,
    spent INTEGER NOT NULL
);
