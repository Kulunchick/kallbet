-- Ticket #68 (spec #67): the shared HLTV client's stop rule and daily budget,
-- persisted so that a restart never resumes HLTV requests after a stop.
-- One row per stop; the open stop is the one with `cleared_at` NULL. Only
-- `kallbet-ai hltv clear-stop` (the operator) sets `cleared_at`.
CREATE TABLE hltv_stops (
    id INTEGER PRIMARY KEY,
    stopped_at TEXT NOT NULL,
    url TEXT NOT NULL,
    status INTEGER NOT NULL,
    reason TEXT NOT NULL,
    -- SHA-256 of the response body that triggered the stop.
    body_sha256 TEXT NOT NULL,
    cleared_at TEXT,
    cleared_note TEXT
);
-- HTTP requests charged per UTC day (`YYYY-MM-DD`), redirect hops included.
CREATE TABLE hltv_daily_requests (
    day TEXT PRIMARY KEY,
    spent INTEGER NOT NULL
);
