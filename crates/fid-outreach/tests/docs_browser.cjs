// Standalone browser acceptance for OUTR.DOCS.SEARCH.UI and OUTR.DOCS.FRAME.BUNDLE.
// See docs/qa/editions.md. Only test fixtures and a fresh temporary profile are used.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const {pathToFileURL} = require("node:url");
const {execFileSync} = require("node:child_process");
const {chromium} = require("playwright-core");

const bin = path.resolve(process.argv[2]);
const scratch = fs.mkdtempSync(path.join(path.dirname(bin), "docs-browser-"));
const fixture = path.resolve(__dirname, "../../../fixtures/outr/docs");
const site = path.join(scratch, "site");
const edition = path.join(site, "v0.2.0");
const offline = path.join(scratch, "docs-v0.2.0");
const args = ["docs-build", "--release", "v0.2.0", "--src", path.join(fixture, "frame/src"),
  "--ref", path.join(fixture, "frame/ref"), "--out", site];

async function check(client, base, local) {
  const context = await client.newContext({offline: local, serviceWorkers: "block"});
  const page = await context.newPage();
  const failures = [];
  page.on("pageerror", e => failures.push(e.message));
  page.on("requestfailed", r => failures.push(r.url()));
  page.on("response", r => { if (r.status() >= 400) failures.push(r.url()); });
  page.on("request", r => { if (!r.url().startsWith(base)) failures.push(r.url()); });
  if (local) {
    await page.goto(base + "index.html");
    const hrefs = await page.locator("nav a").evaluateAll(links => links.map(link => link.href));
    assert.equal(hrefs.length, 6);
    for (const href of hrefs) {
      await page.goto(href);
      await page.locator("main").waitFor();
    }
    await page.getByLabel("Search docs").fill("journal");
    await page.getByLabel("Search docs").press("Enter");
    await page.waitForURL("**/search.html?q=journal");
    assert.equal(await page.locator("#results a").first().getAttribute("href"), "book/replay.html");
  } else {
    await page.goto(base + "search.html?q=fid%20align%20run-bestfit");
    const urls = await page.locator("#results a").evaluateAll(links => links.map(link => link.getAttribute("href")));
    const expected = ["cli", "mcp", "python"].map(surface => "ref/" + surface + "/align.run_bestfit@1.html");
    assert.deepEqual(urls.slice(0, 3), expected);
    assert.equal(new Set(urls).size, urls.length);
    await page.goto(base + "search.html?q=AlphaInput%20%CE%BCm");
    const ranked = await page.locator("#results a").evaluateAll(links => links.map(link => link.getAttribute("href")));
    assert.equal(ranked.length, 50);
    // The two body matches score one each. The title and body match scores four.
    assert.deepEqual(ranked.slice(0, 3), ["ranking/51.html", "ranking/00.html", "ranking/01.html"]);
    assert.equal(await page.locator("#results a").first().textContent(), "AlphaInput <em>title</em>");
    assert.equal(await page.locator("#results em").count(), 0);
  }
  assert.deepEqual(failures, []);
  await context.close();
}

async function run() {
  execFileSync(bin, args);
  execFileSync(bin, ["docs-bundle", "--edition", edition, "--out", scratch]);
  const python = process.platform === "win32" ? "python" : "python3";
  execFileSync(python, ["-m", "zipfile", "-e", offline + ".zip", scratch]);
  const pages = path.join(fixture, "search/edition/v0.2.0");
  fs.cpSync(pages, edition, {recursive: true});
  fs.mkdirSync(path.join(edition, "ranking"));
  for (let i = 0; i < 52; i++) {
    const title = i === 51 ? "AlphaInput &lt;em&gt;title&lt;/em&gt;" : "Sample";
    const file = path.join(edition, "ranking", String(i).padStart(2, "0") + ".html");
    fs.writeFileSync(file, "<title>" + title + "</title><p>alphainput μm</p>");
  }
  execFileSync(bin, ["search-index", "--edition", edition, "--budget", path.join(fixture, "search/search-budget.toml")]);
  const allowed = new Map([["search.html", "text/html"], ["search.js", "text/javascript"],
    ["search-index.js", "text/javascript"], ["frame.css", "text/css"], ["search.css", "text/css"]]);
  const server = http.createServer((req, res) => {
    const name = req.url.split("?")[0].slice(1);
    if (!allowed.has(name)) return res.writeHead(name === "favicon.ico" ? 204 : 404).end();
    res.writeHead(200, {"Content-Type": allowed.get(name) + "; charset=utf-8"});
    res.end(fs.readFileSync(path.join(edition, name)));
  });
  const client = await chromium.launch({executablePath: process.env.DOCS_CHROME, headless: true});
  try {
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    await check(client, "http://127.0.0.1:" + server.address().port + "/", false);
    await check(client, pathToFileURL(offline).href + "/", true);
    console.log("Hosted command ranking and offline navigation and search passed.");
  } finally {
    server.close();
    await client.close();
  }
}

run().catch(e => {
  console.error(e);
  process.exitCode = 1;
}).finally(() => {
  if (path.dirname(scratch) === path.dirname(bin) && path.basename(scratch).startsWith("docs-browser-")) {
    fs.rmSync(scratch, {recursive: true});
  }
});
