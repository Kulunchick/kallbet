-- Ticket #69 (spec #67): the feature store of the opt-in forecaster.
--
-- Every time is UTC microseconds (INTEGER). Every row carries
--   fetched_at:  when the collector last wrote it;
--   finished_at: the instant from which a feature may read it (a Match's
--                known finish, a ranking's end of day, a page's observation).
--                A row is visible to a Match only when finished_at < cutoff;
--                NULL = not known yet, never read.
-- Writes are idempotent upserts keyed by the source's own ids.
-- Valve standings (vrs_snapshots) and market prices are the existing tables.

-- Finished Matches of every tier, from PandaScore.
CREATE TABLE fs_matches (
    match_id INTEGER PRIMARY KEY,           -- PandaScore Match id
    tournament_id INTEGER,
    serie_id INTEGER,
    tier TEXT,                              -- PandaScore tournament tier, lowercase
    team_a_id INTEGER,
    team_a TEXT NOT NULL,
    team_a_key TEXT NOT NULL,               -- team_names::team_key
    team_b_id INTEGER,
    team_b TEXT NOT NULL,
    team_b_key TEXT NOT NULL,
    format TEXT,                            -- bo1 | bo3 | bo5
    scheduled_at INTEGER,
    begin_at INTEGER,
    cutoff INTEGER NOT NULL,                -- min(Scheduled Start - 15 min, actual start)
    a_won INTEGER NOT NULL,
    score_a INTEGER,
    score_b INTEGER,
    finished_at INTEGER,                    -- reported end, if after the start
    fetched_at INTEGER NOT NULL
);
CREATE INDEX fs_matches_finished ON fs_matches(finished_at);

-- Parsed HLTV /matches/<id> records. `details` is the research record shape
-- (kbml hltv_data): started_at, veto [{team, action, map_name}], overall and
-- per_map player stats, halves (CT/T side of every half score), sides
-- (per-player CT-only and T-only stats), lineups and igl ([[ids], [ids]]).
-- Never odds.
CREATE TABLE fs_hltv_records (
    hltv_match_id INTEGER PRIMARY KEY,
    match_id INTEGER UNIQUE,                -- linked PandaScore Match; NULL until linked
    team_a TEXT NOT NULL,
    team_a_key TEXT NOT NULL,
    team_a_id INTEGER,
    team_b TEXT NOT NULL,
    team_b_key TEXT NOT NULL,
    team_b_id INTEGER,
    event_id INTEGER,
    event_name TEXT,
    format TEXT,
    started_at INTEGER NOT NULL,
    lan INTEGER,
    details TEXT NOT NULL,
    finished_at INTEGER,                    -- the linked Match's known finish
    fetched_at INTEGER NOT NULL
);
CREATE INDEX fs_hltv_records_finished ON fs_hltv_records(finished_at);

-- Played maps of a record (with a winner), in page order.
CREATE TABLE fs_hltv_maps (
    hltv_match_id INTEGER NOT NULL REFERENCES fs_hltv_records(hltv_match_id),
    position INTEGER NOT NULL,
    map_name TEXT NOT NULL,
    a_won INTEGER NOT NULL,
    score_a INTEGER,
    score_b INTEGER,
    finished_at INTEGER,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (hltv_match_id, position)
);

-- The pre-match section of a match page (kbml hltv_html `pre`), in page
-- team order: rank badges, lineups with stand-in / role markers, past
-- matches, streaks, head-to-head, note with coach substitutes.
-- finished_at = when this view was observable: the fetch time for a page
-- read before the Match; Match cutoff - 1 us for a projection reconstructed
-- from a page read afterwards (the research archive, `projected` = 1).
CREATE TABLE fs_hltv_pages (
    hltv_match_id INTEGER NOT NULL,
    finished_at INTEGER NOT NULL,
    match_id INTEGER,                       -- linked PandaScore Match, when known
    team_a_key TEXT NOT NULL,
    team_b_key TEXT NOT NULL,
    team_a_id INTEGER,
    team_b_id INTEGER,
    started_at INTEGER,
    lan INTEGER,
    details TEXT,                           -- NULL: the page had no pre section
    projected INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (hltv_match_id, finished_at)
);
CREATE INDEX fs_hltv_pages_match ON fs_hltv_pages(match_id);

-- HLTV rank badges (world ranking only; the VRS badge is never read), dated
-- by the end of the UTC day of the ranking they link to.
CREATE TABLE fs_hltv_rank_badges (
    team_key TEXT NOT NULL,
    finished_at INTEGER NOT NULL,
    rank INTEGER NOT NULL,
    hltv_team_id INTEGER,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (team_key, finished_at, rank)
);

-- Weekly HLTV world rankings, known from the end of their UTC day.
CREATE TABLE fs_hltv_ranking_weeks (
    week TEXT PRIMARY KEY,                  -- YYYY-MM-DD
    finished_at INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL
);
CREATE TABLE fs_hltv_ranking_entries (
    week TEXT NOT NULL REFERENCES fs_hltv_ranking_weeks(week),
    position INTEGER NOT NULL,              -- page order
    rank INTEGER NOT NULL,
    team_id INTEGER NOT NULL,
    team_name TEXT NOT NULL,
    team_key TEXT NOT NULL,
    points INTEGER NOT NULL,
    PRIMARY KEY (week, position)
);

-- Dated request-level inputs recorded when they were read: the market's
-- series probability and the Valve estimate for team A of (team_a_key,
-- team_b_key, format). match_id 0: a hypothetical pairing.
CREATE TABLE fs_observations (
    kind TEXT NOT NULL CHECK (kind IN ('market', 'vrs')),
    match_id INTEGER NOT NULL,
    team_a_key TEXT NOT NULL,
    team_b_key TEXT NOT NULL,
    format TEXT NOT NULL,
    finished_at INTEGER NOT NULL,
    value TEXT NOT NULL,
    source TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (kind, match_id, team_a_key, team_b_key, format, finished_at)
);

-- HLTV match pages still to collect (upcoming listing, past-matches links).
CREATE TABLE fs_hltv_targets (
    hltv_match_id INTEGER PRIMARY KEY,
    source TEXT NOT NULL,                   -- liquipedia | linked
    discovered_at INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    pre_fetched_at INTEGER,                 -- a pre-match view was stored
    done_at INTEGER                         -- the finished record was stored
);

-- Collector bookkeeping: last run and watermark. The HLTV stop is the shared
-- client's (`hltv_stops`, 6800_hltv_guard.sql), not kept here.
CREATE TABLE fs_collector_state (
    collector TEXT PRIMARY KEY,
    last_run_at INTEGER,
    watermark INTEGER
);

-- Bumped by every write, so readers can cache the parsed history.
CREATE TABLE fs_revision (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL
);
INSERT INTO fs_revision(id, revision) VALUES (1, 0);
