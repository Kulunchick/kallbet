-- Ticket #75 (spec #67): the latest monitoring report of the sidecar (live
-- forecaster metrics and collector health), kept for the operator page. One
-- row; every push replaces it. It holds no per-User data.
CREATE TABLE ops_monitoring (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    report TEXT NOT NULL,
    received_at TEXT NOT NULL
);
