ALTER TABLE match_detail_polls ADD COLUMN lineups_polled_before_lock INTEGER NOT NULL DEFAULT 0;
ALTER TABLE match_detail_polls ADD COLUMN lineups_retry INTEGER NOT NULL DEFAULT 0;
ALTER TABLE match_detail_polls ADD COLUMN canonical_url TEXT;
