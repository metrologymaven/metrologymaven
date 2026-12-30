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

        # Verify /quickstart/ links cleanly into Workbench, Benchmarks, and exact CLI binaries/filenames.
        qs_html = qs_path.read_text(encoding="utf-8")
        for token in (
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

// 3. Unsupported format fails closed with path redaction & 64-byte magic cap.
const stpBytes = Buffer.from("ISO-10303-21;\nHEADER;\n/* " + "X".repeat(300) + " */\n", "utf8");
const badRes = gpuMod.parseGeometryFile("C:\\Users\\secret\\gearbox_housing.stp", stpBytes);
assert.strictEqual(badRes.ok, false);
assert.strictEqual(badRes.errorCode, "UNSUPPORTED_FORMAT");
assert.strictEqual(badRes.filename, "gearbox_housing.stp");
assert(badRes.magic.hex.length === 128 && badRes.magic.ascii.length === 64);

// 4. Self-contained offline 3D HTML share export: zero http(s) URLs, XSS-escaped, valid JSON payload.
const stlScene = gpuMod.buildUserScene(
  gpuMod.parseGeometryFile("cube_bin.stl", fs.readFileSync("fixtures/io/mesh/stl/cube_bin.stl")),
  "z_lut"
);
const hostileTitle = "</script><script>alert(1)</script>_part.stl";
const htmlDoc = gpuMod.buildShareable3dHtml(stlScene, {
  title: hostileTitle,
  digest: "sha256:abc123",
  stats: "12 tris · 10x10x10",
  timestampUtc: "2026-12-30T00:00:00Z",
});
assert(htmlDoc.startsWith("<!doctype html>"), "share HTML missing doctype");
assert(!/https?:\/\//i.test(htmlDoc), "share HTML must contain zero external http(s) URLs");
assert(!htmlDoc.includes("<script>alert(1)"), "share HTML failed XSS escaping");
const mData = /<script id="mm-scene-data" type="application\/json">(.*?)<\/script>/.exec(htmlDoc);
assert(mData, "share HTML missing mm-scene-data payload");
const parsedShare = JSON.parse(mData[1]);
assert.strictEqual(parsedShare.schema, "mm-share-3d/v1");
assert.strictEqual(parsedShare.tris.length, 12);

// 5. Privacy-safe diagnostic & GitHub issue URL builder.
const diag = gpuMod.buildFeedbackDiagnostic({
  filename: "/home/alice/private/rotor.stp",
  byteLength: stpBytes.length,
  magic: badRes.magic,
  errorCode: badRes.errorCode,
  errorMessage: badRes.errorMessage,
  category: "format_request",
  backend: "webgpu",
  adapterName: "Test GPU",
});
assert.strictEqual(diag.file_name_sanitized, "rotor.stp");
assert.strictEqual(diag.privacy, "zero_geometry_uploaded_header_64B_only");
assert.strictEqual(diag.magic_header_hex_64b.length, 128);
assert.strictEqual(gpuMod.buildIssueUrl("javascript:alert(1)", diag, "test"), null);
const issueUrl = gpuMod.buildIssueUrl("https://github.com/metrologymaven/metrologymaven/issues/new", diag, "Need browser STEP");
assert(issueUrl && issueUrl.startsWith("https://github.com/metrologymaven/metrologymaven/issues/new?"));
assert(issueUrl.includes("rotor.stp") && !issueUrl.includes("alice"));
console.log("W1-M2 studio ingest, offline 3D HTML share, and feedback checks ok");
"""
        mproc = subprocess.run([node, "-e", w1m2_js], cwd=ROOT, capture_output=True, text=True, check=False)
        self.assertEqual(mproc.returncode, 0, mproc.stdout + mproc.stderr)


if __name__ == "__main__":
    unittest.main()
