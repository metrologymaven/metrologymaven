#!/usr/bin/env node
// SPDX-License-Identifier: MIT OR Apache-2.0
/*
 * First-time-user UX audit for the Metrology Maven Studio (review tooling, not product code).
 *
 *   node tools/tests/ux_audit.js                                  # audit the live site
 *   node tools/tests/ux_audit.js --url http://localhost:8000      # audit a local site build
 *   node tools/tests/ux_audit.js --studio /studio/                # audit a new Studio route
 *   node tools/tests/ux_audit.js --desktop target/release/fid-desktop
 *   Flags: --json <file>  --report-only (always exit 0)
 *
 * Needs Node and Playwright. All geometry is synthetic and generated at run time.
 * Exit codes: 0 all pass, 1 at least one FAIL or ERROR, 2 the audit itself could not run.
 *
 * TEST-HOOK CONTRACT. New UI should expose these; today's labels are the fallback.
 *   [data-ux=viewport]     the 3D canvas              [data-ux=open]    file input for a part/scan
 *   [data-ux=reference]    file input for the CAD     [data-ux=verdict] the pass/fail result text
 *   [data-ux=share-html]   3D HTML export button      [data-ux=report]  "report a problem" button
 *   [data-ux=report-body]  preview of what is sent    [data-ux=message] load/error message
 *   [data-ux=color]        colour-mode <select>       [data-ux=sample]  sample-part buttons
 */
"use strict";
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const arg = (name, dflt) => {
  const i = process.argv.indexOf("--" + name);
  return i > 0 && process.argv[i + 1] ? process.argv[i + 1] : dflt;
};
const BASE = arg("url", "https://metrologymaven.io").replace(/\/$/, "");
const STUDIO = BASE + arg("studio", "/guide/workbench/");
const SCAN = BASE + arg("scan", arg("studio", "/guide/workbench/") + "#scan");

// Budgets come from the Surgical UX Reset Spec. Tighten freely; loosen only with a reason in the PR.
const BUDGET = {
  homeNavLinks: 5, homeCtas: 2, studioControls: 14, studioTabs: 7, studioWords: 120,
  viewportTopPx: 120, viewportAreaPct: 55, mobileViewportTopPx: 200, shareAreaPct: 95,
};

const JARGON = [
  ["determinism class", /\bD[0-3]\b(?!\d)/g], ["KNP-1", /\bKNP-1\b/g], ["REP-1", /\bREP-1\b/gi],
  ["UEC class", /\bUEC(-\d)?\b/g], ["decision ID", /\bD-\d{3}\b/g], ["hash", /\bsha-?256\b/gi],
  ["Euler", /\beuler\b/gi], ["WASM", /\bwasm\b/gi], ["Rust/crate", /\b(rust|crates?)\b/gi],
  ["WebGPU/Canvas2D", /\b(webgpu|canvas2d)\b/gi], ["GGX/LUT/reversed-Z", /\b(ggx|lut|reversed-z)\b/gi],
  ["SE(3)/ICP", /\bSE\(3\)|\bICP\b/g], ["worker/kernel", /\b(web worker|off-thread|kernel)\b/gi],
  ["MCP/CLI", /\b(mcp|cli)\b/gi], ["DSSE/UUIDv5/QPId", /\b(dsse|uuidv5|qpid)\b/gi],
  ["fid-* crate", /\bfid-[a-z-]+/g],
];
const jargonIn = (text) => {
  const hits = {};
  for (const [name, re] of JARGON) { const n = (text.match(re) || []).length; if (n) hits[name] = n; }
  return hits;
};

const results = [];
const record = (id, ok, measured, want) => results.push({ id, status: ok ? "PASS" : "FAIL", measured: String(measured), want: String(want) });
const max = (id, value, limit, note) => record(id, value <= limit, note ? `${value} (${note})` : value, `<= ${limit}`);

// ------------------------------------------------------------------ synthetic parts (mm)
function bushing(segments, rings, dent) {
  const profile = [[10, 0], [30, 0], [30, 8], [18, 8], [18, 40], [10, 40]];
  const ring = [];
  profile.forEach((a, i) => {
    const b = profile[(i + 1) % profile.length];
    for (let k = 0; k < rings; k++) ring.push([a[0] + (k / rings) * (b[0] - a[0]), a[1] + (k / rings) * (b[1] - a[1])]);
  });
  const at = (j, i) => {
    const th = (2 * Math.PI * (j % segments)) / segments;
    const [r, z] = ring[i % ring.length];
    const d = r > 17.9 && z > 8 && z < 40 ? dent * Math.exp(-((th - 1) ** 2 / 0.1 + (z - 25) ** 2 / 30)) : 0;
    return [(r - d) * Math.cos(th), (r - d) * Math.sin(th), z];
  };
  const tris = [];
  for (let j = 0; j < segments; j++) for (let i = 0; i < ring.length; i++) {
    const a = at(j, i), b = at(j + 1, i), c = at(j + 1, i + 1), d = at(j, i + 1);
    tris.push([a, b, c], [a, c, d]);
  }
  return tris;
}
const cross = ([a, b, c]) => {
  const u = b.map((v, i) => v - a[i]), w = c.map((v, i) => v - a[i]);
  return [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
};
const area = (tris) => tris.reduce((s, t) => s + Math.hypot(...cross(t)) / 2, 0);
function stl(tris) {
  const b = Buffer.alloc(84 + 50 * tris.length);
  b.writeUInt32LE(tris.length, 80);
  tris.forEach((t, n) => {
    const c = cross(t), l = Math.hypot(...c) || 1;
    [...c.map((v) => v / l), ...t.flat()].forEach((v, k) => b.writeFloatLE(v, 84 + 50 * n + 4 * k));
  });
  return b;
}
/** 600 perfect rows first, then 5,400 rows 5 mm off the surface: 90 % of this scan is scrap. */
function badScan(tris) {
  let seed = 7;
  const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  return Array.from({ length: 6000 }, (_, i) => {
    const t = tris[Math.floor(rnd() * tris.length)];
    let a = rnd(), b = rnd();
    if (a + b > 1) { a = 1 - a; b = 1 - b; }
    const c = cross(t), l = Math.hypot(...c) || 1, off = i < 600 ? 0 : 5;
    return t[0].map((v, k) => (v + a * (t[1][k] - v) + b * (t[2][k] - v) + (off * c[k]) / l).toFixed(4)).join(" ");
  }).join("\n");
}

// ------------------------------------------------------------------ page helpers
const VISIBLE = `(e)=>{const r=e.getBoundingClientRect(),s=getComputedStyle(e);return r.width>1&&r.height>1&&s.visibility!=="hidden"&&s.display!=="none"}`;
const hook = (page, name, fallback) => page.locator(`[data-ux="${name}"], ${fallback}`).first();
const settle = (page, ms) => page.waitForTimeout(ms);
async function openPage(ctx, url) {
  const page = await ctx.newPage();
  page.setDefaultTimeout(8000);
  const res = await page.goto(url, { waitUntil: "load", timeout: 30000 });
  // A blank error page has no clutter; never let it score.
  if (res && !res.ok()) throw new Error(`HTTP ${res.status()} at ${url}`);
  // Poll for the app instead of sleeping a fixed time; static pages fall straight through.
  await page.waitForFunction(() => !document.querySelector("#workbench-root,[data-ux=viewport]") ||
    [...document.querySelectorAll("canvas")].some((c) => c.offsetParent), null, { timeout: 20000 }).catch(() => {});
  await settle(page, 1500);
  return page;
}
const CANVAS = `canvas:visible`;
const OPEN = `input[type=file][aria-label^="Open local 3D"]`;

// ------------------------------------------------------------------ checks
const checks = {
  async "home"(ctx) {
    const p = await openPage(ctx, BASE + "/");
    const m = await p.evaluate(`(()=>{const v=${VISIBLE};const q=s=>[...document.querySelectorAll(s)].filter(v);
      const fold=q("main h1,main h2,main h3,main p,main a,main .fcf").filter(e=>e.getBoundingClientRect().top<innerHeight-60);
      return {nav:q("header nav a").length,ctas:q("main .btns a, main [data-ux=cta]").filter(e=>e.getBoundingClientRect().top<innerHeight).length,
        text:fold.filter(e=>!fold.some(o=>o!==e&&o.contains(e))).map(e=>e.innerText).join(" "),
        visual:q("main img,main video,main canvas,main picture").filter(e=>e.getBoundingClientRect().top<innerHeight&&e.getBoundingClientRect().width>300).length,
        og:!!document.querySelector('meta[property="og:image"]')}})()`);
    max("home.nav_links", m.nav, BUDGET.homeNavLinks);
    max("home.hero_ctas", m.ctas, BUDGET.homeCtas);
    record("home.product_visible_above_fold", m.visual > 0, m.visual + " images/videos/canvases", ">= 1");
    record("home.link_preview_image", m.og, m.og ? "og:image set" : "no og:image", "og:image set");
    const j = jargonIn(m.text);
    record("home.jargon_above_fold", !Object.keys(j).length, JSON.stringify(j), "none");
  },
  async "studio.clutter"(ctx) {
    const p = await openPage(ctx, STUDIO);
    const m = await p.evaluate(`(()=>{const v=${VISIBLE};const q=s=>[...document.querySelectorAll(s)].filter(v);
      const c=q("[data-ux=viewport],canvas")[0],r=c&&c.getBoundingClientRect();
      const inView=r?Math.max(0,Math.min(innerHeight,r.bottom)-Math.max(0,r.top))*r.width/(innerHeight*innerWidth)*100:0;
      const tabs=q("[role=tab]").map(e=>e.innerText);
      return {controls:q("button,select,input,summary,textarea,a.wb-btn,a.wb-mini-btn").length,tabs:tabs.length,
        numbered:tabs.filter(t=>/^\\d+\\./.test(t)).length,words:q("main")[0]?.innerText.split(/\\s+/).length||0,
        text:q("main")[0]?.innerText||"",top:r?Math.round(r.top+scrollY):99999,area:Math.round(inView)}})()`);
    max("studio.visible_controls", m.controls, BUDGET.studioControls);
    max("studio.tabs", m.tabs, BUDGET.studioTabs);
    max("studio.numbered_tabs", m.numbered, 0);
    max("studio.words", m.words, BUDGET.studioWords);
    max("studio.viewport_top_px", m.top, BUDGET.viewportTopPx);
    record("studio.viewport_area_pct", m.area >= BUDGET.viewportAreaPct, m.area + "% of first screen", `>= ${BUDGET.viewportAreaPct}%`);
    const j = jargonIn(m.text);
    record("studio.jargon", !Object.keys(j).length, JSON.stringify(j), "none");
    const prevented = await p.evaluate(() => ["dragover", "drop"].every((t) => {
      const e = new DragEvent(t, { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() });
      (document.querySelector("h1") || document.body).dispatchEvent(e);
      return e.defaultPrevented;
    }));
    record("flow.drop_anywhere", prevented, prevented ? "handled" : "browser navigates away from the app", "handled anywhere on the page");
  },
  async "mobile"(ctx, browser) {
    const m = await browser.newContext({ viewport: { width: 390, height: 844 } });
    const p = await openPage(m, STUDIO);
    const box = await hook(p, "viewport", CANVAS).boundingBox();
    max("mobile.viewport_top_px", box ? Math.round(box.y) : 99999, BUDGET.mobileViewportTopPx);
    await m.close();
  },
  async "flow.false_accept"(ctx, _b, fx) {
    const p = await openPage(ctx, SCAN);
    await hook(p, "reference", `input[type=file][aria-label="Load local STL or OBJ CAD mesh"]`).setInputFiles(fx.cad);
    await settle(p, 1500);
    await hook(p, "open", `input[type=file][aria-label="Load local XYZ or CSV scan cloud"]`).setInputFiles(fx.bad);
    await settle(p, 3000);
    const text = await p.evaluate(`(()=>{const v=${VISIBLE};const h=[...document.querySelectorAll("[data-ux=verdict]")].filter(v);
      return (h.length?h:[...document.querySelectorAll("[role=tabpanel]")].filter(v)).map(e=>e.innerText).join(" ").replace(/\\s+/g," ")})()`);
    const pct = /(\d+(?:\.\d+)?)\s*%/.exec((/in tol[^%]*%/i.exec(text) || [text])[0]);
    const falsePass = (pct && Number(pct[1]) > 50) || /\b(pass|conforms)\b/i.test(text);
    const evaluated = Boolean(pct) || /\b(fail|nonconforms|out of tolerance)\b/i.test(text);
    record("flow.false_accept", evaluated && !falsePass, pct ? `${pct[1]}% in tolerance` : text.slice(0, 80), "about 10% (90% of points are 5 mm off)");
  },
  async "flow.report_privacy"(ctx, _b, fx) {
    const p = await openPage(ctx, STUDIO);
    await hook(p, "open", OPEN).setInputFiles(fx.secret);
    await settle(p, 1200);
    await hook(p, "report", `button:text-is("Report File / Request Format")`).click();
    await settle(p, 400);
    const body = await hook(p, "report-body", `.wb-feedback-box pre`).innerText();
    const first = fs.readFileSync(fx.secret, "utf8").split(/\s/)[0];
    const leaks = [];
    if (body.includes(first) || body.includes(Buffer.from(first).toString("hex"))) leaks.push("scan coordinates");
    if (body.includes("ACME-88213")) leaks.push("part number / file name");
    record("flow.report_privacy", !leaks.length, leaks.length ? "leaks " + leaks.join(" + ") : "clean", "no coordinates and no file name by default");
  },
  async "flow.step_message"(ctx, _b, fx) {
    const p = await openPage(ctx, STUDIO);
    await hook(p, "open", OPEN).setInputFiles(fx.step);
    await settle(p, 600);
    const msg = await hook(p, "message", "#wb-studio-toast").innerText();
    const j = jargonIn(msg);
    record("flow.step_message", msg.length > 0 && !Object.keys(j).length, JSON.stringify(msg.slice(0, 110)), "opens, or a plain-language next step");
  },
  async "flow.share_html"(ctx, _b, fx) {
    const p = await openPage(ctx, STUDIO);
    await hook(p, "open", OPEN).setInputFiles(fx.scan);
    await settle(p, 2500);
    const [dl] = await Promise.all([p.waitForEvent("download"), hook(p, "share-html", `button:text-is("Share Interactive 3D HTML")`).click()]);
    const out = path.join(fx.dir, "share.html");
    await dl.saveAs(out);
    const m = /<script[^>]*id="mm-scene-data"[^>]*>([\s\S]*?)<\/script>/.exec(fs.readFileSync(out, "utf8"));
    if (!m) throw new Error("no #mm-scene-data payload with tris[] in the exported HTML; keep that contract");
    const tris = JSON.parse(m[1]).tris.map((t) => [t.slice(0, 3), t.slice(3, 6), t.slice(6, 9)]);
    const pct = Math.round((100 * area(tris)) / fx.scanArea);
    record("flow.share_html_surface_pct", pct >= BUDGET.shareAreaPct, `${pct}% of the surface survives export`, `>= ${BUDGET.shareAreaPct}%`);
  },
  async "flow.samples"(ctx) {
    const p = await openPage(ctx, STUDIO);
    const canvas = hook(p, "viewport", CANVAS), color = hook(p, "color", `select[aria-label="Shading color mode"]`);
    if (await color.count()) {
      const before = await canvas.screenshot();
      await color.selectOption({ index: 1 });
      await settle(p, 700);
      const changed = Buffer.compare(before, await canvas.screenshot()) !== 0;
      record("flow.color_control_works_on_sample", changed, changed ? "changes the view" : "does nothing", "changes the view");
    } else record("flow.color_control_works_on_sample", true, "no colour control shown", "works or is absent");
    const samples = p.locator(`[data-ux="sample"], button:text-matches("Cloud \\\\(Deviation|Assembly \\\\(Mesh|Saddle &")`);
    const seen = {};
    for (let i = 0; i < Math.min(4, await samples.count()); i++) {
      await samples.nth(i).click();
      await settle(p, 900);
      const d = /sha256:[0-9a-f]{8,}/i.exec(await p.locator("main").innerText().then((t) => t.split(/RESULT DIGEST/i)[1] || ""));
      if (d) (seen[d[0]] = seen[d[0]] || []).push(i + 1);
    }
    const dup = Object.values(seen).filter((v) => v.length > 1);
    record("trust.sample_digest_is_its_own", !dup.length, dup.length ? `samples ${dup[0].join(" and ")} show one digest` : "no shared digests", "a digest identifies what is on screen");
  },
};

function desktop(bin, fx) {
  const none = spawnSync(bin, [], { encoding: "utf8", timeout: 4000 });
  record("desktop.double_click_opens_window", !/usage:/i.test(none.stdout || ""), /usage:/i.test(none.stdout || "") ? "prints CLI usage and exits" : "no usage text", "opens the app");
  const r = spawnSync(bin, ["inspect", "--input", fx.scan, "--out", path.join(fx.dir, "desk"), "--json"], { encoding: "utf8", timeout: 40000 });
  if (r.error || r.status !== 0) throw new Error("desktop inspect failed: " + (r.error || r.stderr));
  const csv = fs.readFileSync(path.join(fx.dir, "desk", "form3.csv"), "utf8");
  const n = (csv.match(/,,,[^,\n]*,Conforms/g) || []).length;
  record("desktop.no_pass_without_tolerance", n === 0, `${n} "Conforms" rows with no limits on a dented scan`, "0");
}

(async () => {
  let chromium;
  try { ({ chromium } = require("playwright")); } catch (_) { console.error("ux_audit: Playwright is not installed"); process.exit(2); }
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "mm-ux-"));
  const put = (name, data) => { const f = path.join(dir, name); fs.writeFileSync(f, data); return f; };
  const cadTris = bushing(64, 4, 0), scanTris = bushing(360, 30, 0.35), rows = badScan(cadTris);
  const fx = {
    dir, scanArea: area(scanTris), cad: put("cad.stl", stl(cadTris)), scan: put("scan.stl", stl(scanTris)), bad: put("scan.xyz", rows),
    secret: put("ACME-88213-RevC.xyz", rows.split("\n").slice(0, 60).join("\n")),
    step: put("bracket.step", "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n"),
  };
  const proxy = !/localhost|127\.0\.0\.1/.test(BASE) && process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY } : undefined;
  const browser = await chromium.launch({ proxy });
  try {
    const queue = Object.entries(checks);
    const lane = async () => {
      for (let job; (job = queue.shift());) {
        const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
        // A check that cannot find its UI is an ERROR, never a silent pass.
        try { await job[1](ctx, browser, fx); } catch (e) { results.push({ id: job[0], status: "ERROR", measured: e.message.split("\n")[0].slice(0, 160), want: "check can run" }); }
        await ctx.close();
      }
    };
    await Promise.all([lane(), lane(), lane()]);
    if (arg("desktop")) try { desktop(arg("desktop"), fx); } catch (e) { results.push({ id: "desktop", status: "ERROR", measured: e.message.slice(0, 160), want: "check can run" }); }
  } finally {
    await browser.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  results.sort((a, b) => a.id.localeCompare(b.id));
  for (const r of results) console.log(`${r.status.padEnd(5)} ${r.id.padEnd(36)} ${r.measured}   [want ${r.want}]`);
  const bad = results.filter((r) => r.status !== "PASS").length;
  console.log(`\nUX score: ${results.length - bad}/${results.length} checks pass (${STUDIO})`);
  if (arg("json")) fs.writeFileSync(arg("json"), JSON.stringify({ schema: "mm-ux-audit/v1", studio: STUDIO, passed: results.length - bad, total: results.length, results }, null, 2) + "\n");
  process.exit(bad && !process.argv.includes("--report-only") ? 1 : 0);
})().catch((e) => { console.error("ux_audit: " + e.stack); process.exit(2); });
