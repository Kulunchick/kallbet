-- Ticket #82 (spec #77): the MVP Pick part of a Prediction.

-- A Prediction's optional MVP Pick: the HLTV player id of the player the
-- Member bets on to be the Match MVP (NULL = none). It lives on the
-- Prediction's own row, so it is replaced with the pick, Locks with it,
-- follows a Match or team re-key and goes with the League (cascade). The pick
-- is kept when the player later leaves the announced lineup; the Match card
-- then flags it. `players` rows are never deleted.
ALTER TABLE predictions ADD COLUMN mvp_player_id INTEGER;
