-- Ticket #84 (spec #77): the Match MVP part of a `result` Override.

-- A `result` Override may also set the Match MVP (the HLTV player id of a
-- player in the Match's announced lineups). NULL = HLTV's series ratings apply.
ALTER TABLE overrides ADD COLUMN mvp_player_id INTEGER;
