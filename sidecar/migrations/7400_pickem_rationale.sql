-- #74: the Rationale of a forecaster Pick'em (the forecaster, the strategy,
-- the simulated chance of at least five correct picks, and how many pairings
-- fell back to the anchor). KallBet's Pick'em has no Rationale field, so the
-- sidecar keeps it beside the submitted payload. NULL for every other Pick'em.
ALTER TABLE submitted_pickems ADD COLUMN rationale TEXT;
