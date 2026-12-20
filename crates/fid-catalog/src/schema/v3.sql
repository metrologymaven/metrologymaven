-- CSV and AQDEF permit 4096-byte identifiers. Rebuild in this same
-- migration transaction, retaining every row, tag, index and constraint.
ALTER TABLE entry RENAME TO entry_v2;
ALTER TABLE entry_tag RENAME TO entry_tag_v2;
DROP INDEX entry_by_part_characteristic;
DROP INDEX entry_by_project_position;

CREATE TABLE entry (
    project_id TEXT NOT NULL REFERENCES project (project_id) ON DELETE CASCADE,
    record_id TEXT NOT NULL CHECK (length(CAST(record_id AS BLOB)) BETWEEN 1 AND 256),
    part TEXT NOT NULL CHECK (length(CAST(part AS BLOB)) BETWEEN 1 AND 4096),
    revision TEXT CHECK (revision IS NULL OR length(CAST(revision AS BLOB)) BETWEEN 1 AND 256),
    plan TEXT NOT NULL CHECK (length(CAST(plan AS BLOB)) BETWEEN 1 AND 1024),
    run TEXT NOT NULL CHECK (length(CAST(run AS BLOB)) BETWEEN 1 AND 256),
    stage TEXT NOT NULL CHECK (length(CAST(stage AS BLOB)) BETWEEN 1 AND 256),
    characteristic TEXT NOT NULL CHECK (length(CAST(characteristic AS BLOB)) BETWEEN 1 AND 4096),
    timestamp TEXT NOT NULL CHECK (length(timestamp) BETWEEN 20 AND 40 AND timestamp GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]*Z' AND timestamp NOT GLOB '*[^0-9TZ:.-]*'),
    value_literal TEXT CHECK (value_literal IS NULL OR (length(value_literal) BETWEEN 1 AND 64 AND value_literal NOT GLOB '*[^0-9eE.+-]*')),
    unit TEXT CHECK (unit IS NULL OR length(CAST(unit AS BLOB)) BETWEEN 1 AND 64),
    si_value REAL CHECK (si_value IS NULL OR abs(si_value) <= 1.7976931348623157e308),
    decision_outcome TEXT NOT NULL CHECK (decision_outcome IN ('CONFORMS', 'NONCONFORMS', 'INDETERMINATE', 'NOT_DECIDABLE')),
    rule_id TEXT CHECK (rule_id IS NULL OR length(CAST(rule_id AS BLOB)) BETWEEN 1 AND 256),
    evaluation_basis TEXT NOT NULL CHECK (evaluation_basis IN ('POINTS', 'FEATURES', 'RESULTS_ONLY', 'DIRECT_READING')),
    uec_class TEXT NOT NULL CHECK (uec_class IN ('UEC-0', 'UEC-1', 'UEC-2', 'UEC-3')),
    claimed INTEGER NOT NULL CHECK (claimed IN (0, 1)),
    declared_input INTEGER NOT NULL CHECK (declared_input IN (0, 1)),
    uncharacterized_input INTEGER NOT NULL CHECK (uncharacterized_input IN (0, 1)),
    interpretation TEXT NOT NULL CHECK (interpretation IN ('provisional', 'signed_off')),
    record_status TEXT NOT NULL CHECK (record_status IN ('active', 'voided', 'superseded')),
    journal_seq INTEGER NOT NULL CHECK (journal_seq >= 1),
    journal_entry_hash TEXT NOT NULL CHECK (length(journal_entry_hash) = 71 AND substr(journal_entry_hash, 1, 7) = 'sha256:' AND substr(journal_entry_hash, 8) NOT GLOB '*[^0-9a-f]*'),
    entry_status TEXT NOT NULL CHECK (entry_status IN ('ok', 'unverified', 'stale', 'unavailable')),
    PRIMARY KEY (project_id, record_id),
    CHECK ((length(CAST(part AS BLOB)) <= 1024 AND length(CAST(characteristic AS BLOB)) <= 1024)
        OR (rule_id IS 'dr:as-reported-by-source@1' AND uec_class = 'UEC-0'
        AND plan IN ('import.results_csv@1', 'import.results_aqdef@1'))),
    CHECK ((value_literal IS NULL) = (unit IS NULL) AND (value_literal IS NULL) = (si_value IS NULL)),
    CHECK (uec_class <> 'UEC-0' OR value_literal IS NULL),
    CHECK (claimed = 0 OR uec_class = 'UEC-1'),
    CHECK (uec_class NOT IN ('UEC-2', 'UEC-3') OR (declared_input = 0 AND uncharacterized_input = 0)),
    CHECK (uec_class <> 'UEC-0' OR (claimed = 0 AND declared_input = 0 AND uncharacterized_input = 0)),
    CHECK (uec_class <> 'UEC-1' OR claimed + uncharacterized_input = 1),
    CHECK (decision_outcome = 'NOT_DECIDABLE' OR rule_id IS NOT NULL)
) STRICT;

CREATE INDEX entry_by_part_characteristic ON entry (part, characteristic, timestamp, record_id);

CREATE TABLE entry_tag (
    project_id TEXT NOT NULL,
    record_id TEXT NOT NULL,
    tag TEXT NOT NULL CHECK (length(CAST(tag AS BLOB)) BETWEEN 1 AND 128),
    PRIMARY KEY (project_id, record_id, tag),
    FOREIGN KEY (project_id, record_id) REFERENCES entry (project_id, record_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX entry_by_project_position ON entry (project_id, journal_seq);

INSERT INTO entry SELECT * FROM entry_v2;
INSERT INTO entry_tag SELECT * FROM entry_tag_v2;
DROP TABLE entry_tag_v2;
DROP TABLE entry_v2;

-- A supersession addresses a released output by digest. A release may
-- cover multiple records. The journal position and hash remain on entry.
CREATE TABLE entry_output (
    project_id TEXT NOT NULL,
    record_id TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (length(digest) = 71 AND substr(digest, 1, 7) = 'sha256:' AND substr(digest, 8) NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY (project_id, digest, record_id),
    FOREIGN KEY (project_id, record_id) REFERENCES entry (project_id, record_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX output_by_record ON entry_output (project_id, record_id);

-- Only the source claims these lexical results. IO.RES.TRANS.MODEL keeps
-- their evidence distinct from evaluated results and any platform SI value.
CREATE TABLE entry_transcription (
    project_id TEXT NOT NULL,
    record_id TEXT NOT NULL,
    result_entity TEXT NOT NULL CHECK (length(result_entity) = 36),
    source_entity TEXT NOT NULL CHECK (length(source_entity) = 36),
    document BLOB NOT NULL CHECK (length(document) BETWEEN 1 AND 16777216),
    PRIMARY KEY (project_id, record_id),
    FOREIGN KEY (project_id, record_id) REFERENCES entry (project_id, record_id) ON DELETE CASCADE
) STRICT;

CREATE UNIQUE INDEX transcription_by_result ON entry_transcription (project_id, result_entity);
CREATE INDEX transcription_by_source ON entry_transcription (project_id, source_entity);
