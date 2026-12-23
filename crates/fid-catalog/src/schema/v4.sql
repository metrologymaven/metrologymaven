-- What the indexer took from the journal of a project, as a number. Another one, or none, has the project
-- read again from its first entry.
CREATE TABLE project_content (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES project (project_id) ON DELETE CASCADE,
    number INTEGER NOT NULL CHECK (number >= 1)
) STRICT;

-- A check of the next piece took the place of the result of the piece before. A result that no later
-- one of its own stage replaced, and only one of another stage, counts again. Reading the project again does
-- the same, but not while it cannot be reached.
UPDATE entry SET record_status = 'active'
WHERE record_status = 'superseded'
  AND EXISTS (
    SELECT 1 FROM entry AS later
    WHERE later.project_id = entry.project_id AND later.run = entry.run
      AND later.characteristic = entry.characteristic AND later.journal_seq > entry.journal_seq
      AND later.stage <> entry.stage)
  AND NOT EXISTS (
    SELECT 1 FROM entry AS later
    WHERE later.project_id = entry.project_id AND later.run = entry.run
      AND later.characteristic = entry.characteristic AND later.journal_seq > entry.journal_seq
      AND later.stage = entry.stage);
