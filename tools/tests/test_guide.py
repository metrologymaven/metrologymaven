"""End-to-end verification tests for the Executable Metrology Field Guide
(spec nodes OUTR.DOCS.GUIDE.MAP, OUTR.DOCS.GUIDE.TOPICS, OUTR.DOCS.GUIDE.SITE).

Checks:
1. Dimensional Metrology Field Map schema, live spec node existence, D-054 tiers, vocab hygiene.
2. All 10 Field Guide topic chapters: crate existence, spec node existence, D-045 provisional flags,
   no standards-text leakage or incumbent comparisons (including lab instructions & preset text).
3. Bit-exact execution of every preset through the native `fid-guide-wasm` binary.
4. Bit-exact execution of every preset through the browser WASI shim (`site/src/guide-lab.js`)
   running `site/dist/guide/fid-guide-wasm.wasm` under Node.js WebAssembly, plus single-doc canon.
5. `site/build.py` output: `/guide/` + all topic pages built, < 500 KB budget, nothing in any built
   page, stylesheet or script that loads from another origin, zero inline executable `<script>`
   tags, zero inline `style=` attributes (strict `style-src 'self'`), embedded topic JSON with no
   raw `<`, and the lab's digest-compile-probe order.
6. The staged `site/dist/guide/fid-guide-wasm.wasm` embeds no user-home path.
7. `site/worker.js`, run under Node, relaxes `script-src` on `/guide` and `/guide/...` only.

The WASM parts (4 and 6) skip with a visible reason when the binary is not built, and 7 when Node
is missing, except under `FID_GUIDE_REQUIRE_WASM=1` (set by `.github/workflows/site.yml`), where
they fail.
"""

from __future__ import annotations

import hashlib
import html
import json
import os
import re
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
import scope  # noqa: E402

FIELD_MAP = ROOT / "guide" / "map" / "field-map.json"
TOPICS_DIR = ROOT / "guide" / "topics"
INCUMBENTS = ROOT / "house-rules" / "vocab" / "incumbents.txt"
# Honour CARGO_TARGET_DIR (relative paths resolve against the workspace root, as cargo does).
TARGET = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
NATIVE_BIN = TARGET / "debug" / ("fid-guide-wasm.exe" if os.name == "nt" else "fid-guide-wasm")
WASM_BIN = TARGET / "wasm32-wasip1" / "release" / "fid-guide-wasm.wasm"
DIST = ROOT / "site" / "dist"
STAGED_WASM = DIST / "guide" / "fid-guide-wasm.wasm"
# The site workflow sets this: there a missing WASM binary is a failure, never a skip. Other
# runners (the fixture-checks step, a contributor's machine) skip the WASM parts visibly.
REQUIRE_WASM = os.environ.get("FID_GUIDE_REQUIRE_WASM") == "1"
# User-home paths a build must not leak into the staged binary (#567). `/home/runner` is the
# GitHub runner's own home and is allowed.
HOME_PATH_RES = (
    re.compile(rb"[A-Za-z]:[\\/]+Users[\\/]+", re.I),
    re.compile(rb"/home/(?!runner(?![A-Za-z0-9._-]))[A-Za-z0-9._-]+"),
    re.compile(rb"/Users/[A-Za-z0-9._-]+/"),
)


def _load_incumbent_terms() -> list[str]:
    terms = []
    for line in INCUMBENTS.read_text(encoding="utf-8").splitlines():
        s = line.strip()
        if s and not s.startswith("#"):
            terms.append(s)
    return terms


def _check_vocab_hygiene(text: str, where: str, incumbents: list[str]) -> list[str]:
    errors: list[str] = []
    # VC002/VC003: never name incumbent products in Field Guide copy.
    for term in incumbents:
        if re.search(rf"\b{re.escape(term)}\b", text):
            errors.append(f"{where}: mentions external incumbent name `{term}`")
    # VC001 / CL001: regulated claim words require an explicit standard designator in the same sentence.
    claim_re = re.compile(
        r"\b(certif(?:y|ies|ied|ying|ication)|compliant|conformant|validat(?:e|es|ed|ing)|traceab(?:le|ility))\b",
        re.I,
    )
    desig_re = re.compile(r"\b(ISO|ASME|JCGM|VDA|AIAG|ASTM|RFC|IEEE|PTB|VDI)\b")
    for sent in re.split(r"(?<=[.!?])\s+", text):
        if claim_re.search(sent) and not desig_re.search(sent):
            errors.append(f"{where}: unqualified regulated claim wording in sentence: {sent!r}")
    return errors


# The page's own canonical URL names this origin; it is metadata, not a load.
_OWN_ORIGIN = "https://metrologymaven.io/"
# The SVG namespace is an identifier passed to createElementNS, not something fetched.
_ALLOWED_JS_URLS = ("http://www.w3.org/2000/svg",)
_HTTP_URL = r"https?://[^\s\"'<>)]+"
_ATTR_URL = r"(?:https?:)?//[^\s\"'<>)]+"
# Double-quoted, single-quoted or unquoted attribute values.
_LOAD_ATTRS = (r"(?<![\w-])(src|srcset|href|xlink:href|data|action|formaction|poster|background|ping|content)"
               r"\s*=\s*(?:\"([^\"]*)\"|'([^']*)'|([^\s>\"']+))")
# A tag, with `>` allowed inside quoted attribute values.
_TAG = r"<([A-Za-z][\w:-]*)\b((?:\"[^\"]*\"|'[^']*'|[^'\">])*)>"
# A protocol-relative URL inside a script string literal: fetch("//host/x"), import('//host/m.js').
_JS_PROTO_REL = r"[\"'`](//[A-Za-z0-9.-]+\.[A-Za-z]{2,}[^\"'`\s]*)"


def _css_loads(rel: str, css: str) -> list[str]:
    found = [f"{rel}: url({u})" for u in re.findall(r"url\(\s*['\"]?(" + _ATTR_URL + ")", css, re.I)]
    found += [f"{rel}: image-set {u}" for u in re.findall(r"image-set\([^)]*?(" + _ATTR_URL + ")", css, re.I)]
    found += [f"{rel}: @import" for _ in re.finditer(r"@import\b", css, re.I)]
    return found


def _third_party_loads(dist: Path) -> list[str]:
    """Everything under `dist` that would make a browser load a resource from another origin."""
    found: list[str] = []
    for f in sorted(dist.rglob("*")):
        if not f.is_file() or f.suffix not in (".html", ".svg", ".css", ".js", ".mjs"):
            continue
        rel = f.relative_to(dist).as_posix()
        text = f.read_text(encoding="utf-8", errors="replace")
        if f.suffix in (".html", ".svg"):
            for m in re.finditer(_TAG, text):
                tag, attrs = m.group(1).lower(), m.group(2)
                for am in re.finditer(_LOAD_ATTRS, attrs, re.I):
                    name = am.group(1).lower()
                    val = next(g for g in am.group(2, 3, 4) if g is not None)
                    if name == "content" and not (tag == "meta" and re.search(r"http-equiv", attrs, re.I)):
                        continue  # only <meta http-equiv="refresh" content="0;url=..."> loads anything
                    if tag == "a" and name == "href":
                        continue  # a link the reader may follow, not a load
                    if (tag == "link" and name == "href" and re.search(r"\brel\s*=\s*[\"']?canonical", attrs, re.I)
                            and val.startswith(_OWN_ORIGIN)):
                        continue
                    if re.search(_ATTR_URL, val):
                        found.append(f"{rel}: <{tag} {name}={val!r}>")
            for sm in re.finditer(r"<style\b[^>]*>(.*?)</style>", text, re.S | re.I):
                found += _css_loads(f"{rel} <style>", sm.group(1))
        elif f.suffix == ".css":
            found += _css_loads(rel, text)
        else:
            found += [f"{rel}: {u}" for u in re.findall(_HTTP_URL, text) if u not in _ALLOWED_JS_URLS]
            found += [f"{rel}: {u}" for u in re.findall(_JS_PROTO_REL, text)]
    return found


_WORKER_CSP_JS = r"""
const fs = require("fs"), os = require("os"), path = require("path"), url = require("url");
const [workerSrc, pathsJson] = process.argv.slice(1);
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "worker-"));
const mod = path.join(tmp, "worker.mjs");
fs.copyFileSync(workerSrc, mod);
const paths = JSON.parse(pathsJson);
(async () => {
  const worker = (await import(url.pathToFileURL(mod).href)).default;
  const env = { ASSETS: { fetch: async () => new Response("<!doctype html>", { headers: { "content-type": "text/html" } }) } };
  const out = {};
  for (const p of paths) {
    const res = await worker.fetch(new Request("https://metrologymaven.io" + p), env);
    out[p] = { status: res.status, csp: res.headers.get("content-security-policy"),
               nosniff: res.headers.get("x-content-type-options"), referrer: res.headers.get("referrer-policy") };
  }
  fs.rmSync(tmp, { recursive: true, force: true });
  console.log(JSON.stringify(out));
})().catch((e) => { console.error(e.stack || String(e)); process.exit(1); });
"""


class FieldGuideTest(unittest.TestCase):
    def test_ac7_worker_relaxes_script_policy_only_under_guide(self) -> None:
        """Runs site/worker.js under Node and reads the policy it sets on each path."""
        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required to run site/worker.js (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; worker CSP check SKIPPED")
        guide = ["/guide", "/guide/", "/guide/workbench/", "/guide/fits/", "/guide/decisions/", "/guide/fid-guide-wasm.wasm"]
        other = ["/", "/benchmarks/", "/quickstart/", "/status/", "/guide-x/", "/guidebook", "/Guide/", "/guide.",
                 "/%67uide/", "/guide%2f", "/guide-lab.js", "/workbench.js", "/apps/report/", "/404"]
        proc = subprocess.run([node, "-e", _WORKER_CSP_JS, str(ROOT / "site" / "worker.js"), json.dumps(guide + other)],
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        got = json.loads(proc.stdout)
        strict = ("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'none'; "
                  "frame-ancestors 'none'; base-uri 'none'")
        relaxed = strict.replace("script-src 'none'", "script-src 'self' 'wasm-unsafe-eval'")
        for p in guide:
            self.assertEqual(got[p]["csp"], relaxed, p)
        for p in other:
            self.assertEqual(got[p]["csp"], strict, p)
        for p, r in got.items():
            self.assertEqual(r["nosniff"], "nosniff", p)
            self.assertEqual(r["referrer"], "strict-origin-when-cross-origin", p)

    def _require_wasm_or_skip(self, what: str) -> None:
        """Fails under FID_GUIDE_REQUIRE_WASM=1 when the WASM binary is missing, else skips visibly."""
        if WASM_BIN.exists():
            return
        msg = f"{what}: {os.path.relpath(WASM_BIN, ROOT)} is not built"
        if REQUIRE_WASM:
            self.fail(msg + " (FID_GUIDE_REQUIRE_WASM=1); run "
                      "cargo build --release --target wasm32-wasip1 -p fid-guide-wasm first")
        self.skipTest(msg + "; SKIPPED (set FID_GUIDE_REQUIRE_WASM=1 to make this a failure)")

    @classmethod
    def setUpClass(cls) -> None:
        rep = scope.Report()
        cls.nodes = scope.load_nodes(rep)
        cls.by_id = {n.id: n for n in cls.nodes}
        cls.incumbents = _load_incumbent_terms()
        cls.fmap = json.loads(FIELD_MAP.read_text(encoding="utf-8"))
        cls.topics = [
            json.loads(p.read_text(encoding="utf-8"))
            for p in sorted(TOPICS_DIR.glob("*.json"))
        ]
        cls.topics.sort(key=lambda t: t["order"])

    def test_ac1_field_map_schema_and_live_spec_nodes(self) -> None:
        self.assertEqual(self.fmap["schema"], "field-map/v1")
        self.assertEqual(self.fmap["decision_ref"], "D-054")
        tier_ids = {t["id"] for t in self.fmap["tiers"]}
        self.assertEqual(tier_ids, {"core-1.0", "core-post-1.0", "plugin-companion"})
        self.assertGreaterEqual(len(self.fmap["pillars"]), 10)

        by_pillar = {p["id"]: p for p in self.fmap["pillars"]}
        self.assertEqual(by_pillar["msa-quality-stats"]["tier"], "core-post-1.0")
        self.assertEqual(by_pillar["surface-texture-form"]["tier"], "core-post-1.0")
        self.assertEqual(by_pillar["calibration-lab-verification"]["tier"], "core-post-1.0")
        for pid in (
            "vision-2d-optical",
            "industrial-xray-ct",
            "on-machine-cnc-probing",
            "micro-nano-semi-optics",
            "adjacent-dim-engineering",
        ):
            self.assertEqual(by_pillar[pid]["tier"], "plugin-companion")

        slugs = {t["slug"] for t in self.topics}
        vocab_errors: list[str] = []
        for p in self.fmap["pillars"]:
            self.assertIn(p["tier"], tier_ids)
            self.assertGreater(p["scale_max_m"], p["scale_min_m"])
            for dom in p["spec_domains"]:
                self.assertIn(dom, self.by_id, f"field-map references unknown spec node `{dom}`")
            if p.get("guide_slug") is not None:
                self.assertIn(p["guide_slug"], slugs)
            vocab_errors += _check_vocab_hygiene(
                p["title"] + ". " + p["why"], f"field-map:{p['id']}", self.incumbents
            )
        self.assertEqual(vocab_errors, [], "\n".join(vocab_errors))

    def test_ac2_topics_structure_crates_nodes_and_provisional_labels(self) -> None:
        self.assertEqual(len(self.topics), 10)
        by_slug = {t["slug"]: t for t in self.topics}
        for req_slug in (
            "fits", "gdt", "uncertainty", "decisions", "numerics-replay", "field-map",
            "alignment", "scanning", "spc-msa", "trust-provenance",
        ):
            self.assertIn(req_slug, by_slug)

        self.assertTrue(by_slug["gdt"]["provisional"])
        self.assertTrue(by_slug["decisions"]["provisional"])
        self.assertTrue(by_slug["spc-msa"]["provisional"])

        vocab_errors: list[str] = []
        for t in self.topics:
            self.assertEqual(t["schema"], "guide-topic/v1")
            for crate in t["crates"]:
                self.assertTrue((ROOT / "crates" / crate / "Cargo.toml").exists(), f"missing crate {crate}")
            for nid in t["spec_nodes"]:
                self.assertIn(nid, self.by_id, f"topic {t['slug']} references unknown spec node {nid}")
            self.assertTrue(t.get("cli_example"), f"topic {t['slug']} missing cli_example")
            lab = t.get("lab", {})
            chunks = (
                [t["title"], t["subtitle"], lab.get("instructions", "")]
                + [p for s in t["sections"] for p in s["paragraphs"]]
                + [pr["label"] + ". " + pr["description"] for pr in lab.get("presets", [])]
            )
            vocab_errors += _check_vocab_hygiene(" ".join(chunks), f"topic:{t['slug']}", self.incumbents)

        # Also check user-visible string literals in site/src/guide-lab.js.
        js_src = (ROOT / "site" / "src" / "guide-lab.js").read_text(encoding="utf-8")
        js_strings = " ".join(re.findall(r'"([^"\\]{4,})"', js_src))
        vocab_errors += _check_vocab_hygiene(js_strings, "site/src/guide-lab.js", self.incumbents)
        self.assertEqual(vocab_errors, [], "\n".join(vocab_errors))

    def test_ac3_native_kernel_verifies_every_preset_bit_for_bit(self) -> None:
        if not NATIVE_BIN.exists():
            subprocess.run(["cargo", "build", "-q", "-p", "fid-guide-wasm"], cwd=ROOT, check=True)
        checked = 0
        for t in self.topics:
            for pr in t.get("lab", {}).get("presets", []):
                payload = json.dumps(pr["request"]).encode("utf-8")
                proc = subprocess.run([str(NATIVE_BIN)], input=payload, capture_output=True, check=False)
                self.assertEqual(proc.returncode, 0, f"{t['slug']}/{pr['id']}: {proc.stdout.decode()}")
                resp = json.loads(proc.stdout.decode("utf-8"))
                self.assertTrue(resp["ok"])
                self.assertEqual(
                    resp["result_digest"],
                    pr["expected_digest"],
                    f"digest mismatch for {t['slug']}/{pr['id']}; kernel result: "
                    + json.dumps(resp["result"], sort_keys=True),
                )
                # The no-JS fallback tables render expected_result, so it must be the kernel's
                # own result, not only carry the right digest next to it.
                self.assertEqual(
                    resp["result"],
                    pr["expected_result"],
                    f"expected_result differs from the kernel result for {t['slug']}/{pr['id']}",
                )
                checked += 1
        self.assertGreaterEqual(checked, 27)

    def test_ac4_site_build_csp_and_browser_wasi_bit_identity(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(ROOT / "site" / "build.py")],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        # The policy of every page blocks inline styles (strict style-src 'self' CSP).
        pages = sorted(DIST.rglob("*.html"))
        self.assertGreater(len(pages), 10)
        for p in pages:
            html_text = p.read_text(encoding="utf-8")
            for tag, attrs in re.findall(_TAG, html_text):
                names = re.sub(r"\"[^\"]*\"|'[^']*'", "", attrs)
                self.assertNotRegex(names, r"(?i)(?<![\w-])style\s*=", f"inline style of <{tag}> in {p.relative_to(DIST)}")
            self.assertNotRegex(html_text, r"(?i)<style\b", f"style element in {p.relative_to(DIST)}")
        bars = re.findall(r'<rect width="(\d+)" height="8"/>', (DIST / "status" / "index.html").read_text(encoding="utf-8"))
        self.assertGreater(len(bars), 10)
        self.assertGreater(len(set(bars)), 5)
        self.assertTrue(all(0 <= int(b) <= 100 for b in bars), bars)

        guide_pages = [DIST / "guide" / "index.html"] + [
            DIST / "guide" / t["slug"] / "index.html" for t in self.topics
        ]
        for gp in guide_pages:
            self.assertTrue(gp.exists(), f"missing built page {gp}")
            html_text = gp.read_text(encoding="utf-8")
            self.assertLess(len(html_text.encode("utf-8")), 500_000)
            # No inline executable <script> tags (only type="application/json" or the local guide-lab.js).
            for m in re.finditer(r"<script\b([^>]*)>", html_text, re.I):
                attrs = m.group(1)
                is_json = 'type="application/json"' in attrs
                prefix = "../" * len(gp.parent.relative_to(DIST).parts)
                is_same_origin_src = f'src="{prefix}guide-lab.js"' in attrs
                self.assertTrue(is_json or is_same_origin_src, f"disallowed script tag in {gp}: <script{attrs}>")
            # Zero third-party origins in src= links (REQ-OUTR.SITE-007).
            self.assertIsNone(re.search(r'src="https?://', html_text))
            # No-JS fallback preset tables must render real kernel values, never a generic placeholder.
            self.assertNotIn('<td class="mono">verified</td>', html_text, f"placeholder fallback in {gp}")

        # Only core-1.0 branches link to "their" lab; others may link a related chapter only.
        own_labs = sum(1 for p in self.fmap["pillars"] if p.get("guide_slug") and p["tier"] == "core-1.0")
        index_html = (DIST / "guide" / "index.html").read_text(encoding="utf-8")
        self.assertEqual(index_html.count("Open interactive lab"), own_labs)

        # Every no-JS fallback row shows values from the preset's expected_result (which
        # test_ac3 ties to the kernel) and the preset's digest.
        for t in self.topics:
            presets = t.get("lab", {}).get("presets", [])
            if not presets:
                continue
            page_html = (DIST / "guide" / t["slug"] / "index.html").read_text(encoding="utf-8")
            for pr in presets:
                row_start = page_html.find(f"<tr><td><b>{html.escape(pr['label'])}</b>")
                self.assertGreaterEqual(row_start, 0, f"{t['slug']}/{pr['id']}: no fallback row")
                row = page_html[row_start : page_html.index("</tr>", row_start)]
                cells = re.findall(r"<td[^>]*>(.*?)</td>", row, re.S)
                self.assertEqual(len(cells), 4, f"{t['slug']}/{pr['id']}: fallback row {row!r}")
                self.assertIn(html.escape(pr["expected_digest"][:24]), cells[3])
                shown = html.unescape(cells[2]).split(", ")
                self.assertTrue(shown and shown != [""], f"{t['slug']}/{pr['id']}: empty kernel output cell")
                res = pr["expected_result"]
                for pair in shown:
                    key, sep, val = pair.partition("=")
                    self.assertTrue(sep and key in res, f"{t['slug']}/{pr['id']}: `{pair}` not in expected_result")
                    self.assertEqual(val, str(res[key]), f"{t['slug']}/{pr['id']}: fallback shows {pair}")

        # No page, stylesheet or script loads anything from another origin (REQ-OUTR.SITE-007).
        # Links a reader follows (<a href>) and the page's own canonical URL are not loads; the
        # worker's policy is checked by running it (AC-7).
        self.assertEqual(_third_party_loads(DIST), [])

        # The embedded topic JSON cannot open or close markup: no raw `<` survives.
        for t in self.topics:
            page_html = (DIST / "guide" / t["slug"] / "index.html").read_text(encoding="utf-8")
            m = re.search(r'<script type="application/json" id="guide-topic-data">(.*?)</script>', page_html, re.S)
            if t.get("lab", {}).get("widget_kind") == "field-map-explorer":
                continue  # the map chapter renders its section server-side and embeds no topic JSON
            self.assertIsNotNone(m, f"no embedded topic JSON on {t['slug']}")
            if m:
                self.assertNotIn("<", m.group(1), f"raw '<' in embedded topic JSON of {t['slug']}")
                self.assertEqual(json.loads(m.group(1)), t, f"embedded topic JSON of {t['slug']} changed")

        js_src = (ROOT / "site" / "src" / "guide-lab.js").read_text(encoding="utf-8")
        self.assertIsNone(re.search(r"\.style\.", js_src), "runtime .style. write violates strict style-src 'self'")
        # The lab checks the digest, compiles, runs one probe, and only then declares the kernel live.
        init = js_src[js_src.index("async function initLab()"):]
        order = [init.index(k) for k in ("verifyWasmDigest(", "WebAssembly.compile(", "runKernelWasm(compiled",
                                         "wasmModule = compiled")]
        self.assertEqual(order, sorted(order), "initLab must verify the digest, compile, probe, then go live")

        # The non-WASM checks above have passed; the WASM bit-identity part follows.
        self._require_wasm_or_skip("AC-4 browser WASI bit-identity")
        staged_wasm = STAGED_WASM
        self.assertTrue(staged_wasm.exists())
        expected_sha = "sha256:" + hashlib.sha256(staged_wasm.read_bytes()).hexdigest()
        self.assertIn(expected_sha, (DIST / "guide" / "fits" / "index.html").read_text(encoding="utf-8"))

        js_check = r"""
const fs = require("fs");
const path = require("path");
const { runKernelWasm, topUpWasmPool, verifyWasmDigest } = require(path.resolve("site/src/guide-lab.js"));
const canon = (v) => Array.isArray(v) ? "[" + v.map(canon).join(",") + "]"
  : v && typeof v === "object" ? "{" + Object.keys(v).sort().map((k) => JSON.stringify(k) + ":" + canon(v[k])).join(",") + "}"
  : JSON.stringify(v);
const wasmBytes = fs.readFileSync(path.resolve("site/dist/guide/fid-guide-wasm.wasm"));
const wasmMod = new WebAssembly.Module(wasmBytes);
const topicsDir = path.resolve("guide/topics");
let count = 0;
for (const file of fs.readdirSync(topicsDir).sort()) {
  if (!file.endsWith(".json")) continue;
  const topic = JSON.parse(fs.readFileSync(path.join(topicsDir, file), "utf8"));
  for (const pr of (topic.lab && topic.lab.presets) || []) {
    const out = runKernelWasm(wasmMod, pr.request);
    if (out.exitCode !== 0 || !out.response.ok) {
      throw new Error(`WASM failed on ${file}/${pr.id}: ${out.raw}`);
    }
    if (out.response.result_digest !== pr.expected_digest) {
      throw new Error(`WASM digest mismatch on ${file}/${pr.id}: got ${out.response.result_digest} != ${pr.expected_digest}`);
    }
    if (canon(out.response.result) !== canon(pr.expected_result)) {
      throw new Error(`WASM result differs from expected_result on ${file}/${pr.id}`);
    }
    // Verify Uncertainty Lab UI um-to-m slider round-trip preserves exact preset digests.
    if (pr.op === "unc.propagate") {
      const req2 = JSON.parse(JSON.stringify(pr.request));
      const i0 = req2.params.inputs[0];
      const s1 = Number(((i0.sigma != null ? i0.sigma : i0.half_width) * 1e6).toFixed(6));
      const scaled = Number((s1 * 1e-6).toFixed(9));
      if (i0.sigma != null) i0.sigma = scaled;
      else i0.half_width = scaled;
      const out2 = runKernelWasm(wasmMod, req2);
      if (out2.response.result_digest !== pr.expected_digest) {
        throw new Error(`UI slider round-trip digest drift on ${pr.id}: ${out2.response.result_digest} != ${pr.expected_digest}`);
      }
    }
    count++;
  }
}
// Single-doc canon check (Document B omitted).
const single = runKernelWasm(wasmMod, { op: "canon.digest", params: { json_a: '{"b":1,"a":2}' } });
if (single.exitCode !== 0 || !single.response.ok || single.response.result.canonical_a !== '{"a":2,"b":1}') {
  throw new Error("Single-doc canon.digest failed: " + single.raw);
}
// guide-lab.js accepts the staged module only under the digest the page carries, and refuses
// any other digest before compiling; also exercise the async WASI instance pool path.
(async () => {
  const ready = await topUpWasmPool(wasmMod, 2);
  if (ready < 2) throw new Error("topUpWasmPool did not populate 2 instances: " + ready);
  const pooledOut = runKernelWasm(wasmMod, { op: "canon.digest", params: { json_a: '{"b":1,"a":2}' } });
  if (pooledOut.exitCode !== 0 || !pooledOut.response.ok || pooledOut.response.result_digest !== single.response.result_digest) {
    throw new Error("Pooled runKernelWasm diverged from sync run: " + pooledOut.raw);
  }
  const page = fs.readFileSync(path.resolve("site/dist/guide/fits/index.html"), "utf8");
  const m = page.match(/data-wasm-sha256="(sha256:[0-9a-f]{64})"/);
  if (!m) throw new Error("fits page carries no data-wasm-sha256");
  await verifyWasmDigest(wasmBytes, m[1]);
  let refused = false;
  try { await verifyWasmDigest(wasmBytes, "sha256:" + "0".repeat(64)); } catch (e) { refused = true; }
  if (!refused) throw new Error("verifyWasmDigest accepted a wrong digest");
  console.log(`WASM bit-exact verified ${count} presets + UI round-trip + single-doc canon + async pool + digest gate`);
})().catch((e) => { console.error(e.message); process.exit(1); });
"""
        nproc = subprocess.run(["node", "-e", js_check], cwd=ROOT, capture_output=True, text=True, check=False)
        self.assertEqual(nproc.returncode, 0, nproc.stdout + nproc.stderr)
        self.assertIn("WASM bit-exact verified", nproc.stdout)

    def test_ac5_staged_wasm_has_no_user_home_path(self) -> None:
        self._require_wasm_or_skip("AC-5 staged WASM home-path check")
        if not STAGED_WASM.exists():
            proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                                  capture_output=True, text=True, check=False)
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        raw = STAGED_WASM.read_bytes()
        leaks = sorted({m.group(0).decode("latin-1") for rx in HOME_PATH_RES for m in rx.finditer(raw)})
        self.assertEqual(leaks, [], f"staged {STAGED_WASM.relative_to(ROOT)} embeds user-home paths: {leaks}")

    def test_ac8_live_workbench_csp_vocab_and_wasm_parity(self) -> None:
        """Verifies /guide/workbench/ static page, strict CSP, vocab hygiene, and native-vs-WASM D0 parity."""
        wb_html_path = DIST / "guide" / "workbench" / "index.html"
        if not wb_html_path.exists():
            proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                                  capture_output=True, text=True, check=False)
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertTrue(wb_html_path.exists(), "missing site/dist/guide/workbench/index.html")
        wb_html = wb_html_path.read_text(encoding="utf-8")
        self.assertLess(len(wb_html.encode("utf-8")), 500_000)

        # Only same-origin workbench*.js script tags are permitted.
        for m in re.finditer(r"<script\b([^>]*)>", wb_html, re.I):
            attrs = m.group(1)
            self.assertRegex(attrs, r'src="\.\./\.\./workbench(?:-[a-z0-9]+)?\.js"',
                             f"disallowed script tag on workbench page: <script{attrs}>")

        wb_scripts = sorted((ROOT / "site" / "src").glob("workbench*.js"))
        self.assertGreaterEqual(len(wb_scripts), 10)
        for js_path in wb_scripts:
            src_txt = js_path.read_text(encoding="utf-8")
            self.assertIsNone(re.search(r"\.style\.", src_txt), f"{js_path.name} must not write inline styles")
            self.assertIsNone(re.search(r"\binnerHTML\b", src_txt), f"{js_path.name} must not use innerHTML")
            js_strings = " ".join(
                re.findall(r'"([^"\\]{4,})"', src_txt) + re.findall(r"`([^`\\]{4,})`", src_txt)
            )
            self.assertEqual(_check_vocab_hygiene(js_strings, f"site/src/{js_path.name}", self.incumbents), [])

        css_dist = (DIST / "style.css").read_text(encoding="utf-8")
        for tname in ("light", "dark", "hc", "floor"):
            self.assertIn(f':root[data-theme="{tname}"]', css_dist, f"missing data-theme={tname} block in style.css")

        js_src = (ROOT / "site" / "src" / "workbench.js").read_text(encoding="utf-8")
        init = js_src[js_src.index("async function initWorkbench()"):]
        order = [init.index(k) for k in ("verifyWasmDigest(", "WebAssembly.compile(", "runKernelWasm(compiled",
                                         "wasmModule = compiled")]
        self.assertEqual(order, sorted(order), "initWorkbench must verify the digest, compile, probe, then go live")

        wb_text = re.sub(r"<[^>]+>", " ", re.sub(r"<(script|style)\b[^>]*>.*?</\1>", " ", wb_html, flags=re.S | re.I))
        self.assertEqual(_check_vocab_hygiene(wb_text, "site/dist/guide/workbench/index.html", self.incumbents), [])

        self._require_wasm_or_skip("AC-8 Live Workbench WASM parity")
        if not NATIVE_BIN.exists():
            subprocess.run(["cargo", "build", "-q", "-p", "fid-guide-wasm"], cwd=ROOT, check=True)
        expected_sha = "sha256:" + hashlib.sha256(STAGED_WASM.read_bytes()).hexdigest()
        self.assertIn(expected_sha, wb_html)

        # Run native Rust binary on canonical requests for all workbench operations.
        wb_requests = [
            {"op": "workbench.inspect_part", "params": {"preset": "manifold_pass"}},
            {"op": "workbench.scan_compare", "params": {"preset": "stepped_block", "metric": "point_to_plane"}},
            {
                "op": "workbench.form_fit",
                "params": {
                    "feature": "circle2d",
                    "unit": "mm",
                    "tolerance": 0.050,
                    "expanded_u": 0.004,
                    "points": [
                        [10.018, 0.0], [9.659, 2.588], [8.660, 5.0], [7.071, 7.071],
                        [5.0, 8.660], [2.588, 9.659], [0.0, 10.010], [-2.588, 9.659],
                        [-5.0, 8.660], [-7.071, 7.071], [-8.660, 5.0], [-9.659, 2.588],
                        [-10.015, 0.0], [-9.659, -2.588], [-8.660, -5.0], [-7.071, -7.071],
                        [-5.0, -8.660], [-2.588, -9.659], [0.0, -10.005], [2.588, -9.659],
                        [5.0, -8.660], [7.071, -7.071], [8.660, -5.0], [9.659, -2.588],
                    ],
                },
            },
            {
                "op": "workbench.spc_analyze",
                "params": {
                    "unit": "mm",
                    "lsl": 19.980,
                    "usl": 20.020,
                    "rule_set": "nelson",
                    "values": [
                        20.001, 19.999, 20.002, 19.998, 20.000, 20.001, 19.999, 20.000, 19.998, 20.001,
                        19.999, 20.000, 19.997, 19.999, 20.001, 20.003, 20.005, 20.007, 20.009, 20.012,
                    ],
                },
            },
            {"op": "workbench.mesh_inspect", "params": {"preset": "defective_bracket"}},
            {"op": "workbench.section_slice", "params": {"preset": "flange_ring", "mode": "parallel", "axis": "z", "count": 4}},
            {"op": "workbench.edge_analyze", "params": {"profile": "machined_burr", "burr_mm": 0.18, "theta_deg": 30}},
            {"op": "workbench.cloud_mesh", "params": {"preset": "wing_panel", "smoothing": True}},
            {"op": "workbench.dmt_compare", "params": {"callout": "size_envelope"}},
            {"op": "workbench.gdt_fcf", "params": {"feature_kind": "hole", "modifier": "MMC", "actual_dia_mm": 10.06, "dx_mm": 0.055, "dy_mm": -0.042}},
            {"op": "workbench.pattern_eval", "params": {"preset": "bolt_circle_6", "modifier": "MMC"}},
            {"op": "workbench.unc_budget", "params": {"preset": "cmm_aluminum", "temp_dist": "arcsine", "seed": 2026}},
            {"op": "workbench.decision_risk", "params": {"guard_r": 1.0}},
            {"op": "workbench.primitive_fit", "params": {"primitive": "cone", "form_error_um": 18.0, "noise_um": 3.0}},
            {"op": "workbench.filter_points", "params": {"feature": "circle2", "spike_count": 4, "spike_um": 140.0, "k": 2.5}},
            {"op": "workbench.construct_geom", "params": {"kind": "plane_plane_int", "angle_deg": 60.0, "offset_mm": 18.0}},
            {"op": "workbench.align_methods", "params": {"shift_mm": 14.0, "rot_deg": 8.5, "pad_wear_um": 35.0}},
            {"op": "workbench.nurbs_eval", "params": {"preset": "airfoil_suction", "profile_tol_mm": 0.12, "bump_um": 42.0}},
            {"op": "workbench.kernel_eval", "params": {"algorithm": "fit.cylinder.ls@1.0.0", "form_um": 14.0, "seed": 2026}},
            {"op": "workbench.qif_check", "params": {"preset": "qif3_bearing_fai"}},
            {"op": "workbench.replay_compare", "params": {"determinism": "D1", "same_manifest": False, "same_platform_class": False, "delta_nm": 0.4}},
            {"op": "workbench.num_convert", "params": {"mode": "length", "value": 25.00004, "decimals": 3, "lower_limit": 24.98, "upper_limit": 25.0, "nominal_mm": 25.0, "fit_code": "H7/g6"}},
            {"op": "workbench.fai_export", "params": {"preset": "aerospace_manifold_16", "rule": "iso_guard_band"}},
            {"op": "workbench.dsse_verify", "params": {"preset": "ed25519_valid"}},
            {"op": "workbench.chain_audit", "params": {"attack": "clean"}},
            {"op": "workbench.profile_inspect", "params": {"profile": "regulated", "tenant_preset": "two_stage_qa"}},
            {"op": "workbench.uuid_derive", "params": {"namespace": "qif_project", "part_number": "MM-AERO-401", "revision": "Rev-C"}},
            {"op": "workbench.vocab_lint", "params": {"preset": "mixed_audit"}},
            {"op": "workbench.msa_grr", "params": {"preset": "capable_cmm_bore"}},
            {"op": "workbench.msa_linearity", "params": {"preset": "linear_grade0_cmm"}},
            {"op": "workbench.thermal_comp", "params": {"part_material": "aluminum_6061", "scale_material": "zerodur", "length_mm": 250, "t_part_c": 24.0, "t_scale_c": 22.0}},
            {"op": "workbench.cmm_mpe", "params": {"preset": "bridge_cmm_pass"}},
            {"op": "workbench.tol_stackup", "params": {"preset": "gearbox_shaft_endplay", "seed": 2026}},
            {"op": "workbench.cloud_register", "params": {"preset": "three_view_connected"}},
            {"op": "workbench.cloud_select", "params": {"operation": "intersection", "box_half_mm": 28, "normal_cone_deg": 35}},
            {"op": "workbench.cad_export_plan", "params": {"preset": "datum_frame_assembly", "margin_mm": 2.5}},
            {"op": "workbench.solver_bench", "params": {"benchmark": "circle_ls_eccentric", "method": "lm", "starts": 6, "seed": 2026}},
            {"op": "workbench.hal_encode", "params": {"scenario": "cmm_full_session", "raw_counts": 250018, "scale": 1e-7, "unit": "m"}},
            {"op": "workbench.thread_3wire", "params": {"preset": "m10x1_5_6g"}},
            {"op": "workbench.surface_roughness", "params": {"preset": "honed_plateau_bore"}},
            {"op": "workbench.taper_sine", "params": {"preset": "iso_7_24_cat40"}},
            {"op": "workbench.cap_nonnormal", "params": {"preset": "unilateral_true_pos"}},
            {"op": "workbench.cmm_sampling", "params": {"preset": "trilobe_under_sampled"}},
        ]
        native_digests = []
        for req in wb_requests:
            proc = subprocess.run([str(NATIVE_BIN)], input=json.dumps(req).encode("utf-8"),
                                  capture_output=True, check=False)
            self.assertEqual(proc.returncode, 0, proc.stdout.decode("utf-8", "replace"))
            resp = json.loads(proc.stdout.decode("utf-8"))
            self.assertTrue(resp["ok"])
            native_digests.append(resp["result_digest"])

        wb_js_check = r"""
const fs = require("fs");
const path = require("path");
const { runKernelWasm, verifyWasmDigest, tamperMemberInZip, bytesToBase64, base64ToBytes } =
  require(path.resolve("site/src/workbench.js"));
const wasmBytes = fs.readFileSync(path.resolve("site/dist/guide/fid-guide-wasm.wasm"));
const wasmMod = new WebAssembly.Module(wasmBytes);
const requests = JSON.parse(process.argv[1]);
const expectedDigests = JSON.parse(process.argv[2]);

let inspectRes = null;
for (let i = 0; i < requests.length; i++) {
  const out = runKernelWasm(wasmMod, requests[i]);
  if (out.exitCode !== 0 || !out.response || !out.response.ok) {
    throw new Error(`WASM workbench op ${requests[i].op} failed: ${out.raw}`);
  }
  if (out.response.result_digest !== expectedDigests[i]) {
    throw new Error(`Native vs WASM D0 digest mismatch on ${requests[i].op}: ${out.response.result_digest} != ${expectedDigests[i]}`);
  }
  if (requests[i].op === "workbench.inspect_part") inspectRes = out.response.result;
}
// Verify unmodified Result Package passes and 1-byte tamper in results/form3.csv is caught as pkg.digest_mismatch!
const vOk = runKernelWasm(wasmMod, {
  op: "workbench.verify_package",
  params: { package_zip_base64: inspectRes.package_zip_base64 },
});
if (vOk.exitCode !== 0 || !vOk.response.ok || !vOk.response.result.verified) {
  throw new Error("Expected unmodified package to verify: " + vOk.raw);
}
const origBytes = base64ToBytes(inspectRes.package_zip_base64);
const badCsv = Buffer.from(inspectRes.form3_csv.replace("conforms", "tampered"), "utf8");
const tamperedZip = tamperMemberInZip(origBytes, "results/form3.csv", new Uint8Array(badCsv));
const vBad = runKernelWasm(wasmMod, {
  op: "workbench.verify_package",
  params: { package_zip_base64: bytesToBase64(tamperedZip) },
});
if (vBad.exitCode !== 0 || !vBad.response.ok || vBad.response.result.verified !== false) {
  throw new Error("Expected tampered package to fail verification: " + vBad.raw);
}
if (vBad.response.result.error_code !== "pkg.digest_mismatch") {
  throw new Error("Expected pkg.digest_mismatch on tampered CSV, got: " + vBad.response.result.error_code);
}
(async () => {
  const page = fs.readFileSync(path.resolve("site/dist/guide/workbench/index.html"), "utf8");
  const m = page.match(/data-wasm-sha256="(sha256:[0-9a-f]{64})"/);
  if (!m) throw new Error("workbench page missing data-wasm-sha256");
  await verifyWasmDigest(wasmBytes, m[1]);
  console.log("Workbench WASM D0 parity + PDF/ZIP + 1-byte tamper detection verified");
})().catch((e) => { console.error(e.message); process.exit(1); });
"""
        nproc = subprocess.run(
            ["node", "-e", wb_js_check, json.dumps(wb_requests), json.dumps(native_digests)],
            cwd=ROOT, capture_output=True, text=True, check=False,
        )
        self.assertEqual(nproc.returncode, 0, nproc.stdout + nproc.stderr)
        self.assertIn("Workbench WASM D0 parity", nproc.stdout)

    def test_ac9_benchmarks_quickstart_and_workbench_ux_contracts(self) -> None:
        """Verifies static zero-JS /benchmarks/ and /quickstart/, homepage hygiene, scoreboard parity, and 43-tab UX maps."""
        proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        bench_path = DIST / "benchmarks" / "index.html"
        qs_path = DIST / "quickstart" / "index.html"
        home_path = DIST / "index.html"

        for rel, p in (("benchmarks/index.html", bench_path), ("quickstart/index.html", qs_path), ("index.html", home_path)):
            self.assertTrue(p.exists(), f"missing built page {rel}")
            raw_html = p.read_text(encoding="utf-8")
            self.assertLess(len(raw_html.encode("utf-8")), 500_000, f"{rel} exceeds 500 KB budget")
            # Outside /guide/, worker.js enforces script-src 'none' and style-src 'self'.
            self.assertIsNone(re.search(r"<script\b", raw_html, re.I), f"{rel} must contain zero <script> tags")
            self.assertIsNone(re.search(r"<style\b", raw_html, re.I), f"{rel} must contain zero <style> tags")
            for tm in re.finditer(_TAG, raw_html):
                self.assertIsNone(
                    re.search(r"(?<![\w-])style\s*=", tm.group(2), re.I),
                    f"{rel} has inline style= on <{tm.group(1)}>",
                )
            plain = html.unescape(re.sub(r"<[^>]+>", " ", raw_html))
            self.assertEqual(_check_vocab_hygiene(plain, f"site/dist/{rel}", self.incumbents), [])

        # Verify /benchmarks/ matches live benchmarks/scoreboard.json counts, metric IDs, and real D-056 link.
        sb_path = ROOT / "benchmarks" / "scoreboard.json"
        self.assertTrue(sb_path.exists(), "missing benchmarks/scoreboard.json")
        sb = json.loads(sb_path.read_text(encoding="utf-8"))
        bench_html = bench_path.read_text(encoding="utf-8")
        total = len(sb["metrics"])
        self.assertIn(f"{sb['floors_met']}/{total}", bench_html)
        self.assertIn(f"{sb['moonshots_met']}/{total}", bench_html)
        self.assertIn("decisions/D-056-north-star-zero-human-benchmarks.md", bench_html)
        for m in sb["metrics"]:
            self.assertIn(m["id"], bench_html, f"/benchmarks/ missing metric ID {m['id']}")

        # Verify /quickstart/ links cleanly into Workbench, Benchmarks, native fid-desktop open (with honest caps), and CLI binaries.
        qs_html = qs_path.read_text(encoding="utf-8")
        for token in (
            "fid-desktop",
            "fid-desktop open",
            "qs-desktop-h",
            "untrimmed surface preview",
            "64 MiB",
            "2,000,000",
            "--headless-smoke",
            "fid-slice",
            "result-package.zip",
            "fid-verify",
            "--trust-root",
            "fid-guide-wasm",
            "fid-mcp",
            "--print-profile",
            "fid-northstar",
            "--remap-path-prefix=$HOME=/~",
            "guide/workbench/#verify",
        ):
            self.assertIn(token, qs_html, f"/quickstart/ missing expected reference `{token}`")
        self.assertNotIn("zero browser file-size caps", qs_html)

        # Verify real hardware WebGPU hero image & OpenGraph/Twitter social card metadata on homepage.
        home_html = home_path.read_text(encoding="utf-8")
        for token in (
            'property="og:image" content="https://metrologymaven.io/og-studio.png"',
            'name="twitter:card" content="summary_large_image"',
            'name="twitter:image" content="https://metrologymaven.io/og-studio.png"',
            'class="hero-img" src="./og-studio.png"',
            'quickstart/#qs-desktop-h',
            'untrimmed surface preview',
        ):
            self.assertIn(token, home_html, f"homepage missing expected hero/social token `{token}`")
        self.assertNotIn("native desktop viewer (in development)", home_html)
        self.assertNotIn('<a class="hero-preview" href="./guide/workbench/" aria-label=', home_html)
        og_img = DIST / "og-studio.png"
        self.assertTrue(og_img.is_file(), "missing staged site/dist/og-studio.png")
        og_bytes = og_img.read_bytes()
        self.assertTrue(og_bytes.startswith(b"\x89PNG\r\n\x1a\n"), "og-studio.png is not a valid PNG")
        self.assertLess(len(og_bytes), 200_000, f"og-studio.png too large: {len(og_bytes)} bytes")

        # Verify self-hosted Championship Geist WOFF2 fonts & 4-corner fiducial favicon staged cleanly.
        sans_woff = DIST / "fonts" / "geist-latin.woff2"
        mono_woff = DIST / "fonts" / "geist-mono-latin.woff2"
        self.assertTrue(sans_woff.is_file(), "missing staged site/dist/fonts/geist-latin.woff2")
        self.assertTrue(mono_woff.is_file(), "missing staged site/dist/fonts/geist-mono-latin.woff2")
        self.assertTrue(sans_woff.read_bytes().startswith(b"wOF2"), "geist-latin.woff2 invalid WOFF2 header")
        self.assertTrue(mono_woff.read_bytes().startswith(b"wOF2"), "geist-mono-latin.woff2 invalid WOFF2 header")
        self.assertLess(sans_woff.stat().st_size + mono_woff.stat().st_size, 90_000, "self-hosted fonts exceed 90 KB budget")
        fav_svg = (DIST / "favicon.svg").read_text(encoding="utf-8")
        self.assertIn("m16 7 9 9-9 9-9-9z", fav_svg, "favicon.svg missing 4-corner fiducial diamond mark")

        # Verify zero third-party loads across the full rebuilt dist/.
        self.assertEqual(_third_party_loads(DIST), [])

        # Verify Workbench 44-tab discipline category map & CLI snippet coverage via Node.
        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required for Workbench UX contract test (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; Workbench UX contract check SKIPPED")
        expected_tabs = [
            "inspect", "scan", "form", "verify",
            "mesh", "section", "edge", "poly",
            "dmt", "fcf", "pattern", "unc", "risk",
            "primitives", "filter", "construct", "align", "nurbs",
            "kernel", "qif", "replay", "units", "fai",
            "dsse", "chain", "profile", "uuid", "vocab",
            "msa", "bias", "thermal", "cmm10360", "stackup",
            "multireg", "select", "cadexport", "solv", "hal",
            "thread", "surface", "taper", "nonnormal", "sampling",
            "webgpu3d",
        ]
        ux_js = r"""
const path = require("path");
const { TAB_CATEGORIES, TAB_CLI_SNIPPETS, SPC_CLI_SNIPPET } = require(path.resolve("site/src/workbench.js"));
const expected = JSON.parse(process.argv[1]);
const seen = [];
for (const c of TAB_CATEGORIES) {
  if (c.tabs === null) continue;
  for (const t of c.tabs) seen.push(t);
}
if (seen.length !== expected.length || new Set(seen).size !== expected.length) {
  throw new Error(`Category tab partition mismatch: got ${seen.length} (${new Set(seen).size} unique), expected ${expected.length}`);
}
for (const t of expected) {
  if (!seen.includes(t)) throw new Error(`Tab missing from TAB_CATEGORIES: ${t}`);
  if (typeof TAB_CLI_SNIPPETS[t] !== "string" || TAB_CLI_SNIPPETS[t].length < 10) {
    throw new Error(`Tab missing CLI snippet: ${t}`);
  }
}
const all = Object.assign({}, TAB_CLI_SNIPPETS, { spc: SPC_CLI_SNIPPET });
console.log(JSON.stringify(all));
"""
        nproc = subprocess.run([node, "-e", ux_js, json.dumps(expected_tabs)], cwd=ROOT,
                               capture_output=True, text=True, check=False)
        self.assertEqual(nproc.returncode, 0, nproc.stdout + nproc.stderr)
        snippets = json.loads(nproc.stdout)

        # Every `fid-guide-wasm` JSON CLI snippet shown in the Workbench toolbar must actually succeed natively!
        if not NATIVE_BIN.exists():
            subprocess.run(["cargo", "build", "-q", "-p", "fid-guide-wasm"], cwd=ROOT, check=True)
        executed = 0
        for tab_id, cmd in snippets.items():
            m = re.match(r"^echo '(\{.*\})' \| cargo run -q -p fid-guide-wasm$", cmd)
            if not m:
                continue
            payload = m.group(1).encode("utf-8")
            res = subprocess.run([str(NATIVE_BIN)], input=payload, capture_output=True, check=False)
            self.assertEqual(res.returncode, 0, f"CLI snippet for #{tab_id} failed: {res.stdout.decode('utf-8', 'replace')}")
            parsed = json.loads(res.stdout.decode("utf-8"))
            self.assertTrue(parsed.get("ok"), f"CLI snippet for #{tab_id} returned ok!=true: {parsed}")
            executed += 1
        self.assertGreaterEqual(executed, 44, f"expected >= 44 executable fid-guide-wasm snippets, ran {executed}")

        # Verify every Field Guide chapter page deep-links to a real Workbench tab ID.
        valid_tabs = set(snippets.keys())
        for t in self.topics:
            ch_html = (DIST / "guide" / t["slug"] / "index.html").read_text(encoding="utf-8")
            m = re.search(r'href="\.\./\.\./guide/workbench/#([a-z0-9]+)"', ch_html)
            self.assertIsNotNone(m, f"Field Guide chapter {t['slug']} missing Workbench deep-link")
            if m:
                self.assertIn(m.group(1), valid_tabs, f"Chapter {t['slug']} links to unknown tab #{m.group(1)}")

    def test_ac10_wave13_public_trust_and_glossary_pages(self) -> None:
        """Verifies Wave 13 zero-JS public pages: /crates/, /formats/, /trust/, /mcp/, /glossary/."""
        proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        new_routes = ("crates", "formats", "trust", "mcp", "glossary")
        sitemap_xml = (DIST / "sitemap.xml").read_text(encoding="utf-8")
        for route in new_routes:
            self.assertIn(f"https://metrologymaven.io/{route}/", sitemap_xml, f"/{route}/ missing from sitemap.xml")
            p = DIST / route / "index.html"
            self.assertTrue(p.exists(), f"missing built Wave 13 page /{route}/index.html")
            raw_html = p.read_text(encoding="utf-8")
            self.assertLess(len(raw_html.encode("utf-8")), 500_000, f"/{route}/ exceeds 500 KB budget")
            self.assertIsNone(re.search(r"<script\b", raw_html, re.I), f"/{route}/ must have zero <script> tags")
            self.assertIsNone(re.search(r"<style\b", raw_html, re.I), f"/{route}/ must have zero <style> tags")
            for tm in re.finditer(_TAG, raw_html):
                self.assertIsNone(
                    re.search(r"(?<![\w-])style\s*=", tm.group(2), re.I),
                    f"/{route}/ has inline style= on <{tm.group(1)}>",
                )
            self.assertNotIn("`", re.sub(r"<pre>.*?</pre>", "", raw_html, flags=re.S),
                             f"/{route}/ leaked raw markdown backticks outside <pre>")
            plain = html.unescape(re.sub(r"<[^>]+>", " ", raw_html))
            self.assertEqual(_check_vocab_hygiene(plain, f"site/dist/{route}/index.html", self.incumbents), [])

        # Verify zero third-party loads across full rebuilt dist/.
        self.assertEqual(_third_party_loads(DIST), [])

        # Verify /crates/ lists every live workspace crate (crates/* + vendor/fid-clarabel/crate) with zero unmapped.
        expected_manifests = list((ROOT / "crates").glob("*/Cargo.toml"))
        clarabel_manifest = ROOT / "vendor" / "fid-clarabel" / "crate" / "Cargo.toml"
        if clarabel_manifest.is_file():
            expected_manifests.append(clarabel_manifest)
        crates_html = (DIST / "crates" / "index.html").read_text(encoding="utf-8")
        crate_links = re.findall(r'/tree/main/(?:crates|vendor)/[^"]+">([^<]+)</a>', crates_html)
        self.assertEqual(len(crate_links), len(expected_manifests),
                         f"expected {len(expected_manifests)} workspace crates, found {len(crate_links)}")
        self.assertNotIn(">unmapped<", crates_html, "/crates/ has unmapped crates outside layers.toml")
        for must_crate in ("fid-num", "fid-fit", "fid-clarabel", "fid-rep", "fid-verify", "fid-mcp", "fid-guide-wasm", "fid-northstar"):
            self.assertIn(must_crate, crate_links, f"/crates/ missing {must_crate}")

        # Verify /formats/, /trust/, /mcp/ carry exact CONSTITUTION & repo references.
        formats_html = (DIST / "formats" / "index.html").read_text(encoding="utf-8")
        for tok in ("QIF 3.0", "ISO 23952:2020", "STEP AP242", "PDF 1.7", "IO.QIF", "IO.CAD", "fid-io-cad-export"):
            self.assertIn(tok, formats_html, f"/formats/ missing {tok}")

        trust_html = (DIST / "trust" / "index.html").read_text(encoding="utf-8")
        for tok in ("KNP-1", "DSSE v1.0", "Ed25519", "D0 / D1 / D2 / D3 / N", "Principle <code>C2</code>",
                    "H1", "H2", "H3", "lean", "regulated", "assistive_only", "TRUST.VERIFY"):
            self.assertIn(tok, trust_html, f"/trust/ missing {tok}")

        mcp_html = (DIST / "mcp" / "index.html").read_text(encoding="utf-8")
        for tok in ("--server core --print-profile", "McpBus", "M1, S1, A0", "motion_tool_forbidden",
                    "AUTO.MCP", "AGENT.BOARD", "AGENT.HARNESS", "AGENT.LOCAL", "AGENT.REDTEAM"):
            self.assertIn(tok, mcp_html, f"/mcp/ missing {tok}")

        # Verify the JSON CLI examples on /mcp/ actually execute cleanly against fid-guide-wasm.
        if not NATIVE_BIN.exists():
            subprocess.run(["cargo", "build", "-q", "-p", "fid-guide-wasm"], cwd=ROOT, check=True)
        for cmd in re.findall(r"echo '(\{[^']+\})' \| cargo run -q -p fid-guide-wasm", html.unescape(mcp_html)):
            res = subprocess.run([str(NATIVE_BIN)], input=cmd.encode("utf-8"), capture_output=True, check=False)
            self.assertEqual(res.returncode, 0, f"/mcp/ CLI example failed: {res.stdout.decode('utf-8', 'replace')}")
            self.assertTrue(json.loads(res.stdout.decode("utf-8")).get("ok"), f"/mcp/ CLI example returned ok!=true")

        # Verify /glossary/ links strictly to real Workbench tabs and real Field Guide chapters.
        site_str = str(ROOT / "site")
        if site_str not in sys.path:
            sys.path.insert(0, site_str)
        import pages_public  # noqa: E402
        glossary_html = (DIST / "glossary" / "index.html").read_text(encoding="utf-8")
        self.assertGreaterEqual(len(pages_public.GLOSSARY_TERMS), 35)
        self.assertNotIn("Default Mapping Table", glossary_html)
        self.assertIn("Dialect Mapping Table (DMT)", glossary_html)
        valid_slugs = {t["slug"] for t in self.topics}

        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required for Wave 13 glossary tab & worker CSP checks (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; Wave 13 glossary tab & worker CSP checks SKIPPED")

        tab_proc = subprocess.run(
            [node, "-e", 'const { TAB_CATEGORIES } = require("./site/src/workbench.js"); '
             'const s = []; for (const c of TAB_CATEGORIES) if (c.tabs) s.push(...c.tabs); '
             'console.log(JSON.stringify(s));'],
            cwd=ROOT, capture_output=True, text=True, check=True,
        )
        valid_tabs = set(json.loads(tab_proc.stdout))
        seen_ids: set[str] = set()
        for item in pages_public.GLOSSARY_TERMS:
            self.assertNotIn(item["id"], seen_ids, f"duplicate glossary id {item['id']}")
            seen_ids.add(item["id"])
            self.assertIn(f'id="{item["id"]}"', glossary_html)
            if item["guide_slug"] is not None:
                self.assertIn(item["guide_slug"], valid_slugs, f"glossary {item['id']} invalid guide_slug")
            if item["workbench_tab"] is not None:
                self.assertIn(item["workbench_tab"], valid_tabs, f"glossary {item['id']} invalid workbench_tab")

        # Verify worker.js enforces strict script-src 'none' on all 5 new routes.
        strict_paths = [f"/{r}/" for r in new_routes]
        wproc = subprocess.run([node, "-e", _WORKER_CSP_JS, str(ROOT / "site" / "worker.js"),
                                json.dumps(strict_paths)], capture_output=True, text=True, check=False)
        self.assertEqual(wproc.returncode, 0, wproc.stdout + wproc.stderr)
        got = json.loads(wproc.stdout)
        strict = ("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'none'; "
                  "frame-ancestors 'none'; base-uri 'none'")
        for p in strict_paths:
            self.assertEqual(got[p]["csp"], strict, p)

    def test_ac11_full_site_audit_search_index_and_sitemap(self) -> None:
        """Audits every built HTML page (32+), /sitemap/, search-index.json integrity, and Ctrl+K URL safety."""
        proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        all_html = sorted(DIST.rglob("*.html"))
        self.assertGreaterEqual(len(all_html), 32, f"expected >= 32 built HTML pages, found {len(all_html)}")

        seen_titles: set[str] = set()
        sitemap_xml = (DIST / "sitemap.xml").read_text(encoding="utf-8")
        # Pages that intentionally print D-053 commercial text or seeds/ filenames are checked structurally only.
        vocab_exempt = {"company/index.html", "status/index.html", "apps/inspect/index.html",
                        "apps/probe/index.html", "apps/network/index.html"}

        for p in all_html:
            rel = p.relative_to(DIST).as_posix()
            raw = p.read_text(encoding="utf-8")
            self.assertLess(len(raw.encode("utf-8")), 500_000, f"{rel} exceeds 500 KB budget")
            self.assertIsNone(re.search(r"<style\b", raw, re.I), f"{rel} contains <style>")
            for tm in re.finditer(_TAG, raw):
                names = re.sub(r"\"[^\"]*\"|'[^']*'", "", tm.group(2))
                self.assertIsNone(re.search(r"(?<![\w-])style\s*=", names, re.I), f"{rel} has inline style= on <{tm.group(1)}>")
            if not rel.startswith("guide/"):
                self.assertIsNone(re.search(r"<script\b", raw, re.I), f"non-guide page {rel} must have zero <script>")
            mt = re.search(r"<title>(.*?)</title>", raw, re.S)
            self.assertIsNotNone(mt, f"{rel} missing <title>")
            title_txt = html.unescape(mt.group(1)).strip() if mt else ""
            self.assertTrue(title_txt, f"{rel} empty <title>")
            self.assertNotIn(title_txt, seen_titles, f"duplicate <title> {title_txt!r} on {rel}")
            seen_titles.add(title_txt)
            self.assertIsNotNone(re.search(r"<h1\b[^>]*>.+?</h1>", raw, re.S), f"{rel} missing non-empty <h1>")
            self.assertIn('<nav class="foot-cols" aria-label="Site directory">', raw, f"{rel} missing semantic <nav> footer directory")
            if rel != "404.html":
                url_path = "/" if rel == "index.html" else "/" + rel.removesuffix("index.html")
                self.assertIn(f"https://metrologymaven.io{url_path}</loc>", sitemap_xml, f"{rel} missing in sitemap.xml")
            if rel not in vocab_exempt:
                plain = html.unescape(re.sub(r"<[^>]+>", " ", re.sub(r"<(script|style)\b[^>]*>.*?</\1>", " ", raw, flags=re.S | re.I)))
                self.assertEqual(_check_vocab_hygiene(plain, f"site/dist/{rel}", self.incumbents), [])

        self.assertEqual(_third_party_loads(DIST), [])

        # Verify /sitemap/ page count parity and 44-tab/8-discipline WORKBENCH_DIRECTORY parity with site/src/workbench.js.
        sm_html = (DIST / "sitemap" / "index.html").read_text(encoding="utf-8")
        self.assertIn("search-index.json", sm_html)
        self.assertIn("sitemap.xml", sm_html)
        self.assertIn(f"<span>{len(all_html)} PAGES</span>", sm_html, "/sitemap/ page count drifted from built HTML count")
        site_str = str(ROOT / "site")
        if site_str not in sys.path:
            sys.path.insert(0, site_str)
        import pages_public  # noqa: E402
        dir_groups = [{"label": lbl, "tabs": [tid for tid, _ in tabs]} for lbl, tabs in pages_public.WORKBENCH_DIRECTORY]
        dir_tabs = [tid for g in dir_groups for tid in g["tabs"]]
        self.assertEqual(len(dir_tabs), 44)
        self.assertEqual(len(set(dir_tabs)), 44)

        # Verify homepage shows all 8 disciplines, live crate counts, and zero stale "32" crate count.
        home_html = (DIST / "index.html").read_text(encoding="utf-8")
        self.assertNotIn("32 Metrology Maven", home_html)
        for href in ("guide/workbench/#dsse", "guide/workbench/#msa", "guide/workbench/#thread",
                     "crates/", "formats/", "trust/", "mcp/", "glossary/", "sitemap/"):
            self.assertIn(href, home_html, f"homepage missing link to {href}")

        # Verify /guide/workbench/ carries relative data-search-index="../../search-index.json".
        wb_html = (DIST / "guide" / "workbench" / "index.html").read_text(encoding="utf-8")
        self.assertIn('data-search-index="../../search-index.json"', wb_html)
        self.assertNotIn("Backed by 32 pure-Rust crates", wb_html)

        # Verify build-time search-index.json schema, manifest inclusion, and every URL/fragment resolves.
        idx_path = DIST / "search-index.json"
        self.assertTrue(idx_path.exists(), "missing site/dist/search-index.json")
        manifest = json.loads((DIST / "build-manifest.json").read_text(encoding="utf-8"))
        self.assertIn("search-index.json", manifest["files"])
        idx = json.loads(idx_path.read_text(encoding="utf-8"))
        self.assertEqual(idx["schema"], "search-index/v1")
        items = idx["items"]
        self.assertGreaterEqual(len(items), 65)
        idx_urls = {it["url"] for it in items}
        for t in self.topics:
            self.assertIn(f"guide/{t['slug']}/", idx_urls)
        for g in pages_public.GLOSSARY_TERMS:
            self.assertIn(f"glossary/#{g['id']}", idx_urls)
        self.assertIn("sitemap/", idx_urls)

        html_cache: dict[Path, str] = {}
        for it in items:
            u = it["url"]
            self.assertTrue(it.get("title") and it.get("kind"), f"incomplete search entry {it!r}")
            self.assertFalse(u.startswith("/") or u.startswith(".//") or "://" in u or ".." in u, f"non-relative search URL {u!r}")
            path_part, _, frag = u.partition("#")
            clean_path = "" if path_part in ("", "./") else path_part.removeprefix("./")
            self.assertFalse(clean_path.startswith("/"), f"malformed search-index URL {u!r}")
            target = DIST / "index.html" if clean_path == "" else (DIST / clean_path.rstrip("/") / "index.html")
            self.assertTrue(target.is_file(), f"broken search-index URL {u!r} -> {target}")
            if frag:
                if target not in html_cache:
                    html_cache[target] = target.read_text(encoding="utf-8")
                self.assertIn(f'id="{frag}"', html_cache[target], f"broken fragment #{frag} in {target}")

        # Verify Node checks: WORKBENCH_DIRECTORY == TAB_CATEGORIES, worker.js CSP, and hardened workbench-ux.js URL resolver.
        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required for Wave 14 search-index & CSP checks (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; Wave 14 Node checks SKIPPED")

        node_script = r"""
const { TAB_CATEGORIES } = require("./site/src/workbench.js");
const { isSafeRelativeUrl, resolveSearchEntryUrl } = require("./site/src/workbench-ux.js");
const dirGroups = JSON.parse(process.argv[1]);
const jsGroups = TAB_CATEGORIES.filter((c) => Array.isArray(c.tabs)).map((c) => ({ label: c.label, tabs: c.tabs }));
if (JSON.stringify(jsGroups) !== JSON.stringify(dirGroups)) {
  throw new Error("WORKBENCH_DIRECTORY diverges from TAB_CATEGORIES: " + JSON.stringify({ jsGroups, dirGroups }));
}
const hostile = [
  "", " javascript:alert(1)", "javascript:alert(1)", "//evil.com/x", "https://evil.com/",
  "/root-escape/", "../escape/", "a/../b", "%2e%2e/secret/", "%2E%2E/secret/", ".%2e/secret/",
  "a/%2e%2e/%2e%2e/secret/", ".//evil.com", "././javascript:alert(1)", "foo\\bar",
  "ok\x00bad", "foo bar", "foo\u0085bar",
];
function runChecks(mode) {
  const rHome = resolveSearchEntryUrl("./", "../../search-index.json?v=1/2");
  const rCrates = resolveSearchEntryUrl("crates/", "../../search-index.json");
  const rGloss = resolveSearchEntryUrl("glossary/#dsse-envelope", "../../search-index.json");
  if (!rHome || rHome.url !== "../../" || rHome.displayUrl !== "/") throw new Error(mode + " bad home: " + JSON.stringify(rHome));
  if (!rCrates || rCrates.url !== "../../crates/" || rCrates.displayUrl !== "/crates/") throw new Error(mode + " bad crates");
  if (!rGloss || rGloss.url !== "../../glossary/#dsse-envelope" || rGloss.displayUrl !== "/glossary/#dsse-envelope") throw new Error(mode + " bad glossary");
  if (resolveSearchEntryUrl("crates/", "https://evil.com/search-index.json") !== null) {
    throw new Error(mode + " accepted unsafe searchIdxUrl");
  }
  for (const bad of hostile) {
    if (resolveSearchEntryUrl(bad, "../../search-index.json") !== null) {
      throw new Error(mode + " accepted hostile URL: " + JSON.stringify(bad));
    }
  }
  const rRootIdx = resolveSearchEntryUrl("crates/", "/mirror/site/search-index.json");
  if (!rRootIdx || rRootIdx.url !== "/mirror/site/crates/" || rRootIdx.displayUrl !== "/crates/") {
    throw new Error(mode + " bad root-relative searchIdxUrl: " + JSON.stringify(rRootIdx));
  }
  if (!isSafeRelativeUrl("../../search-index.json") || !isSafeRelativeUrl("/crates/") ||
      !isSafeRelativeUrl("/search-index.json") || isSafeRelativeUrl(".//evil.com") ||
      isSafeRelativeUrl("..//evil.com") || isSafeRelativeUrl("javascript:1") ||
      isSafeRelativeUrl("../../javascript:alert(1)") || isSafeRelativeUrl("foo bar") || isSafeRelativeUrl("foo\u0085bar")) {
    throw new Error(mode + " isSafeRelativeUrl check failed");
  }
}
runChecks("node");
// Also test with browser window.location under /mirror/site/guide/workbench/
global.window = { location: { href: "https://metrologymaven.io/mirror/site/guide/workbench/", origin: "https://metrologymaven.io" } };
runChecks("browser-mirror");
delete global.window;
console.log("Wave 14 Node + mirror-browser checks ok");
"""
        nproc = subprocess.run([node, "-e", node_script, json.dumps(dir_groups)], cwd=ROOT,
                               capture_output=True, text=True, check=False)
        self.assertEqual(nproc.returncode, 0, nproc.stdout + nproc.stderr)

        strict_paths = ["/sitemap/", "/search-index.json"]
        wproc = subprocess.run([node, "-e", _WORKER_CSP_JS, str(ROOT / "site" / "worker.js"),
                                json.dumps(strict_paths)], capture_output=True, text=True, check=False)
        self.assertEqual(wproc.returncode, 0, wproc.stdout + wproc.stderr)
        got = json.loads(wproc.stdout)
        strict = ("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'none'; "
                  "frame-ancestors 'none'; base-uri 'none'")
        for p in strict_paths:
            self.assertEqual(got[p]["csp"], strict, p)

    def test_ac12_wave3_webgpu_viewport_and_wasm_worker(self) -> None:
        """Verifies D-069 WebGPU 3D Studio + same-origin /guide/ WASI Web Worker CSP & D0 parity."""
        proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        # 1. Worker script MUST be staged strictly under /guide/ (never at root site/dist/).
        worker_dist = DIST / "guide" / "workbench-wasm-worker.js"
        self.assertTrue(worker_dist.is_file(), "missing site/dist/guide/workbench-wasm-worker.js")
        self.assertFalse((DIST / "workbench-wasm-worker.js").exists(),
                         "workbench-wasm-worker.js must NOT be copied to root site/dist/")
        manifest = json.loads((DIST / "build-manifest.json").read_text(encoding="utf-8"))
        self.assertIn("guide/workbench-wasm-worker.js", manifest["files"])
        self.assertNotIn("workbench-wasm-worker.js", manifest["files"])

        # 2. /guide/workbench/ must wire relative data-worker-url, runtime pill, and workbench-webgpu.js.
        wb_html = (DIST / "guide" / "workbench" / "index.html").read_text(encoding="utf-8")
        self.assertIn('data-worker-url="../../guide/workbench-wasm-worker.js"', wb_html)
        self.assertIn('id="wb-runtime-pill"', wb_html)
        self.assertIn('src="../../workbench-webgpu.js"', wb_html)

        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required for Wave 3 WebGPU/Worker checks (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; Wave 3 WebGPU/Worker checks SKIPPED")

        # 3. site/worker.js CSP: relaxed only under /guide/workbench-wasm-worker.js, strict at root.
        paths = ["/guide/workbench-wasm-worker.js", "/workbench-wasm-worker.js"]
        wproc = subprocess.run([node, "-e", _WORKER_CSP_JS, str(ROOT / "site" / "worker.js"),
                                json.dumps(paths)], capture_output=True, text=True, check=False)
        self.assertEqual(wproc.returncode, 0, wproc.stdout + wproc.stderr)
        got = json.loads(wproc.stdout)
        guide_csp = ("default-src 'self'; img-src 'self' data:; style-src 'self'; "
                     "script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'; base-uri 'none'")
        strict_csp = ("default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'none'; "
                      "frame-ancestors 'none'; base-uri 'none'")
        self.assertEqual(got["/guide/workbench-wasm-worker.js"]["csp"], guide_csp)
        self.assertEqual(got["/workbench-wasm-worker.js"]["csp"], strict_csp)

        # 4. Node unit checks for workbench-webgpu.js + bit-exact D0 parity of workbench-wasm-worker.js.
        wasm_path = DIST / "guide" / "fid-guide-wasm.wasm"
        check_js = r"""
const assert = require("assert");
const fs = require("fs");
const wb = require("./site/src/workbench.js");
const workerMod = require("./site/src/workbench-wasm-worker.js");
const gpuMod = require("./site/src/workbench-webgpu.js");

assert(gpuMod.POINT_WGSL.includes("var corners = array<vec2<f32>, 6>"), "POINT_WGSL needs var corners");
assert(gpuMod.MESH_WGSL.includes("@fragment fn fs"), "MESH_WGSL missing fs");
assert(gpuMod.LINE_WGSL.includes("@vertex fn vs"), "LINE_WGSL missing vs");

const cam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: 64, target: [0, 0, 0] };
const cu = gpuMod.buildCameraUniforms(cam, 800, 600, 100.0, 3.2);
assert.strictEqual(cu.buf.length, 32);
assert(cu.mvp[14] > 0, "reversed-Z near plane must be > 0");
for (const preset of ["bore_cloud", "freeform_saddle", "multi_datum"]) {
  const s1 = gpuMod.buildSceneGeometry(preset, 4000, {});
  const s2 = gpuMod.buildSceneGeometry(preset, 4000, {});
  assert(s1.pointCount > 0 && s1.points.length === s1.pointCount * 6);
  assert.strictEqual(s1.points[0], s2.points[0]);
}

(async () => {
  const probe = await gpuMod.probeWebGpu();
  assert.strictEqual(probe.backend, "canvas2d");
  const wasmFile = process.argv[1];
  if (wasmFile && fs.existsSync(wasmFile)) {
    const mod = await WebAssembly.compile(fs.readFileSync(wasmFile));
    const req = { op: "workbench.inspect_part", params: { preset: "manifold_pass" } };
    const mainOut = wb.runKernelWasm(mod, req);
    await workerMod.topUpPool(mod, 2);
    const wrkOut = await workerMod.runKernelInWorker(mod, req);
    assert.strictEqual(mainOut.exitCode, 0);
    assert.strictEqual(wrkOut.exitCode, 0);
    assert.strictEqual(wrkOut.raw, mainOut.raw);
    assert.strictEqual(wrkOut.response.result_digest, mainOut.response.result_digest);
  }
  console.log("Wave 3 WebGPU + Worker D0 checks ok");
})().catch((e) => { console.error(e); process.exit(1); });
"""
        cproc = subprocess.run([node, "-e", check_js, str(wasm_path) if wasm_path.exists() else ""],
                               cwd=ROOT, capture_output=True, text=True, check=False)
        self.assertEqual(cproc.returncode, 0, cproc.stdout + cproc.stderr)

    def test_ac13_w1_m2_studio_ingest_share_and_feedback(self) -> None:
        """Verifies W1-M2 WebGPU 3D Studio local STL/OBJ/PLY/XYZ ingest, offline 3D HTML share, and feedback packager."""
        proc = subprocess.run([sys.executable, str(ROOT / "site" / "build.py")], cwd=ROOT,
                              capture_output=True, text=True, check=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)

        wb_html = (DIST / "guide" / "workbench" / "index.html").read_text(encoding="utf-8")
        self.assertIn('id="wb-issue-base"', wb_html)
        self.assertIn('href="https://github.com/metrologymaven/metrologymaven/issues/new"', wb_html)
        self.assertEqual(_third_party_loads(DIST), [])

        node = shutil.which("node")
        if node is None:
            if REQUIRE_WASM:
                self.fail("node is required for W1-M2 studio checks (FID_GUIDE_REQUIRE_WASM=1)")
            self.skipTest("node not found; W1-M2 studio checks SKIPPED")

        w1m2_js = r"""
const assert = require("assert");
const fs = require("fs");
const gpuMod = require("./site/src/workbench-webgpu.js");

// 1. Parse all 3 locked real-world mesh oracle fixtures (binary STL, OBJ quads, binary_little_endian PLY).
for (const [label, relPath] of [
  ["STL binary oracle", "fixtures/io/mesh/stl/cube_bin.stl"],
  ["OBJ quads oracle", "fixtures/io/mesh/obj/cube_quads.obj"],
  ["PLY binary_le oracle", "fixtures/io/mesh/ply/cube_bin_le.ply"],
]) {
  const bytes = fs.readFileSync(relPath);
  const parsed = gpuMod.parseGeometryFile(relPath, bytes);
  assert.strictEqual(parsed.ok, true, label + " parse failed: " + parsed.errorMessage);
  assert.strictEqual(parsed.totalTriangles, 12, label + " expected 12 tris, got " + parsed.totalTriangles);
  assert.strictEqual(parsed.displayedTriangles, 12, label + " displayed tris mismatch");
  for (let a = 0; a < 3; a++) {
    assert(Math.abs(parsed.extent[a] - 10.0) < 1e-4, label + " extent[" + a + "]=" + parsed.extent[a]);
  }
  for (const mode of ["z_lut", "metal", "radial_lut"]) {
    const sc = gpuMod.buildUserScene(parsed, mode);
    assert.strictEqual(sc.triCount, 12);
    assert.strictEqual(sc.mesh.length, 12 * 27);
    assert(sc.lines.length > 0 && sc.radius > 0);
  }
}

// 2. ASCII STL, ASCII PLY RGB point cloud, and CSV/XYZ point cloud parsing.
const asciiStl = "solid tri\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 5 0 0\nvertex 0 5 0\nendloop\nendfacet\nendsolid tri\n";
const pStl = gpuMod.parseGeometryFile("tri.stl", Buffer.from(asciiStl, "utf8"));
assert.strictEqual(pStl.ok, true);
assert.strictEqual(pStl.totalTriangles, 1);

const asciiPly = [
  "ply",
  "format ascii 1.0",
  "element vertex 3",
  "property float x",
  "property float y",
  "property float z",
  "property uchar red",
  "property uchar green",
  "property uchar blue",
  "end_header",
  "0 0 0 255 0 0",
  "2 0 1 0 255 0",
  "0 2 2 0 0 255",
].join("\n");
const pPly = gpuMod.parseGeometryFile("scan_rgb.ply", Buffer.from(asciiPly, "utf8"));
assert.strictEqual(pPly.ok, true);
assert.strictEqual(pPly.totalPoints, 3);
assert(pPly.pointColors && pPly.pointColors.length === 9);
const scPly = gpuMod.buildUserScene(pPly, "source_rgb");
assert.strictEqual(scPly.pointCount, 3);
assert.strictEqual(scPly.points[3], 1.0); // red channel preserved

const xyzTxt = "# sample cloud\nx,y,z\n1.0,2.0,3.0\n4.0,5.0,6.0\n7.0,8.0,9.0\n";
const pXyz = gpuMod.parseGeometryFile("probe.csv", Buffer.from(xyzTxt, "utf8"));
assert.strictEqual(pXyz.ok, true);
assert.strictEqual(pXyz.totalPoints, 3);

// 3. Unsupported format fails closed with accurate desktop format referrals (no false IGES/LAZ/QIF claims).
const stpBytes = Buffer.from("ISO-10303-21;\nHEADER;\n/* " + "X".repeat(300) + " */\n", "utf8");
const badRes = gpuMod.parseGeometryFile("C:\\Users\\secret\\gearbox_housing.stp", stpBytes);
assert.strictEqual(badRes.ok, false);
assert.strictEqual(badRes.errorCode, "UNSUPPORTED_FORMAT");
assert.strictEqual(badRes.filename, "gearbox_housing.stp");
assert(badRes.errorMessage.includes("fid-desktop"));
const igesRes = gpuMod.parseGeometryFile("bracket.iges", Buffer.from("S      1\n", "utf8"));
assert.strictEqual(igesRes.ok, false);
assert(!igesRes.errorMessage.includes("fid-desktop"), "must not falsely claim IGES is supported in fid-desktop");

// 3b. P0 precision & security regressions:
//   - f64 origin rebasing preserves 1 um separation at 50,000 mm (50 m laser tracker coordinates)
const trackerTxt = "50000.000 0 0\n50000.001 0 0\n50000.002 0 0\n";
const pTrack = gpuMod.parseGeometryFile("tracker_50m.xyz", Buffer.from(trackerTxt, "utf8"));
assert.strictEqual(pTrack.ok, true);
assert(Math.abs((pTrack.points[3] - pTrack.points[0]) - 0.001) < 1e-6, "50m f64 rebasing lost 1 um spacing");
assert(Math.abs(pTrack.extent[0] - 0.002) < 1e-9, "50m f64 extent mismatch");
//   - Full-resolution f64 bounding box survives >250k preview stride cap
const bigLines = [];
for (let i = 0; i < 250005; i++) bigLines.push("0 0 0");
bigLines.push("100 100 100");
const pBig = gpuMod.parseGeometryFile("dense.xyz", Buffer.from(bigLines.join("\n"), "utf8"));
assert.strictEqual(pBig.ok, true);
assert.strictEqual(pBig.totalPoints, 250006);
assert(Math.abs(pBig.bboxMax[0] - 100) < 1e-9, "decimated bbox missed true max 100");
//   - Truncated PLY & end_header-in-comment PLY & bad ASCII PLY fail closed
const truncPly = "ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n1 2 3\n";
assert.strictEqual(gpuMod.parseGeometryFile("trunc.ply", Buffer.from(truncPly, "utf8")).ok, false);
const commentEndPly = Buffer.concat([
  Buffer.from("ply\nformat binary_little_endian 1.0\ncomment fake end_header\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n", "latin1"),
  Buffer.from([0x01]),
]);
assert.strictEqual(gpuMod.parseGeometryFile("comment_trunc.ply", commentEndPly).ok, false);
const badAsciiPly = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0\n1 0 0 0 255 0\n0 1 0 0 0 255\n3 0 1 x\n";
assert.strictEqual(gpuMod.parseGeometryFile("bad_ascii.ply", Buffer.from(badAsciiPly, "utf8")).ok, false);
//   - Binary STL with NaN Y fails closed
const nanStl = Buffer.alloc(84 + 50, 0);
nanStl.writeUInt32LE(1, 80);
nanStl.writeFloatLE(Number.NaN, 84 + 16);
assert.strictEqual(gpuMod.parseGeometryFile("nan_y.stl", nanStl).ok, false);
//   - OBJ strict validation: out-of-range, 3.5, 3x, 2-index face fail closed; inline # comment succeeds
assert.strictEqual(gpuMod.parseGeometryFile("bad.obj", Buffer.from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 999 3\n", "utf8")).ok, false);
assert.strictEqual(gpuMod.parseGeometryFile("bad_float.obj", Buffer.from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3.5\n", "utf8")).ok, false);
assert.strictEqual(gpuMod.parseGeometryFile("bad_tok.obj", Buffer.from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3x\n", "utf8")).ok, false);
assert.strictEqual(gpuMod.parseGeometryFile("bad_2v.obj", Buffer.from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2\n", "utf8")).ok, false);
const commentObj = gpuMod.parseGeometryFile("comment.obj", Buffer.from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3 # triangle\n", "utf8"));
assert.strictEqual(commentObj.ok, true);
assert.strictEqual(commentObj.totalTriangles, 1);
//   - PLY missing Z axis fails closed; ASCII PLY with preceding vertex list property preserves true XYZ
const noZPly = Buffer.concat([
  Buffer.from("ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty float x\nproperty float y\nend_header\n", "latin1"),
  Buffer.alloc(8, 0),
]);
assert.strictEqual(gpuMod.parseGeometryFile("no_z.ply", noZPly).ok, false, "PLY without Z must fail closed");
const listBeforeXyzPly = [
  "ply",
  "format ascii 1.0",
  "element vertex 2",
  "property list uchar int tags",
  "property float x",
  "property float y",
  "property float z",
  "end_header",
  "2 10 20 0 0 0",
  "3 7 8 9 5 5 11",
].join("\n");
const pListPly = gpuMod.parseGeometryFile("list_before_xyz.ply", Buffer.from(listBeforeXyzPly, "utf8"));
assert.strictEqual(pListPly.ok, true, "ASCII PLY with preceding list property failed: " + pListPly.errorMessage);
assert.deepStrictEqual(pListPly.sampleWorldPointsF64[1], [5, 5, 11], "ASCII PLY list shifted XYZ coordinates");
//   - Understated ASCII PLY list count and negative binary PLY list count MUST fail closed
const underListPly = "ply\nformat ascii 1.0\nelement vertex 1\nproperty list uchar int tags\nproperty float x\nproperty float y\nproperty float z\nend_header\n1 10 20 5 5 11\n";
assert.strictEqual(gpuMod.parseGeometryFile("under_list.ply", Buffer.from(underListPly, "utf8")).ok, false, "understated ASCII PLY list must fail closed");
const negListPly = Buffer.concat([
  Buffer.from("ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty list char int tags\nproperty float x\nproperty float y\nproperty float z\nend_header\n", "latin1"),
  Buffer.from([0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
]);
assert.strictEqual(gpuMod.parseGeometryFile("neg_list.ply", negListPly).ok, false, "negative binary PLY list count must fail closed");
//   - Scientific notation on row 1 (`5e0,5,11`) must NOT be mistaken for a header; malformed CSV fails closed!
const sciCsv = gpuMod.parseGeometryFile("sci.csv", Buffer.from("5e0,5,11\n0,0,0\n", "utf8"));
assert.strictEqual(sciCsv.ok, true, "scientific notation first row must parse");
assert.strictEqual(sciCsv.totalPoints, 2, "scientific notation first row was skipped as header");
assert.deepStrictEqual(sciCsv.sampleWorldPointsF64[0], [5, 5, 11]);
assert.strictEqual(gpuMod.parseGeometryFile("bad_col.csv", Buffer.from("1,,3,42\n", "utf8")).ok, false);
assert.strictEqual(gpuMod.parseGeometryFile("mixed_bad.csv", Buffer.from("0,0,0\n1,1,1\n5,,11,42\n", "utf8")).ok, false, "mixed CSV with malformed row must fail closed");

// 4. Self-contained offline 3D HTML share export: zero http(s) URLs, XSS-escaped, pan/clip/precision/sampling preserved.
const stlScene = gpuMod.buildUserScene(
  gpuMod.parseGeometryFile("cube_bin.stl", fs.readFileSync("fixtures/io/mesh/stl/cube_bin.stl")),
  "metal"
);
stlScene.points = new Float32Array([0, 0, 0, 0.88, 0.14, 0.20]);
stlScene.pointCount = 1;
stlScene.hoverPoints = [{ idx: 16, label: "Bore", valid: true, devMm: 0.025273 }];
const hostileTitle = "</script><script>alert(1)</script>_part.stl";
const htmlDoc = gpuMod.buildShareable3dHtml(stlScene, {
  title: hostileTitle,
  verdict: "SAMPLED — 0 OUT IN SUBSET",
  verdictTone: "warn",
  toleranceLabel: "Limit: +-0.025 mm",
  worstLabel: "Worst: +0.0253 mm",
  sampledNote: "Sampled 600 of 601 scan pts (full scan not checked)",
  tolMm: 0.025,
  digest: "sha256:abc123",
  stats: "12 tris · 10x10x10",
  timestampUtc: "2026-12-30T00:00:00Z",
  camera: { yaw: -0.5, pitch: 0.4, zoom: 1.2, target: [-1.81, 1.464, 0], clipPct: 80, clipZ: 6.614 },
});
assert(htmlDoc.startsWith("<!doctype html>"), "share HTML missing doctype");
assert(!/https?:\/\//i.test(htmlDoc), "share HTML must contain zero external http(s) URLs");
assert(!htmlDoc.includes("<script>alert(1)"), "share HTML failed XSS escaping");
assert(htmlDoc.includes("Sampled 600 of 601"), "share HTML missing sampled scan disclosure");
assert(htmlDoc.includes("metrologymaven.io/guide/workbench/"), "share HTML missing site attribution");
const mData = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(htmlDoc);
assert(mData, "share HTML missing mm-scene-data payload");
const parsedShare = JSON.parse(mData[1]);
assert.strictEqual(parsedShare.schema, "mm-share-3d/v1");
assert.strictEqual(parsedShare.tris.length, 12);
assert.strictEqual(parsedShare.camera.clipPct, 80);
assert.strictEqual(parsedShare.camera.clipZ, 6.614);
assert.deepStrictEqual(parsedShare.camera.target, [-1.81, 1.464, 0]);
assert.strictEqual(parsedShare.pts[0][6], 0.0253, "offline HTML must preserve 0.0001 mm precision past +-0.025");
assert.strictEqual(parsedShare.pts[0][7], "Bore #16", "offline HTML must preserve original point label/id");

// 4b. Depth-aware, mesh-occlusion-tested hover picking (pickHoverPoint) + cross-language MAX_SCAN_POINTS & sampling parity.
{
  const scanRs = fs.readFileSync("crates/fid-guide-wasm/src/workbench/scan.rs", "utf8");
  const mMax = /const MAX_SCAN_POINTS:\s*usize\s*=\s*(\d+);/.exec(scanRs);
  assert(mMax, "could not read MAX_SCAN_POINTS from crates/fid-guide-wasm/src/workbench/scan.rs");
  const rustCap = Number(mMax[1]);
  const wbMod = require("./site/src/workbench.js");
  assert.strictEqual(gpuMod.MAX_COMPARE_POINTS, rustCap, "workbench-webgpu.js MAX_COMPARE_POINTS drifted from Rust scan.rs");
  assert.strictEqual(wbMod.MAX_SCAN_COMPARE_POINTS, rustCap, "workbench.js MAX_SCAN_COMPARE_POINTS drifted from Rust scan.rs");

  // Exact sampling parity across Studio (workbench-webgpu.js) and Tab 2 (workbench.js) at cap + 4 points.
  const rowsOver = [];
  for (let i = 0; i < rustCap + 4; i++) rowsOver.push([i, 0, 0]);
  const gpuOver = gpuMod.parseGeometryFile("over.xyz", Buffer.from(rowsOver.map((r) => r.join(" ")).join("\n"))).sampleWorldPointsF64;
  const tab2Over = wbMod.downsampleEvenly(rowsOver, wbMod.MAX_SCAN_COMPARE_POINTS);
  assert.strictEqual(gpuOver.length, rustCap);
  assert.strictEqual(tab2Over.length, rustCap);
  for (let i = 0; i < rustCap; i++) {
    assert.strictEqual(gpuOver[i][0], tab2Over[i][0], "Studio vs Tab 2 sampling index mismatch at " + i);
  }
}
{
  const camTop = { yaw: 0, pitch: 1.47, zoom: 1.0, radius: 60, target: [0, 0, 0] };
  const W = 800, H = 600;
  const cuTop = gpuMod.buildCameraUniforms(camTop, W, H, 100, 5.5, 0.08);
  const projPt = (x, y, z, cu) => {
    const m = (cu || cuTop).mvp;
    const cx = m[0] * x + m[4] * y + m[8] * z + m[12];
    const cy = m[1] * x + m[5] * y + m[9] * z + m[13];
    const cw = m[3] * x + m[7] * y + m[11] * z + m[15];
    return [(cx / cw * 0.5 + 0.5) * W, (0.5 - cy / cw * 0.5) * H];
  };
  // Opaque 2-triangle CAD quad at z = 0 spanning [-10..10, -10..10]
  const wallQuad = new Float32Array([
    -10, -10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
     10, -10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
     10,  10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
    -10, -10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
     10,  10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
    -10,  10, 0, 0, 0, 1, 0.6, 0.6, 0.6,
  ]);
  const ptFront = { idx: 1, x: 0, y: 0, z: 0.0 }; // front-face coplanar dot -> MUST stay pickable
  const ptBack = { idx: 2, x: 0, y: 0, z: -3.0 }; // back-wall dot 3 mm behind solid wall -> MUST be occluded
  const [mxF, myF] = projPt(ptFront.x, ptFront.y, ptFront.z);
  const [mxB, myB] = projPt(ptBack.x, ptBack.y, ptBack.z);

  const hitFront = gpuMod.pickHoverPoint({ mesh: wallQuad, triCount: 2, hoverPoints: [ptFront] }, camTop, W, H, 100, 5.5, mxF, myF);
  assert.strictEqual(hitFront, ptFront, "front-face minus-material point must NOT be self-occluded");

  const hitBackOccluded = gpuMod.pickHoverPoint({ mesh: wallQuad, triCount: 2, hoverPoints: [ptBack] }, camTop, W, H, 100, 5.5, mxB, myB);
  assert.strictEqual(hitBackOccluded, null, "back-face point behind opaque CAD wall MUST be occluded");

  const hitBoth = gpuMod.pickHoverPoint({ mesh: wallQuad, triCount: 2, hoverPoints: [ptBack, ptFront] }, camTop, W, H, 100, 5.5, mxF, myF);
  assert.strictEqual(hitBoth, ptFront, "visible front point MUST beat occluded back point even when back is listed first");

  const hitAfterClip = gpuMod.pickHoverPoint({ mesh: wallQuad, triCount: 2, hoverPoints: [ptBack] }, camTop, W, H, -0.5, 5.5, mxB, myB);
  assert.strictEqual(hitAfterClip, ptBack, "Z-clipped CAD wall (z=0 > clipZ=-0.5) must NOT occlude point behind it");

  // Thin 0.5 mm back wall at camera distance 198 mm MUST stay occluded (world-space pull, not distance-scaled NDC bias).
  const camFar = { yaw: 0, pitch: 1.47, zoom: 1.0, radius: 198, target: [0, 0, 0] };
  const cuFar = gpuMod.buildCameraUniforms(camFar, W, H, 100, 5.5, 0.08);
  const ptThinBack = { idx: 5, x: 0, y: 0, z: -0.5 };
  const [mxThin, myThin] = projPt(ptThinBack.x, ptThinBack.y, ptThinBack.z, cuFar);
  assert.strictEqual(
    gpuMod.pickHoverPoint({ mesh: wallQuad, triCount: 2, hoverPoints: [ptThinBack] }, camFar, W, H, 100, 5.5, mxThin, myThin),
    null,
    "0.5 mm back wall at camera distance 198 mm MUST stay occluded"
  );

  // Horizontal face at z = 0.1 with clipZ = 0.1 (exact Float32 parity with MESH_WGSL): must occlude point behind it.
  const z01Wall = new Float32Array([
    -10, -10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
     10, -10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
     10,  10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
    -10, -10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
     10,  10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
    -10,  10, 0.1, 0, 0, 1, 0.6, 0.6, 0.6,
  ]);
  const ptBehind01 = { idx: 6, x: 0, y: 0, z: -2.0 };
  const [mx01, my01] = projPt(ptBehind01.x, ptBehind01.y, ptBehind01.z);
  assert.strictEqual(
    gpuMod.pickHoverPoint({ mesh: z01Wall, triCount: 2, hoverPoints: [ptBehind01] }, camTop, W, H, 0.1, 5.5, mx01, my01),
    null,
    "horizontal face at z=0.1 with clipZ=0.1 must occlude point behind it"
  );

  // Straddling tilted CAD triangle (z from -5 to +5): fragment hit at z=0 > clipZ=-1 is discarded -> NOT occluding,
  // while fragment hit at z=-2 <= clipZ=-1 IS solid -> occludes point at z=-4 behind it.
  const tiltedQuad = new Float32Array([
    -10, -10, -5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
     10, -10, -5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
     10,  10,  5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
    -10, -10, -5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
     10,  10,  5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
    -10,  10,  5, 0, -0.45, 0.89, 0.6, 0.6, 0.6,
  ]);
  const ptUnderClippedHalf = { idx: 3, x: 0, y: 0, z: -3.0 }; // ray hits tilted wall near z=0 > clipZ=-1
  const ptUnderSolidHalf = { idx: 4, x: 0, y: -4, z: -4.5 };  // ray hits tilted wall near z=-2 <= clipZ=-1
  const [mxC, myC] = projPt(ptUnderClippedHalf.x, ptUnderClippedHalf.y, ptUnderClippedHalf.z);
  const [mxS, myS] = projPt(ptUnderSolidHalf.x, ptUnderSolidHalf.y, ptUnderSolidHalf.z);
  assert.strictEqual(
    gpuMod.pickHoverPoint({ mesh: tiltedQuad, triCount: 2, hoverPoints: [ptUnderClippedHalf] }, camTop, W, H, -1.0, 5.5, mxC, myC),
    ptUnderClippedHalf,
    "point seen through clipped half of a straddling triangle must remain pickable"
  );
  assert.strictEqual(
    gpuMod.pickHoverPoint({ mesh: tiltedQuad, triCount: 2, hoverPoints: [ptUnderSolidHalf] }, camTop, W, H, -1.0, 5.5, mxS, myS),
    null,
    "point behind unclipped solid half of a straddling triangle must remain occluded"
  );

  // Pure point cloud (triCount = 0): front-most overlapping point wins over far point even when listed second.
  const ptNear = { idx: 10, x: 0, y: 0, z: 4.0 };
  const ptFar = { idx: 11, x: 0, y: 0, z: -4.0 };
  const [mxN, myN] = projPt(ptNear.x, ptNear.y, ptNear.z);
  assert.strictEqual(
    gpuMod.pickHoverPoint({ mesh: new Float32Array(0), triCount: 0, hoverPoints: [ptFar, ptNear] }, camTop, W, H, 100, 5.5, mxN, myN),
    ptNear,
    "unoccluded point cloud must prefer front-most overlapping point"
  );
}

// 5. Privacy-safe diagnostic & GitHub issue URL builder: ZERO customer filenames, strict ext allowlist, no double-normalization.
const secretCoord = "12.345 67.890 1.234";
const diag = gpuMod.buildFeedbackDiagnostic({
  filename: "/home/alice/private/" + "A".repeat(115) + ".PART12345678.stl",
  byteLength: 42000,
  magic: { hex: "deadbeef", ascii: secretCoord },
  errorCode: "PARSE_ERROR",
  errorMessage: "failed near " + secretCoord,
  category: "broken_file",
  backend: "webgpu",
  adapterName: "Secret Workstation GPU",
});
assert.strictEqual(diag.schema, "mm-feedback-diag/v2");
assert.strictEqual(diag.privacy, "metadata_only_no_filename_no_file_bytes");
assert.strictEqual(diag.file_extension, ".stl", "long filename must not leak mid-name token as extension");
assert.strictEqual(diag.size_bucket, "10KB-100KB");
const weirdExtDiag = gpuMod.buildFeedbackDiagnostic({ filename: "secret.part12345678", byteLength: 500 });
assert.strictEqual(weirdExtDiag.file_extension, "other", "unlisted extension must map to 'other'");
const diagStr = JSON.stringify(diag);
assert(!diagStr.includes("PART12345678") && !diagStr.includes("alice"), "filename leaked into diag");
assert(!diagStr.includes("12.345") && !diagStr.includes("deadbeef"), "raw bytes/coords leaked into diag");
assert.strictEqual(gpuMod.buildIssueUrl("javascript:alert(1)", diag, "test"), null);
const issueUrl = gpuMod.buildIssueUrl("https://github.com/metrologymaven/metrologymaven/issues/new", diag, "Need format support");
assert(issueUrl && issueUrl.startsWith("https://github.com/metrologymaven/metrologymaven/issues/new?"));
const issueBody = new URL(issueUrl).searchParams.get("body") || "";
assert(!issueBody.includes("PART12345678") && !issueBody.includes("12.345"), "customer data leaked into issue URL");
assert(issueBody.includes('"file_extension": ".stl"') && issueBody.includes('"size_bucket": "10KB-100KB"') && issueBody.includes('"error_code": "PARSE_ERROR"') && issueBody.includes('"renderer_backend": "webgpu"'), "issue URL double-normalized diagnostic fields");

// 5b. Worker pool cap === 3 in both main & worker scripts; Tab 4 never claims SIGNED on unsigned packages.
const workerSrc = fs.readFileSync("site/src/workbench-wasm-worker.js", "utf8");
const wbSrc = fs.readFileSync("site/src/workbench.js", "utf8");
assert(workerSrc.includes("const WASM_POOL_TARGET = 3;"), "worker pool target must be 3");
assert(wbSrc.includes("const WASM_POOL_TARGET = 3;"), "main pool target must be 3");
assert(!wbSrc.includes("PACKAGE SIGNED & INTACT"), "Tab 4 must never claim SIGNED & INTACT without signature verification");
assert(gpuMod.signedDevColor(26, 25)[0] > 0.8 && gpuMod.signedDevColor(-26, 25)[2] > 0.8, "signedDevColor hard tolerance step");

// 6. Real Rust WASM scan_compare + inspect_part + Studio behavioral harness (units, 601-pt sampling, 64 MiB preflight, failure isolation)
const wasmPath = "site/dist/guide/fid-guide-wasm.wasm";
if (fs.existsSync(wasmPath)) {
  const wb = require("./site/src/workbench.js");
  const mod = new WebAssembly.Module(fs.readFileSync(wasmPath));
  const scOut = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { preset: "stepped_block", metric: "point_to_plane", tol_um: 25 } });
  assert.strictEqual(scOut.exitCode, 0);
  assert.strictEqual(scOut.response.ok, true);
  const realScene = gpuMod.buildScanCompareScene(scOut.response.result, { stage: "after" });
  assert.strictEqual(realScene.isEvaluated, true);
  assert.strictEqual(realScene.hasDevScale, true);
  assert(realScene.triCount === 20 && realScene.pointCount === scOut.response.result.point_count);
  assert(realScene.hoverPoints.length === realScene.pointCount && realScene.worstPoint && realScene.worstPoint.valid);

  // Verify real Stepped Housing scene: top-face worstPoint is pickable from Iso view, hidden bottom-face point is occluded,
  // oblique red defect #22 (+0.0274 mm) is NOT stolen by nearby green #14 in BOTH live picking and offline 3D HTML,
  // a -0.30 mm minus-material sink stays visible/pickable at zoom 1..4, and a dense 5,000-pt scan matches top-pixel truth 100%.
  {
    const vmMod = require("vm");
    const isoCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice() };
    const cuIso = gpuMod.buildCameraUniforms(isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, realScene.pointPull);
    const projWith = (cu, pt, W, H) => {
      const m = cu.mvp;
      const cx = m[0] * pt.x + m[4] * pt.y + m[8] * pt.z + m[12];
      const cy = m[1] * pt.x + m[5] * pt.y + m[9] * pt.z + m[13];
      const cw = m[3] * pt.x + m[7] * pt.y + m[11] * pt.z + m[15];
      return [(cx / cw * 0.5 + 0.5) * W, (0.5 - cy / cw * 0.5) * H, cw];
    };
    const [wx, wy] = projWith(cuIso, realScene.worstPoint, 960, 600);
    const pickedWorst = gpuMod.pickHoverPoint(realScene, isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, wx, wy);
    assert(pickedWorst && pickedWorst.idx === realScene.worstPoint.idx, "visible top-face worstPoint must be pickable");
    const hiddenBottom = { idx: 9999, x: 0, y: 0, z: realScene.zRange[0] - 0.01 };
    const [bx, by] = projWith(cuIso, hiddenBottom, 960, 600);
    const pickedHidden = gpuMod.pickHoverPoint(
      Object.assign({}, realScene, { hoverPoints: [hiddenBottom] }),
      isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, bx, by
    );
    assert.strictEqual(pickedHidden, null, "hidden bottom-face point must be occluded behind Stepped Housing mesh");

    // Oblique & grazing views: red defect #22 must NOT be misread as passing neighbor #14 or #27 (live + offline HTML).
    const obliqueCam = { yaw: -0.44, pitch: 0.16, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice() };
    const hitOblique = gpuMod.pickHoverPoint(realScene, obliqueCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, 374, 222);
    assert(hitOblique && hitOblique.idx === 22 && !hitOblique.inTol, "oblique hover at (374,222) must pick red defect #22");

    const grazingCam = { yaw: 0.58, pitch: 0.10, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice() };
    const hitGrazing = gpuMod.pickHoverPoint(realScene, grazingCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, 413.5, 218.5);
    assert(hitGrazing && hitGrazing.idx === 22 && !hitGrazing.inTol, "grazing pixel-ray hover at (413.5,218.5) must pick visible red #22");

    // Canvas2D mode matches _renderCanvas2d center-ray visibility & back-to-front draw order at grazing yaw=-1.156, pitch=0.106.
    const c2dCam = { yaw: -1.156, pitch: 0.106, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice() };
    const c2dArcs = [];
    const c2dCtx = new Proxy({}, {
      get: (_t, k) => (k === "arc" ? (x, y, r) => { if (r <= 4) c2dArcs.push({ x, y, r }); } : (k === "measureText" ? () => ({ width: 50 }) : () => {})),
    });
    const c2dVp = new gpuMod.WebGpuViewport({
      setAttribute() {}, addEventListener() {},
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }),
      getContext: () => c2dCtx, width: 960, height: 600,
    }, {});
    c2dVp.backend = "canvas2d";
    c2dVp.scene = realScene;
    c2dVp.cam = c2dCam;
    c2dVp.clipZ = realScene.zRange[1] + 2.0;
    c2dVp._renderCanvas2d(960, 600, 1, { paper: "#111", ink: "#fff", rule: "#333" });
    let topC2dArc = null;
    for (const a of c2dArcs) if (Math.hypot(a.x - 410.5, a.y - 220.5) <= a.r + 1e-6) topC2dArc = a;
    const hitC2d = gpuMod.pickHoverPoint(realScene, c2dCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, 410.5, 220.5, { mode: "canvas2d" });
    const cuC2d = gpuMod.buildCameraUniforms(c2dCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, 0);
    const [hc2x, hc2y] = projWith(cuC2d, hitC2d, 960, 600);
    assert(topC2dArc && Math.hypot(topC2dArc.x - hc2x, topC2dArc.y - hc2y) < 1e-4, "Canvas2D hover must match exact top-painted Canvas2D disc");

    // Off-center hover 1-2.7 px from Worst dot and 1.5 px around all visible Stepped Housing dots: 0% misses.
    for (const dy of [0, 1, 2, 2.7]) {
      const hOff = gpuMod.pickHoverPoint(realScene, isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, wx, wy + dy, { mode: "webgpu" });
      assert(hOff && !hOff.inTol, "off-center hover " + dy + "px from Worst dot must return OUT OF TOLERANCE");
    }
    for (const pt of realScene.hoverPoints) {
      const [sx, sy] = projWith(cuIso, pt, 960, 600);
      if (!gpuMod.pickHoverPoint(Object.assign({}, realScene, { hoverPoints: [pt] }), isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, sx, sy)) continue;
      for (const [dx, dy] of [[1.5, 0], [-1.5, 0], [0, 1.5], [0, -1.5]]) {
        assert(gpuMod.pickHoverPoint(realScene, isoCam, 960, 600, realScene.zRange[1] + 2.0, 5.5, sx + dx, sy + dy), "1.5px off-center hover must not drop visible dot");
      }
    }

    // Tapered Rib Before Align keeps front-face dots visible (>= 75 Iso, >= 40 Top).
    const ribRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { preset: "tapered_rib", metric: "point_to_plane", tol_um: 25 } }).response.result;
    const ribBefore = gpuMod.buildScanCompareScene(ribRes, { stage: "before" });
    for (const [rCam, minVis] of [
      [{ yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: ribBefore.radius, target: ribBefore.target.slice() }, 70],
      [{ yaw: 0, pitch: 1.47, zoom: 1.05, radius: ribBefore.radius, target: ribBefore.target.slice() }, 40],
    ]) {
      const cuR = gpuMod.buildCameraUniforms(rCam, 960, 600, ribBefore.zRange[1] + 2, 5.5, 0);
      let vis = 0;
      for (const pt of ribBefore.hoverPoints) {
        const [sx, sy] = projWith(cuR, pt, 960, 600);
        if (gpuMod.pickHoverPoint(Object.assign({}, ribBefore, { hoverPoints: [pt] }), rCam, 960, 600, ribBefore.zRange[1] + 2, 5.5, sx, sy)) vis++;
      }
      assert(vis >= minVis, "tapered_rib Before stage lost dots: " + vis + " < " + minVis);
    }

    // Equal-depth projected defects ([5,5,9.99] PASS vs [5.025,5,9.94] FAIL), 45-deg rotation invariance,
    // worst-pin hidden under closer passing dot, and offline clip-slider probe clearing.
    {
      const cBytes = fs.readFileSync("fixtures/io/mesh/obj/cube_quads.obj");
      const c600 = [];
      for (let i = 0; i < 600; i++) {
        const a = 0.8 + (Math.floor(i / 6) % 10) * 0.9, b = 0.8 + (Math.floor(i / 60) % 10) * 0.9;
        c600.push([[a, b, 0], [a, b, 10], [a, 0, b], [a, 10, b], [0, a, b], [10, a, b]][i % 6]);
      }
      const eqPts = c600.concat([[5, 5, 9.99], [5.025, 5, 9.94]]);
      const eqRes = wb.runKernelWasm(mod, {
        op: "workbench.scan_compare",
        params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: eqPts, unit: "mm", metric: "point_to_plane", tol_um: 25 },
      }).response.result;
      const eqSc = gpuMod.buildScanCompareScene(eqRes, { stage: "after" });
      const cTopEq = { yaw: 0, pitch: 1.47, zoom: 1.05, radius: eqSc.radius, target: eqSc.target.slice() };
      const cuEq = gpuMod.buildCameraUniforms(cTopEq, 960, 600, eqSc.zRange[1] + 2, 5.5, 0);
      const [ex, ey] = projWith(cuEq, eqSc.hoverPoints[600], 960, 600);
      const hEqGpu = gpuMod.pickHoverPoint(eqSc, cTopEq, 960, 600, eqSc.zRange[1] + 2, 5.5, ex, ey, { mode: "webgpu" });
      const hEqC2d = gpuMod.pickHoverPoint(eqSc, cTopEq, 960, 600, eqSc.zRange[1] + 2, 5.5, ex, ey, { mode: "canvas2d" });
      assert(hEqGpu && hEqGpu.idx === 602 && !hEqGpu.inTol, "WebGPU equal-depth tie must pick failing #602");
      assert(hEqC2d && hEqC2d.idx === 602 && !hEqC2d.inTol, "Canvas2D equal-depth tie must pick failing #602");

      // 45-degree Z rotation invariance of basePull on an ASYMMETRIC right triangular prism (true mean centroid, not AABB midpoint).
      const a45 = Math.PI / 4, c45 = Math.cos(a45), s45 = Math.sin(a45);
      const rotZ = ([x, y, z]) => [x * c45 - y * s45, x * s45 + y * c45, z];
      const prismV = [[0,0,0],[20,0,0],[0,20,0],[0,0,10],[20,0,10],[0,20,10]];
      const prismFaces = ["f 1 3 2","f 4 5 6","f 1 2 5 4","f 2 3 6 5","f 3 1 4 6"];
      const prismObj0 = prismV.map((v) => "v " + v.join(" ")).concat(prismFaces).join("\n");
      const prismObj45 = prismV.map((v) => "v " + rotZ(v).map((n) => n.toFixed(6)).join(" ")).concat(prismFaces).join("\n");
      const pPts = [];
      for (let i = 0; i < 15; i++) {
        const t = 2 + (i % 5) * 3.0, s = 2 + Math.floor(i / 5) * 2.5, w = 1.5 + (i % 4) * 2.2;
        if (t + s < 18) { pPts.push([t, s, 0]); pPts.push([t, s, 10]); }
        pPts.push([1.5 + i * 1.1, 0, w]);
        pPts.push([0, 1.5 + i * 1.1, w]);
        pPts.push([1.5 + i * 1.1, 20 - (1.5 + i * 1.1), w]);
      }
      const pOut0 = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: Buffer.from(prismObj0).toString("base64"), cad_unit: "mm", scan_points: pPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } });
      const pOut45 = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: Buffer.from(prismObj45).toString("base64"), cad_unit: "mm", scan_points: pPts.map(rotZ), unit: "mm", metric: "point_to_plane", tol_um: 25 } });
      assert.strictEqual(pOut0.response.ok, true, "prism 0-deg compare failed: " + JSON.stringify(pOut0.response));
      assert.strictEqual(pOut45.response.ok, true, "prism 45-deg compare failed: " + JSON.stringify(pOut45.response));
      const pSc0 = gpuMod.buildScanCompareScene(pOut0.response.result, { stage: "after" });
      const pSc45 = gpuMod.buildScanCompareScene(pOut45.response.result, { stage: "after" });
      assert(Math.abs(pSc0.pointPull - pSc45.pointPull) < 1e-6, "basePull must stay rotation-invariant on asymmetric triangular prism");

      // Exact WGSL 2-triangle interpolated fragment depth: failing #601 (-0.0603 mm) vs passing #602 (+0.0197 mm) at Iso (481.5,144.5).
      const triIntPts = c600.concat([[5, 5, 9.94], [5.06, 5.05, 10.02], [3, 3, 10.10]]);
      const triIntRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: triIntPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
      const triIntSc = gpuMod.buildScanCompareScene(triIntRes, { stage: "after" });
      const isoCube = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: triIntSc.radius, target: triIntSc.target.slice() };
      const hitTriInt = gpuMod.pickHoverPoint(triIntSc, isoCube, 960, 600, triIntSc.zRange[1] + 2, 5.5, 481.5, 144.5, { mode: "webgpu" });
      assert(hitTriInt && hitTriInt.idx === 601 && !hitTriInt.inTol, "WGSL triangle-interpolated hover at (481.5,144.5) must pick failing #601");

      // Offline severity ordering preserves sub-micron tolerance-boundary distinction (-24.9792 um PASS vs -25.0192 um FAIL).
      const bndPts = c600.concat([[5, 5, 9.97477], [5, 5, 9.97473]]);
      const bndRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: bndPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
      const bndSc = gpuMod.buildScanCompareScene(bndRes, { stage: "after" });
      const bndOffHtml = gpuMod.buildShareable3dHtml(bndSc, { title: "Boundary", verdict: "OUT", verdictTone: "bad", tolMm: 0.025, camera: { yaw: 0, pitch: 1.47, zoom: 1.05, radius: bndSc.radius, target: bndSc.target.slice(), clipPct: 100 } });
      const mBD = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(bndOffHtml);
      const mBJ = /<\/script>\n<script>([\s\S]*?)<\/script>\n<\/body>/.exec(bndOffHtml);
      const bndProbe = { textContent: "" }, bndEv = {};
      const bndIds = { "mm-scene-data": { textContent: mBD[1] }, cv: { clientWidth: 960, clientHeight: 600, width: 960, height: 600, getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }), getContext: () => new Proxy({}, { get: () => () => {} }), addEventListener: (e, f) => { (bndEv[e] = bndEv[e] || []).push(f); } }, clip: { value: "100", addEventListener(e, f) { bndEv["clip_" + e] = f; } }, clipl: { textContent: "" }, probe: bndProbe, "b-iso": {}, "b-top": {}, "b-front": {}, "b-side": {}, "b-copy": {}, "b-png": {} };
      vmMod.runInNewContext(mBJ[1], { document: { getElementById: (id) => bndIds[id], createElement: () => ({ click() {} }) }, window: { devicePixelRatio: 1, addEventListener() {} }, navigator: {}, Math, JSON, Array, Number, String, isFinite, setTimeout, clearTimeout });
      const cuBnd = gpuMod.buildCameraUniforms({ yaw: 0, pitch: 1.47, zoom: 1.05, radius: bndSc.radius, target: bndSc.target.slice() }, 960, 600, bndSc.zRange[1] + 2, 5.5, 0);
      const [bx601, by601] = projWith(cuBnd, bndSc.hoverPoints[600], 960, 600);
      bndEv.pointermove[0]({ clientX: bx601, clientY: by601 });
      assert(bndProbe.textContent.includes("Pt #602"), "offline HTML boundary tie must pick failing #602, got: " + bndProbe.textContent);
      bndIds.clip.value = "0";
      bndEv.clip_input();
      assert(!bndProbe.textContent.includes("Pt #602"), "offline HTML section clip must unconditionally clear stale probe");

      // Offline HTML lossless Float32 round-trip + exact Float32 mvp parity: both [3.32,6,10.01] and [4.3,6,10.01] variants pick failing #602 live + offline.
      for (const extraPt of [[3.32, 6, 10.01], [4.3, 6, 10.01]]) {
        const tieOffPts = c600.concat([[5, 5, 9.99], [5, 5, 9.94], extraPt]);
        const tieOffRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: tieOffPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
        const tieOffSc = gpuMod.buildScanCompareScene(tieOffRes, { stage: "after" });
        const tieOffCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: tieOffSc.radius, target: tieOffSc.target.slice(), clipPct: 100 };
        const hTieGpu = gpuMod.pickHoverPoint(tieOffSc, tieOffCam, 960, 600, tieOffSc.zRange[1] + 2, 5.5, 480, 142, { mode: "webgpu" });
        const hTieC2d = gpuMod.pickHoverPoint(tieOffSc, tieOffCam, 960, 600, tieOffSc.zRange[1] + 2, 5.5, 480, 142, { mode: "canvas2d" });
        assert(hTieGpu && hTieGpu.idx === 602 && !hTieGpu.inTol, "live WebGPU hover at (480,142) must pick failing #602");
        assert(hTieC2d && hTieC2d.idx === 602 && !hTieC2d.inTol, "live Canvas2D hover at (480,142) must pick failing #602");
        const tieOffHtml = gpuMod.buildShareable3dHtml(tieOffSc, { title: "TieOff", verdict: "OUT", verdictTone: "bad", tolMm: 0.025, camera: tieOffCam });
        const mTD = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(tieOffHtml);
        const mTJ = /<\/script>\n<script>([\s\S]*?)<\/script>\n<\/body>/.exec(tieOffHtml);
        const tieProbe = { textContent: "" }, tieEv = {};
        const tieIds = { "mm-scene-data": { textContent: mTD[1] }, cv: { clientWidth: 960, clientHeight: 600, width: 960, height: 600, getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }), getContext: () => new Proxy({}, { get: () => () => {} }), addEventListener: (e, f) => { (tieEv[e] = tieEv[e] || []).push(f); } }, clip: { value: "100", addEventListener() {} }, clipl: { textContent: "" }, probe: tieProbe, "b-iso": {}, "b-top": {}, "b-front": {}, "b-side": {}, "b-copy": {}, "b-png": {} };
        vmMod.runInNewContext(mTJ[1], { document: { getElementById: (id) => tieIds[id], createElement: () => ({ click() {} }) }, window: { devicePixelRatio: 1, addEventListener() {} }, navigator: {}, Math, JSON, Array, Number, String, isFinite, setTimeout, clearTimeout });
        tieEv.pointermove[0]({ clientX: 480, clientY: 142 });
        assert(tieProbe.textContent.includes("Pt #602"), "offline HTML hover at (480,142) must pick failing Pt #602, got: " + tieProbe.textContent);
      }

      // Large-scale 1000 mm part Float32 parity: Canvas2D painted top disc and Canvas2D hover picker must agree on failing #602 at Iso (458,210).
      const bigCubeObj = cBytes.toString("utf8").replace(/^v\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)/gm, (_, x, y, z) => `v ${Number(x)*100} ${Number(y)*100} ${Number(z)*100}`);
      const bigPts = c600.map((p) => [p[0] * 100, p[1] * 100, p[2] * 100]).concat([[130, 120, 999.99], [130.073, 119.941, 999.94]]);
      const bigRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: Buffer.from(bigCubeObj).toString("base64"), cad_unit: "mm", scan_points: bigPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
      const bigSc = gpuMod.buildScanCompareScene(bigRes, { stage: "after" });
      const bigCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: bigSc.radius, target: bigSc.target.slice() };
      const bigArcs = [];
      let bigLastStyle = "";
      const bigCtx = new Proxy({}, {
        get: (_t, k) => (k === "arc" ? (x, y, r) => { if (r <= 4) bigArcs.push({ x, y, r, style: bigLastStyle }); } : (k === "measureText" ? () => ({ width: 50 }) : () => {})),
        set: (_t, k, v) => { if (k === "fillStyle") bigLastStyle = String(v); return true; },
      });
      const bigVp = new gpuMod.WebGpuViewport({
        setAttribute() {}, addEventListener() {},
        getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }),
        getContext: () => bigCtx, width: 960, height: 600,
      }, {});
      bigVp.backend = "canvas2d";
      bigVp.scene = bigSc;
      bigVp.cam = bigCam;
      bigVp.clipZ = bigSc.zRange[1] + 2;
      bigVp._renderCanvas2d(960, 600, 1, { paper: "#111", ink: "#fff", rule: "#333" });
      let topBigArc = null;
      for (const a of bigArcs) if (Math.hypot(a.x - 458, a.y - 210) <= a.r + 1e-6) topBigArc = a;
      const hitBigC2d = gpuMod.pickHoverPoint(bigSc, bigCam, 960, 600, bigSc.zRange[1] + 2, 5.5, 458, 210, { mode: "canvas2d" });
      const cuBig = gpuMod.buildCameraUniforms(bigCam, 960, 600, bigSc.zRange[1] + 2, 5.5, 0);
      const [hbx, hby] = projWith(cuBig, { x: Math.fround(hitBigC2d.x), y: Math.fround(hitBigC2d.y), z: Math.fround(hitBigC2d.z) }, 960, 600);
      assert(hitBigC2d && hitBigC2d.idx === 602 && !hitBigC2d.inTol, "1000 mm Canvas2D hover at (458,210) must pick failing #602");
      assert(topBigArc && Math.hypot(topBigArc.x - hbx, topBigArc.y - hby) < 1e-4, "1000 mm Canvas2D painted top disc must match Canvas2D hover picker");

      // Small 1 mm rotated part offline mesh lossless Float32 export: zero dots lost to mesh rounding (live === offline).
      const smallRot = ([x, y, z]) => {
        const ax = 0.4, ay = 0.35;
        const y1 = y * Math.cos(ax) - z * Math.sin(ax), z1 = y * Math.sin(ax) + z * Math.cos(ax);
        return [x * Math.cos(ay) + z1 * Math.sin(ay), y1, -x * Math.sin(ay) + z1 * Math.cos(ay)];
      };
      const smallObj = cBytes.toString("utf8").replace(/^v\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)/gm, (_, x, y, z) => "v " + smallRot([Number(x)*0.1, Number(y)*0.1, Number(z)*0.1]).map((n) => n.toFixed(6)).join(" "));
      const smallPts = c600.map((p) => smallRot([p[0] * 0.1, p[1] * 0.1, p[2] * 0.1]));
      const smallRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: Buffer.from(smallObj).toString("base64"), cad_unit: "mm", scan_points: smallPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
      const smallSc = gpuMod.buildScanCompareScene(smallRes, { stage: "after" });
      const smallCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: smallSc.radius, target: smallSc.target.slice(), clipPct: 100 };
      let smallLiveVis = 0;
      const cuSm = gpuMod.buildCameraUniforms(smallCam, 960, 600, smallSc.zRange[1] + 2, 5.5, 0);
      for (const pt of smallSc.hoverPoints) {
        const [sx, sy] = projWith(cuSm, { x: Math.fround(pt.x), y: Math.fround(pt.y), z: Math.fround(pt.z) }, 960, 600);
        if (gpuMod.pickHoverPoint(Object.assign({}, smallSc, { hoverPoints: [pt] }), smallCam, 960, 600, smallSc.zRange[1] + 2, 5.5, sx, sy, { mode: "canvas2d" })) smallLiveVis++;
      }
      const smallOffHtml = gpuMod.buildShareable3dHtml(smallSc, { title: "Small1mm", verdict: "IN", verdictTone: "ok", tolMm: 0.025, camera: smallCam });
      const mSD = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(smallOffHtml);
      const mSJ = /<\/script>\n<script>([\s\S]*?)<\/script>\n<\/body>/.exec(smallOffHtml);
      let smallOffDots = 0;
      const smIds = { "mm-scene-data": { textContent: mSD[1] }, cv: { clientWidth: 960, clientHeight: 600, width: 960, height: 600, getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }), getContext: () => new Proxy({}, { get: (_t, k) => (k === "fillRect" ? (...a) => { if (a[2] === 4 && a[3] === 4) smallOffDots++; } : () => {}) }), addEventListener() {} }, clip: { value: "100", addEventListener() {} }, clipl: { textContent: "" }, probe: { textContent: "" }, "b-iso": {}, "b-top": {}, "b-front": {}, "b-side": {}, "b-copy": {}, "b-png": {} };
      vmMod.runInNewContext(mSJ[1], { document: { getElementById: (id) => smIds[id], createElement: () => ({ click() {} }) }, window: { devicePixelRatio: 1, addEventListener() {} }, navigator: {}, Math, JSON, Array, Number, String, isFinite, setTimeout, clearTimeout });
      assert.strictEqual(smallOffDots, smallLiveVis, "1 mm rotated part offline dots must match live visible count exactly (" + smallOffDots + " vs " + smallLiveVis + ")");

      // Strict transitive total-order depth sorting: permuting Codex Round 7 triple across all 6 orders MUST preserve identical painted === picked winner in BOTH Canvas2D and offline HTML!
      const triTriple = [[5.209, 4.831, 9.98], [4.979, 5.017, 9.94], [5, 5, 9.99]];
      const perms = [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]];
      const trResBase = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: c600.concat(triTriple), unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
      const trScBase = gpuMod.buildScanCompareScene(trResBase, { stage: "after" });
      const trCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: trScBase.radius, target: trScBase.target.slice(), clipPct: 100 };
      const cuTr = gpuMod.buildCameraUniforms(trCam, 960, 600, trScBase.zRange[1] + 2, 5.5, 0);
      let expectedWorldZ = null;
      for (const perm of perms) {
        const permPts = c600.concat(perm.map((k) => triTriple[k]));
        const pRes = wb.runKernelWasm(mod, { op: "workbench.scan_compare", params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: permPts, unit: "mm", metric: "point_to_plane", tol_um: 25 } }).response.result;
        const pSc = gpuMod.buildScanCompareScene(pRes, { stage: "after" });
        const pCam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: pSc.radius, target: pSc.target.slice(), clipPct: 100 };
        const trArcs = [];
        const trCtx = new Proxy({}, { get: (_t, k) => (k === "arc" ? (x, y, r) => { if (r <= 4) trArcs.push({ x, y, r }); } : (k === "measureText" ? () => ({ width: 50 }) : () => {})) });
        const trVp = new gpuMod.WebGpuViewport({ setAttribute() {}, addEventListener() {}, getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }), getContext: () => trCtx, width: 960, height: 600 }, {});
        trVp.backend = "canvas2d"; trVp.scene = pSc; trVp.cam = pCam; trVp.clipZ = pSc.zRange[1] + 2;
        trVp._renderCanvas2d(960, 600, 1, { paper: "#111", ink: "#fff", rule: "#333" });
        let topTrArc = null;
        for (const a of trArcs) if (Math.hypot(a.x - 479, a.y - 142) <= a.r + 1e-6) topTrArc = a;
        const hitTrC2d = gpuMod.pickHoverPoint(pSc, pCam, 960, 600, pSc.zRange[1] + 2, 5.5, 479, 142, { mode: "canvas2d" });
        const cuP = gpuMod.buildCameraUniforms(pCam, 960, 600, pSc.zRange[1] + 2, 5.5, 0);
        const [htx, hty] = projWith(cuP, { x: Math.fround(hitTrC2d.x), y: Math.fround(hitTrC2d.y), z: Math.fround(hitTrC2d.z) }, 960, 600);
        assert(topTrArc && Math.hypot(topTrArc.x - htx, topTrArc.y - hty) < 1e-4, "Canvas2D transitive sort painted top disc must match picker on perm " + perm.join(","));
        const pOffHtml = gpuMod.buildShareable3dHtml(pSc, { title: "Trans", verdict: "OUT", verdictTone: "bad", tolMm: 0.025, camera: pCam });
        const mPD = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(pOffHtml);
        const mPJ = /<\/script>\n<script>([\s\S]*?)<\/script>\n<\/body>/.exec(pOffHtml);
        const pProbe = { textContent: "" }, pEv = {}, pRects = [];
        let pFill = "";
        const pIds = { "mm-scene-data": { textContent: mPD[1] }, cv: { clientWidth: 960, clientHeight: 600, width: 960, height: 600, getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }), getContext: () => new Proxy({}, { get: (_t, k) => (k === "fillRect" ? (x, y, w, h) => { if (w === 4 && h === 4) pRects.push({ cx: x + 2, cy: y + 2, style: pFill }); } : () => {}), set: (_t, k, v) => { if (k === "fillStyle") pFill = String(v); return true; } }), addEventListener: (e, f) => { (pEv[e] = pEv[e] || []).push(f); } }, clip: { value: "100", addEventListener() {} }, clipl: { textContent: "" }, probe: pProbe, "b-iso": {}, "b-top": {}, "b-front": {}, "b-side": {}, "b-copy": {}, "b-png": {} };
        vmMod.runInNewContext(mPJ[1], { document: { getElementById: (id) => pIds[id], createElement: () => ({ click() {} }) }, window: { devicePixelRatio: 1, addEventListener() {} }, navigator: {}, Math, JSON, Array, Number, String, isFinite, setTimeout, clearTimeout });
        let topPRect = null;
        for (const r of pRects) if (Math.abs(r.cx - 479) <= 2.0 && Math.abs(r.cy - 142) <= 2.0) topPRect = r;
        pEv.pointermove[0]({ clientX: 479, clientY: 142 });
        assert(topPRect && Math.hypot(topPRect.cx - htx, topPRect.cy - hty) < 1e-3, "Offline HTML painted top square must match Canvas2D on perm " + perm.join(","));
        assert(pProbe.textContent.includes("Pt #" + hitTrC2d.idx), "Offline HTML probe must match Canvas2D picked Pt #" + hitTrC2d.idx + ", got: " + pProbe.textContent);
        if (expectedWorldZ === null) expectedWorldZ = hitTrC2d.worldZ;
        else assert.strictEqual(hitTrC2d.worldZ, expectedWorldZ, "Permutation changed depth-sort winner!");
      }

      // Worst marker hidden when passing dot sits strictly in front of worst dot center.
      const covRes = wb.runKernelWasm(mod, {
        op: "workbench.scan_compare",
        params: { cad_mesh_base64: cBytes.toString("base64"), cad_unit: "mm", scan_points: c600.concat([[5, 5, 9.96], [5.005, 5, 10.01]]), unit: "mm", metric: "point_to_plane", tol_um: 25 },
      }).response.result;
      const covSc = gpuMod.buildScanCompareScene(covRes, { stage: "after" });
      assert.strictEqual(
        gpuMod.isWorstCalloutVisible(covSc, { yaw: 0, pitch: 1.47, zoom: 1.05, radius: covSc.radius, target: covSc.target.slice() }, 960, 600, covSc.zRange[1] + 2, 5.5),
        false,
        "worst callout must hide when a closer passing dot covers its center"
      );
    }

    // Back view: occluded worstPoint callout MUST be hidden so it never circles passing front point #79.
    const backCam = { yaw: 0.677, pitch: -0.263, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice() };
    assert.strictEqual(
      gpuMod.isWorstCalloutVisible(realScene, backCam, 960, 600, realScene.zRange[1] + 2.0, 5.5),
      false,
      "occluded worstPoint callout must be hidden in back view"
    );

    const offHtml = gpuMod.buildShareable3dHtml(realScene, {
      title: "Stepped", verdict: "OUT OF TOLERANCE", verdictTone: "bad", tolMm: 0.025,
      camera: { yaw: -0.44, pitch: 0.16, zoom: 1.0, radius: realScene.radius, target: realScene.target.slice(), clipPct: 100 },
    });
    const mOffData = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(offHtml);
    const mOffJs = /<\/script>\n<script>([\s\S]*?)<\/script>\n<\/body>/.exec(offHtml);
    assert(mOffData && mOffJs, "offline HTML missing payload or viewer script");
    const offProbe = { textContent: "" };
    const offEv = {};
    let offDrawnDots = 0;
    const offIds = {
      "mm-scene-data": { textContent: mOffData[1] },
      cv: {
        clientWidth: 960, clientHeight: 600, width: 960, height: 600,
        getBoundingClientRect: () => ({ left: 0, top: 0, width: 960, height: 600 }),
        getContext: () => new Proxy({}, { get: (_t, k) => (k === "fillRect" ? (...a) => { if (a[2] === 4 && a[3] === 4) offDrawnDots++; } : () => {}) }),
        addEventListener: (ev, fn) => { (offEv[ev] = offEv[ev] || []).push(fn); },
      },
      clip: { value: "100", addEventListener() {} }, clipl: { textContent: "" }, probe: offProbe,
      "b-iso": {}, "b-top": {}, "b-front": {}, "b-side": {}, "b-copy": {}, "b-png": {},
    };
    vmMod.runInNewContext(mOffJs[1], {
      document: { getElementById: (id) => offIds[id], createElement: () => ({ click() {} }) },
      window: { devicePixelRatio: 1, addEventListener() {} },
      navigator: {}, Math, JSON, Array, Number, String, isFinite, setTimeout, clearTimeout,
    });
    assert(offDrawnDots < 150 && offDrawnDots > 60, "offline HTML must occlude hidden back-face dots, drew " + offDrawnDots);
    offEv.pointermove[0]({ clientX: 374, clientY: 222 });
    assert(offProbe.textContent.includes("Pt #22"), "offline HTML hover at (374,222) must pick Pt #22, got: " + offProbe.textContent);

    // 8,112-triangle mesh exports completely (zero missing triangles in offline occlusion).
    const fullExportHtml = gpuMod.buildShareable3dHtml(
      { mesh: new Float32Array(8112 * 27), triCount: 8112, totalSourceTriangles: 8112, points: new Float32Array(0), pointCount: 0, zRange: [-1, 1], target: [0, 0, 0], radius: 10 },
      {}
    );
    const fullExportData = JSON.parse(/<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(fullExportHtml)[1]);
    assert.strictEqual(fullExportData.tris.length, 8112, "8,112-tri mesh must export without stride holes");

    // Thin 100x100x0.5 mm sheet ROTATED 10 deg around X: SE(3)-invariant surface projection keeps top -0.12 mm sink #602 visible
    // while BOTH underside passing #601 AND underside -0.15 mm defect #603 stay strictly occluded (live + offline).
    const rAng = 10 * Math.PI / 180, rCa = Math.cos(rAng), rSa = Math.sin(rAng);
    const rotX = ([x, y, z]) => [x, y * rCa - z * rSa, y * rSa + z * rCa];
    const sheetObjStr = [
      [0,0,0],[100,0,0],[100,100,0],[0,100,0],
      [0,0,0.5],[100,0,0.5],[100,100,0.5],[0,100,0.5],
    ].map((v) => "v " + rotX(v).map((n) => n.toFixed(6)).join(" ")).concat([
      "f 1 4 3 2","f 5 6 7 8","f 1 2 6 5","f 2 3 7 6","f 3 4 8 7","f 4 1 5 8",
    ]).join("\n");
    const sheetPts = [];
    for (let i = 0; i < 600; i++) {
      const f = i % 6, u = 5 + ((Math.floor(i / 6) * 13) % 90), v = 5 + ((Math.floor(i / 6) * 17) % 90), w = 0.1 + ((i % 3) * 0.15);
      const p = f === 0 ? [u, v, 0] : f === 1 ? [u, v, 0.5] : f === 2 ? [u, 0, w] : f === 3 ? [u, 100, w] : f === 4 ? [0, v, w] : [100, v, w];
      sheetPts.push(rotX(p));
    }
    sheetPts.push(rotX([50, 50, 0.0]));  // #601 underside passing
    sheetPts.push(rotX([25, 25, 0.38])); // #602 top -0.12 mm sink
    sheetPts.push(rotX([50, 50, 0.15])); // #603 underside -0.15 mm defect
    const sheetRes = wb.runKernelWasm(mod, {
      op: "workbench.scan_compare",
      params: { cad_mesh_base64: Buffer.from(sheetObjStr).toString("base64"), cad_unit: "mm", scan_points: sheetPts, unit: "mm", metric: "point_to_plane", tol_um: 25 },
    }).response.result;
    const sheetScene = gpuMod.buildScanCompareScene(sheetRes, { stage: "after" });
    const ptUnder601 = sheetScene.hoverPoints[600];
    const ptSink602 = sheetScene.hoverPoints[601];
    const ptUnder603 = sheetScene.hoverPoints[602];
    for (const sCam of [
      { yaw: 0, pitch: 1.47, zoom: 1.0, radius: sheetScene.radius, target: sheetScene.target.slice() },
      { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: sheetScene.radius, target: sheetScene.target.slice() },
    ]) {
      const cuS = gpuMod.buildCameraUniforms(sCam, 960, 600, sheetScene.zRange[1] + 2, 5.5, 0);
      const [ux, uy] = projWith(cuS, ptUnder601, 960, 600);
      const [sx, sy] = projWith(cuS, ptSink602, 960, 600);
      const [u3x, u3y] = projWith(cuS, ptUnder603, 960, 600);
      assert.strictEqual(
        gpuMod.pickHoverPoint(Object.assign({}, sheetScene, { hoverPoints: [ptUnder601] }), sCam, 960, 600, sheetScene.zRange[1] + 2, 5.5, ux, uy),
        null,
        "rotated underside #601 on 0.5 mm sheet must remain occluded"
      );
      const hitSink = gpuMod.pickHoverPoint(Object.assign({}, sheetScene, { hoverPoints: [ptSink602] }), sCam, 960, 600, sheetScene.zRange[1] + 2, 5.5, sx, sy);
      assert(hitSink && hitSink.idx === 602, "rotated top -0.12 mm sink #602 must remain visible");
      assert.strictEqual(
        gpuMod.pickHoverPoint(Object.assign({}, sheetScene, { hoverPoints: [ptUnder603] }), sCam, 960, 600, sheetScene.zRange[1] + 2, 5.5, u3x, u3y),
        null,
        "rotated underside -0.15 mm defect #603 must remain occluded behind top face"
      );
    }

    // -0.30 mm minus-material sink defect must stay visible/pickable across zoom 1..4, and Front/Side must hide occluded worst pin!
    const boxObjStr = [
      "v 0 0 0","v 50 0 0","v 50 30 0","v 0 30 0",
      "v 0 0 10","v 50 0 10","v 50 30 10","v 0 30 10",
      "f 1 4 3 2","f 5 6 7 8","f 1 2 6 5","f 2 3 7 6","f 3 4 8 7","f 4 1 5 8",
    ].join("\n");
    const sinkPts = [];
    for (let i = 0; i < 600; i++) {
      const f = i % 6;
      const u = 2 + ((Math.floor(i / 6) * 17) % 46), v = 2 + ((Math.floor(i / 6) * 11) % 26), w = 1 + ((Math.floor(i / 6) * 7) % 8);
      if (f === 0) sinkPts.push([u, v, 0]);
      else if (f === 1) sinkPts.push([u, v, ((u - 25) * (u - 25) + (v - 15) * (v - 15) < 64) ? 9.70 : 10.0]);
      else if (f === 2) sinkPts.push([u, 0, w]);
      else if (f === 3) sinkPts.push([u, 30, w]);
      else if (f === 4) sinkPts.push([0, v, w]);
      else sinkPts.push([50, v, w]);
    }
    const sinkRes = wb.runKernelWasm(mod, {
      op: "workbench.scan_compare",
      params: { cad_mesh_base64: Buffer.from(boxObjStr).toString("base64"), cad_unit: "mm", scan_points: sinkPts, unit: "mm", metric: "point_to_plane", tol_um: 25 },
    }).response.result;
    const sinkScene = gpuMod.buildScanCompareScene(sinkRes, { stage: "after" });
    const badSink = sinkScene.hoverPoints.filter((p) => p.valid && p.devMm < -0.1);
    assert(badSink.length >= 10 && sinkScene.worstPoint && !sinkScene.worstPoint.inTol);
    for (const zCam of [
      { yaw: -0.68, pitch: 0.48, zoom: 1, radius: sinkScene.radius, target: sinkScene.target.slice() },
      { yaw: -0.68, pitch: 0.48, zoom: 2, radius: sinkScene.radius, target: sinkScene.target.slice() },
      { yaw: 0, pitch: 1.47, zoom: 3, radius: sinkScene.radius, target: sinkScene.target.slice() },
      { yaw: 0, pitch: 1.47, zoom: 4, radius: sinkScene.radius, target: sinkScene.target.slice() },
    ]) {
      assert.strictEqual(gpuMod.isWorstCalloutVisible(sinkScene, zCam, 960, 600, sinkScene.zRange[1] + 2, 5.5), true);
      const cuZ = gpuMod.buildCameraUniforms(zCam, 960, 600, sinkScene.zRange[1] + 2, 5.5, 0);
      for (const bp of badSink) {
        const [sx, sy] = projWith(cuZ, bp, 960, 600);
        const solo = gpuMod.pickHoverPoint(Object.assign({}, sinkScene, { hoverPoints: [bp] }), zCam, 960, 600, sinkScene.zRange[1] + 2, 5.5, sx, sy);
        assert(solo, "minus-material sink dot hidden at zoom " + zCam.zoom);
      }
      const [wsx, wsy] = projWith(cuZ, sinkScene.worstPoint, 960, 600);
      const hw = gpuMod.pickHoverPoint(sinkScene, zCam, 960, 600, sinkScene.zRange[1] + 2, 5.5, wsx, wsy);
      assert(hw && !hw.inTol, "hovering worst minus-material dot must report OUT OF TOLERANCE at zoom " + zCam.zoom);
    }
    // Front & Side views where top sink is occluded behind side wall must hide the worst pin (zero pin vs hover contradiction).
    for (const sideCam of [
      { yaw: 0, pitch: 0.03, zoom: 1.05, radius: sinkScene.radius, target: sinkScene.target.slice() },
      { yaw: -1.57, pitch: 0.03, zoom: 1.05, radius: sinkScene.radius, target: sinkScene.target.slice() },
    ]) {
      assert.strictEqual(
        gpuMod.isWorstCalloutVisible(sinkScene, sideCam, 960, 600, sinkScene.zRange[1] + 2, 5.5),
        false,
        "Front/Side view must hide occluded top-sink worst callout pin"
      );
    }

    // Dense 5,000-point dead-center pick accuracy: every visible point must match exact center or a closer overlapping drawn splat (<= 2.75 px).
    const pts5k = [];
    for (let i = 0; i < 5000; i++) {
      const f = i % 6, k = Math.floor(i / 6), a = k % 30, b = Math.floor(k / 30);
      const u50 = 1 + a * (48 / 29), v30 = 1 + b * (28 / 27), u30 = 1 + a * (28 / 29), w10 = 0.5 + b * (9 / 27);
      if (f === 0) pts5k.push([u50, v30, 0]);
      else if (f === 1) pts5k.push([u50, v30, (u50 > 20 && u50 < 30 && v30 > 10 && v30 < 20) ? 10.04 : 10]);
      else if (f === 2) pts5k.push([u50, 0, w10]);
      else if (f === 3) pts5k.push([u50, 30, w10]);
      else if (f === 4) pts5k.push([0, u30, w10]);
      else pts5k.push([50, u30, w10]);
    }
    const res5k = wb.runKernelWasm(mod, {
      op: "workbench.scan_compare",
      params: { cad_mesh_base64: Buffer.from(boxObjStr).toString("base64"), cad_unit: "mm", scan_points: pts5k, unit: "mm", metric: "point_to_plane", tol_um: 25 },
    }).response.result;
    const sc5k = gpuMod.buildScanCompareScene(res5k, { stage: "after" });
    const cam5k = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: sc5k.radius, target: sc5k.target.slice() };
    const cu5k = gpuMod.buildCameraUniforms(cam5k, 960, 600, sc5k.zRange[1] + 2, 5.5, sc5k.pointPull);
    const p5kProj = sc5k.hoverPoints.map((pt) => {
      const [sx, sy, cw] = projWith(cu5k, pt, 960, 600);
      return { pt, sx, sy, cw };
    });
    let checked5k = 0;
    for (let i = 0; i < p5kProj.length; i += 4) {
      const it = p5kProj[i];
      if (!gpuMod.pickHoverPoint(Object.assign({}, sc5k, { hoverPoints: [it.pt] }), cam5k, 960, 600, sc5k.zRange[1] + 2, 5.5, it.sx, it.sy)) continue;
      checked5k++;
      const got = gpuMod.pickHoverPoint(sc5k, cam5k, 960, 600, sc5k.zRange[1] + 2, 5.5, it.sx, it.sy);
      assert(got, "visible dense point must be pickable");
      if (got !== it.pt) {
        const gp = p5kProj[got.idx - 1];
        assert(Math.hypot(gp.sx - it.sx, gp.sy - it.sy) <= 2.75 + 1e-6 && gp.cw <= it.cw + 1e-6, "dense hover picked non-overlapping neighbor");
      }
    }
    assert(checked5k >= 500, "expected >= 500 visible dense points checked");
  }

  // Bored Bracket inspect_part: no contradictory green Worst pin, no signed color bar, bore axis callout shows 0.1156 mm failure, no opaque occluding plate
  const insOut = wb.runKernelWasm(mod, { op: "workbench.inspect_part", params: { preset: "housing_fail_pos" } });
  assert.strictEqual(insOut.response.ok, true);
  const brkScene = gpuMod.buildInspectPartScene(insOut.response.result);
  assert.strictEqual(brkScene.hasDevScale, false, "inspect_part must not display signed deviation scale");
  assert.strictEqual(brkScene.worstPoint, null, "inspect_part must not display misleading bore-form Worst pin");
  assert.strictEqual(brkScene.triCount, 0, "inspect_part must not place opaque plate over bore points");
  assert(brkScene.axisCallout && brkScene.axisCallout.bad && brkScene.axisCallout.label.includes("0.1156"), "inspect_part missing True Position axis callout");

  // Inch vs mm parity check in real WASM: 0.010 in defect fails in inches at +-25 um
  const cubeBytes = fs.readFileSync("fixtures/io/mesh/obj/cube_quads.obj");
  const goodPts = [];
  for (let i = 0; i < 60; i++) {
    const a = 1 + (i % 10) * 0.8;
    const b = 1 + Math.floor(i / 10) * 1.4;
    goodPts.push([[a, b, 0], [a, b, 10], [a, 0, b], [a, 10, b], [0, a, b], [10, a, b]][i % 6]);
  }
  const inchPts = goodPts.concat([[5, 5, 10.010]]);
  const inchRes = wb.runKernelWasm(mod, {
    op: "workbench.scan_compare",
    params: { cad_mesh_base64: cubeBytes.toString("base64"), cad_unit: "in", scan_points: inchPts, unit: "in", metric: "point_to_plane", tol_um: 25 },
  });
  assert.strictEqual(inchRes.response.ok, true);
  assert(inchRes.response.result.after_stats.max_um > 200, "0.010 in defect must exceed 200 um when unit='in'");

  // 7. End-to-end Studio mount behavioral tests (64 MiB preflight, unit confirm, 601-pt sampled non-green, failed compare isolation, stale async drop)
  const vm = require("vm");
  function makeStubEl(tag, attrs, kids) {
    let _txt = "";
    const node = {
      tagName: String(tag || "div").toUpperCase(),
      children: [],
      listeners: {},
      attrs: {},
      classList: { add() {}, remove() {}, toggle() {} },
      className: "",
      id: "",
      value: "",
      get textContent() { return _txt; },
      set textContent(v) { _txt = String(v == null ? "" : v); this.children.length = 0; },
      hidden: false,
      disabled: false,
      width: 640,
      height: 420,
      append(...xs) { for (const x of xs) if (x && typeof x === "object") this.children.push(x); },
      appendChild(x) { if (x && typeof x === "object") this.children.push(x); return x; },
      setAttribute(k, v) { this.attrs[k] = String(v); if (k === "id") this.id = String(v); },
      getAttribute(k) { return this.attrs[k] || null; },
      addEventListener(ev, fn) { (this.listeners[ev] = this.listeners[ev] || []).push(fn); },
      contains() { return false; },
      getBoundingClientRect() { return { left: 0, top: 0, width: 800, height: 600 }; },
      getContext() {
        return new Proxy({}, { get: (t, k) => (k === "measureText" ? () => ({ width: 50 }) : () => {}) });
      },
      click() {
        const ev = { target: this, stopPropagation() {}, preventDefault() {} };
        if (typeof this.onclick === "function") this.onclick(ev);
        for (const fn of (this.listeners.click || [])) fn(ev);
      },
    };
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (k === "onclick") node.onclick = v;
        else if (k === "onchange") node.onchange = v;
        else if (k === "className") node.className = v;
        else if (k === "textContent") node.textContent = v;
        else if (k === "value") node.value = v;
        else if (k === "id") node.id = v;
        else node.attrs[k] = String(v);
      }
    }
    if (Array.isArray(kids)) {
      for (const k of kids) if (k && typeof k === "object") node.children.push(k);
    }
    return node;
  }
  function findById(root, id) {
    if (!root || typeof root !== "object") return null;
    if (root.id === id) return root;
    for (const c of (root.children || [])) {
      const hit = findById(c, id);
      if (hit) return hit;
    }
    return null;
  }
  let registeredTab = null;
  let lastDownloaded = null;
  let customKernelHook = null;
  const stubWin = {
    devicePixelRatio: 1,
    addEventListener() {},
    setTimeout,
    clearTimeout,
    MMWorkbench: {
      el: makeStubEl,
      callKernel: (req) => {
        const out = wb.runKernelWasm(mod, req);
        if (!out.response || !out.response.ok) return { ok: false, error: (out.response && out.response.message) || "err", ms: 1 };
        return { ok: true, result: out.response.result, digest: out.response.result_digest, ms: 1 };
      },
      callKernelAsync: async (req) => {
        if (customKernelHook) return customKernelHook(req);
        const out = wb.runKernelWasm(mod, req);
        if (!out.response || !out.response.ok) return { ok: false, error: (out.response && out.response.message) || "err", ms: 1, viaWorker: true };
        return { ok: true, result: out.response.result, digest: out.response.result_digest, ms: 1, viaWorker: true };
      },
      triggerDownload: (name, content) => { lastDownloaded = { name, content: String(content) }; },
      bytesToBase64: (u8) => Buffer.from(u8).toString("base64"),
      base64ToBytes: (b64) => new Uint8Array(Buffer.from(b64, "base64")),
      registerTab: (t) => { registeredTab = t; },
      registerCanvasInstance() {},
      setGpuStatus() {},
      getThemeColors: () => ({ paper: "#11161f", sheet: "#171d27", ink: "#f4f4ef", rule: "#2a3446" }),
    },
  };
  const stubDoc = {
    createElement: (t) => makeStubEl(t),
    addEventListener() {},
    getElementById: () => null,
  };
  const ctxObj = {
    window: stubWin,
    document: stubDoc,
    navigator: {},
    TextDecoder,
    TextEncoder,
    Uint8Array,
    Float32Array,
    Float64Array,
    Int32Array,
    Uint32Array,
    DataView,
    ArrayBuffer,
    URL,
    Set,
    Map,
    Promise,
    Math,
    Number,
    String,
    Array,
    Object,
    JSON,
    Date,
    RegExp,
    Error,
    console,
    setTimeout,
    clearTimeout,
    performance: { now: () => Date.now() },
  };
  vm.runInNewContext(fs.readFileSync("site/src/workbench-webgpu.js", "utf8"), ctxObj);
  assert(registeredTab && typeof registeredTab.mount === "function", "webgpu3d failed to register in stub");
  const panel = makeStubEl("section");
  const ctrl = registeredTab.mount(panel, {});
  const dropEl = findById(panel, "wb-gpu-drop");
  const verdictEl = findById(panel, "wb-studio-verdict");
  const shareHtmlBtn = findById(panel, "wb-btn-share-html");

  (async () => {
    await ctrl.run();
    await new Promise((r) => setTimeout(r, 20));
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE");

    // 7-brand. Focus Worst / Next Defect updates hoverPill + camera target, and changing tolSel or Before Align clears stale hoverPill!
    const hoverPillEl = findById(panel, "wb-hover-pill");
    const focusWorstBtn = findById(panel, "wb-focus-worst");
    const nextDefectBtn = findById(panel, "wb-next-defect");
    const tolSelEl = findById(panel, "wb-tol-select");
    const btnBeforeEl = findById(panel, "wb-align-before");
    const btnAfterEl = findById(panel, "wb-align-after");
    assert(hoverPillEl && focusWorstBtn && nextDefectBtn && tolSelEl && btnBeforeEl && btnAfterEl, "missing Studio focus/align/tolerance controls");
    assert(nextDefectBtn.textContent.includes("total"), "Next Defect label must avoid (2) hotkey confusion: " + nextDefectBtn.textContent);
    focusWorstBtn.click();
    assert(hoverPillEl.className.includes("bad") && hoverPillEl.textContent.includes("OUT OF TOLERANCE"), "Focus Worst must highlight worst point readout: " + hoverPillEl.textContent);
    const worstPillText = hoverPillEl.textContent;
    nextDefectBtn.click();
    assert(hoverPillEl.textContent !== worstPillText && hoverPillEl.textContent.includes("OUT OF TOLERANCE"), "Next Defect must step to a distinct failing point");
    btnBeforeEl.click();
    assert.strictEqual(verdictEl.textContent, "NOT LINED UP YET", "Before Align must display NOT LINED UP YET");
    assert(!hoverPillEl.className.includes("bad") && !hoverPillEl.textContent.includes("OUT OF TOLERANCE"), "Before Align must clear stale hover pill: " + hoverPillEl.textContent);
    btnAfterEl.click();
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE");
    focusWorstBtn.click();
    assert(hoverPillEl.className.includes("bad"), "Focus Worst after re-align must highlight defect");
    tolSelEl.value = "50";
    for (const fn of (tolSelEl.listeners.change || [])) fn({ target: tolSelEl });
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(verdictEl.textContent, "IN TOLERANCE", "widening tolerance to 50 um must turn sample IN TOLERANCE");
    assert(!hoverPillEl.className.includes("bad") && !hoverPillEl.textContent.includes("OUT OF TOLERANCE"), "tolerance change must clear stale red hover pill: " + hoverPillEl.textContent);
    tolSelEl.value = "25";
    for (const fn of (tolSelEl.listeners.change || [])) fn({ target: tolSelEl });
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE");

    // 7a. Oversized File.size rejected BEFORE calling arrayBuffer()
    let readCalled = false;
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: { files: [{ name: "huge.ply", size: 70 * 1024 * 1024, arrayBuffer() { readCalled = true; throw new Error("MUST_NOT_READ"); } }] },
    });
    assert.strictEqual(readCalled, false, "oversized file must be rejected before arrayBuffer()");

    // 7b-1. 1,000-point scan (previously truncated at 600!) is now evaluated unsampled (1000/1000 IN TOLERANCE)
    const scan1000 = [];
    for (let i = 0; i < 1000; i++) {
      const a = 0.8 + (Math.floor(i / 6) % 13) * 0.68, b = 0.8 + (Math.floor(i / 78) % 13) * 0.68;
      scan1000.push([[a, b, 0], [a, b, 10], [a, 0, b], [a, 10, b], [0, a, b], [10, a, b]][i % 6].join(" "));
    }
    const scan1000Buf = Buffer.from(scan1000.join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: {
        files: [
          { name: "cube.obj", size: cubeBytes.length, arrayBuffer: async () => cubeBytes.buffer.slice(cubeBytes.byteOffset, cubeBytes.byteOffset + cubeBytes.byteLength) },
          { name: "scan1000.xyz", size: scan1000Buf.length, arrayBuffer: async () => scan1000Buf.buffer.slice(scan1000Buf.byteOffset, scan1000Buf.byteOffset + scan1000Buf.byteLength) },
        ],
      },
    });
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(verdictEl.textContent, "CONFIRM UNITS", "unitless user pair must ask for unit confirmation");
    assert.strictEqual(shareHtmlBtn.disabled, true, "share must stay disabled while units are unconfirmed");
    const mmBtn = findById(panel, "wb-confirm-unit-mm");
    assert(mmBtn, "missing mm unit confirm button");
    mmBtn.click();
    await new Promise((r) => setTimeout(r, 60));
    assert.strictEqual(verdictEl.textContent, "IN TOLERANCE", "1000-pt scan must now evaluate unsampled as IN TOLERANCE, got: " + verdictEl.textContent);
    assert(verdictEl.className.includes(" ok"), "unsampled 1000/1000 conforming scan must render green ok verdict");

    // 7b-2. 5,001-point scan (5,000 good + 1 defective at end) -> CONFIRM UNITS -> click mm -> SAMPLED non-green verdict + HTML disclosure
    const scan5001 = [];
    for (let i = 0; i < 5000; i++) {
      const a = 0.5 + (Math.floor(i / 6) % 29) * 0.31, b = 0.5 + (Math.floor(i / 174) % 29) * 0.31;
      scan5001.push([[a, b, 0], [a, b, 10], [a, 0, b], [a, 10, b], [0, a, b], [10, a, b]][i % 6].join(" "));
    }
    scan5001.push("5 5 11");
    const scan5001Buf = Buffer.from(scan5001.join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: {
        files: [
          { name: "cube.obj", size: cubeBytes.length, arrayBuffer: async () => cubeBytes.buffer.slice(cubeBytes.byteOffset, cubeBytes.byteOffset + cubeBytes.byteLength) },
          { name: "scan5001.xyz", size: scan5001Buf.length, arrayBuffer: async () => scan5001Buf.buffer.slice(scan5001Buf.byteOffset, scan5001Buf.byteOffset + scan5001Buf.byteLength) },
        ],
      },
    });
    await new Promise((r) => setTimeout(r, 35));
    assert.strictEqual(verdictEl.textContent, "CONFIRM UNITS");
    findById(panel, "wb-confirm-unit-mm").click();
    await new Promise((r) => setTimeout(r, 120));
    assert(!verdictEl.className.includes(" ok"), "sampled 5000/5001 scan must NEVER render green ok verdict");
    assert(verdictEl.textContent.includes("SAMPLED"), "sampled 5001-pt scan must display SAMPLED verdict, got: " + verdictEl.textContent);
    shareHtmlBtn.click();
    assert(lastDownloaded && /Sampled 5[\s.,\u00a0\u202f]?000 of 5[\s.,\u00a0\u202f]?001/.test(lastDownloaded.content), "offline HTML missing sampled 5000 of 5001 disclosure");

    // 7c. Failed compare (one-sided plate -> UnobservableStep) replaces sample/prior scene with COULD NOT COMPARE and zero prior digest
    const flatPts = [];
    for (let i = 0; i < 30; i++) flatPts.push(`${(i % 6) + 1} ${Math.floor(i / 6) + 1} 10`);
    const flatBuf = Buffer.from(flatPts.join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: {
        files: [
          { name: "plate.obj", size: cubeBytes.length, arrayBuffer: async () => cubeBytes.buffer.slice(cubeBytes.byteOffset, cubeBytes.byteOffset + cubeBytes.byteLength) },
          { name: "flat.xyz", size: flatBuf.length, arrayBuffer: async () => flatBuf.buffer.slice(flatBuf.byteOffset, flatBuf.byteOffset + flatBuf.byteLength) },
        ],
      },
    });
    await new Promise((r) => setTimeout(r, 25));
    findById(panel, "wb-confirm-unit-mm").click();
    await new Promise((r) => setTimeout(r, 40));
    assert.strictEqual(verdictEl.textContent, "COULD NOT COMPARE", "failed compare must show COULD NOT COMPARE");
    shareHtmlBtn.click();
    assert(lastDownloaded && lastDownloaded.content.includes("COULD NOT COMPARE") && !lastDownloaded.content.includes("Stepped Aerospace Housing"), "failed compare leaked prior sample");

    // 7d. Delayed async compare interrupted by a new single-file drop must NOT overwrite the new file with stale result/digest
    let releaseDelayed;
    const delayedGate = new Promise((res) => { releaseDelayed = res; });
    customKernelHook = async (req) => {
      await delayedGate;
      const out = wb.runKernelWasm(mod, req);
      return { ok: true, result: out.response.result, digest: out.response.result_digest, ms: 5, viaWorker: true };
    };
    const scanSmallBuf = Buffer.from(goodPts.map((p) => p.join(" ")).join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: {
        files: [
          { name: "first.obj", size: cubeBytes.length, arrayBuffer: async () => cubeBytes.buffer.slice(cubeBytes.byteOffset, cubeBytes.byteOffset + cubeBytes.byteLength) },
          { name: "first.xyz", size: scanSmallBuf.length, arrayBuffer: async () => scanSmallBuf.buffer.slice(scanSmallBuf.byteOffset, scanSmallBuf.byteOffset + scanSmallBuf.byteLength) },
        ],
      },
    });
    await new Promise((r) => setTimeout(r, 25));
    findById(panel, "wb-confirm-unit-mm").click(); // now waiting on delayedGate
    await new Promise((r) => setTimeout(r, 15));
    const singleTri = Buffer.from("v 0 0 0\nv 2 0 0\nv 0 2 0\nf 1 2 3\n", "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: { files: [{ name: "second.obj", size: singleTri.length, arrayBuffer: async () => singleTri.buffer.slice(singleTri.byteOffset, singleTri.byteOffset + singleTri.byteLength) }] },
    });
    await new Promise((r) => setTimeout(r, 25));
    releaseDelayed();
    await new Promise((r) => setTimeout(r, 40));
    assert.strictEqual(verdictEl.textContent, "VIEW ONLY — NO TOLERANCE", "delayed compare overwrote replacement file");
    shareHtmlBtn.click();
    assert(lastDownloaded && lastDownloaded.content.includes("second.obj") && lastDownloaded.content.includes("View only (no inspection digest)"), "stale digest leaked onto replacement part");

    // 7e. Replacing ONLY the scan on a confirmed mm comparison MUST re-prompt CONFIRM UNITS (and mixed CAD mm / Scan in catches 0.010 in bump)
    customKernelHook = null;
    const scanMmBuf = Buffer.from(goodPts.map((p) => p.join(" ")).join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: {
        files: [
          { name: "housing.obj", size: cubeBytes.length, arrayBuffer: async () => cubeBytes.buffer.slice(cubeBytes.byteOffset, cubeBytes.byteOffset + cubeBytes.byteLength) },
          { name: "scan_mm.xyz", size: scanMmBuf.length, arrayBuffer: async () => scanMmBuf.buffer.slice(scanMmBuf.byteOffset, scanMmBuf.byteOffset + scanMmBuf.byteLength) },
        ],
      },
    });
    await new Promise((r) => setTimeout(r, 25));
    findById(panel, "wb-confirm-unit-mm").click();
    await new Promise((r) => setTimeout(r, 40));
    assert.strictEqual(verdictEl.textContent, "IN TOLERANCE");
    const inchScanBuf = Buffer.from(inchPts.map((p) => p.join(" ")).join("\n"), "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: { files: [{ name: "scan_in.xyz", size: inchScanBuf.length, arrayBuffer: async () => inchScanBuf.buffer.slice(inchScanBuf.byteOffset, inchScanBuf.byteOffset + inchScanBuf.byteLength) }] },
    });
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(verdictEl.textContent, "CONFIRM UNITS", "replacing scan must require unit reconfirmation");
    findById(panel, "wb-cad-unit-pick").value = "in";
    findById(panel, "wb-scan-unit-pick").value = "in";
    findById(panel, "wb-confirm-unit-custom").click();
    await new Promise((r) => setTimeout(r, 40));
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE", "0.010 in scan bump must fail when confirmed as inches");

    // 7f. Failed sample switch after customer compare must NEVER export previous customer geometry as SAMPLE DATA
    const sampleSelEl = findById(panel, "wb-sample-select");
    customKernelHook = async () => ({ ok: false, error: "worker_timeout", code: "worker_timeout", ms: 15000, viaWorker: true });
    lastDownloaded = null;
    sampleSelEl.value = "tapered_rib";
    await sampleSelEl.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 30));
    assert.strictEqual(shareHtmlBtn.disabled, true, "share must stay disabled after failed sample switch");
    shareHtmlBtn.click();
    assert.strictEqual(lastDownloaded, null, "failed sample switch must never export prior customer geometry");

    // 7g. Dropping an unsupported .step file on an active sample leaves the sample view and Sample Data tag intact
    customKernelHook = null;
    sampleSelEl.value = "stepped_block";
    await sampleSelEl.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 30));
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE");
    const stepBuf = Buffer.from("ISO-10303-21;\nHEADER;\nEND-ISO-10303-21;\n", "utf8");
    await dropEl.listeners.drop[0]({
      preventDefault() {},
      dataTransfer: { files: [{ name: "fixture.step", size: stepBuf.length, arrayBuffer: async () => stepBuf.buffer.slice(stepBuf.byteOffset, stepBuf.byteOffset + stepBuf.byteLength) }] },
    });
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(verdictEl.textContent, "OUT OF TOLERANCE", "rejected .step drop must not wipe active sample");
    assert.strictEqual(shareHtmlBtn.disabled, false);

    // 7h. Behavioral DOM test of real Tab 1 (mountInspectTab) + Tab 4 (mountVerifyTab) + Tab 10 (workbench-gdt.js)
    //     executed against the real compiled fid-guide-wasm.wasm binary!
    const cryptoMod = require("crypto");
    const wasmBytes = fs.readFileSync(wasmPath);
    const wasmSha = "sha256:" + cryptoMod.createHash("sha256").update(wasmBytes).digest("hex");
    const wbRoot = makeStubEl("div");
    wbRoot.id = "workbench-root";
    wbRoot.attrs["data-wasm-url"] = "/guide/fid-guide-wasm.wasm";
    wbRoot.attrs["data-wasm-sha256"] = wasmSha;
    const wbStatus = makeStubEl("span");
    wbStatus.id = "wb-wasm-status";
    const wbDoc = {
      readyState: "complete",
      documentElement: makeStubEl("html"),
      body: makeStubEl("body"),
      createElement: (tag) => makeStubEl(tag),
      createElementNS: (_ns, tag) => makeStubEl(tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      getElementById: (id) => (id === "workbench-root" ? wbRoot : id === "wb-wasm-status" ? wbStatus : findById(wbRoot, id)),
      addEventListener() {},
    };
    const wbWin = {
      location: { hash: "#inspect", href: "https://metrologymaven.io/guide/workbench/#inspect" },
      history: { replaceState() {} },
      devicePixelRatio: 1,
      addEventListener() {},
      setTimeout,
      clearTimeout,
      getComputedStyle: () => ({ getPropertyValue: () => "#222222" }),
      crypto: { subtle: { digest: async (_a, b) => new Uint8Array(cryptoMod.createHash("sha256").update(Buffer.from(b)).digest()).buffer } },
    };
    const wbCtx = {
      window: wbWin,
      document: wbDoc,
      fetch: async () => ({ ok: true, status: 200, arrayBuffer: async () => wasmBytes.buffer.slice(wasmBytes.byteOffset, wasmBytes.byteOffset + wasmBytes.byteLength) }),
      WebAssembly,
      crypto: wbWin.crypto,
      getComputedStyle: wbWin.getComputedStyle,
      requestAnimationFrame: (fn) => setTimeout(fn, 0),
      TextEncoder,
      TextDecoder,
      Uint8Array,
      Uint16Array,
      Uint32Array,
      Int32Array,
      Float32Array,
      Float64Array,
      DataView,
      ArrayBuffer,
      Map,
      WeakMap,
      Set,
      Promise,
      FileReader: class StubFileReader {
        readAsText(file) {
          if (file && typeof file._startRead === "function") {
            file._startRead(this);
          } else {
            this.result = file && file._text != null ? file._text : "";
            if (typeof this.onload === "function") this.onload();
          }
        }
      },
      URL: { createObjectURL: () => "blob:test", revokeObjectURL() {} },
      Blob,
      Math,
      Number,
      String,
      Array,
      Object,
      JSON,
      Date,
      RegExp,
      Error,
      btoa: (s) => Buffer.from(s, "binary").toString("base64"),
      atob: (s) => Buffer.from(s, "base64").toString("binary"),
      console,
      setTimeout,
      clearTimeout,
      performance: { now: () => Date.now() },
      navigator: {},
    };
    vm.runInNewContext(fs.readFileSync("site/src/workbench.js", "utf8"), wbCtx);
    for (let wait = 0; wait < 200 && !findById(wbRoot, "wb-panel-verify"); wait++) {
      await new Promise((r) => setTimeout(r, 25));
    }
    const findAll = (node, pred, acc = []) => {
      if (!node) return acc;
      if (pred(node)) acc.push(node);
      for (const ch of node.children || []) findAll(ch, pred, acc);
      return acc;
    };
    const textOf = (node) => {
      if (!node) return "";
      let s = node.textContent || "";
      for (const ch of node.children || []) s += " " + textOf(ch);
      return s;
    };
    const inspPanel = findById(wbRoot, "wb-panel-inspect");
    const verPanel = findById(wbRoot, "wb-panel-verify");
    assert(inspPanel && verPanel, "workbench.js failed to mount inspect & verify panels: " + wbStatus.textContent);
    const dlBar = findAll(inspPanel, (n) => n.className === "wb-downloads")[0];
    const customTa = findAll(inspPanel, (n) => n.tagName === "TEXTAREA")[0];
    const runPastedBtn = findAll(inspPanel, (n) => n.tagName === "BUTTON" && n.textContent === "Run on Pasted Points")[0];
    const verVerdict = findAll(verPanel, (n) => String(n.className || "").startsWith("wb-verdict"))[0];
    const verMembers = findAll(verPanel, (n) => n.className === "tbl")[0];
    const verFileInp = findAll(verPanel, (n) => n.tagName === "INPUT" && n.attrs.type === "file")[0];
    const loadSampleBtn = () => findAll(verPanel, (n) => n.tagName === "BUTTON" && n.textContent === "Load Sample Aerospace Package")[0];
    const dlZipBtn = () => findAll(verPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes(".zip"))[0];

    // Capture a valid sample ZIP before testing invalidation paths.
    wbWin.MMWorkbench.activate("verify", true);
    assert(textOf(verVerdict).includes("PACKAGE INTACT"), "initial verify tab must show PACKAGE INTACT");
    assert(findAll(verMembers, (n) => n.tagName === "TR").length >= 7, "verify member table must list package members");
    assert(dlBar.children.length >= 4, "valid inspect must render download buttons");

    // 7h-1. Pasting 1 row (< 6) clears downloads, tables, AND Verify tab's PACKAGE INTACT / members!
    customTa.value = "50, 40, -5";
    runPastedBtn.click();
    assert.strictEqual(dlBar.children.length, 0, "1-row paste failure must clear Tab 1 download buttons");
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "1-row paste failure must clear stale Verify verdict");
    assert.strictEqual(findAll(verMembers, (n) => n.tagName === "TR").length, 0, "1-row paste failure must clear Verify member table");
    assert.strictEqual(dlZipBtn().disabled, true, "Verify download zip button must be disabled after inspect invalidation");

    // Recover cleanly via Load Sample Aerospace Package (must reset stale customBorePts too!).
    loadSampleBtn().click();
    assert(textOf(verVerdict).includes("PACKAGE INTACT"), "Load Sample button must recover after failed paste");

    const verTabBtn = findById(wbRoot, "wb-tab-verify");
    const housingBtn = findAll(inspPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Bearing Housing"))[0];
    const manifoldBtn = findAll(inspPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Aerospace Manifold"))[0];
    const tamperBtn = () => findAll(verPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Simulate 1-Byte Tamper"))[0];
    assert(verTabBtn && housingBtn && manifoldBtn, "missing preset/verify tab buttons");

    // 7h-2. Malformed first-row measurements (`61,4O,-5`, `61,NaN,-5`, `;1;2;3`), swapped/wrong-unit
    //       headers, AND mixed decimal-comma + semicolon delimiters (`60,40;-5,00;40,00`) MUST fail closed!
    const valid48 = [];
    for (const z of [-5, -15, -25]) {
      for (let k = 0; k < 16; k++) {
        const th = (k * Math.PI * 2) / 16;
        valid48.push(`${(50 + 10 * Math.cos(th)).toFixed(5)}, ${(40 + 10 * Math.sin(th)).toFixed(5)}, ${z}`);
      }
    }
    for (const badRow of ["61,4O,-5", "61,NaN,-5", ";1;2;3", "Y (mm),X (mm),Z (mm)", "X (in),Y (in),Z (in)", "R,G,B"]) {
      manifoldBtn.click();
      verTabBtn.click();
      customTa.value = [badRow].concat(valid48).join("\n");
      runPastedBtn.click();
      assert.strictEqual(dlBar.children.length, 0, `malformed/unsupported header or row ${badRow} must fail closed and clear downloads`);
      assert(!textOf(verVerdict).includes("PACKAGE INTACT"), `malformed/unsupported header or row ${badRow} must clear Verify tab`);
    }
    // Mixed semicolon + decimal-comma CSV MUST fail closed on BOTH workbench.js AND workbench-webgpu.js!
    const decCommaText = "X (mm);Y (mm);Z (mm)\n" + Array.from({ length: 8 }, () => "60,40;-5,00;40,00").join("\n");
    manifoldBtn.click();
    customTa.value = decCommaText;
    runPastedBtn.click();
    assert.strictEqual(dlBar.children.length, 0, "mixed decimal-comma + semicolon CSV must fail closed in workbench.js");
    const pDecCommaGpu = gpuMod.parseGeometryFile("eu_comma.csv", Buffer.from(decCommaText, "utf8"));
    assert.strictEqual(pDecCommaGpu.ok, false, "mixed decimal-comma + semicolon CSV must fail closed in workbench-webgpu.js");

    // Also verify workbench-webgpu.js rejects swapped Y,X,Z, R,G,B, mixed units, and inconsistent column counts.
    for (const badGpuHdr of [
      "Y (mm),X (mm),Z (mm)\n1,2,3\n",
      "R,G,B\n1,2,3\n",
      "X (mm),Y (in),Z (mm)\n1,2,3\n",
      "X (mm),Y (mm),Z (mm)\n1,2,3,4\n",
    ]) {
      const pBad = gpuMod.parseGeometryFile("bad.csv", Buffer.from(badGpuHdr, "utf8"));
      assert.strictEqual(pBad.ok, false, "workbench-webgpu.js must reject unsupported/inconsistent CSV: " + badGpuHdr.trim());
    }
    const pInHdr = gpuMod.parseGeometryFile("in_pts.csv", Buffer.from("X (in),Y (in),Z (in)\n1,2,3\n", "utf8"));
    assert.strictEqual(pInHdr.ok, true);
    assert.strictEqual(pInHdr.headerUnit, "in");

    manifoldBtn.click();
    customTa.value = ["X (mm), Y (mm), Z (mm)"].concat(valid48).join("\n");
    runPastedBtn.click();
    assert(dlBar.children.length >= 4, "explicit ordered X,Y,Z (mm) header row must be accepted");

    // 7h-2a. Adjusting Position Tol slider MUST preserve loaded custom points (never silently swap back to synthetic)
    //        AND preserve rejected custom-input state until explicit Clear / preset / valid paste!
    //        AND Simulate Tamper MUST stay disabled when no package exists (never resetting Tab 1!).
    const shifted48 = [];
    for (const z of [-5, -15, -25]) {
      for (let k = 0; k < 16; k++) {
        const th = (k * Math.PI * 2) / 16;
        shifted48.push(`${(50.5 + 10 * Math.cos(th)).toFixed(5)}, ${(40 + 10 * Math.sin(th)).toFixed(5)}, ${z}`);
      }
    }
    const inspVerdict = findAll(inspPanel, (n) => String(n.className || "").startsWith("wb-verdict"))[0];
    const posTolSlider = findAll(inspPanel, (n) => n.tagName === "INPUT" && n.attrs["aria-label"] === "Position Tol")[0];
    assert(inspVerdict && posTolSlider, "missing inspect verdict or Position Tol slider");
    customTa.value = shifted48.join("\n");
    runPastedBtn.click();
    assert(textOf(inspVerdict).includes("NONCONFORMS"), "0.5 mm shifted custom bore must NONCONFORMS");
    posTolSlider.value = "0.045";
    for (const fn of (posTolSlider.listeners.input || [])) fn({ target: posTolSlider });
    assert(textOf(inspVerdict).includes("NONCONFORMS"), "tightening Position Tol slider must preserve shifted custom points (never revert to synthetic CONFORMS)");

    customTa.value = valid48.concat(["50, malformed_y, -15"]).join("\n");
    runPastedBtn.click();
    assert.strictEqual(dlBar.children.length, 0, "48 valid + 1 malformed row must fail closed and clear downloads");
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "malformed row must clear Verify tab");
    assert.strictEqual(tamperBtn().disabled, true, "Simulate Tamper MUST be disabled when no package exists");
    tamperBtn().click();
    assert.strictEqual(dlBar.children.length, 0, "Simulate Tamper on empty Verify state MUST NOT restore Tab 1 downloads or CONFORMS");
    posTolSlider.value = "0.040";
    for (const fn of (posTolSlider.listeners.input || [])) fn({ target: posTolSlider });
    assert.strictEqual(dlBar.children.length, 0, "adjusting Position Tol after rejected paste must keep rejected state");

    // 7h-2b. Ordinary tab navigation (clicking Tab 4 button WITHOUT forceRun) MUST re-verify when
    //        active package changes from Preset A to Preset B, AND after recovery from a failed inspect!
    manifoldBtn.click();
    verTabBtn.click();
    assert(textOf(verVerdict).includes("MM-BRKT-001"), "Verify tab must show MM-BRKT-001 initially");
    housingBtn.click();
    verTabBtn.click();
    assert(
      textOf(verVerdict).includes("BH-4402-B") && !textOf(verVerdict).includes("MM-BRKT-001"),
      "ordinary Tab 4 click after inspecting Preset B must update Verify view to BH-4402-B, got: " + textOf(verVerdict)
    );
    customTa.value = "50, 40, -5";
    runPastedBtn.click();
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "failed paste clears Verify tab");
    housingBtn.click();
    verTabBtn.click();
    assert(
      textOf(verVerdict).includes("PACKAGE INTACT") && textOf(verVerdict).includes("BH-4402-B"),
      "ordinary Tab 4 click after recovering from failed inspect must show BH-4402-B intact"
    );

    // 7h-2c. Immutable Inspect handoff + Batch FAI ownership & failure clearing + async upload race & empty-ZIP clearing!
    const pkgABytes = wb.base64ToBytes(wb.runKernelWasm(mod, { op: "workbench.inspect_part", params: { preset: "manifold_pass" } }).response.result.package_zip_base64);
    const pkgBBytes = wb.base64ToBytes(wb.runKernelWasm(mod, { op: "workbench.inspect_part", params: { preset: "housing_fail_pos" } }).response.result.package_zip_base64);
    manifoldBtn.click();
    // Upload B in Tab 4, then click A's Verify button in Tab 1 -> MUST verify A (MM-BRKT-001), NOT B!
    verFileInp.files = [{ name: "uploaded-B.zip", size: pkgBBytes.length, arrayBuffer: async () => pkgBBytes.buffer.slice(pkgBBytes.byteOffset, pkgBBytes.byteOffset + pkgBBytes.byteLength) }];
    verFileInp.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 25));
    assert(textOf(verVerdict).includes("uploaded-B.zip"), "uploaded B must verify");
    const verifyFromInspectBtn = findAll(dlBar, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Verify & Tamper-Test"))[0];
    verifyFromInspectBtn.click();
    assert(textOf(verVerdict).includes("MM-BRKT-001"), "clicking Inspect A's Verify button after uploading B must re-activate and verify A");

    // Slow upload A superseded by fast upload B must NOT overwrite B when A resolves!
    let releaseSlowUpload;
    const slowGate = new Promise((res) => { releaseSlowUpload = res; });
    verFileInp.files = [{ name: "slow-A.zip", size: pkgABytes.length, arrayBuffer: async () => { await slowGate; return pkgABytes.buffer.slice(pkgABytes.byteOffset, pkgABytes.byteOffset + pkgABytes.byteLength); } }];
    verFileInp.listeners.change[0]();
    verFileInp.files = [{ name: "fast-B.zip", size: pkgBBytes.length, arrayBuffer: async () => pkgBBytes.buffer.slice(pkgBBytes.byteOffset, pkgBBytes.byteOffset + pkgBBytes.byteLength) }];
    verFileInp.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 25));
    assert(textOf(verVerdict).includes("fast-B.zip"), "fast upload B must verify");
    releaseSlowUpload();
    await new Promise((r) => setTimeout(r, 25));
    assert(textOf(verVerdict).includes("fast-B.zip") && !textOf(verVerdict).includes("slow-A.zip"), "superseded slow upload A must NEVER overwrite fast upload B");

    // Uploading an empty 0-byte ZIP must clear previous table rows & CSV AND disable Simulate Tamper!
    verFileInp.files = [{ name: "empty.zip", size: 0, arrayBuffer: async () => new ArrayBuffer(0) }];
    verFileInp.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 25));
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "empty ZIP must fail cleanly");
    assert.strictEqual(findAll(verMembers, (n) => n.tagName === "TR").length, 0, "empty ZIP must clear prior member table rows");
    assert.strictEqual(tamperBtn().disabled, true, "empty ZIP must disable Simulate Tamper");

    // Batch FAI package verified in Tab 4 survives a rejected Tab 1 inspect, AND a failed Batch FAI
    // evaluation disables deliverables & clears its FAI-owned Verify state!
    vm.runInNewContext(fs.readFileSync("site/src/workbench-dev.js", "utf8"), wbCtx);
    wbWin.MMWorkbench.activate("fai", true);
    const faiPanel = findById(wbRoot, "wb-panel-fai");
    const faiVerifyBtn = findAll(faiPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Verify FAI .zip"))[0];
    const faiCsvTa = findAll(faiPanel, (n) => n.tagName === "TEXTAREA")[0];
    const faiRunBtn = findAll(faiPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Evaluate Batch"))[0];
    const faiPnInp = findById(faiPanel, "wb-fai-pn");
    const faiSnInp = findById(faiPanel, "wb-fai-sn");
    const faiFileInp = findById(faiPanel, "wb-fai-file");
    const faiMedPresetBtn = findAll(faiPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Medical"))[0];
    assert(faiVerifyBtn && faiCsvTa && faiRunBtn && faiPnInp && faiSnInp && faiFileInp && faiMedPresetBtn, "missing Batch FAI controls");
    faiVerifyBtn.click();
    assert(textOf(verVerdict).includes("PACKAGE INTACT") && textOf(verVerdict).includes("-fai-package.zip"), "Batch FAI package must verify in Tab 4");
    customTa.value = "50, 40, -5";
    runPastedBtn.click();
    assert(textOf(verVerdict).includes("PACKAGE INTACT") && textOf(verVerdict).includes("-fai-package.zip"), "rejected Tab 1 inspect must NEVER wipe an independently verified Batch FAI package");
    faiCsvTa.value = "1,Bad Bore,20.0,19.98,20.02,not_a_number,1.0";
    faiRunBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, true, "failed Batch FAI evaluation must disable Verify FAI button");
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "failed Batch FAI evaluation must clear its FAI-owned Verify tab state");

    // 7h-2c-ii. Empty custom CSV & zero-byte CSV import MUST NOT silently fall back to synthetic preset!
    faiMedPresetBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, false, "Medical preset must succeed");
    faiPnInp.value = "CUST-PART-99";
    faiSnInp.value = "SN-999";
    faiCsvTa.value = "   \n  ";
    faiRunBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, true, "empty custom CSV must fail closed and disable deliverables (zero preset fallback)");
    faiMedPresetBtn.click();
    faiFileInp.files = [{ name: "empty.csv", size: 0, _text: "" }];
    faiFileInp.listeners.change[0]();
    assert.strictEqual(faiVerifyBtn.disabled, true, "zero-byte CSV import must fail closed and disable deliverables");

    // 7h-2c-iii. Delayed FileReader import superseded by a newer invalid eval MUST NOT resurrect old rows under NEW-PART!
    //            And FileReader.onerror MUST invalidate previous deliverables!
    faiMedPresetBtn.click();
    let finishDelayedFaiReader = null;
    faiPnInp.value = "OLD-PART";
    faiSnInp.value = "OLD-SN";
    faiFileInp.files = [{
      name: "old.csv",
      size: 64,
      _startRead(r) {
        finishDelayedFaiReader = () => {
          r.result = "1,OLD-DIAMETER,20.0,19.98,20.02,20.001,1.0";
          r.onload();
        };
      },
    }];
    faiFileInp.listeners.change[0]();
    faiPnInp.value = "NEW-PART";
    faiSnInp.value = "NEW-SN";
    faiCsvTa.value = "1,BAD-ROW,20.0,19.98,20.02,not_num,1.0";
    faiRunBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, true, "invalid NEW-PART eval must disable deliverables");
    finishDelayedFaiReader();
    assert.strictEqual(faiVerifyBtn.disabled, true, "superseded delayed FAI CSV import MUST NOT resurrect deliverables under NEW-PART");
    faiMedPresetBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, false);
    faiFileInp.files = [{ name: "err.csv", size: 32, _startRead(r) { r.onerror(); } }];
    faiFileInp.listeners.change[0]();
    assert.strictEqual(faiVerifyBtn.disabled, true, "FileReader onerror must clear and disable previous FAI deliverables");
    assert.strictEqual(faiCsvTa.value, "", "FileReader onerror must clear textarea so Evaluate cannot resurrect prior rows");
    faiRunBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, true, "clicking Evaluate after failed import must stay disabled (never resurrect prior preset)");

    // Pending import clears textarea & blocks Evaluate AND decision-rule clicks until import finishes!
    faiMedPresetBtn.click();
    let finishPendingNonconform = null;
    faiPnInp.value = "PEND-PART";
    faiSnInp.value = "PEND-SN";
    faiFileInp.files = [{
      name: "pending-fail.csv",
      size: 64,
      _startRead(r) {
        finishPendingNonconform = () => {
          r.result = "1,Bore,10.000,9.990,10.010,10.500,1.0";
          r.onload();
        };
      },
    }];
    faiFileInp.listeners.change[0]();
    assert.strictEqual(faiCsvTa.value, "", "pending import must clear textarea immediately");
    assert.strictEqual(faiVerifyBtn.disabled, true, "pending import must disable deliverables immediately");
    const simpleAccBtn = findAll(faiPanel, (n) => n.tagName === "BUTTON" && String(n.textContent || "").includes("Simple Acceptance"))[0];
    assert(simpleAccBtn, "missing Simple Acceptance button");
    simpleAccBtn.click();
    assert.strictEqual(faiVerifyBtn.disabled, true, "decision rule click during pending import must stay blocked");
    finishPendingNonconform();
    assert.strictEqual(faiVerifyBtn.disabled, false, "completed nonconforming import should finish evaluating");
    const faiVerdictEl = findAll(faiPanel, (n) => String(n.className || "").startsWith("wb-verdict"))[0];
    assert(textOf(faiVerdictEl).includes("NONCONFORMS"), "pending nonconforming CSV must evaluate as NONCONFORMS");

    // 7h-2c-iv. Editing textarea CSV and clicking Simple Acceptance MUST evaluate the edited CSV (never stale values)!
    faiCsvTa.value = "1,Bore,10.000,9.990,10.010,10.001,1.0";
    faiRunBtn.click();
    assert(textOf(faiVerdictEl).includes("CONFORMS"), "in-spec 10.001 row must CONFORMS");
    faiCsvTa.value = "1,Bore,10.000,9.990,10.010,10.500,1.0";
    simpleAccBtn.click();
    assert(textOf(faiVerdictEl).includes("NONCONFORMS"), "clicking Simple Acceptance after editing CSV to 10.500 MUST evaluate live CSV as NONCONFORMS");

    // 7h-2d. Tab 2 Scan async upload race: delayed valid scan must NOT overwrite newer rejected/defective scan,
    //        and rejection clears stale charts & digest!
    wbWin.MMWorkbench.activate("scan", true);
    const scanPanel = findById(wbRoot, "wb-panel-scan");
    const scanFileInputs = findAll(scanPanel, (n) => n.tagName === "INPUT" && n.attrs.type === "file");
    const tab2ScanInp = scanFileInputs[1];
    const tab2Digest = findAll(scanPanel, (n) => String(n.className || "").includes("lab-digest"))[0];
    assert(tab2ScanInp && tab2Digest, "missing Tab 2 scan upload input or digest");
    let releaseSlowScan;
    const slowScanGate = new Promise((res) => { releaseSlowScan = res; });
    const goodScanTxt = goodPts.map((p) => p.join(" ")).join("\n");
    tab2ScanInp.files = [{ name: "slow-good.xyz", size: goodScanTxt.length, text: async () => { await slowScanGate; return goodScanTxt; } }];
    tab2ScanInp.listeners.change[0]();
    const badUnitTxt = "X (in),Y (in),Z (in)\n" + goodPts.map((p) => p.join(",")).join("\n");
    tab2ScanInp.files = [{ name: "fast-bad-unit.csv", size: badUnitTxt.length, text: async () => badUnitTxt }];
    tab2ScanInp.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(tab2Digest.textContent, "", "rejected Tab 2 scan must clear stale digest");
    releaseSlowScan();
    await new Promise((r) => setTimeout(r, 25));
    assert.strictEqual(tab2Digest.textContent, "", "superseded delayed Tab 2 scan MUST NOT overwrite newer rejected scan");

    // 7h-3. Real kernel rejection on 48 alternating-radius (7 mm / 13 mm) bore points clears downloads & Verify tab,
    //       and activating Verify tab does NOT resurrect the stale package.
    manifoldBtn.click();
    verTabBtn.click();
    const bad48 = [];
    for (const z of [-5, -15, -25]) {
      for (let k = 0; k < 16; k++) {
        const th = (k * Math.PI * 2) / 16;
        const r = k % 2 === 0 ? 7.0 : 13.0;
        bad48.push(`${(50 + r * Math.cos(th)).toFixed(5)}, ${(40 + r * Math.sin(th)).toFixed(5)}, ${z}`);
      }
    }
    customTa.value = bad48.join("\n");
    runPastedBtn.click();
    assert.strictEqual(dlBar.children.length, 0, "flagged alternating-radius bore must clear Tab 1 downloads");
    wbWin.MMWorkbench.activate("verify", true);
    assert(!textOf(verVerdict).includes("PACKAGE INTACT"), "switching to Verify after rejected inspect must NOT show stale PACKAGE INTACT");

    // 7h-4. User-uploaded ZIP with the EXACT SAME FILENAME as the preset package MUST survive a later Tab 1 failure!
    const freshPkgB64 = wb.runKernelWasm(mod, { op: "workbench.inspect_part", params: { preset: "manifold_pass" } }).response.result.package_zip_base64;
    const freshPkgBytes = wb.base64ToBytes(freshPkgB64);
    verFileInp.files = [{
      name: "MM-BRKT-001-SN-2026-0001-package.zip",
      size: freshPkgBytes.length,
      arrayBuffer: async () => freshPkgBytes.buffer.slice(freshPkgBytes.byteOffset, freshPkgBytes.byteOffset + freshPkgBytes.byteLength),
    }];
    verFileInp.listeners.change[0]();
    await new Promise((r) => setTimeout(r, 25));
    assert(textOf(verVerdict).includes("PACKAGE INTACT"), "uploaded same-filename ZIP must verify intact, got: " + textOf(verVerdict));
    customTa.value = bad48.join("\n");
    runPastedBtn.click();
    assert(textOf(verVerdict).includes("PACKAGE INTACT"), "rejected Tab 1 inspect must NEVER wipe a user-uploaded ZIP even with same filename");
    assert.strictEqual(dlZipBtn().disabled, false, "uploaded ZIP download button must remain enabled");

    // 7h-5. Behavioral DOM test of workbench-gdt.js on inclusive RFS boundary with Datum B MMB violation.
    let gdtTabs = [];
    const origRegister = wbWin.MMWorkbench.registerTab;
    wbWin.MMWorkbench.registerTab = (spec) => { gdtTabs.push(spec); origRegister(spec); };
    vm.runInNewContext(fs.readFileSync("site/src/workbench-gdt.js", "utf8"), wbCtx);
    const fcfSpec = gdtTabs.find((t) => t.id === "fcf");
    assert(fcfSpec, "workbench-gdt.js failed to register fcf tab");
    const inclGdt = wb.runKernelWasm(mod, {
      op: "workbench.gdt_fcf",
      params: { feature_kind: "hole", modifier: "RFS", actual_dia_mm: 10.0, geo_tol_mm: 0.120, dx_mm: 0.048, dy_mm: 0.036, datum_b_modifier: "MMB", datum_b_mmc_mm: 20.0, datum_b_actual_mm: 19.98 },
    }).response;
    assert.strictEqual(inclGdt.ok, true);
    assert.strictEqual(inclGdt.result.position_conforms, true, "inclusive RFS boundary must report position_conforms=true");
    assert.strictEqual(inclGdt.result.overall_conforms, false, "Datum B MMB violation must fail overall_conforms");
    const fcfPanel = findById(wbRoot, "wb-panel-fcf");
    const fcfSelects = findAll(fcfPanel, (n) => n.tagName === "SELECT");
    const findCtrlByAria = (arr, sub) => arr.find((n) => String(n.attrs["aria-label"] || "").toLowerCase().includes(sub));
    const modSel = findCtrlByAria(fcfSelects, "material condition");
    const dbModSel = findCtrlByAria(fcfSelects, "datum b");
    const diaInp = findById(fcfPanel, "wb-fcf-dia");
    const tolInp = findById(fcfPanel, "wb-fcf-tol");
    const dxInp = findById(fcfPanel, "wb-fcf-dx");
    const dyInp = findById(fcfPanel, "wb-fcf-dy");
    const dbActInp = findById(fcfPanel, "wb-fcf-db");
    assert(modSel && dbModSel && diaInp && tolInp && dxInp && dyInp && dbActInp, "missing expected FCF DOM controls");
    const setAndFire = (ctrl, val, evName) => {
      ctrl.value = String(val);
      for (const fn of (ctrl.listeners[evName] || [])) fn({ target: ctrl });
    };
    setAndFire(modSel, "RFS", "change");
    setAndFire(dbModSel, "MMB", "change");
    setAndFire(diaInp, "10.0", "input");
    setAndFire(tolInp, "0.120", "input");
    setAndFire(dxInp, "0.048", "input");
    setAndFire(dyInp, "0.036", "input");
    setAndFire(dbActInp, "19.98", "input");
    const fcfText = textOf(fcfPanel);
    assert(fcfText.includes("NONCONFORMS — DATUM B VIOLATES MMB"), "FCF UI must display Datum B MMB failure on inclusive RFS pass, got: " + fcfText.slice(0, 300));
    console.log("W1-M2 studio ingest, f64 precision, privacy, offline 3D HTML share, and full Studio+Inspect+Verify+FCF behavioral checks ok");
  })().catch((e) => { console.error(e); process.exit(1); });
} else {
  console.log("W1-M2 studio ingest, f64 precision, privacy, and offline 3D HTML share checks ok");
}
"""
        mproc = subprocess.run([node], input=w1m2_js, cwd=ROOT, capture_output=True, text=True, check=False)
        self.assertEqual(mproc.returncode, 0, mproc.stdout + mproc.stderr)


if __name__ == "__main__":
    unittest.main()
