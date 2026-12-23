-- A check of the next piece took the place of the result of the piece before. A result that no later
-- one of its own stage replaced, and only one of another stage, counts again.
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
