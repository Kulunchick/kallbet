-- Ticket #71 (spec #67): the Event title of a stored Match, for the retrain
-- job's training matrix. The research table's Event is the PandaScore serie
-- (fs_matches.serie_id) and its title "<league> <serie full name>"; a title
-- naming an RMR or a Qualifier marks a qualifier, which is never trained on
-- (kbml/table.py, lab/runner.rs::is_qualifier). NULL: written before this
-- column existed; the next collector pass or backfill fills it.
ALTER TABLE fs_matches ADD COLUMN event TEXT;
