// OUTR.DOCS.SEARCH.UI. Both scripts live beside search.html, including in the offline ZIP.
(function () {
  "use strict";
  const query = (new URLSearchParams(location.search).get("q") || "").trim();
  document.getElementById("q").value = query;
  if (!query) return;

  const summary = document.getElementById("summary");
  const results = document.getElementById("results");
  const index = window.FID_SEARCH_INDEX;
  if (!index) {
    summary.textContent = "The search index is missing. Use the navigation links to browse.";
    return;
  }

  // Match search_index::tokenize, including Unicode scalar lengths and ASCII-only case folding.
  const separator = /[\u0080-\u00bf\u00d7\u00f7\u1680\u2000-\u206f\u2e00-\u2e7f\u3000-\u303f\ufe10-\ufe1f\ufe30-\ufe6f\uff00-\uff0f\uff1a-\uff20\uff3b-\uff40\uff5b-\uff65\ufffd]/;
  function word(c) {
    return c && (c.codePointAt(0) < 128 ? /[a-z0-9]/.test(c) : !separator.test(c));
  }
  function tokens(text) {
    const chars = Array.from(text.replace(/[A-Z]/g, c => c.toLowerCase()));
    const parts = [];
    let token = [];
    for (let i = 0; i <= chars.length; i++) {
      const c = chars[i];
      if (word(c) || (token.length && "._@-".includes(c) && word(chars[i + 1]))) {
        token.push(c);
      } else {
        if (token.length >= 2 && token.length <= 64) parts.push(token.join(""));
        token = [];
      }
    }
    return parts;
  }

  function entries(table, key) {
    return Object.prototype.hasOwnProperty.call(table, key) ? table[key] : [];
  }
  const scores = new Map();
  for (const token of tokens(query)) {
    for (const [id, weight] of entries(index.terms, token)) {
      const url = index.docs[id].u;
      scores.set(url, (scores.get(url) || 0) + weight);
    }
  }
  // The exact-name table already orders surfaces by CLI, MCP, then Python.
  const urls = new Set(entries(index.names, query));
  const ranked = Array.from(scores.keys()).sort((a, b) =>
    scores.get(b) - scores.get(a) || (a < b ? -1 : a > b ? 1 : 0)
  );
  for (const url of ranked) urls.add(url);
  const titles = new Map(index.docs.map(doc => [doc.u, doc.t]));
  let shown = 0;
  for (const url of urls) {
    if (shown === 50) break;
    const item = document.createElement("li");
    const link = document.createElement("a");
    link.href = url;
    link.textContent = titles.get(url) || url;
    item.appendChild(link);
    const path = document.createElement("small");
    path.textContent = url;
    item.appendChild(path);
    results.appendChild(item);
    shown++;
  }
  summary.textContent = shown === 0 ? "No matches in this edition." :
    (shown < urls.size ? "Showing 50 of " : "") + urls.size + (urls.size === 1 ? " result" : " results");
}());
