"""Offline JSON Schema 2020-12 checks independent of the Rust emitter and validator."""
import json
from pathlib import Path

from jsonschema import Draft202012Validator


def read(path):
    return json.loads(path.read_bytes())


repo = Path(__file__).resolve().parents[3]
fixtures = repo / "fixtures/io/qif"
generated = repo / "crates/fid-qif-model"
for schema_path, ir_path in (
    (generated / "qif-json.schema.json", generated / "qif-ir.json"),
    (fixtures / "gen/jschema/mini.schema.json", fixtures / "gen/jschema/mini.ir.json"),
):
    schema = read(schema_path)
    Draft202012Validator.check_schema(schema)
    if len(schema["$defs"]) != len(read(ir_path)["types"]):
        raise ValueError(f"{schema_path} has the wrong number of type definitions")

validate = Draft202012Validator(read(generated / "qif-json.schema.json"))
for golden in sorted((fixtures / "json/proj/golden").glob("*.json")):
    validate.validate(read(golden))
validate.validate(read(fixtures / "json/cmd/ok.json"))
if validate.is_valid(read(fixtures / "json/cmd/bad_schema.json")):
    raise ValueError("A lexical number was accepted as a JSON number")

mini = Draft202012Validator(read(fixtures / "gen/jschema/mini.schema.json"))
item = {"$type": "SpecialType", "@id": 1, "@note": "x"}
doc = {"$form": "qif-json/lossless@1", "Items": {"Item": [item], "Ref": [{"@target": 1}]}}
mini.validate(doc)
for unrelated in ("RefType", "ItemType", None):
    if unrelated:
        item["$type"] = unrelated
    else:
        item.pop("$type")
    if mini.is_valid(doc):
        raise ValueError("A derived attribute was accepted on a base or unrelated type")
