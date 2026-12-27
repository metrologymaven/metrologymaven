# `CORE.PRJ.TPL.PKG` Fixtures

Licence: **CC-BY-4.0** (synthetic clean-room test fixtures authored for Metrology Maven).

## Contents

Generated deterministically by `make_fixtures.py` (Python 3 standard library only):

- `expected_id.txt` — expected `sha256:<64 hex>` template ID of `good/template.json` (kept outside `good/` because a valid template package may contain only `template.json` and its listed blob files).
- `good/` — valid schema version 1 template package (`template.json` in RFC 8785 canonical JSON + 3 bare 64-lowercase-hex blob files) (`AC-1`).
- `bad_blob/` — copy of `good/` with one byte flipped in the first blob file (`AC-2`, `AC-3`).
- `missing_blob/` — copy of `good/` with the second listed blob file omitted (`AC-2`).
- `extra_file/` — copy of `good/` with an unlisted file `unlisted.txt` added (`AC-2`).

## Regenerate and Verify

```bash
python3 fixtures/core/prj/tpl/pkg/make_fixtures.py
python3 fixtures/core/prj/tpl/pkg/make_fixtures.py --check
sha256sum fixtures/core/prj/tpl/pkg/good/template.json
cat fixtures/core/prj/tpl/pkg/expected_id.txt
```
