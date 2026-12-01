-- Ticket #79 (spec #77): the Exact Score part of a Prediction.

-- A Prediction's optional Exact Score: the series map score, in the Match's
-- team order (`score_a` maps for team A), always in favour of the picked
-- team (`domain::exact_score::validate`). Both NULL = no Exact Score. They
-- live on the Prediction's own row, so they are replaced with the pick, Lock
-- with it, follow a Match or team re-key and go with the League (cascade).
ALTER TABLE predictions ADD COLUMN score_a INTEGER;
ALTER TABLE predictions ADD COLUMN score_b INTEGER;

-- A `result` Override may also set the map score (in the Match's team
-- order, in favour of `winner`). NULL = the Data Sources' score applies if it
-- agrees with the winner.
ALTER TABLE overrides ADD COLUMN score_a INTEGER;
ALTER TABLE overrides ADD COLUMN score_b INTEGER;

-- When KallBet first saw the Match Finished (NULL while it is not): an Exact
-- Score waits for the map score until 24 hours after it, then is Void.
-- Matches finished before this migration get their last poll, the closest
-- moment known.
ALTER TABLE matches ADD COLUMN finished_at TEXT;
UPDATE matches SET finished_at = updated_at WHERE status = 'finished';
