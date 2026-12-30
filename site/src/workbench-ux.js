/* Metrology Maven Live Workbench — Wave 11 Power-User Platform UX:
 * 1. Ctrl+K / "/" Instant Command Palette (all 44 tools + optional site search index)
 * 2. 4-Theme Token Switcher (Auto / Light / Dark / HC / Floor via [data-theme])
 * 3. Raw JSON Kernel Runner Drawer (edit, execute in live WASM, download canonical JSON)
 * 4. Pin Snapshot & Side-by-Side Diff Comparator (live field-by-field numeric delta)
 * 5. RAM-Local Session History & Replay Tray (last 25 calls, zero persistence/upload)
 * 6. "?" Keyboard Shortcuts Dialog
 * Strict CSP (style-src 'self', zero inline style writes, zero third-party URLs).
 */
(function () {
  "use strict";

  /**
   * Checks that url is a strictly same-origin relative URL with no ASCII/C1 control chars,
   * whitespace, backslashes, or non-http(s) scheme under both Node and WHATWG URL parsing.
   */
  function isSafeRelativeUrl(url) {
    if (typeof url !== "string" || url.length === 0) return false;
    if (url !== url.trim()) return false;
    if (/[\u0000-\u0020\u007f-\u009f\\]/.test(url)) return false;
    if (url.startsWith("//") || /^[a-z][a-z0-9+.-]*:/i.test(url)) return false;
    if (!/^(?:\.\.?\/)*[A-Za-z0-9._~/?#&=%+-]+$|^(?:\.\.?\/)+$/.test(url)) return false;
    const withoutRel = url.replace(/^(?:\.\.?\/)+/, "");
    if ((withoutRel !== url && withoutRel.startsWith("/")) || /^[a-z][a-z0-9+.-]*:/i.test(withoutRel)) return false;
    if (typeof window !== "undefined" && window.location && window.location.href) {
      try {
        const resolved = new URL(url, window.location.href);
        if (resolved.origin !== window.location.origin) return false;
        if (resolved.protocol !== "http:" && resolved.protocol !== "https:") return false;
        return true;
      } catch (_) {
        return false;
      }
    }
    return true;
  }

  /**
   * Resolves a prefix-agnostic site-root relative entry from search-index.json (e.g. "crates/"
   * or "glossary/#dsse-envelope") against the directory prefix of searchIdxUrl (e.g. "../../"
   * on /guide/workbench/), so navigation works identically under / and /mirror/site/ and can
   * never escape the mount prefix via literal or percent-encoded dot segments.
   */
  function resolveSearchEntryUrl(rawUrl, searchIdxUrl) {
    if (typeof rawUrl !== "string" || rawUrl.length === 0) return null;
    if (rawUrl !== rawUrl.trim()) return null;
    if (/[\u0000-\u0020\u007f-\u009f\\]/.test(rawUrl)) return null;
    if (rawUrl.startsWith("/") || /^[a-z][a-z0-9+.-]*:/i.test(rawUrl)) return null;
    const clean = rawUrl.replace(/^(?:\.\/)+/, "");
    if (clean.startsWith("/") || /^[a-z][a-z0-9+.-]*:/i.test(clean)) return null;
    const pathOnly = clean.split(/[?#]/, 1)[0];
    if (/(?:^|\/)(?:\.|%2e){2}(?:\/|$)/i.test(pathOnly)) return null;
    let basePrefix = "";
    if (typeof searchIdxUrl === "string" && searchIdxUrl.length > 0) {
      if (!isSafeRelativeUrl(searchIdxUrl)) return null;
      const idxPath = searchIdxUrl.split(/[?#]/, 1)[0];
      const slash = idxPath.lastIndexOf("/");
      basePrefix = slash >= 0 ? idxPath.slice(0, slash + 1) : "";
    }
    const joined = (basePrefix + clean) || "./";
    if (!isSafeRelativeUrl(joined)) return null;
    if (typeof window !== "undefined" && window.location && window.location.href) {
      try {
        const baseDir = new URL(basePrefix || "./", window.location.href);
        const resolved = new URL(joined, window.location.href);
        const prefixPath = baseDir.pathname.endsWith("/") ? baseDir.pathname : (baseDir.pathname + "/");
        if (resolved.origin !== baseDir.origin) return null;
        if (!resolved.pathname.startsWith(prefixPath)) return null;
      } catch (_) {
        return null;
      }
    }
    return { url: joined, displayUrl: "/" + clean };
  }

  if (typeof module === "object" && module.exports) {
    module.exports = { isSafeRelativeUrl, resolveSearchEntryUrl };
  }

  const wb = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!wb || typeof wb.registerPlatformUx !== "function") return;
  const { el, callKernel, triggerDownload, onKernelCall } = wb;

  const MAX_HISTORY = 25;
  const DIFF_EPS = 1e-12;
  const THEMES = [
    { id: "auto", label: "Auto" },
    { id: "light", label: "Light" },
    { id: "dark", label: "Dark" },
    { id: "hc", label: "HC" },
    { id: "floor", label: "Floor" },
  ];

  function extractOpFromCli(snippet) {
    if (typeof snippet !== "string") return "";
    const m = snippet.match(/"op"\s*:\s*"([^"]+)"/);
    return m ? m[1] : "";
  }

  function isEditableTarget(target) {
    if (!target || target.nodeType !== 1) return false;
    const tag = (target.tagName || "").toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
    return Boolean(target.isContentEditable);
  }

  function sanitizePreviewObj(val, depth) {
    if (depth > 5) return "[nested]";
    if (val === null || typeof val !== "object") {
      if (typeof val === "string" && val.length > 240) {
        return val.slice(0, 120) + "... [" + val.length + " chars]";
      }
      return val;
    }
    if (Array.isArray(val)) {
      if (val.length > 24) {
        return val.slice(0, 12).map((x) => sanitizePreviewObj(x, depth + 1)).concat(["... (" + val.length + " items)"]);
      }
      return val.map((x) => sanitizePreviewObj(x, depth + 1));
    }
    const out = {};
    for (const [k, v] of Object.entries(val)) {
      out[k] = sanitizePreviewObj(v, depth + 1);
    }
    return out;
  }

  function flattenScalars(val, prefix, out, depth) {
    if (depth > 4) return;
    if (val === null || typeof val === "boolean" || typeof val === "number") {
      out[prefix] = val;
      return;
    }
    if (typeof val === "string") {
      if (val.length <= 120) out[prefix] = val;
      else out[prefix + ".chars"] = val.length;
      return;
    }
    if (Array.isArray(val)) {
      out[prefix + ".count"] = val.length;
      if (val.length <= 6) {
        for (let i = 0; i < val.length; i++) {
          flattenScalars(val[i], prefix + "[" + i + "]", out, depth + 1);
        }
      }
      return;
    }
    if (typeof val === "object") {
      for (const [k, v] of Object.entries(val)) {
        const key = prefix ? prefix + "." + k : k;
        flattenScalars(v, key, out, depth + 1);
      }
    }
  }

  function formatScalar(v) {
    if (v === undefined) return "\u2014";
    if (v === null) return "null";
    if (typeof v === "boolean") return v ? "true" : "false";
    if (typeof v === "number") {
      if (!Number.isFinite(v)) return String(v);
      if (Number.isInteger(v)) return String(v);
      const av = Math.abs(v);
      if (av >= 100) return v.toFixed(2);
      if (av >= 0.01) return v.toFixed(4);
      return v.toExponential(3);
    }
    return String(v);
  }

  function isDifferent(a, b) {
    if (typeof a === "number" && typeof b === "number" && Number.isFinite(a) && Number.isFinite(b)) {
      return Math.abs(b - a) >= DIFF_EPS;
    }
    return a !== b;
  }

  function formatDelta(a, b) {
    if (typeof a === "number" && typeof b === "number" && Number.isFinite(a) && Number.isFinite(b)) {
      const d = b - a;
      if (Math.abs(d) < DIFF_EPS) return "0";
      const sign = d > 0 ? "+" : "";
      const ad = Math.abs(d);
      if (ad >= 100) return sign + d.toFixed(2);
      if (ad >= 0.001) return sign + d.toFixed(4);
      return sign + d.toExponential(2);
    }
    return a === b ? "same" : "changed";
  }

  function snapshotJson(obj) {
    try {
      return JSON.stringify(obj, null, 2);
    } catch (_) {
      return "{}";
    }
  }

  function getFocusableElements(container) {
    if (!container) return [];
    const selector = 'a[href], button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return Array.from(container.querySelectorAll(selector)).filter((node) => {
      if (node.hidden) return false;
      if (node.getAttribute("tabindex") === "-1") return false;
      return node.offsetParent !== null || node === document.activeElement;
    });
  }

  wb.registerPlatformUx(function mountPlatformUx(ctx) {
    const latestByTab = {};
    const history = [];
    let historySeq = 0;
    let pinnedSnap = null;
    let activeTheme = "auto";
    let runnerDirty = false;
    let lastRunnerRaw = "";
    let extraSearchEntries = [];
    let activeModal = null;
    let savedFocus = null;

    const searchIdxUrl = ctx.root.getAttribute("data-search-index") || "";

    function applyExtraSearchEntries(entries, allowRootRelative) {
      if (!Array.isArray(entries)) return;
      const out = [];
      for (const e of entries) {
        if (!e || typeof e.title !== "string") continue;
        if (allowRootRelative && typeof e.url === "string" && e.url.startsWith("/")) {
          if (isSafeRelativeUrl(e.url)) {
            out.push({ title: e.title, url: e.url, displayUrl: e.displayUrl || e.url, kind: e.kind, keywords: e.keywords });
          }
          continue;
        }
        const res = resolveSearchEntryUrl(e.url, searchIdxUrl);
        if (res) {
          out.push({ title: e.title, url: res.url, displayUrl: e.displayUrl || res.displayUrl, kind: e.kind, keywords: e.keywords });
        }
      }
      extraSearchEntries = out;
      if (activeModal === "cmdk") renderCmdkList();
    }

    wb.setExtraSearchEntries = function setExtraSearchEntries(entries, opts) {
      const allowRoot = opts && typeof opts.allowRootRelative === "boolean"
        ? opts.allowRootRelative
        : !(searchIdxUrl && !searchIdxUrl.startsWith("/"));
      applyExtraSearchEntries(entries, allowRoot);
    };

    // Optional same-origin search-index.json preload (enabled when site/build.py stamps data-search-index).
    if (searchIdxUrl && isSafeRelativeUrl(searchIdxUrl) && typeof fetch === "function") {
      fetch(searchIdxUrl)
        .then((r) => (r.ok ? r.json() : null))
        .then((data) => {
          if (data && Array.isArray(data.items)) {
            applyExtraSearchEntries(data.items, false);
          }
        })
        .catch(() => { /* optional progressive enhancement */ });
    }

    function categoryNameForTab(tabId) {
      for (const c of ctx.getCategories()) {
        if (Array.isArray(c.tabs) && c.tabs.includes(tabId)) return c.label;
      }
      return "Workbench";
    }

    function tabLabelForId(tabId) {
      const found = ctx.getTabsMeta().find((t) => t.id === tabId);
      return found ? found.label : "#" + tabId;
    }

    // ---------------------------------------------------------------- 1. Platform Utility Bar
    const cmdkOpenBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-open-cmdk",
      textContent: "Search Site & Tools (Ctrl+K)",
      onclick: () => openCmdk(),
    });

    const themeBtns = {};
    const themeGroup = el("div", {
      className: "wb-util-group",
      role: "group",
      "aria-label": "Color theme mode",
    }, [el("span", { className: "wb-cat-lbl", textContent: "Theme:" })]);

    function setTheme(mode) {
      activeTheme = mode;
      if (mode === "auto") {
        document.documentElement.removeAttribute("data-theme");
      } else {
        document.documentElement.setAttribute("data-theme", mode);
      }
      for (const t of THEMES) {
        const on = t.id === activeTheme;
        themeBtns[t.id].classList.toggle("active", on);
        themeBtns[t.id].setAttribute("aria-pressed", on ? "true" : "false");
      }
      ctx.rerenderCanvases();
      if (typeof window.requestAnimationFrame === "function") {
        window.requestAnimationFrame(() => ctx.rerenderCanvases());
      }
    }

    for (const t of THEMES) {
      const btn = el("button", {
        type: "button",
        className: "wb-mini-btn" + (t.id === activeTheme ? " active" : ""),
        id: "wb-theme-" + t.id,
        "aria-pressed": t.id === activeTheme ? "true" : "false",
        textContent: t.label,
        onclick: () => setTheme(t.id),
      });
      themeBtns[t.id] = btn;
      themeGroup.appendChild(btn);
    }

    const pinBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-pin-btn",
      "aria-pressed": "false",
      textContent: "Pin Snapshot",
      onclick: () => pinActiveTab(),
    });
    const runnerToggleBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-toggle-runner",
      "aria-expanded": "false",
      "aria-controls": "wb-runner-drawer",
      textContent: "JSON Runner",
      onclick: () => toggleDrawer(runnerDrawer, runnerToggleBtn),
    });
    const historyToggleBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-toggle-history",
      "aria-expanded": "false",
      "aria-controls": "wb-history-drawer",
      textContent: "History (0)",
      onclick: () => toggleDrawer(historyDrawer, historyToggleBtn),
    });
    const helpOpenBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-open-help",
      textContent: "? Shortcuts",
      onclick: () => openHelp(),
    });

    const utilBar = el("div", { className: "wb-util-bar", role: "toolbar", "aria-label": "Workbench platform tools" }, [
      el("div", { className: "wb-util-group" }, [cmdkOpenBtn, themeGroup]),
      el("div", { className: "wb-util-group" }, [pinBtn, runnerToggleBtn, historyToggleBtn, helpOpenBtn]),
    ]);

    function toggleDrawer(drawer, btn, forceOpen) {
      const open = forceOpen != null ? Boolean(forceOpen) : drawer.hidden;
      drawer.hidden = !open;
      btn.classList.toggle("active", open);
      btn.setAttribute("aria-expanded", open ? "true" : "false");
    }

    // ---------------------------------------------------------------- 2. Snapshot Diff Comparator Drawer
    const diffDrawer = el("section", {
      className: "wb-drawer",
      id: "wb-diff-drawer",
      "aria-label": "Pinned snapshot diff comparator",
    });
    diffDrawer.hidden = true;
    const diffStatusPill = el("span", { className: "pill ok", id: "wb-diff-status", textContent: "NO SNAPSHOT" });
    const diffMetaP = el("p", { className: "muted mono", id: "wb-diff-meta" });
    const diffTableWrap = el("div", { className: "tbl", id: "wb-diff-table" });

    diffDrawer.append(
      el("div", { className: "wb-drawer-head" }, [
        el("div", { className: "wb-util-group" }, [
          el("strong", { textContent: "Snapshot Diff Comparator" }),
          diffStatusPill,
        ]),
        el("div", { className: "wb-util-group" }, [
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            id: "wb-repin-btn",
            textContent: "Re-Pin Active Run",
            onclick: () => pinActiveTab(),
          }),
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            id: "wb-clear-pin-btn",
            textContent: "Clear Pin",
            onclick: () => {
              pinnedSnap = null;
              diffDrawer.hidden = true;
              pinBtn.classList.remove("active");
              pinBtn.setAttribute("aria-pressed", "false");
              pinBtn.textContent = "Pin Snapshot";
            },
          }),
        ]),
      ]),
      diffMetaP,
      diffTableWrap
    );

    function pinActiveTab() {
      const tabId = ctx.getActiveTabId();
      const latest = latestByTab[tabId];
      if (!latest || !latest.out || !latest.out.ok) {
        diffDrawer.hidden = false;
        diffStatusPill.className = "pill spec";
        diffStatusPill.textContent = "RUN TAB FIRST";
        diffMetaP.textContent = "No successful kernel result recorded yet on #" + tabId + ".";
        diffTableWrap.textContent = "";
        return;
      }
      pinnedSnap = {
        tabId,
        tabLabel: tabLabelForId(tabId),
        op: latest.op || "unknown",
        digest: latest.out.digest || "",
        result: latest.out.result,
      };
      pinBtn.classList.add("active");
      pinBtn.setAttribute("aria-pressed", "true");
      pinBtn.textContent = "Pinned: #" + tabId;
      diffDrawer.hidden = false;
      renderDiff();
    }

    function renderDiff() {
      if (!pinnedSnap) return;
      const activeId = ctx.getActiveTabId();
      const live = latestByTab[pinnedSnap.tabId];
      if (!live || !live.out || !live.out.ok) {
        diffStatusPill.className = "pill spec";
        diffStatusPill.textContent = "AWAITING LIVE RUN";
        diffMetaP.textContent = "Pinned #" + pinnedSnap.tabId + " (" + pinnedSnap.op + ").";
        diffTableWrap.textContent = "";
        return;
      }
      const sameDigest = Boolean(pinnedSnap.digest && pinnedSnap.digest === live.out.digest);
      const flatPin = {};
      const flatLive = {};
      flattenScalars(pinnedSnap.result, "", flatPin, 0);
      flattenScalars(live.out.result, "", flatLive, 0);
      const keys = Array.from(new Set([...Object.keys(flatPin), ...Object.keys(flatLive)])).sort();

      const changed = [];
      const unchanged = [];
      for (const k of keys) {
        const a = flatPin[k];
        const b = flatLive[k];
        if (isDifferent(a, b)) changed.push([k, a, b]);
        else unchanged.push([k, a, b]);
      }

      if (sameDigest) {
        diffStatusPill.className = "pill ok";
        diffStatusPill.textContent = "IDENTICAL D0 DIGEST";
      } else if (changed.length === 0) {
        diffStatusPill.className = "pill spec";
        diffStatusPill.textContent = "DIGEST CHANGED (DEEP FIELD)";
      } else {
        diffStatusPill.className = "pill spec";
        diffStatusPill.textContent = changed.length + " FIELD" + (changed.length === 1 ? "" : "S") + " CHANGED";
      }

      const otherTabNote = activeId !== pinnedSnap.tabId
        ? " \u00b7 Viewing #" + activeId + " (return to #" + pinnedSnap.tabId + " or click Re-Pin Active Run)."
        : " \u00b7 Adjust any slider or preset above to see live deltas.";
      diffMetaP.textContent =
        "Pinned #" + pinnedSnap.tabId + " (" + pinnedSnap.op + ") " +
        (pinnedSnap.digest || "").slice(0, 19) + " vs Live " +
        (live.out.digest || "").slice(0, 19) + otherTabNote;

      const rowsToShow = changed.slice(0, 50).concat(unchanged.slice(0, 10));
      const tb = el("tbody");
      for (const [k, a, b] of rowsToShow) {
        const isChg = isDifferent(a, b);
        tb.appendChild(el("tr", { className: isChg ? "wb-diff-chg" : "" }, [
          el("td", { className: "mono", textContent: k }),
          el("td", { className: "n", textContent: formatScalar(a) }),
          el("td", { className: "n", textContent: formatScalar(b) }),
          el("td", {
            className: isChg ? "n wb-diff-delta" : "n wb-diff-same",
            textContent: formatDelta(a, b),
          }),
        ]));
      }
      diffTableWrap.textContent = "";
      diffTableWrap.appendChild(el("table", {}, [
        el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Result Field" }),
          el("th", { textContent: "Pinned Snapshot" }),
          el("th", { textContent: "Live Run" }),
          el("th", { textContent: "Delta" }),
        ])]),
        tb,
      ]));
    }

    // ---------------------------------------------------------------- 3. Raw JSON Kernel Runner Drawer
    const runnerDrawer = el("section", {
      className: "wb-drawer",
      id: "wb-runner-drawer",
      "aria-label": "Raw JSON kernel runner",
    });
    runnerDrawer.hidden = true;
    const runnerTa = el("textarea", {
      id: "wb-runner-input",
      className: "lab-ta mono",
      rows: "7",
      "aria-label": "Raw JSON request envelope for fid-guide-wasm",
      value: JSON.stringify({ op: "canon.digest", params: { json_a: "{\"b\":1,\"a\":2}" } }, null, 2),
    });
    runnerTa.addEventListener("input", () => { runnerDirty = true; });
    const runnerVerdict = el("div", { className: "wb-verdict", id: "wb-runner-verdict", "aria-live": "polite" });
    runnerVerdict.hidden = true;
    const runnerPre = el("pre", { className: "wb-pre", id: "wb-runner-output", textContent: "Click \"Run in WASM\" to execute any JSON envelope locally." });
    const runnerDlBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      id: "wb-runner-download",
      disabled: true,
      textContent: "Download JSON",
      onclick: () => {
        if (lastRunnerRaw) triggerDownload("workbench-kernel-result.json", lastRunnerRaw, "application/json");
      },
    });

    function runRawJson() {
      let parsed;
      try {
        parsed = JSON.parse(runnerTa.value);
      } catch (err) {
        runnerVerdict.hidden = false;
        runnerVerdict.className = "wb-verdict bad";
        runnerVerdict.textContent = "Invalid JSON syntax: " + String(err && err.message ? err.message : err);
        return;
      }
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) || typeof parsed.op !== "string") {
        runnerVerdict.hidden = false;
        runnerVerdict.className = "wb-verdict bad";
        runnerVerdict.textContent = "Request must be a JSON object with a string \"op\" field.";
        return;
      }
      const out = callKernel(parsed, { source: "runner", tabId: ctx.getActiveTabId() });
      runnerVerdict.hidden = false;
      runnerVerdict.textContent = "";
      if (!out.ok) {
        runnerVerdict.className = "wb-verdict bad";
        runnerVerdict.textContent = "ERROR" + (out.code ? " (" + out.code + ")" : "") + ": " + (out.error || "kernel call failed");
        lastRunnerRaw = out.raw || JSON.stringify({ ok: false, code: out.code || "error", message: out.error }, null, 2);
        runnerPre.textContent = lastRunnerRaw;
        runnerDlBtn.disabled = false;
        return;
      }
      runnerVerdict.className = "wb-verdict ok";
      runnerVerdict.append(
        el("div", {}, [
          el("strong", { textContent: "OK \u00b7 " + parsed.op }),
          el("div", { className: "mono", textContent: "D0 digest: " + (out.digest || "\u2014") + " (" + out.ms.toFixed(1) + " ms)" }),
        ]),
        el("span", { className: "pill ok", textContent: out.ms.toFixed(1) + " ms" })
      );
      lastRunnerRaw = out.raw || JSON.stringify({ ok: true, result_digest: out.digest, result: out.result }, null, 2);
      runnerPre.textContent = JSON.stringify({ ok: true, result_digest: out.digest, result: sanitizePreviewObj(out.result, 0) }, null, 2);
      runnerDlBtn.disabled = false;
    }

    runnerDrawer.append(
      el("div", { className: "wb-drawer-head" }, [
        el("strong", { textContent: "Raw JSON Kernel Runner (fid-guide-wasm \u00b7 D0 Local WASM)" }),
        el("div", { className: "wb-util-group" }, [
          el("button", {
            type: "button",
            className: "wb-btn primary",
            id: "wb-runner-exec",
            textContent: "Run in WASM",
            onclick: runRawJson,
          }),
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            id: "wb-runner-sync",
            textContent: "Load Active Tab Request",
            onclick: () => {
              const latest = latestByTab[ctx.getActiveTabId()];
              if (latest && latest.reqJson) {
                runnerTa.value = latest.reqJson;
                runnerDirty = false;
              }
            },
          }),
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            id: "wb-runner-format",
            textContent: "Format JSON",
            onclick: () => {
              try {
                runnerTa.value = JSON.stringify(JSON.parse(runnerTa.value), null, 2);
              } catch (_) { /* keep current text for user to fix */ }
            },
          }),
          runnerDlBtn,
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: "Close",
            onclick: () => toggleDrawer(runnerDrawer, runnerToggleBtn, false),
          }),
        ]),
      ]),
      runnerTa,
      runnerVerdict,
      runnerPre
    );

    // ---------------------------------------------------------------- 4. Session History & Replay Tray
    const historyDrawer = el("section", {
      className: "wb-drawer",
      id: "wb-history-drawer",
      "aria-label": "RAM-local session history",
    });
    historyDrawer.hidden = true;
    const historyTableWrap = el("div", { className: "tbl", id: "wb-history-table" });

    function renderHistory() {
      historyToggleBtn.textContent = "History (" + history.length + ")";
      historyTableWrap.textContent = "";
      if (!history.length) {
        historyTableWrap.appendChild(el("p", { className: "muted", textContent: "No kernel calls recorded yet in this session." }));
        return;
      }
      const tb = el("tbody");
      for (const h of history) {
        const loadBtn = el("button", {
          type: "button",
          className: "wb-mini-btn",
          textContent: "Load in Runner",
          onclick: () => {
            runnerTa.value = h.reqJson;
            runnerDirty = true;
            toggleDrawer(runnerDrawer, runnerToggleBtn, true);
            runRawJson();
          },
        });
        const jumpBtn = el("button", {
          type: "button",
          className: "wb-mini-btn",
          textContent: "Open #" + h.tabId,
          onclick: () => ctx.activate(h.tabId, false),
        });
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: "#" + h.seq }),
          el("td", { className: "mono", textContent: "#" + h.tabId }),
          el("td", { className: "mono", textContent: h.op }),
          el("td", {}, [el("span", { className: h.ok ? "pill ok" : "pill red", textContent: h.ok ? "OK" : "ERR" })]),
          el("td", { className: "n", textContent: h.ms.toFixed(1) + " ms" }),
          el("td", { className: "mono", textContent: h.digest ? h.digest.slice(0, 18) + "\u2026" : "\u2014" }),
          el("td", {}, [el("div", { className: "wb-util-group" }, [loadBtn, jumpBtn])]),
        ]));
      }
      historyTableWrap.appendChild(el("table", {}, [
        el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Run" }),
          el("th", { textContent: "Tab" }),
          el("th", { textContent: "Operation" }),
          el("th", { textContent: "Status" }),
          el("th", { textContent: "Time" }),
          el("th", { textContent: "D0 Digest" }),
          el("th", { textContent: "Replay" }),
        ])]),
        tb,
      ]));
    }

    historyDrawer.append(
      el("div", { className: "wb-drawer-head" }, [
        el("strong", { textContent: "Session History (RAM-Only \u00b7 0 B Uploaded \u00b7 Last " + MAX_HISTORY + " Runs)" }),
        el("div", { className: "wb-util-group" }, [
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            id: "wb-history-clear",
            textContent: "Clear History",
            onclick: () => {
              history.length = 0;
              renderHistory();
            },
          }),
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: "Close",
            onclick: () => toggleDrawer(historyDrawer, historyToggleBtn, false),
          }),
        ]),
      ]),
      historyTableWrap
    );

    // ---------------------------------------------------------------- 5. Ctrl+K Command Palette Modal
    const cmdkWrap = el("div", { className: "wb-modal-wrap", id: "wb-cmdk-modal" });
    cmdkWrap.hidden = true;
    const cmdkInput = el("input", {
      type: "search",
      id: "wb-cmdk-input",
      className: "wb-cmdk-input",
      placeholder: "Search 44 Workbench tools, 10 Field Guide chapters, 38 glossary terms, or site pages...",
      autocomplete: "off",
      role: "combobox",
      "aria-autocomplete": "list",
      "aria-expanded": "true",
      "aria-controls": "wb-cmdk-list",
      "aria-label": "Search Workbench tools, Field Guide chapters, glossary terms, and site pages",
    });
    const cmdkList = el("ul", { className: "wb-cmdk-list", id: "wb-cmdk-list", role: "listbox", "aria-label": "Matching tools and site pages" });
    const cmdkEmpty = el("p", { className: "muted", id: "wb-cmdk-empty", textContent: "No matching tools, chapters, or pages found." });
    cmdkEmpty.hidden = true;
    const cmdkCount = el("span", { className: "wb-cat-lbl", id: "wb-cmdk-count", textContent: "" });
    let cmdkResults = [];
    let cmdkSelIdx = 0;

    function buildSearchPool() {
      const items = [];
      for (const tm of ctx.getTabsMeta()) {
        const op = extractOpFromCli(ctx.getCliSnippet(tm.id));
        const cat = categoryNameForTab(tm.id);
        items.push({
          kind: "tab",
          tabId: tm.id,
          title: tm.label,
          meta: "#" + tm.id + " \u00b7 " + cat + (op ? " \u00b7 " + op : ""),
          haystack: (tm.label + " " + tm.id + " " + cat + " " + op).toLowerCase(),
        });
      }
      for (const ex of extraSearchEntries) {
        const shown = ex.displayUrl || ex.url;
        items.push({
          kind: "url",
          url: ex.url,
          title: ex.title,
          meta: (ex.kind || "Page") + " \u00b7 " + shown,
          haystack: (ex.title + " " + (ex.keywords || "") + " " + (ex.kind || "") + " " + shown).toLowerCase(),
        });
      }
      return items;
    }

    function renderCmdkList() {
      const q = (cmdkInput.value || "").trim().toLowerCase();
      const tokens = q ? q.split(/\s+/).filter(Boolean) : [];
      const pool = buildSearchPool();
      const scored = [];
      for (const item of pool) {
        if (!tokens.every((tok) => item.haystack.includes(tok))) continue;
        let score = 10;
        if (q) {
          if (item.tabId && item.tabId === q) score = 0;
          else if (item.tabId && item.tabId.startsWith(q)) score = 1;
          else if (item.title.toLowerCase().includes(q)) score = 2;
          else score = 5;
        }
        scored.push({ score, item });
      }
      scored.sort((a, b) => a.score - b.score);
      cmdkResults = scored.map((s) => s.item);
      cmdkSelIdx = Math.min(cmdkSelIdx, Math.max(0, cmdkResults.length - 1));
      cmdkCount.textContent = cmdkResults.length + " match" + (cmdkResults.length === 1 ? "" : "es");
      cmdkList.textContent = "";
      if (!cmdkResults.length) {
        cmdkInput.removeAttribute("aria-activedescendant");
        cmdkInput.setAttribute("aria-expanded", "false");
        cmdkList.hidden = true;
        cmdkEmpty.hidden = false;
        return;
      }
      cmdkList.hidden = false;
      cmdkEmpty.hidden = true;
      cmdkInput.setAttribute("aria-expanded", "true");
      cmdkResults.forEach((item, idx) => {
        const optId = "wb-cmdk-opt-" + idx;
        const active = idx === cmdkSelIdx;
        const btn = el("button", {
          type: "button",
          className: "wb-cmdk-item" + (active ? " active" : ""),
          id: optId,
          role: "option",
          tabindex: "-1",
          "aria-selected": active ? "true" : "false",
          onclick: () => chooseCmdkItem(item),
        }, [
          el("strong", { textContent: item.title }),
          el("span", { className: "wb-cmdk-meta", textContent: item.meta }),
        ]);
        cmdkList.appendChild(el("li", { role: "none" }, [btn]));
      });
      cmdkInput.setAttribute("aria-activedescendant", "wb-cmdk-opt-" + cmdkSelIdx);
      const activeEl = document.getElementById("wb-cmdk-opt-" + cmdkSelIdx);
      if (activeEl && typeof activeEl.scrollIntoView === "function") {
        activeEl.scrollIntoView({ block: "nearest" });
      }
    }

    function chooseCmdkItem(item) {
      closeModals();
      if (!item) return;
      if (item.kind === "tab") {
        ctx.activate(item.tabId, false);
      } else if (item.kind === "url" && isSafeRelativeUrl(item.url)) {
        window.location.href = item.url;
      }
    }

    cmdkInput.addEventListener("input", () => {
      cmdkSelIdx = 0;
      renderCmdkList();
    });
    cmdkInput.addEventListener("keydown", (ev) => {
      if (ev.key === "ArrowDown") {
        ev.preventDefault();
        if (cmdkResults.length) {
          cmdkSelIdx = (cmdkSelIdx + 1) % cmdkResults.length;
          renderCmdkList();
        }
      } else if (ev.key === "ArrowUp") {
        ev.preventDefault();
        if (cmdkResults.length) {
          cmdkSelIdx = (cmdkSelIdx - 1 + cmdkResults.length) % cmdkResults.length;
          renderCmdkList();
        }
      } else if (ev.key === "Enter") {
        ev.preventDefault();
        if (cmdkResults[cmdkSelIdx]) chooseCmdkItem(cmdkResults[cmdkSelIdx]);
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        closeModals();
      }
    });

    const cmdkDialog = el("div", { className: "wb-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "wb-cmdk-title" }, [
      el("div", { className: "wb-drawer-head" }, [
        el("strong", { id: "wb-cmdk-title", textContent: "Command Palette (44 Tools + Site Index)" }),
        el("div", { className: "wb-util-group" }, [
          cmdkCount,
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            "aria-label": "Close command palette",
            textContent: "Esc",
            onclick: () => closeModals(),
          }),
        ]),
      ]),
      cmdkInput,
      cmdkList,
      cmdkEmpty,
      el("p", { className: "muted", textContent: "Use Up/Down arrows and Enter to jump, or Esc to close." }),
    ]);

    cmdkWrap.append(
      el("div", { className: "wb-modal-bg", onclick: () => closeModals() }),
      cmdkDialog
    );

    // ---------------------------------------------------------------- 6. "?" Keyboard Shortcuts Modal
    const helpWrap = el("div", { className: "wb-modal-wrap", id: "wb-help-modal" });
    helpWrap.hidden = true;
    const helpCloseBtn = el("button", { type: "button", className: "wb-mini-btn", id: "wb-help-close", textContent: "Close (Esc)", onclick: () => closeModals() });
    const shortcuts = [
      ["Ctrl+K / Cmd+K or /", "Open Command Palette to search 44 tools, Field Guide chapters, glossary & pages"],
      ["?", "Show this keyboard shortcuts legend"],
      ["ArrowLeft / ArrowRight", "Switch between visible discipline tabs (when tab focused)"],
      ["Home / End", "Jump to first or last visible tab (when tab focused)"],
      ["Esc", "Close active modal dialog"],
      ["Drag / Wheel (3D stage)", "Orbit and zoom interactive 3D metrology viewports"],
    ];
    const helpRows = el("tbody");
    for (const [keys, desc] of shortcuts) {
      helpRows.appendChild(el("tr", {}, [
        el("td", {}, [el("kbd", { className: "wb-kbd", textContent: keys })]),
        el("td", { textContent: desc }),
      ]));
    }
    const helpDialog = el("div", { className: "wb-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "wb-help-title" }, [
      el("div", { className: "wb-drawer-head" }, [
        el("strong", { id: "wb-help-title", textContent: "Workbench Keyboard Shortcuts" }),
        helpCloseBtn,
      ]),
      el("div", { className: "tbl" }, [
        el("table", {}, [
          el("thead", {}, [el("tr", {}, [
            el("th", { textContent: "Shortcut" }),
            el("th", { textContent: "Action" }),
          ])]),
          helpRows,
        ]),
      ]),
    ]);
    helpWrap.append(
      el("div", { className: "wb-modal-bg", onclick: () => closeModals() }),
      helpDialog
    );

    function openCmdk() {
      if (activeModal === "cmdk") return;
      if (!activeModal) savedFocus = document.activeElement;
      helpWrap.hidden = true;
      cmdkWrap.hidden = false;
      activeModal = "cmdk";
      cmdkInput.value = "";
      cmdkSelIdx = 0;
      renderCmdkList();
      cmdkInput.focus();
    }

    function openHelp() {
      if (activeModal === "help") return;
      if (!activeModal) savedFocus = document.activeElement;
      cmdkWrap.hidden = true;
      helpWrap.hidden = false;
      activeModal = "help";
      helpCloseBtn.focus();
    }

    function closeModals() {
      cmdkWrap.hidden = true;
      helpWrap.hidden = true;
      activeModal = null;
      if (savedFocus && typeof savedFocus.focus === "function" && savedFocus.isConnected) {
        savedFocus.focus();
      }
      savedFocus = null;
    }

    document.addEventListener("keydown", (ev) => {
      if (typeof ev.key !== "string") return;
      if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === "k") {
        ev.preventDefault();
        if (activeModal === "cmdk") closeModals();
        else openCmdk();
        return;
      }
      if (ev.key === "Escape" && activeModal) {
        ev.preventDefault();
        closeModals();
        return;
      }
      if (ev.key === "Tab" && activeModal) {
        const dialog = activeModal === "cmdk" ? cmdkDialog : helpDialog;
        const focusables = getFocusableElements(dialog);
        if (focusables.length) {
          const first = focusables[0];
          const last = focusables[focusables.length - 1];
          if (ev.shiftKey && (document.activeElement === first || !dialog.contains(document.activeElement))) {
            ev.preventDefault();
            last.focus();
          } else if (!ev.shiftKey && (document.activeElement === last || !dialog.contains(document.activeElement))) {
            ev.preventDefault();
            first.focus();
          }
        }
        return;
      }
      if (isEditableTarget(ev.target)) return;
      if (ev.key === "/" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        ev.preventDefault();
        openCmdk();
      } else if (ev.key === "?" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        ev.preventDefault();
        if (activeModal === "help") closeModals();
        else openHelp();
      }
    });

    // ---------------------------------------------------------------- Wire DOM + Kernel Telemetry
    if (ctx.catBar && ctx.catBar.parentNode) {
      ctx.catBar.parentNode.insertBefore(utilBar, ctx.catBar);
    } else {
      ctx.root.prepend(utilBar);
    }
    const drawerHost = ctx.labHost || ctx.root;
    drawerHost.append(diffDrawer, runnerDrawer, historyDrawer);
    ctx.root.append(cmdkWrap, helpWrap);
    wb.openCommandPalette = openCmdk;
    wb.openShortcutsHelp = openHelp;
    wb.setTheme = setTheme;
    wb.getActiveTheme = () => activeTheme;

    onKernelCall((ev) => {
      historySeq += 1;
      const op = ev.req && ev.req.op ? String(ev.req.op) : "unknown";
      const reqJson = snapshotJson(ev.req);
      const rec = {
        seq: historySeq,
        tabId: ev.tabId || ctx.getActiveTabId(),
        op,
        ok: Boolean(ev.out && ev.out.ok),
        ms: (ev.out && typeof ev.out.ms === "number") ? ev.out.ms : 0,
        digest: (ev.out && ev.out.digest) || "",
        reqJson,
        out: ev.out,
        source: ev.source || "tab",
      };
      if (rec.source === "tab") {
        latestByTab[rec.tabId] = rec;
        if (!runnerDirty && reqJson) {
          runnerTa.value = reqJson;
        }
      }
      history.unshift(rec);
      if (history.length > MAX_HISTORY) history.length = MAX_HISTORY;
      renderHistory();
      if (pinnedSnap && rec.tabId === pinnedSnap.tabId && rec.source === "tab") {
        renderDiff();
      }
    });

    ctx.onActivate((tabId) => {
      const latest = latestByTab[tabId];
      if (!runnerDirty && latest && latest.reqJson) {
        runnerTa.value = latest.reqJson;
      }
      if (pinnedSnap) renderDiff();
    });

    renderHistory();
  });
})();
