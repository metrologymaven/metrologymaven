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
