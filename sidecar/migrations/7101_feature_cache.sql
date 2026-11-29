-- Ticket #71 (spec #67): the retrain dump's cache of computed feature rows.
-- A finished Match's p3_all at its own cutoff depends only on the rows
-- visible before that cutoff, so it is computed once and reused while those
-- inputs are unchanged:
--   feature_key: SHA-256 of the feature code version and the p3_all column
--                order and antisymmetric flags (other code, other entries);
--   digest:      SHA-256 of the request, the history visible before its
--                cutoff (a running hash over the history in visibility
--                order) and its own market / Valve / page rows. A late row
--                that a Match could see changes the digest, and the entry is
--                recomputed.
--   features:    the p3_all vector as JSON, null = NaN.
CREATE TABLE fs_feature_cache (
    match_id INTEGER NOT NULL,
    feature_key TEXT NOT NULL,
    digest TEXT NOT NULL,
    features TEXT NOT NULL,
    computed_at INTEGER NOT NULL,
    PRIMARY KEY (match_id, feature_key)
);
