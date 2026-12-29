"""Unit tests for tools/ci_scope.py, tools/run_fixture_checks.py, and tools/run_wasm32_tests.py."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))

import ci_scope
import run_fixture_checks
import run_wasm32_tests


class TestCiScope(unittest.TestCase):
    def setUp(self) -> None:
        self.crate_dirs = {
            "fid-types": Path("crates/fid-types"),
            "fid-num": Path("crates/fid-num"),
            "fid-kernel-wasm": Path("crates/fid-kernel-wasm"),
            "fid-wasm-check": Path("crates/fid-wasm-check"),
            "fid-xart": Path("crates/fid-xart"),
            "fid-report": Path("crates/fid-report"),
            "fid-io-dmis": Path("crates/fid-io-dmis"),
            "fid-overlay": Path("crates/fid-overlay"),
            "fid-geo-nurbs": Path("crates/fid-geo-nurbs"),
            "fid-xtask": Path("crates/fid-xtask"),
            "fid-val": Path("crates/fid-val"),
            "fid-guide-wasm": Path("crates/fid-guide-wasm"),
            "fid-render": Path("crates/fid-render"),
        }
        self.fwd_deps = {
            "fid-num": {"fid-types"},
            "fid-kernel-wasm": {"fid-num", "fid-types"},
            "fid-wasm-check": {"fid-types"},
            "fid-xart": {"fid-wasm-check", "fid-types"},
            "fid-report": {"fid-types"},
            "fid-io-dmis": {"fid-types"},
            "fid-overlay": {"fid-types"},
            "fid-geo-nurbs": {"fid-num"},
            "fid-xtask": {"fid-types"},
            "fid-val": {"fid-io-dmis", "fid-types"},
            "fid-guide-wasm": {"fid-types"},
            "fid-render": {"fid-types"},
        }
        self.rev_deps = {
            "fid-types": {
                "fid-num",
                "fid-kernel-wasm",
                "fid-wasm-check",
                "fid-xart",
                "fid-report",
                "fid-io-dmis",
                "fid-overlay",
                "fid-xtask",
                "fid-guide-wasm",
                "fid-render",
            },
            "fid-num": {"fid-kernel-wasm", "fid-geo-nurbs"},
            "fid-wasm-check": {"fid-xart"},
            "fid-io-dmis": {"fid-val"},
        }
        self.ext_deps = {
            "fid-kernel-wasm": {"libm"},
            "fid-report": {"serde"},
            "fid-overlay": {"wgpu"},
        }
        self.wasm32 = {"fid-num", "fid-geo-nurbs", "fid-types"}

    def _run(self, event: str, files: list[str] | None, ext: set[str] | None = None) -> dict[str, str]:
        return ci_scope.compute_scope(
            event=event,
            files=files,
            crate_dirs=self.crate_dirs,
            rev_deps=self.rev_deps,
            fwd_deps=self.fwd_deps,
            ext_deps=self.ext_deps,
            wasm32_crates=self.wasm32,
            changed_external_deps=ext or set(),
            root=ROOT,
        )

    def test_spec_only_pr_skips_rust_and_kernel_workflows(self) -> None:
        out = self._run("pull_request", ["spec/viz/NODE.md", "decisions/D-052.md", "README.md"])
        self.assertEqual(out["rust"], "false")
        self.assertEqual(out["mode"], "skip")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_deny"], "false")

    def test_leaf_crate_pr_uses_affected_mode_and_skips_unrelated_heavy_jobs(self) -> None:
        out = self._run(
            "pull_request",
            ["crates/fid-overlay/src/lib.rs", "spec/viz/overlay/NODE.md", "ci/fixture-checks.txt"],
        )
        self.assertEqual(out["rust"], "true")
        self.assertEqual(out["mode"], "affected")
        self.assertEqual(out["crates"], "-p fid-overlay")
        self.assertEqual(out["wasm_crates"], "NONE")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_tmpl_fuzz"], "false")
        self.assertEqual(out["run_nurbs_oracle"], "false")
        self.assertEqual(out["run_deny"], "false")

    def test_workspace_only_cargo_lock_does_not_trigger_xart_or_full_mode(self) -> None:
        out = self._run(
            "pull_request",
            ["crates/fid-overlay/Cargo.toml", "crates/fid-overlay/src/lib.rs", "Cargo.lock"],
            ext=set(),
        )
        self.assertEqual(out["mode"], "affected")
        self.assertEqual(out["crates"], "-p fid-overlay")
        self.assertEqual(out["run_deny"], "true")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")

    def test_kernel_crate_pr_triggers_kernel_repro_xart_and_wasm32(self) -> None:
        out = self._run("pull_request", ["crates/fid-num/src/lib.rs"])
        self.assertEqual(out["mode"], "affected")
        self.assertIn("-p fid-num", out["crates"])
        self.assertIn("-p fid-kernel-wasm", out["crates"])
        self.assertIn("-p fid-geo-nurbs", out["crates"])
        self.assertEqual(out["run_kernel_repro"], "true")
        self.assertEqual(out["run_xart"], "true")
        self.assertEqual(out["run_wasm32"], "true")
        self.assertEqual(out["wasm_crates"], "fid-geo-nurbs,fid-num")
        self.assertEqual(out["run_nurbs_oracle"], "true")

    def test_golden_calls_run_through_both_kernel_artifacts(self) -> None:
        for calls in ["fixtures/man/asm/golden-v1.txt", "fixtures/man/repro/calls-reference-v1.txt"]:
            out = self._run("pull_request", [calls])
            self.assertEqual((out["run_kernel_repro"], out["run_wasm_kernel"]), ("true", "true"), calls)
        self.assertEqual(self._run("pull_request", ["fixtures/viz/labels/part20/project.json"])["run_kernel_repro"], "false")

    def test_validation_tables_run_the_reference_module(self) -> None:
        out = self._run("pull_request", ["crates/fid-val/rdl/mappings.toml"])
        self.assertEqual((out["run_wasm_kernel"], out["run_wasm32"]), ("true", "true"))
        self.assertEqual((out["run_kernel_repro"], out["run_xart"]), ("false", "false"))
        # A crate that the tool is built from does not start the job by itself.
        out = self._run("pull_request", ["crates/fid-io-dmis/src/lib.rs"])
        self.assertIn("fid-val", out["crates"])
        self.assertEqual(out["run_wasm_kernel"], "false")

    def test_wide_core_crate_promotes_to_full_mode(self) -> None:
        out = self._run("pull_request", ["crates/fid-types/src/lib.rs"])
        self.assertEqual(out["mode"], "full")
        self.assertEqual(out["crates"], "")
        self.assertEqual(out["wasm_crates"], "ALL")

    def test_push_and_merge_group_always_run_full(self) -> None:
        for ev in ("push", "merge_group", "workflow_dispatch"):
            out = self._run(ev, ["spec/NODE.md"])
            self.assertEqual(out["mode"], "full", ev)
            self.assertEqual(out["run_kernel_repro"], "true", ev)
            self.assertEqual(out["run_xart"], "true", ev)

    def test_lockfile_external_diff_ignores_workspace_only_entries(self) -> None:
        base = """
[[package]]
name = "fid-a"
version = "0.0.1"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaa"
"""
        head_ws_only = base + '\n[[package]]\nname = "fid-b"\nversion = "0.0.1"\n'
        self.assertEqual(ci_scope.external_deps_diff(base, head_ws_only), set())
        head_ext_bump = base.replace('version = "1.0.0"', 'version = "1.0.1"')
        self.assertEqual(ci_scope.external_deps_diff(base, head_ext_bump), {"serde"})

    def test_site_guide_and_test_guide_only_pr_skips_rust_workflows(self) -> None:
        out = self._run(
            "pull_request",
            [
                "site/build.py",
                "site/src/workbench.js",
                "guide/topics/alignment.json",
                "tools/tests/test_guide.py",
            ],
        )
        self.assertEqual(out["rust"], "false")
        self.assertEqual(out["mode"], "skip")
        self.assertEqual(out["affected_count"], "0")
        self.assertEqual(out["wasm_crates"], "NONE")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_msrv"], "false")
        self.assertEqual(out["run_deny"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")

    def test_guide_wasm_pr_with_workspace_lock_and_test_guide_uses_affected_mode(self) -> None:
        out = self._run(
            "pull_request",
            [
                "crates/fid-guide-wasm/Cargo.toml",
                "crates/fid-guide-wasm/src/lib.rs",
                "Cargo.lock",
                "site/build.py",
                "tools/tests/test_guide.py",
            ],
            ext=set(),
        )
        self.assertEqual(out["rust"], "true")
        self.assertEqual(out["mode"], "affected")
        self.assertEqual(out["crates"], "-p fid-guide-wasm")
        self.assertEqual(out["affected_count"], "1")
        self.assertEqual(out["wasm_crates"], "NONE")
        self.assertEqual(out["run_deny"], "true")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")

    def test_factory_audit_and_prompts_only_pr_skips_rust_workflows(self) -> None:
        out = self._run(
            "pull_request",
            [
                "factory.toml",
                "audit/baseline.json",
                "audit/l2/io.mesh.toml",
                "audit/receipts/io.mesh.json",
                "audit/oracles/manifest.json",
                "prompts/audit-subsystem.md",
                "tools/factory.py",
                "tools/factory/gates.py",
                "tools/tests/test_factory.py",
                ".github/workflows/factory-gate.yml",
            ],
        )
        self.assertEqual(out["rust"], "false")
        self.assertEqual(out["mode"], "skip")
        self.assertEqual(out["affected_count"], "0")
        self.assertEqual(out["wasm_crates"], "NONE")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_msrv"], "false")
        self.assertEqual(out["run_deny"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")

    def test_other_tools_paths_still_fail_closed_to_full_mode(self) -> None:
        for path in (
            "tools/ci_scope.py",
            "tools/tests/test_ci_tools.py",
            "tools/scope.py",
            "tools/tests/test_guide_extra.py",
            "tools/factory_extra.py",
            "tools/factory/../ci_scope.py",
            "audit_extra/baseline.json",
            ".github/workflows/rust.yml",
            ".github/workflows/factory-gate-extra.yml",
            "guide_extra/topics.json",
        ):
            out = self._run("pull_request", [path, "tools/tests/test_guide.py"])
            self.assertEqual(out["mode"], "full", path)
            self.assertEqual(out["rust"], "true", path)
            self.assertEqual(out["wasm_crates"], "ALL", path)

    def test_push_and_merge_group_on_guide_paths_still_run_full(self) -> None:
        for ev in ("push", "merge_group", "workflow_dispatch"):
            out = self._run(
                ev,
                ["guide/topics/alignment.json", "tools/tests/test_guide.py"],
            )
            self.assertEqual(out["mode"], "full", ev)
            self.assertEqual(out["rust"], "true", ev)
            self.assertEqual(out["wasm_crates"], "ALL", ev)
            self.assertEqual(out["run_kernel_repro"], "true", ev)
            self.assertEqual(out["run_xart"], "true", ev)

    def test_non_canonical_and_traversal_paths_fail_closed_solo_and_mixed(self) -> None:
        payloads = (
            "guide/../crates/fid-num/src/lib.rs",
            "guide/topics/../../Cargo.toml",
            "guide/..",
            "guide/./../crates/fid-num/src/lib.rs",
            "guide/foo\\..\\..\\Cargo.toml",
            "guide/topics/a.json\nCargo.toml",
            "guide/topics/a.json\rCargo.toml",
            "guide/topics/a.json\x00.rs",
            "guide/topics/a.json\x7f.rs",
            "guide/topics/a.json\tCargo.toml",
            "guide/",
            "guide/.",
            "guide/./topics/a.json",
            "guide//topics/a.json",
            "/guide/topics/a.json",
            "",
            "site/../crates/fid-num/src/lib.rs",
            "spec/../Cargo.toml",
        )
        all_count = str(len(self.crate_dirs))
        for path in payloads:
            self.assertFalse(ci_scope.is_non_rust_path(path), repr(path))

            solo = self._run("pull_request", [path])
            self.assertEqual(solo["mode"], "full", repr(path))
            self.assertEqual(solo["rust"], "true", repr(path))
            self.assertEqual(solo["wasm_crates"], "ALL", repr(path))
            self.assertEqual(solo["crates"], "", repr(path))
            self.assertEqual(solo["affected_count"], all_count, repr(path))

            mixed = self._run("pull_request", [path, "crates/fid-guide-wasm/src/lib.rs"])
            self.assertEqual(mixed["mode"], "full", repr(path))
            self.assertEqual(mixed["rust"], "true", repr(path))
            self.assertEqual(mixed["wasm_crates"], "ALL", repr(path))
            self.assertEqual(mixed["crates"], "", repr(path))
            self.assertEqual(mixed["affected_count"], all_count, repr(path))

    def test_guide_and_test_guide_near_miss_paths_fail_closed(self) -> None:
        near_misses = (
            "guide",
            "guide-extra/a.json",
            "guides/a.json",
            "tools/tests/test_guide.py.bak",
            "tools/tests/test_guide2.py",
            "tools/tests/test_guide.pyc",
            "./tools/tests/test_guide.py",
            "tools/tests/../ci_scope.py",
            "tools/tests/./test_guide.py",
            "tools//tests/test_guide.py",
            "tools/tests/test_guide.py/",
            "tools/tests/test_guide.py/extra",
            "tools\\tests\\test_guide.py",
            "GUIDE/topics/a.json",
            "TOOLS/TESTS/TEST_GUIDE.PY",
        )
        all_count = str(len(self.crate_dirs))
        for path in near_misses:
            self.assertFalse(ci_scope.is_non_rust_path(path), repr(path))

            solo = self._run("pull_request", [path])
            self.assertEqual(solo["mode"], "full", repr(path))
            self.assertEqual(solo["rust"], "true", repr(path))
            self.assertEqual(solo["wasm_crates"], "ALL", repr(path))
            self.assertEqual(solo["affected_count"], all_count, repr(path))

            mixed = self._run("pull_request", [path, "crates/fid-guide-wasm/src/lib.rs"])
            self.assertEqual(mixed["mode"], "full", repr(path))
            self.assertEqual(mixed["rust"], "true", repr(path))
            self.assertEqual(mixed["wasm_crates"], "ALL", repr(path))
            self.assertEqual(mixed["affected_count"], all_count, repr(path))

        # Legitimate canonical paths with dots inside a filename segment remain non-Rust.
        for valid in ("site/.nojekyll", "guide/topics/a..b.json", "tools/tests/test_guide.py"):
            self.assertTrue(ci_scope.is_non_rust_path(valid), repr(valid))

    def test_benchmarks_scoreboard_only_pr_skips_rust_workflows(self) -> None:
        for files in (
            ["benchmarks/SCOREBOARD.md"],
            ["benchmarks/scoreboard.json"],
            ["benchmarks/SCOREBOARD.md", "benchmarks/scoreboard.json"],
        ):
            out = self._run("pull_request", files)
            self.assertEqual(out["rust"], "false", repr(files))
            self.assertEqual(out["mode"], "skip", repr(files))
            self.assertEqual(out["affected_count"], "0", repr(files))
            self.assertEqual(out["wasm_crates"], "NONE", repr(files))
            self.assertEqual(out["run_wasm32"], "false", repr(files))
            self.assertEqual(out["run_msrv"], "false", repr(files))
            self.assertEqual(out["run_deny"], "false", repr(files))
            self.assertEqual(out["run_xart"], "false", repr(files))
            self.assertEqual(out["run_kernel_repro"], "false", repr(files))

    def test_benchmarks_scoreboard_with_render_crate_uses_affected_mode(self) -> None:
        out = self._run(
            "pull_request",
            [
                "benchmarks/SCOREBOARD.md",
                "benchmarks/scoreboard.json",
                "crates/fid-render/src/lib.rs",
            ],
        )
        self.assertEqual(out["rust"], "true")
        self.assertEqual(out["mode"], "affected")
        self.assertEqual(out["crates"], "-p fid-render")
        self.assertEqual(out["affected_count"], "1")
        self.assertEqual(out["wasm_crates"], "NONE")
        self.assertEqual(out["run_wasm32"], "false")
        self.assertEqual(out["run_deny"], "false")
        self.assertEqual(out["run_xart"], "false")
        self.assertEqual(out["run_kernel_repro"], "false")

    def test_benchmarks_non_scoreboard_files_fail_closed_to_full_mode(self) -> None:
        fail_closed_paths = (
            "benchmarks/baseline.json",
            "benchmarks/targets.toml",
            "benchmarks/other.json",
            "benchmarks",
            "benchmarks/",
            "benchmarks/SCOREBOARD.md.bak",
            "benchmarks/scoreboard.json.bak",
            "benchmarks/scoreboard.md",
            "benchmarks/SCOREBOARD.JSON",
            "BENCHMARKS/SCOREBOARD.md",
            "benchmarks/SCOREBOARD.md/",
            "benchmarks/scoreboard.json/extra",
        )
        all_count = str(len(self.crate_dirs))
        for path in fail_closed_paths:
            self.assertFalse(ci_scope.is_non_rust_path(path), repr(path))

            for files in (
                [path],
                [path, "benchmarks/SCOREBOARD.md", "benchmarks/scoreboard.json"],
                [path, "crates/fid-render/src/lib.rs"],
            ):
                out = self._run("pull_request", files)
                self.assertEqual(out["mode"], "full", repr(files))
                self.assertEqual(out["rust"], "true", repr(files))
                self.assertEqual(out["wasm_crates"], "ALL", repr(files))
                self.assertEqual(out["crates"], "", repr(files))
                self.assertEqual(out["affected_count"], all_count, repr(files))

    def test_benchmarks_traversal_and_non_canonical_paths_fail_closed(self) -> None:
        payloads = (
            "benchmarks/../Cargo.toml",
            "benchmarks/./SCOREBOARD.md",
            "benchmarks//scoreboard.json",
            "./benchmarks/scoreboard.json",
            "./benchmarks/SCOREBOARD.md",
            "benchmarks\\SCOREBOARD.md",
            "benchmarks\\scoreboard.json",
            "/benchmarks/SCOREBOARD.md",
            "/benchmarks/scoreboard.json",
            "benchmarks/..",
            "benchmarks/.",
            "benchmarks/SCOREBOARD.md\nCargo.toml",
            "benchmarks/scoreboard.json\x00.rs",
        )
        all_count = str(len(self.crate_dirs))
        for path in payloads:
            self.assertFalse(ci_scope.is_non_rust_path(path), repr(path))

            solo = self._run("pull_request", [path])
            self.assertEqual(solo["mode"], "full", repr(path))
            self.assertEqual(solo["rust"], "true", repr(path))
            self.assertEqual(solo["wasm_crates"], "ALL", repr(path))
            self.assertEqual(solo["crates"], "", repr(path))
            self.assertEqual(solo["affected_count"], all_count, repr(path))

            mixed = self._run("pull_request", [path, "crates/fid-render/src/lib.rs"])
            self.assertEqual(mixed["mode"], "full", repr(path))
            self.assertEqual(mixed["rust"], "true", repr(path))
            self.assertEqual(mixed["wasm_crates"], "ALL", repr(path))
            self.assertEqual(mixed["crates"], "", repr(path))
            self.assertEqual(mixed["affected_count"], all_count, repr(path))

        for valid in ("benchmarks/SCOREBOARD.md", "benchmarks/scoreboard.json"):
            self.assertTrue(ci_scope.is_non_rust_path(valid), repr(valid))

    def test_push_and_merge_group_on_benchmarks_scoreboard_still_run_full(self) -> None:
        for ev in ("push", "merge_group", "workflow_dispatch"):
            for files in (
                ["benchmarks/SCOREBOARD.md"],
                ["benchmarks/SCOREBOARD.md", "benchmarks/scoreboard.json"],
            ):
                out = self._run(ev, files)
                self.assertEqual(out["mode"], "full", (ev, files))
                self.assertEqual(out["rust"], "true", (ev, files))
                self.assertEqual(out["wasm_crates"], "ALL", (ev, files))
                self.assertEqual(out["run_kernel_repro"], "true", (ev, files))
                self.assertEqual(out["run_xart"], "true", (ev, files))

    @staticmethod
    def _git(repo: Path, *args: str, input_bytes: bytes | None = None) -> bytes:
        proc = subprocess.run(
            ["git", *args],
            cwd=repo,
            input=input_bytes,
            capture_output=True,
            check=True,
        )
        return proc.stdout

    def _init_temp_repo(self, repo: Path) -> str:
        self._git(repo, "init", "-q")
        self._git(repo, "config", "user.email", "ci-test@example.invalid")
        self._git(repo, "config", "user.name", "CI Test")
        self._git(repo, "config", "commit.gpgsign", "false")
        self._git(repo, "config", "core.autocrlf", "false")
        (repo / "benchmarks").mkdir()
        (repo / "benchmarks" / "baseline.json").write_text(
            '{"schema":1,"floors":{}}\n', encoding="utf-8", newline="\n"
        )
        (repo / "benchmarks" / "SCOREBOARD.md").write_text("# Scoreboard\n", encoding="utf-8", newline="\n")
        (repo / "Cargo.toml").write_text('[workspace]\nmembers = []\n', encoding="utf-8", newline="\n")
        (repo / "crates" / "fid-render" / "src").mkdir(parents=True)
        (repo / "crates" / "fid-render" / "src" / "lib.rs").write_text(
            "pub fn render() {}\n", encoding="utf-8", newline="\n"
        )
        self._git(repo, "add", ".")
        self._git(repo, "commit", "-q", "-m", "base")
        return self._git(repo, "rev-parse", "HEAD").decode("ascii").strip()

    def _commit_with_index_paths(
        self,
        repo: Path,
        parent: str | None,
        additions: list[tuple[bytes, bytes]],
        message: str,
    ) -> str:
        """Create a real git commit containing arbitrary raw path bytes (cross-platform, NTFS-safe)."""
        if parent is not None:
            self._git(repo, "read-tree", parent)
        else:
            self._git(repo, "read-tree", "--empty")
        for raw_path, content in additions:
            blob = self._git(repo, "hash-object", "-w", "--stdin", input_bytes=content).decode("ascii").strip()
            entry = f"100644 blob {blob}\t".encode("ascii") + raw_path + b"\n"
            self._git(repo, "update-index", "--index-info", input_bytes=entry)
        tree = self._git(repo, "write-tree").decode("ascii").strip()
        cmd = ["commit-tree", tree]
        if parent is not None:
            cmd.extend(["-p", parent])
        cmd.extend(["-m", message])
        return self._git(repo, *cmd).decode("ascii").strip()

    def test_git_changed_files_genuine_scoreboard_edit_skips_rust(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            base = self._init_temp_repo(repo)
            (repo / "benchmarks" / "SCOREBOARD.md").write_text(
                "# Scoreboard updated\n", encoding="utf-8", newline="\n"
            )
            self._git(repo, "add", "benchmarks/SCOREBOARD.md")
            self._git(repo, "commit", "-q", "-m", "update scoreboard")
            head = self._git(repo, "rev-parse", "HEAD").decode("ascii").strip()

            files = ci_scope.git_changed_files(base, head, root=repo)
            self.assertEqual(files, ["benchmarks/SCOREBOARD.md"])
            out = self._run("pull_request", files)
            self.assertEqual(out["mode"], "skip")
            self.assertEqual(out["rust"], "false")
            self.assertEqual(out["affected_count"], "0")
            self.assertEqual(out["wasm_crates"], "NONE")

            # Empty diff (identical trees) returns [] and skips.
            self._git(repo, "commit", "-q", "--allow-empty", "-m", "empty")
            empty_head = self._git(repo, "rev-parse", "HEAD").decode("ascii").strip()
            self.assertEqual(ci_scope.git_changed_files(head, empty_head, root=repo), [])

    def test_git_changed_files_whitespace_paths_fail_closed(self) -> None:
        all_count = str(len(self.crate_dirs))
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            base = self._init_temp_repo(repo)

            cases = [
                ("benchmarks/SCOREBOARD.md ", [(b"benchmarks/SCOREBOARD.md ", b"sneaky\n")]),
                ("benchmarks/scoreboard.json ", [(b"benchmarks/scoreboard.json ", b"{}\n")]),
                (" benchmarks/SCOREBOARD.md", [(b" benchmarks/SCOREBOARD.md", b"sneaky\n")]),
                ("benchmarks/SCOREBOARD.md\\t", [(b"benchmarks/SCOREBOARD.md\t", b"sneaky\n")]),
                ("benchmarks/SCOREBOARD.md\\u00a0", [("benchmarks/SCOREBOARD.md\u00a0".encode("utf-8"), b"sneaky\n")]),
                (" ", [(b" ", b"space-only\n")]),
                (
                    "trailing-space + fid-render",
                    [
                        (b"benchmarks/SCOREBOARD.md ", b"sneaky\n"),
                        (b"crates/fid-render/src/lib.rs", b"pub fn render() { /* edited */ }\n"),
                    ],
                ),
            ]
            for label, additions in cases:
                head = self._commit_with_index_paths(repo, base, additions, f"case: {label}")
                files = ci_scope.git_changed_files(base, head, root=repo)
                expected_paths = sorted(p.decode("utf-8") for p, _ in additions)
                self.assertEqual(files, expected_paths, label)

                out = self._run("pull_request", files)
                self.assertEqual(out["mode"], "full", label)
                self.assertEqual(out["rust"], "true", label)
                self.assertEqual(out["crates"], "", label)
                self.assertEqual(out["wasm_crates"], "ALL", label)
                self.assertEqual(out["affected_count"], all_count, label)

    def test_git_changed_files_renames_emit_both_paths_and_fail_closed(self) -> None:
        all_count = str(len(self.crate_dirs))
        rename_cases = [
            ("benchmarks/baseline.json", "benchmarks/scoreboard.json", False),
            ("benchmarks/baseline.json", "site/baseline.json", False),
            ("Cargo.toml", "site/Cargo.toml", True),
        ]
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            base = self._init_temp_repo(repo)

            for diff_renames_cfg in (None, "true", "copies"):
                if diff_renames_cfg is not None:
                    self._git(repo, "config", "diff.renames", diff_renames_cfg)
                for src, dst, is_cargo_toml in rename_cases:
                    self._git(repo, "checkout", "-q", "-f", base)
                    self._git(repo, "clean", "-q", "-fdx")
                    (repo / dst).parent.mkdir(parents=True, exist_ok=True)
                    self._git(repo, "mv", src, dst)
                    self._git(repo, "commit", "-q", "-m", f"mv {src} -> {dst}")
                    head = self._git(repo, "rev-parse", "HEAD").decode("ascii").strip()

                    files = ci_scope.git_changed_files(base, head, root=repo)
                    cfg_label = diff_renames_cfg or "default"
                    label = f"diff.renames={cfg_label} {src} -> {dst}"
                    self.assertEqual(files, sorted([src, dst]), label)

                    out = self._run("pull_request", files)
                    self.assertEqual(out["mode"], "full", label)
                    self.assertEqual(out["rust"], "true", label)
                    self.assertEqual(out["crates"], "", label)
                    self.assertEqual(out["wasm_crates"], "ALL", label)
                    self.assertEqual(out["affected_count"], all_count, label)
                    if is_cargo_toml:
                        self.assertEqual(out["run_deny"], "true", label)
                        self.assertEqual(out["run_kernel_repro"], "true", label)
                        self.assertEqual(out["run_xart"], "true", label)

    def test_git_changed_files_two_dot_fallback_and_non_utf8_fail_closed(self) -> None:
        all_count = str(len(self.crate_dirs))
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            base = self._init_temp_repo(repo)

            # Unrelated orphan root commit forces three-dot diff failure -> two-dot fallback.
            orphan_rename = self._commit_with_index_paths(
                repo,
                None,
                [
                    (b"benchmarks/scoreboard.json", b'{"schema":1,"floors":{}}\n'),
                    (b"benchmarks/SCOREBOARD.md", b"# Scoreboard\n"),
                    (b"Cargo.toml", b'[workspace]\nmembers = []\n'),
                    (b"crates/fid-render/src/lib.rs", b"pub fn render() {}\n"),
                ],
                "orphan rename",
            )
            files_rename = ci_scope.git_changed_files(base, orphan_rename, root=repo)
            self.assertEqual(files_rename, ["benchmarks/baseline.json", "benchmarks/scoreboard.json"])
            out_rename = self._run("pull_request", files_rename)
            self.assertEqual(out_rename["mode"], "full")
            self.assertEqual(out_rename["rust"], "true")

            orphan_space = self._commit_with_index_paths(
                repo,
                None,
                [
                    (b"benchmarks/baseline.json", b'{"schema":1,"floors":{}}\n'),
                    (b"benchmarks/SCOREBOARD.md", b"# Scoreboard\n"),
                    (b"benchmarks/SCOREBOARD.md ", b"sneaky\n"),
                    (b"Cargo.toml", b'[workspace]\nmembers = []\n'),
                    (b"crates/fid-render/src/lib.rs", b"pub fn render() {}\n"),
                ],
                "orphan trailing space",
            )
            files_space = ci_scope.git_changed_files(base, orphan_space, root=repo)
            self.assertEqual(files_space, ["benchmarks/SCOREBOARD.md "])
            out_space = self._run("pull_request", files_space)
            self.assertEqual(out_space["mode"], "full")
            self.assertEqual(out_space["rust"], "true")

            # Non-UTF-8 path bytes fail closed to None -> full_scope().
            bad_utf8 = self._commit_with_index_paths(
                repo,
                base,
                [(b"benchmarks/SCOREBOARD.md\xff", b"bad utf8\n")],
                "non-utf8 path",
            )
            self.assertIsNone(ci_scope.git_changed_files(base, bad_utf8, root=repo))
            out_bad = self._run("pull_request", None)
            self.assertEqual(out_bad["mode"], "full")
            self.assertEqual(out_bad["rust"], "true")
            self.assertEqual(out_bad["run_kernel_repro"], "true")
            self.assertEqual(out_bad["run_xart"], "true")
            self.assertEqual(out_bad["affected_count"], all_count)

            # Invalid / flag-like refs fail closed to None.
            for bad_base, bad_head in (
                ("", base),
                (ci_scope.ZERO_SHA, base),
                (base, ""),
                (base, ci_scope.ZERO_SHA),
                ("-p", base),
                (base, "--all"),
                ("deadbeef" * 5, base),
            ):
                self.assertIsNone(ci_scope.git_changed_files(bad_base, bad_head, root=repo), (bad_base, bad_head))

            # git_show returns None on invalid/flag-like refs or non-UTF-8 blob bytes so external_deps_diff fails closed.
            for bad_rev in ("", ci_scope.ZERO_SHA, "-p", "--all"):
                self.assertIsNone(ci_scope.git_show(bad_rev, "Cargo.toml", root=repo), repr(bad_rev))
            bad_lock = self._commit_with_index_paths(repo, base, [(b"Cargo.lock", b"\xff\xfe")], "bad lock")
            self.assertIsNone(ci_scope.git_show(bad_lock, "Cargo.lock", root=repo))
            self.assertEqual(ci_scope.external_deps_diff(ci_scope.git_show(bad_lock, "Cargo.lock", root=repo), ""), {"*"})
            self.assertEqual(ci_scope.git_show(base, "Cargo.toml", root=repo), "[workspace]\nmembers = []\n")

    def test_git_changed_files_malformed_nul_stream_fails_closed(self) -> None:
        ok = subprocess.CompletedProcess(args=["git"], returncode=0, stdout=b"", stderr=b"")
        for bad_stdout in (b"benchmarks/SCOREBOARD.md", b"\x00", b"benchmarks/SCOREBOARD.md\x00\x00"):
            diff_proc = subprocess.CompletedProcess(args=["git"], returncode=0, stdout=bad_stdout, stderr=b"")
            with mock.patch.object(ci_scope.subprocess, "run", side_effect=[ok, ok, diff_proc]):
                self.assertIsNone(ci_scope.git_changed_files("aaaa", "bbbb"), repr(bad_stdout))


class TestFixtureAndWasmRunners(unittest.TestCase):
    def test_fixture_list_sort_and_uniqueness_validation(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "checks.txt"
            p.write_text("# comment\npython a.py\npython b.py\n", encoding="utf-8", newline="\n")
            self.assertEqual(run_fixture_checks.parse_and_validate_list(p), ["python a.py", "python b.py"])
            p.write_text("python b.py\npython a.py\n", encoding="utf-8", newline="\n")
            with self.assertRaises(ValueError):
                run_fixture_checks.parse_and_validate_list(p)
            p.write_text("python a.py\npython a.py\n", encoding="utf-8", newline="\n")
            with self.assertRaises(ValueError):
                run_fixture_checks.parse_and_validate_list(p)

    def test_wasm_batching_and_filtering(self) -> None:
        entries = [
            ("fid-a", []),
            ("fid-b", ["--test", "t1"]),
            ("fid-c", []),
        ]
        cmds = run_wasm32_tests.build_commands(entries, "ALL", use_nextest=True)
        self.assertEqual(len(cmds), 2)
        self.assertEqual(
            cmds[0][1],
            [
                "cargo",
                "nextest",
                "run",
                "--no-fail-fast",
                "--no-tests=pass",
                "--target",
                "wasm32-wasip1",
                "-p",
                "fid-a",
                "-p",
                "fid-c",
            ],
        )
        self.assertEqual(
            cmds[1][1],
            ["cargo", "test", "--target", "wasm32-wasip1", "-p", "fid-b", "--test", "t1"],
        )
        filtered = run_wasm32_tests.build_commands(entries, "fid-c", use_nextest=False)
        self.assertEqual(len(filtered), 1)
        self.assertEqual(filtered[0][1], ["cargo", "test", "--no-fail-fast", "--target", "wasm32-wasip1", "-p", "fid-c"])
        self.assertEqual(run_wasm32_tests.build_commands(entries, "NONE", use_nextest=True), [])

    def test_fixture_affected_selection(self) -> None:
        entries = [
            "python fixtures/geo/nurbs/invert/make_invert_fixtures.py --check",
            "python fixtures/viz/labels/make_part20.py --check",
            "python tools/check_command_defs.py",
            "python tools/rpt_float_lint.py",
        ]
        sel = run_fixture_checks.select_affected_entries(
            entries,
            changed_files=["crates/fid-overlay/src/lib.rs", "fixtures/viz/labels/part20/project.json"],
            added_or_changed_lines={"python fixtures/viz/labels/make_part20.py --check"},
            affected_crates={"fid-overlay"},
        )
        self.assertIn("python fixtures/viz/labels/make_part20.py --check", sel)
        self.assertIn("python tools/check_command_defs.py", sel)
        self.assertNotIn("python fixtures/geo/nurbs/invert/make_invert_fixtures.py --check", sel)
        self.assertNotIn("python tools/rpt_float_lint.py", sel)

    def test_repo_lists_validate_cleanly(self) -> None:
        entries = run_fixture_checks.parse_and_validate_list(ROOT / "ci" / "fixture-checks.txt")
        self.assertGreater(len(entries), 100)
        members = run_wasm32_tests.workspace_member_names(ROOT)
        wasm_entries = run_wasm32_tests.parse_and_validate_wasm_list(ROOT / "ci" / "wasm32-crates.txt", members)
        self.assertGreater(len(wasm_entries), 20)


if __name__ == "__main__":
    unittest.main()
