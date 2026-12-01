ALTER TABLE match_detail_polls ADD COLUMN stats_polled_at TEXT;

CREATE TABLE match_player_stats (
    match_id INTEGER NOT NULL REFERENCES matches (id) ON DELETE CASCADE,
    player_id INTEGER NOT NULL REFERENCES players (id),
    rating REAL NOT NULL,
    rating_version TEXT NOT NULL,
    maps_played INTEGER NOT NULL CHECK (maps_played >= 0),
    PRIMARY KEY (match_id, player_id)
);
