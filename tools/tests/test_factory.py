"""Comprehensive stdlib unittest suite for the modular anti-hallucination factory (`tools/factory.py`)."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parents[1]
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from factory.charter import CharterError, load_charter
from factory.gates import evaluate_gates
from factory.ledger import (
    build_ratcheted_baseline,
    canonical_json_bytes,
    compute_subsystem_trees,
    find_dirty_subsystems,
    load_l2_cards,
    sha256_file,
)
from factory.reachability import scan_workspace
from factory.receipts import verify_and_write_receipt
from factory.report import render_truth_markdown
from factory.seeds_reality import scan_seeds_and_specs


def _make_fake_repo(tmp: Path) -> tuple[Path, dict]:
    """Build a tiny deterministic fixture repo + synthetic `cargo metadata` payload."""
    root = tmp / "repo"
    (root / "crates" / "app-bin" / "src").mkdir(parents=True)
    (root / "crates" / "core-lib" / "src").mkdir(parents=True)
    (root / "crates" / "tool-lint" / "src").mkdir(parents=True)
    (root / "crates" / "orphan-lib" / "src").mkdir(parents=True)
    (root / "spec" / "core" / "math").mkdir(parents=True)
    (root / "spec" / "frozen" / "sub").mkdir(parents=True)
    (root / "seeds").mkdir(parents=True)
    (root / "audit" / "l2").mkdir(parents=True)
    (root / "audit" / "receipts").mkdir(parents=True)
    (root / "audit" / "oracles").mkdir(parents=True)

    (root / "crates" / "app-bin" / "Cargo.toml").write_text('[package]\nname = "app-bin"\n', encoding="utf-8")
    (root / "crates" / "app-bin" / "src" / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
    (root / "crates" / "core-lib" / "Cargo.toml").write_text('[package]\nname = "core-lib"\n', encoding="utf-8")
    (root / "crates" / "core-lib" / "src" / "lib.rs").write_text(
        "/// Doc example mentioning todo!() safely.\n"
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod t { #[test] fn ok() {} }\n",
        encoding="utf-8",
    )
    (root / "crates" / "tool-lint" / "Cargo.toml").write_text('[package]\nname = "tool-lint"\n', encoding="utf-8")
    (root / "crates" / "tool-lint" / "src" / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
    (root / "crates" / "orphan-lib" / "Cargo.toml").write_text('[package]\nname = "orphan-lib"\n', encoding="utf-8")
    (root / "crates" / "orphan-lib" / "src" / "lib.rs").write_text("pub fn unused() {}\n", encoding="utf-8")

    (root / "layers.toml").write_text(
        'order = ["kernel", "app", "tool"]\n'
        "[crates]\n"
        '"core-lib" = "kernel"\n'
        '"orphan-lib" = "kernel"\n'
        '"app-bin" = "app"\n'
        '"tool-lint" = "tool"\n',
        encoding="utf-8",
    )

    (root / "seeds" / "incumbent.md").write_text(
        "# Incumbent\n\n| Seed | Feature |\n|---|---|\n"
        "| INC.FIT.01 | Plane fit |\n"
        "| INC.CT.01 | CT volume |\n"
        "| INC.PER.01 | Persona one |\n"
        "| INC.OPEN.01 | Unbuilt feature |\n",
        encoding="utf-8",
    )
    (root / "seeds" / "out-of-scope.md").write_text(
        "# Out of scope\n\n| Pattern | Reason |\n|---|---|\n| `INC.CT.*` | Deferred |\n",
        encoding="utf-8",
    )

    (root / "spec" / "core" / "math" / "NODE.md").write_text(
        "---\n"
        "id: CORE.MATH\n"
        "status: leaf\n"
        "built_in: [core-lib]\n"
        "covers: [INC.FIT.01, INC.PER.*]\n"
        "---\n# CORE.MATH\n",
        encoding="utf-8",
    )
    (root / "spec" / "frozen" / "sub" / "NODE.md").write_text(
        "---\n"
        "id: FROZEN.SUB\n"
        "status: open\n"
        "covers: [INC.OPEN.01]\n"
        "---\n# FROZEN.SUB\n",
        encoding="utf-8",
    )

    (root / "factory.toml").write_text(
        'schema_version = 1\n'
        '[product]\nid = "demo"\nactive_wedge = "w1"\nsummary = "demo"\n'
        '[direct_to_consumer]\n'
        'human_code_review = false\n'
        'human_manual_qa = false\n'
        'require_execution_receipt_for_l4_plus = true\n'
        'require_independent_reviewer_model = true\n'
        'require_visual_proof_for_ui_releases = true\n'
        'require_clean_env_consumer_smoke = true\n'
        'auto_rollback_on_canary_failure = true\n'
        'release_stages = ["dev", "canary", "beta", "stable"]\n'
        '[shipping]\n'
        'binaries = ["app-bin"]\n'
        'primary_desktop_bin = "app-bin"\n'
        'primary_cli_bin = "app-bin"\n'
        '[scope]\n'
        'active_domains = ["CORE"]\n'
        'frozen_domains = ["FROZEN"]\n'
        '[budgets]\n'
        'max_tool_layer_prod_loc = 100\n'
        'max_todo_macros = 0\n'
        'legacy_orphan_quarantine = ["orphan-lib"]\n'
        '[immutability]\n'
        'protected_paths = ["factory.toml", "audit/baseline.json", "audit/oracles/manifest.json"]\n'
        'human_decision_categories = ["scope_expansion"]\n'
        '[[priorities]]\n'
        'id = "W1-M0"\ntier = "Tier 0"\ntitle = "Factory"\ntarget_grade = "L4"\nexit_signal = "green"\n',
        encoding="utf-8",
    )

    meta = {
        "workspace_members": ["app-bin", "core-lib", "tool-lint", "orphan-lib"],
        "packages": [
            {
                "id": "app-bin",
                "name": "app-bin",
                "manifest_path": str(root / "crates" / "app-bin" / "Cargo.toml"),
                "dependencies": [{"name": "core-lib", "kind": None}],
                "targets": [{"kind": ["bin"]}],
            },
            {
                "id": "core-lib",
                "name": "core-lib",
                "manifest_path": str(root / "crates" / "core-lib" / "Cargo.toml"),
                "dependencies": [],
                "targets": [{"kind": ["lib"]}],
            },
            {
                "id": "tool-lint",
                "name": "tool-lint",
                "manifest_path": str(root / "crates" / "tool-lint" / "Cargo.toml"),
                "dependencies": [],
                "targets": [{"kind": ["bin"]}],
            },
            {
                "id": "orphan-lib",
                "name": "orphan-lib",
                "manifest_path": str(root / "crates" / "orphan-lib" / "Cargo.toml"),
                "dependencies": [],
                "targets": [{"kind": ["lib"]}],
            },
        ],
    }
    return root, meta


class FactoryTest(unittest.TestCase):
    def test_charter_validation_rejects_domain_overlap(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, _ = _make_fake_repo(Path(td))
            bad = (root / "factory.toml").read_text(encoding="utf-8").replace(
                'frozen_domains = ["FROZEN"]', 'frozen_domains = ["CORE"]'
            )
            (root / "factory.toml").write_text(bad, encoding="utf-8")
            with self.assertRaises(CharterError):
                load_charter(root / "factory.toml")

    def test_clean_repo_passes_gates_and_wildcards(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, meta = _make_fake_repo(Path(td))
            charter = load_charter(root / "factory.toml")
            ws = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            ss = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees = compute_subsystem_trees(root, ws, ss)

            self.assertEqual(ws.shipping_crates, ("app-bin", "core-lib"))
            self.assertEqual(ws.orphan_lib_crates, ("orphan-lib",))
            self.assertEqual(ss.seed_stages["INC.FIT.01"], "BUILT_DESKTOP_WIRED")
            self.assertEqual(ss.seed_stages["INC.PER.01"], "BUILT_DESKTOP_WIRED")
            self.assertEqual(ss.seed_stages["INC.CT.01"], "OUT_OF_SCOPE")
            self.assertEqual(ss.seed_stages["INC.OPEN.01"], "SPEC_OPEN")

            findings = evaluate_gates(root, charter, ws, ss, trees)
            self.assertEqual(findings, [])

            md = render_truth_markdown(charter, ws, ss, trees, {}, find_dirty_subsystems(trees, {}, charter.active_domains), findings)
            self.assertIn("PASS", md)
            self.assertIn("W1-M0", md)

    def test_new_orphan_and_tooling_bloat_and_todo_fail(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, meta = _make_fake_repo(Path(td))
            # Add a new unquarantined orphan crate with todo!()
            (root / "crates" / "rogue-lib" / "src").mkdir(parents=True)
            (root / "crates" / "rogue-lib" / "Cargo.toml").write_text('[package]\nname = "rogue-lib"\n', encoding="utf-8")
            (root / "crates" / "rogue-lib" / "src" / "lib.rs").write_text("pub fn f() { todo!() }\n", encoding="utf-8")
            meta["workspace_members"].append("rogue-lib")
            meta["packages"].append(
                {
                    "id": "rogue-lib",
                    "name": "rogue-lib",
                    "manifest_path": str(root / "crates" / "rogue-lib" / "Cargo.toml"),
                    "dependencies": [],
                    "targets": [{"kind": ["lib"]}],
                }
            )
            # Push tool-lint over 100 LOC ceiling
            (root / "crates" / "tool-lint" / "src" / "main.rs").write_text(
                "fn main() {}\n" + ("// line\n" * 105), encoding="utf-8"
            )

            charter = load_charter(root / "factory.toml")
            ws = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            ss = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees = compute_subsystem_trees(root, ws, ss)
            findings = evaluate_gates(root, charter, ws, ss, trees)
            codes = {f.code for f in findings}
            self.assertIn("FACT-NEW-ORPHAN", codes)
            self.assertIn("FACT-TOOLING-BLOAT", codes)
            self.assertIn("FACT-TODO-MACRO", codes)

    def test_diff_blocks_frozen_domain_and_protected_charter(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, meta = _make_fake_repo(Path(td))
            charter = load_charter(root / "factory.toml")
            ws = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            ss = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees = compute_subsystem_trees(root, ws, ss)

            findings = evaluate_gates(
                root,
                charter,
                ws,
                ss,
                trees,
                changed_files=["factory.toml", "spec/frozen/sub/NODE.md"],
            )
            codes = {f.code for f in findings}
            self.assertIn("FACT-IMMUTABLE-TAMPER", codes)
            self.assertIn("FACT-FROZEN-DOMAIN", codes)

            # Overrides permit intentional human updates
            findings_ok = evaluate_gates(
                root,
                charter,
                ws,
                ss,
                trees,
                changed_files=["factory.toml", "spec/frozen/sub/NODE.md"],
                allow_charter_edit=True,
                allow_frozen_domain=True,
            )
            self.assertEqual(findings_ok, [])

    def test_l4_receipt_anti_hallucination_and_tamper_detection(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, meta = _make_fake_repo(Path(td))
            charter = load_charter(root / "factory.toml")
            ws = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            ss = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees = compute_subsystem_trees(root, ws, ss)
            live_sha = trees["CORE.MATH"].source_tree_sha

            card_path = root / "audit" / "l2" / "core.math.toml"
            card_path.write_text(
                f'schema_version = 1\n'
                f'subsystem = "CORE.MATH"\n'
                f'source_tree_sha = "{live_sha}"\n'
                f'depth_grade = "L4"\n'
                f'author_model = "model-a"\n'
                f'reviewer_model = "model-a"\n'
                f'evidence_paths = ["crates/core-lib/src/lib.rs"]\n'
                f'verify_commands = [[{json.dumps(sys.executable)}, "-c", "print(123)"]]\n'
                f'switching_blockers = []\n'
                f'notes = "verified"\n',
                encoding="utf-8",
            )

            # Should reject BOTH self-review AND missing receipt
            findings = evaluate_gates(root, charter, ws, ss, trees)
            codes = {f.code for f in findings}
            self.assertIn("FACT-SELF-REVIEW", codes)
            self.assertIn("FACT-MISSING-RECEIPT", codes)

            # Fix reviewer_model to independent model and execute real receipt
            card_path.write_text(
                card_path.read_text(encoding="utf-8").replace('reviewer_model = "model-a"', 'reviewer_model = "model-b"'),
                encoding="utf-8",
            )
            cards, errs = load_l2_cards(root)
            self.assertEqual(errs, [])
            rpath, rpayload = verify_and_write_receipt(root, cards["CORE.MATH"], trees["CORE.MATH"])
            self.assertTrue(rpayload["all_passed"])
            self.assertTrue(rpath.is_file())

            # Now gates pass cleanly AND subsystem is no longer dirty!
            self.assertEqual(evaluate_gates(root, charter, ws, ss, trees), [])
            self.assertEqual(find_dirty_subsystems(trees, cards, charter.active_domains), {})

            # Editing source code invalidates both card and receipt deterministically!
            (root / "crates" / "core-lib" / "src" / "lib.rs").write_text(
                "pub fn add(a: i32, b: i32) -> i32 { a + b + 1 }\n", encoding="utf-8"
            )
            ws2 = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            trees2 = compute_subsystem_trees(root, ws2, ss)
            findings_stale = evaluate_gates(root, charter, ws2, ss, trees2)
            stale_codes = {f.code for f in findings_stale}
            self.assertIn("FACT-AUDIT-STALE", stale_codes)
            self.assertIn("FACT-RECEIPT-STALE", stale_codes)
            self.assertIn("FACT-RECEIPT-EVIDENCE-DRIFT", stale_codes)

    def test_oracle_manifest_tamper_and_monotonic_ratchet(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root, meta = _make_fake_repo(Path(td))
            fx = root / "audit" / "oracles" / "part.step"
            fx.write_text("ISO-10303-21;\nEND-ISO-10303-21;\n", encoding="utf-8")
            manifest = {
                "schema_version": 1,
                "fixtures": [{"path": "audit/oracles/part.step", "sha256": sha256_file(fx)}],
            }
            (root / "audit" / "oracles" / "manifest.json").write_bytes(canonical_json_bytes(manifest))

            charter = load_charter(root / "factory.toml")
            ws = scan_workspace(root, charter.shipping_binaries, metadata=meta)
            ss = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees = compute_subsystem_trees(root, ws, ss)
            self.assertEqual(evaluate_gates(root, charter, ws, ss, trees), [])

            # Tamper with locked oracle fixture -> FACT-ORACLE-TAMPER
            fx.write_text("TAMPERED\n", encoding="utf-8")
            codes = {f.code for f in evaluate_gates(root, charter, ws, ss, trees)}
            self.assertIn("FACT-ORACLE-TAMPER", codes)

            # Restore fixture, ratchet baseline, then simulate baseline regression
            fx.write_text("ISO-10303-21;\nEND-ISO-10303-21;\n", encoding="utf-8")
            base, changes = build_ratcheted_baseline({}, ws, ss, {})
            self.assertTrue(changes)
            (root / "audit" / "baseline.json").write_bytes(canonical_json_bytes(base))
            self.assertEqual(evaluate_gates(root, charter, ws, ss, trees), [])

            # Simulate seed regression: demote CORE.MATH from leaf+built to open
            (root / "spec" / "core" / "math" / "NODE.md").write_text(
                "---\nid: CORE.MATH\nstatus: open\ncovers: [INC.FIT.01, INC.PER.*]\n---\n",
                encoding="utf-8",
            )
            ss_reg = scan_seeds_and_specs(root, ws, charter.primary_desktop_bin, charter.primary_cli_bin)
            trees_reg = compute_subsystem_trees(root, ws, ss_reg)
            reg_codes = {f.code for f in evaluate_gates(root, charter, ws, ss_reg, trees_reg)}
            self.assertIn("FACT-BASELINE-REGRESSION", reg_codes)


if __name__ == "__main__":
    unittest.main()
