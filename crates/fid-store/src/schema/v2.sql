-- fid-store project.db schema migration 1 -> 2 (spec node CORE.BUS.ROUTE REQ-006..008).
--
-- Replaces the placeholder v1 idempotency table with the per-branch idempotency table
-- keyed by (branch, key), carrying canonical argument and result digests plus the
-- canonical result JSON (NULL when the handler returned no result value).
-- Applied inside the migration runner's BEGIN IMMEDIATE transaction; no transaction
-- control statements here.
--
-- idempotency remains one of the mutable tables (no append-only triggers).

DROP TABLE idempotency;

CREATE TABLE idempotency (
    branch TEXT NOT NULL,
    key TEXT NOT NULL,
    args_digest TEXT NOT NULL
        CHECK (length(args_digest) = 71 AND substr(args_digest, 1, 7) = 'sha256:'
            AND NOT substr(args_digest, 8) GLOB '*[^0-9a-f]*'),
    entry_hash TEXT NOT NULL REFERENCES entries (hash),
    result_digest TEXT NOT NULL
        CHECK (length(result_digest) = 71 AND substr(result_digest, 1, 7) = 'sha256:'
            AND NOT substr(result_digest, 8) GLOB '*[^0-9a-f]*'),
    result_json BLOB,
    PRIMARY KEY (branch, key)
) WITHOUT ROWID;
