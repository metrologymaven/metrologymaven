/* Metrology Maven Executable Field Guide — zero-dependency same-origin WASI host & SVG labs.
 * Runs the real pure-Rust `fid-guide-wasm.wasm` (wasm32-wasip1) directly in the browser.
 * Zero third-party origins (REQ-OUTR.SITE-007); also exportable to Node.js for CI verification.
 */
(function () {
  "use strict";

  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8");

  const WASI_IMPORT_NAMES = [
    "args_sizes_get", "args_get", "environ_sizes_get", "environ_get",
    "clock_time_get", "random_get", "fd_read", "fd_write", "fd_close",
    "fd_seek", "fd_fdstat_get", "fd_filestat_get", "fd_prestat_get",
    "fd_prestat_dir_name", "path_open", "proc_exit",
  ];
  const wasmPools = new WeakMap();
  const WASM_POOL_TARGET = 12;

  async function spawnPooledInstance(wasmModule) {
    let active = null;
    const proxy = {};
    for (const fn of WASI_IMPORT_NAMES) {
      proxy[fn] = (...args) => (active ? active[fn](...args) : 52);
    }
    const instance = await WebAssembly.instantiate(wasmModule, { wasi_snapshot_preview1: proxy });
    return { instance, setActive: (w) => { active = w; } };
  }

  function topUpWasmPool(wasmModule, target) {
    let ps = wasmPools.get(wasmModule);
    if (!ps) {
      ps = { ready: [], inflight: 0, lastError: null };
      wasmPools.set(wasmModule, ps);
    }
    const goal = target || WASM_POOL_TARGET;
    const pending = [];
    while (ps.ready.length + ps.inflight < goal) {
      ps.inflight += 1;
      const p = spawnPooledInstance(wasmModule)
        .then((entry) => {
          ps.lastError = null;
          ps.ready.push(entry);
        })
        .catch((err) => {
          ps.lastError = err;
        })
        .finally(() => { ps.inflight -= 1; });
      pending.push(p);
    }
    return Promise.all(pending).then(() => {
      if (ps.ready.length === 0 && ps.lastError) {
        throw ps.lastError;
      }
      return ps.ready.length;
    });
  }

  /**
   * Executes one JSON request object against a compiled WebAssembly.Module of fid-guide-wasm
   * using a minimal, memory-bounded wasi_snapshot_preview1 host (REQ-OUTR.DOCS.GUIDE.SITE-003).
   */
  function runKernelWasm(wasmModule, requestObj) {
    const stdinBytes = encoder.encode(JSON.stringify(requestObj));
    let stdinOffset = 0;
    const stdoutChunks = [];
    let exitCode = 0;
    let memRef = null;

    class ProcExit extends Error {
      constructor(code) {
        super("proc_exit:" + code);
        this.code = code;
      }
    }

    const view = () => new DataView(memRef.buffer);
    const u8 = () => new Uint8Array(memRef.buffer);

    const wasi = {
      args_sizes_get(argcPtr, argvBufSizePtr) {
        const dv = view();
        dv.setUint32(argcPtr, 0, true);
        dv.setUint32(argvBufSizePtr, 0, true);
        return 0;
      },
      args_get() {
        return 0;
      },
      environ_sizes_get(countPtr, bufSizePtr) {
        const dv = view();
        dv.setUint32(countPtr, 0, true);
        dv.setUint32(bufSizePtr, 0, true);
        return 0;
      },
      environ_get() {
        return 0;
      },
      clock_time_get(_id, _prec, timePtr) {
        const dv = view();
        dv.setBigUint64(timePtr, 0n, true);
        return 0;
      },
      random_get(bufPtr, bufLen) {
        // Deterministic zero fill: KNP-1 algorithms never draw from OS randomness.
        u8().fill(0, bufPtr, bufPtr + bufLen);
        return 0;
      },
      fd_read(fd, iovsPtr, iovsLen, nreadPtr) {
        if (fd !== 0) return 8; // EBADF
        const dv = view();
        const bytes = u8();
        let total = 0;
        for (let i = 0; i < iovsLen; i++) {
          const bufPtr = dv.getUint32(iovsPtr + i * 8, true);
          const bufLen = dv.getUint32(iovsPtr + i * 8 + 4, true);
          const avail = stdinBytes.length - stdinOffset;
          if (avail <= 0) break;
          const take = Math.min(bufLen, avail);
          bytes.set(stdinBytes.subarray(stdinOffset, stdinOffset + take), bufPtr);
          stdinOffset += take;
          total += take;
        }
        dv.setUint32(nreadPtr, total, true);
        return 0;
      },
      fd_write(fd, iovsPtr, iovsLen, nwrittenPtr) {
        if (fd !== 1 && fd !== 2) return 8; // EBADF
        const dv = view();
        const bytes = u8();
        let total = 0;
        for (let i = 0; i < iovsLen; i++) {
          const bufPtr = dv.getUint32(iovsPtr + i * 8, true);
          const bufLen = dv.getUint32(iovsPtr + i * 8 + 4, true);
          if (fd === 1 && bufLen > 0) {
            stdoutChunks.push(bytes.slice(bufPtr, bufPtr + bufLen));
          }
          total += bufLen;
        }
        dv.setUint32(nwrittenPtr, total, true);
        return 0;
      },
      fd_close() { return 8; },
      fd_seek() { return 8; },
      fd_fdstat_get() { return 8; },
      fd_filestat_get() { return 8; },
      fd_prestat_get() { return 8; },
      fd_prestat_dir_name() { return 8; },
      path_open() { return 52; },
      proc_exit(code) {
        exitCode = code;
        throw new ProcExit(code);
      },
    };

    let instance;
    let releaseActive = null;
    const ps = wasmPools.get(wasmModule);
    const pooled = ps && ps.ready.length > 0 ? ps.ready.pop() : null;
    if (pooled) {
      pooled.setActive(wasi);
      instance = pooled.instance;
      releaseActive = () => pooled.setActive(null);
      topUpWasmPool(wasmModule, WASM_POOL_TARGET).catch(() => {});
    } else {
      if (ps) topUpWasmPool(wasmModule, WASM_POOL_TARGET).catch(() => {});
      try {
        instance = new WebAssembly.Instance(wasmModule, { wasi_snapshot_preview1: wasi });
      } catch (err) {
        const cause = ps && ps.lastError ? ps.lastError : err;
        return {
          exitCode: 3,
          raw: "",
          response: { ok: false, code: "wasm_instantiate", message: String(cause && cause.message ? cause.message : cause) },
        };
      }
    }
    memRef = instance.exports.memory;
    try {
      instance.exports._start();
    } catch (err) {
      if (!(err instanceof ProcExit)) {
        return {
          exitCode: 3,
          raw: "",
          response: { ok: false, code: "wasm_trap", message: String(err && err.message ? err.message : err) },
        };
      }
    } finally {
      if (releaseActive) releaseActive();
    }

    const totalLen = stdoutChunks.reduce((acc, c) => acc + c.length, 0);
    const merged = new Uint8Array(totalLen);
    let pos = 0;
    for (const c of stdoutChunks) {
      merged.set(c, pos);
      pos += c.length;
    }
    const text = decoder.decode(merged);
    if (!text.trim()) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        response: { ok: false, code: "wasm_empty_output", message: "WASM module exited with empty stdout" },
      };
    }
    try {
      return { exitCode, raw: text, response: JSON.parse(text) };
    } catch (err) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        response: { ok: false, code: "wasm_invalid_json", message: String(err && err.message ? err.message : err) },
      };
    }
  }

  /**
   * Resolves only when `bytes` hash to `expected` ("sha256:" + 64 lowercase hex), the digest
   * build.py wrote into `data-wasm-sha256`. Rejects on a mismatch, a malformed or missing
   * expected digest, or when Web Crypto is unavailable: the module is never run unchecked.
   */
  async function verifyWasmDigest(bytes, expected) {
    if (typeof expected !== "string" || !/^sha256:[0-9a-f]{64}$/.test(expected)) {
      throw new Error("no expected WASM digest on the page");
    }
    const subtle = typeof crypto !== "undefined" && crypto.subtle ? crypto.subtle : null;
    if (!subtle) throw new Error("Web Crypto unavailable, cannot check the WASM digest");
    const hash = new Uint8Array(await subtle.digest("SHA-256", bytes));
    let hex = "";
    for (const b of hash) hex += b.toString(16).padStart(2, "0");
    const got = "sha256:" + hex;
    if (got !== expected) throw new Error("WASM digest mismatch: got " + got + ", page expects " + expected);
    return got;
  }

  // Export for Node.js CI verification (OUTR.DOCS.GUIDE.SITE AC-4).
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { runKernelWasm, topUpWasmPool, verifyWasmDigest };
    return;
  }

  // ---------------------------------------------------------------- Browser UI
  const SVG_NS = "http://www.w3.org/2000/svg";
  function el(tag, attrs, children) {
    const node = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (k === "className") node.className = v;
        else if (k === "textContent") node.textContent = v;
        else if (k.startsWith("on") && typeof v === "function") node.addEventListener(k.slice(2), v);
        else node.setAttribute(k, String(v));
      }
    }
    if (children) {
      for (const ch of children) {
        if (ch == null) continue;
        node.appendChild(typeof ch === "string" ? document.createTextNode(ch) : ch);
      }
    }
    return node;
  }

  function sel(tag, attrs, text) {
    const node = document.createElementNS(SVG_NS, tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
    }
    if (text != null) node.textContent = text;
    return node;
  }

  function fmt(n, digits) {
    if (typeof n !== "number" || !Number.isFinite(n)) return "—";
    return n.toFixed(digits == null ? 4 : digits);
  }

  function renderKV(container, rows, digest, modeNote) {
    container.textContent = "";
    const dl = el("div", { className: "lab-kv" });
    for (const [k, v, cls] of rows) {
      const card = el("div", { className: "kv-item" + (cls ? " " + cls : "") }, [
        el("span", { className: "kv-k", textContent: k }),
        el("strong", { className: "kv-v mono", textContent: v }),
      ]);
      dl.appendChild(card);
    }
    container.appendChild(dl);
    if (digest) {
      container.appendChild(
        el("p", { className: "lab-digest mono" }, [
          el("span", { className: "muted", textContent: (modeNote || "kernel") + " digest: " }),
          digest,
        ])
      );
    }
  }

  /**
   * Creates or returns a persistent <svg> inside `wrap` with an inner `<g data-layer>` so
   * pointer capture on the outer `<svg>` stays intact across rapid redraws while dragging.
   */
  function ensurePersistentSvg(wrap, key, W, H, ariaLabel, onPointer) {
    let svg = wrap.querySelector(`svg[data-svg-key="${key}"]`);
    if (!svg) {
      wrap.textContent = "";
      svg = sel("svg", {
        viewBox: `0 0 ${W} ${H}`,
        class: "lab-svg",
        role: "img",
        "aria-label": ariaLabel,
        "data-svg-key": key,
      });
      const layer = sel("g", { "data-layer": "1" });
      svg.appendChild(layer);
      wrap.appendChild(svg);
      let dragIdx = -1;
      const svgCoords = (ev) => {
        const rect = svg.getBoundingClientRect();
        return [
          ((ev.clientX - rect.left) / Math.max(rect.width, 1)) * (svg._W || W),
          ((ev.clientY - rect.top) / Math.max(rect.height, 1)) * (svg._H || H),
        ];
      };
      svg.addEventListener("pointerdown", (ev) => {
        if (!svg._onPointer) return;
        const target = ev.target;
        if (!target || !target.hasAttribute || !target.hasAttribute("data-drag-idx")) return;
        dragIdx = Number(target.getAttribute("data-drag-idx"));
        if (!Number.isInteger(dragIdx) || dragIdx < 0) return;
        ev.preventDefault();
        if (svg.setPointerCapture) svg.setPointerCapture(ev.pointerId);
      });
      svg.addEventListener("pointermove", (ev) => {
        if (dragIdx < 0 || !svg._onPointer) return;
        ev.preventDefault();
        const [sx, sy] = svgCoords(ev);
        svg._onPointer(dragIdx, sx, sy);
      });
      const endDrag = () => {
        dragIdx = -1;
      };
      svg.addEventListener("pointerup", endDrag);
      svg.addEventListener("pointercancel", endDrag);
      svg.addEventListener("lostpointercapture", endDrag);
    }
    svg._W = W;
    svg._H = H;
    svg.setAttribute("viewBox", `0 0 ${W} ${H}`);
    svg.setAttribute("aria-label", ariaLabel);
    svg._onPointer = onPointer || null;
    svg.setAttribute("class", onPointer ? "lab-svg has-drag" : "lab-svg");
    const layer = svg.querySelector("g[data-layer]");
    layer.textContent = "";
    return { svg, layer };
  }

  function initFieldMapFilter() {
    const filterRoot = document.querySelector("[data-field-map-filter]");
    if (!filterRoot) return;
    const cards = Array.from(document.querySelectorAll("[data-pillar-tier]"));
    const buttons = Array.from(filterRoot.querySelectorAll("button[data-tier]"));
    buttons.forEach((btn) => {
      btn.addEventListener("click", () => {
        const want = btn.getAttribute("data-tier");
        buttons.forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
        cards.forEach((card) => {
          const show = want === "all" || card.getAttribute("data-pillar-tier") === want;
          card.hidden = !show;
        });
      });
    });
  }

  async function initLab() {
    initFieldMapFilter();
    const host = document.getElementById("guide-lab-root");
    const dataEl = document.getElementById("guide-topic-data");
    if (!host || !dataEl) return;

    const topic = JSON.parse(dataEl.textContent);
    const kind = host.getAttribute("data-widget-kind");
    if (!kind || kind === "field-map-explorer") return;

    const wasmUrl = host.getAttribute("data-wasm-url");
    const wasmSha256 = host.getAttribute("data-wasm-sha256");
    const statusEl = document.getElementById("guide-wasm-status");
    let wasmModule = null;

    if (wasmUrl && typeof WebAssembly !== "undefined") {
      try {
        if (statusEl) statusEl.textContent = "Loading pure-Rust WASM kernel…";
        const resp = await fetch(wasmUrl);
        if (!resp.ok) throw new Error("HTTP " + resp.status);
        const bytes = await resp.arrayBuffer();
        // Check the bytes against the digest the page was built with before compiling them.
        await verifyWasmDigest(bytes, wasmSha256);
        const compiled = await WebAssembly.compile(bytes);
        await topUpWasmPool(compiled, WASM_POOL_TARGET);
        // One probe run before going live: a module that compiles but cannot be instantiated or run
        // here leaves the static presets in place instead of an empty lab under a "live" pill.
        const probe = runKernelWasm(compiled, { op: "canon.digest", params: { json_a: "{}" } });
        if (!probe.response || !probe.response.ok) {
          throw new Error("probe run failed: " + (probe.response ? probe.response.code : "no response"));
        }
        wasmModule = compiled;
        if (statusEl) {
          statusEl.textContent = "Live WASM kernel active (fid-guide-wasm · wasm32-wasip1 · D0 bit-exact)";
          statusEl.className = "pill ok";
        }
      } catch (err) {
        if (statusEl) {
          statusEl.textContent = "Static kernel-verified presets (WASM module unavailable: " + err.message + ")";
          statusEl.className = "pill spec";
        }
      }
    } else if (statusEl) {
      statusEl.textContent = "Static kernel-verified presets (build fid-guide-wasm for live sandbox)";
      statusEl.className = "pill spec";
    }

    function evaluate(req, fallbackPreset) {
      if (wasmModule) {
        const out = runKernelWasm(wasmModule, req);
        if (!out.response.ok) {
          return { ok: false, error: out.response.code + ": " + out.response.message, live: true };
        }
        return { ok: true, result: out.response.result, digest: out.response.result_digest, live: true };
      }
      if (fallbackPreset) {
        return { ok: true, result: fallbackPreset.expected_result, digest: fallbackPreset.expected_digest, live: false };
      }
      return { ok: false, error: "Live WASM kernel required for custom edits", live: false };
    }

    const presets = (topic.lab && topic.lab.presets) || [];
    if (kind === "fit-lab") mountFitLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "gdt-zone-lab") mountGdtLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "unc-lab") mountUncLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "decision-lab") mountDecisionLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "canon-lab") mountCanonLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "alignment-lab") mountAlignmentLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "scanning-lab") mountScanningLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "spc-msa-lab") mountSpcMsaLab(host, presets, evaluate, !!wasmModule);
    else if (kind === "trust-lab") mountTrustLab(host, presets, evaluate, !!wasmModule);
  }

  // ---------------------------------------------------------------- Fit Lab
  function mountFitLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let pts2d = JSON.parse(JSON.stringify(presets[0].request.params.points));
    let excludeOutlier = presets[0].request.params.exclude_index != null;
    let planeVariant = "external_minimax";

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    function renderPresetButtons() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (idx === activeIdx ? " active" : ""),
            textContent: p.label,
            onclick() {
              activeIdx = idx;
              if (p.op === "fit.circle2d") {
                pts2d = JSON.parse(JSON.stringify(p.request.params.points));
                excludeOutlier = p.request.params.exclude_index != null;
              } else if (p.op === "fit.plane_datum") {
                planeVariant = p.request.params.variant || "external_minimax";
              }
              renderPresetButtons();
              buildControls();
              update();
            },
          })
        );
      });
    }

    function buildControls() {
      const preset = presets[activeIdx];
      controls.textContent = "";
      if (preset.op === "fit.circle2d") {
        const chk = el("input", { type: "checkbox" });
        chk.checked = excludeOutlier;
        chk.disabled = !isLive;
        chk.addEventListener("change", () => {
          excludeOutlier = chk.checked;
          update();
        });
        controls.append(
          el("label", { className: "lab-check" }, [chk, " Compute impact disclosure excluding last point"]),
          el("button", {
            type: "button",
            className: "lab-btn",
            textContent: "Reset points",
            onclick() {
              pts2d = JSON.parse(JSON.stringify(preset.request.params.points));
              update();
            },
          })
        );
      } else if (preset.op === "fit.plane_datum") {
        const selEl = el("select", { className: "lab-select" }, [
          el("option", { value: "external_minimax", textContent: "External Minimax (ISO 5459)" }),
          el("option", { value: "constrained_l1", textContent: "Constrained L1" }),
        ]);
        selEl.value = planeVariant;
        selEl.disabled = !isLive;
        selEl.addEventListener("change", () => {
          planeVariant = selEl.value;
          update();
        });
        controls.append(el("label", {}, ["Tangential variant: ", selEl]));
      }
    }

    function update() {
      const preset = presets[activeIdx];
      note.textContent = preset.description;

      if (preset.op === "fit.circle2d") {
        const req = { op: "fit.circle2d", params: { unit: "mm", points: pts2d } };
        if (excludeOutlier && pts2d.length > 3) req.params.exclude_index = pts2d.length - 1;
        const out = evaluate(req, preset);
        if (!out.ok) {
          readouts.textContent = out.error;
          svgWrap.textContent = "";
          return;
        }
        const r = out.result;
        drawCircleSvg(svgWrap, pts2d, r, isLive, (idx, nx, ny) => {
          pts2d[idx] = [Number(nx.toFixed(4)), Number(ny.toFixed(4))];
          update();
        });
        const rows = [
          ["Algorithm", r.algorithm_id],
          ["LSQ Diameter", fmt(r.diameter, 5) + " mm"],
          ["Centre (X, Y)", "(" + fmt(r.center_x, 4) + ", " + fmt(r.center_y, 4) + ") mm"],
          ["Residual RMS", fmt(r.rms, 5) + " mm"],
          ["Roundness PV (max-min)", fmt(r.roundness_pv, 5) + " mm"],
        ];
        if (r.without_outlier) {
          rows.push(["Clean Diameter (w/o outlier)", fmt(r.without_outlier.diameter, 5) + " mm", "ok"]);
          rows.push(["Outlier Diameter Shift", fmt(r.without_outlier.diameter_delta, 5) + " mm", "warn"]);
          rows.push(["Centre Shift", fmt(r.without_outlier.center_shift, 5) + " mm", "warn"]);
        }
        renderKV(readouts, rows, out.digest, out.live ? "WASM fid-fit" : "Verified preset");
      } else if (preset.op === "fit.plane_datum") {
        const req = {
          op: "fit.plane_datum",
          params: { unit: "mm", variant: planeVariant, points: preset.request.params.points },
        };
        const out = evaluate(req, preset);
        if (!out.ok) {
          readouts.textContent = out.error;
          svgWrap.textContent = "";
          return;
        }
        const r = out.result;
        drawPlaneSvg(svgWrap, preset.request.params.points, r);
        renderKV(
          readouts,
          [
            ["LSQ Flatness Span", fmt(r.least_squares.flatness_span, 5) + " mm"],
            ["LSQ RMS", fmt(r.least_squares.rms, 5) + " mm"],
            ["Tangential Objective", fmt(r.tangential.objective, 5) + " mm", "ok"],
            ["Contact Vertex Indices", "[" + r.tangential.contacts.join(", ") + "]"],
            ["LSQ vs. Tangential Tilt", fmt(r.tilt_mrad, 4) + " mrad", "warn"],
            ["Rocking Detected", r.tangential.rocking ? "Yes (" + r.tangential.rock_candidates + ")" : "No (unique)"],
            ["Interpretation (D-045)", r.interpretation_status, "warn"],
          ],
          out.digest,
          out.live ? "WASM fid-fit" : "Verified preset"
        );
      } else if (preset.op === "fit.cylinder_mcc") {
        const out = evaluate(preset.request, preset);
        if (!out.ok) {
          readouts.textContent = out.error;
          svgWrap.textContent = "";
          return;
        }
        const r = out.result;
        drawCylSvg(svgWrap, preset.request.params.points, r);
        renderKV(
          readouts,
          [
            ["Gaussian LSQ Diameter", fmt(r.least_squares.diameter, 5) + " mm"],
            ["MCC Mating Envelope Ø", fmt(r.minimum_circumscribed.diameter, 5) + " mm", "ok"],
            ["Envelope Excess (MCC - LSQ)", "+" + fmt(r.diameter_envelope_excess, 5) + " mm", "warn"],
            ["MCC Active Contacts", "[" + r.minimum_circumscribed.contacts.join(", ") + "]"],
            ["LSQ Residual RMS", fmt(r.least_squares.rms, 5) + " mm"],
            ["Interpretation (D-045)", r.interpretation_status, "warn"],
          ],
          out.digest,
          out.live ? "WASM fid-fit" : "Verified preset"
        );
      }
    }

    renderPresetButtons();
    buildControls();
    update();
  }

  function drawCircleSvg(wrap, pts, res, draggable, onDrag) {
    const W = 360, H = 360, CX = W / 2, CY = H / 2, S = 12.5;
    const handler = draggable
      ? (idx, sx, sy) => {
          const mx = Math.max(-13, Math.min(13, (sx - CX) / S));
          const my = Math.max(-13, Math.min(13, (CY - sy) / S));
          onDrag(idx, mx, my);
        }
      : null;
    const { layer } = ensurePersistentSvg(wrap, "fit-circle2d", W, H, "2D circle fit canvas", handler);

    layer.appendChild(sel("line", { x1: 12, y1: CY, x2: W - 12, y2: CY, class: "svg-axis" }));
    layer.appendChild(sel("line", { x1: CX, y1: 12, x2: CX, y2: H - 12, class: "svg-axis" }));

    const toPx = (x, y) => [CX + x * S, CY - y * S];

    if (res.without_outlier) {
      const [cx2, cy2] = toPx(res.without_outlier.center_x, res.without_outlier.center_y);
      layer.appendChild(sel("circle", { cx: cx2, cy: cy2, r: res.without_outlier.radius * S, class: "svg-clean" }));
    }

    const [cx, cy] = toPx(res.center_x, res.center_y);
    layer.appendChild(sel("circle", { cx, cy, r: res.radius * S, class: "svg-fit" }));
    layer.appendChild(sel("line", { x1: cx - 5, y1: cy, x2: cx + 5, y2: cy, class: "svg-center" }));
    layer.appendChild(sel("line", { x1: cx, y1: cy - 5, x2: cx, y2: cy + 5, class: "svg-center" }));

    pts.forEach((p, idx) => {
      const [px, py] = toPx(p[0], p[1]);
      const isEx = res.without_outlier && res.without_outlier.excluded_index === idx;
      const attrs = {
        cx: px,
        cy: py,
        r: isEx ? 7 : 6,
        class: (isEx ? "svg-pt outlier" : "svg-pt") + (draggable ? " draggable" : ""),
      };
      if (draggable) attrs["data-drag-idx"] = String(idx);
      layer.appendChild(sel("circle", attrs));
      layer.appendChild(sel("text", { x: px + 8, y: py - 6, class: "svg-lbl" }, String(idx)));
    });

    layer.appendChild(
      sel("text", { x: 10, y: H - 10, class: "svg-cap" }, draggable ? "Drag points to re-solve live in WASM" : "Static kernel preview")
    );
  }

  function drawPlaneSvg(wrap, pts, res) {
    const W = 360, H = 300;
    const { layer } = ensurePersistentSvg(wrap, "fit-plane", W, H, "Tangential datum plane contacts", null);
    const contacts = new Set(res.tangential.contacts);
    const pad = 42;
    const mapX = (x) => pad + (x / 40) * (W - 2 * pad);
    const mapY = (y) => H - pad - (y / 40) * (H - 2 * pad);

    layer.appendChild(sel("rect", { x: pad, y: pad, width: W - 2 * pad, height: H - 2 * pad, class: "svg-zone" }));
    if (res.tangential.contacts.length >= 3) {
      const cpts = res.tangential.contacts.slice(0, 3).map((idx) => `${mapX(pts[idx][0])},${mapY(pts[idx][1])}`).join(" ");
      layer.appendChild(sel("polygon", { points: cpts, class: "svg-hull" }));
    }
    pts.forEach((p, idx) => {
      const cx = mapX(p[0]), cy = mapY(p[1]);
      const isC = contacts.has(idx);
      layer.appendChild(sel("circle", { cx, cy, r: isC ? 8 : 5.5, class: isC ? "svg-pt outlier" : "svg-pt" }));
      layer.appendChild(sel("text", { x: cx + 9, y: cy - 6, class: "svg-lbl" }, `#${idx} z=${p[2]}`));
    });
    layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, "Red vertices = KKT-verified tangential datum contacts"));
  }

  function drawCylSvg(wrap, pts, res) {
    const W = 360, H = 320, CX = W / 2, CY = H / 2, R0 = 10.0, BASE = 95, AMP = 1400;
    const { layer } = ensurePersistentSvg(wrap, "fit-cyl", W, H, "Exaggerated radial cylinder comparison", null);
    const rLs = res.least_squares.diameter / 2;
    const rMc = res.minimum_circumscribed.diameter / 2;
    layer.appendChild(sel("circle", { cx: CX, cy: CY, r: BASE + (rMc - R0) * AMP, class: "svg-clean" }));
    layer.appendChild(sel("circle", { cx: CX, cy: CY, r: BASE + (rLs - R0) * AMP, class: "svg-fit" }));
    const contacts = new Set(res.minimum_circumscribed.contacts);
    pts.slice(0, 8).forEach((p, idx) => {
      const ang = Math.atan2(p[1], p[0]);
      const rad = Math.hypot(p[0], p[1]);
      const pr = BASE + (rad - R0) * AMP;
      const isC = contacts.has(idx) || contacts.has(idx + 8) || contacts.has(idx + 16);
      layer.appendChild(sel("circle", { cx: CX + pr * Math.cos(ang), cy: CY - pr * Math.sin(ang), r: isC ? 6.5 : 4.5, class: isC ? "svg-pt outlier" : "svg-pt" }));
    });
    layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, "Radial form exaggerated 1400x: green = MCC mating envelope, blue = LSQ"));
  }

  // ---------------------------------------------------------------- GD&T Lab
  function mountGdtLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let tolVal = presets[0].request.params.tolerance;
    let pts = JSON.parse(JSON.stringify(presets[0].request.params.points));
    let devs = presets[0].request.params.deviations ? presets[0].request.params.deviations.slice() : null;
    let currentScale = 1000;

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    // Build persistent controls ONCE (never rebuilt on slider input).
    const slider = el("input", { type: "range", min: "0.02", max: "0.30", step: "0.005", value: String(tolVal) });
    slider.disabled = !isLive;
    const valSpan = el("span", { className: "mono", textContent: fmt(tolVal, 3) + " mm" });
    slider.addEventListener("input", () => {
      tolVal = Number(slider.value);
      valSpan.textContent = fmt(tolVal, 3) + " mm";
      update();
    });
    const resetBtn = el("button", {
      type: "button",
      className: "lab-btn",
      textContent: "Reset points",
      onclick() {
        const p = presets[activeIdx];
        tolVal = p.request.params.tolerance;
        pts = JSON.parse(JSON.stringify(p.request.params.points));
        devs = p.request.params.deviations ? p.request.params.deviations.slice() : null;
        slider.value = String(tolVal);
        valSpan.textContent = fmt(tolVal, 3) + " mm";
        update();
      },
    });
    controls.append(
      el("label", { className: "lab-slider" }, ["Tolerance zone callout: ", slider, " ", valSpan]),
      resetBtn
    );

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (idx === activeIdx ? " active" : ""),
            textContent: p.label,
            onclick() {
              activeIdx = idx;
              tolVal = p.request.params.tolerance;
              pts = JSON.parse(JSON.stringify(p.request.params.points));
              devs = p.request.params.deviations ? p.request.params.deviations.slice() : null;
              slider.value = String(tolVal);
              valSpan.textContent = fmt(tolVal, 3) + " mm";
              renderBar();
              update();
            },
          })
        );
      });
    }

    function update() {
      const preset = presets[activeIdx];
      note.textContent = preset.description;

      const req = JSON.parse(JSON.stringify(preset.request));
      req.params.tolerance = tolVal;
      req.params.points = pts;
      if (devs) req.params.deviations = devs;

      const out = evaluate(req, preset);
      if (!out.ok) {
        readouts.textContent = out.error;
        svgWrap.textContent = "";
        return;
      }
      const r = out.result;
      currentScale = 95 / Math.max(r.tolerance, 0.12);
      drawZoneSvg(svgWrap, req.params, r, currentScale, isLive, (idx, sx, sy) => {
        const W = 360, H = 300, CX = W / 2, CY = H / 2;
        if (r.shape === "cylinder" || r.shape === "circle" || r.shape === "sphere") {
          const nx = Math.max(-0.2, Math.min(0.2, (sx - CX) / currentScale));
          const ny = Math.max(-0.2, Math.min(0.2, (CY - sy) / currentScale));
          pts[idx][0] = Number(nx.toFixed(5));
          pts[idx][1] = Number(ny.toFixed(5));
        } else {
          const shift = req.params.disposition_shift || 0;
          const nv = Math.max(-0.25, Math.min(0.25, shift + (CY - sy) / currentScale));
          if (r.shape === "offset" && devs) devs[idx] = Number(nv.toFixed(5));
          else pts[idx][2] = Number(nv.toFixed(5));
        }
        update();
      });
      renderKV(
        readouts,
        [
          ["Zone Shape", r.shape],
          ["Dialect Context", r.dialect],
          ["Full Zone Usage", fmt(r.usage_size, 5) + " mm", r.contains ? "ok" : "bad"],
          ["Callout Limit", fmt(r.tolerance, 4) + " mm"],
          ["Utilization", fmt(r.utilization_pct, 1) + "%", r.contains ? "ok" : "bad"],
          ["Driving Point Index", "#" + r.driving_index, "warn"],
          ["Containment Verdict", r.contains ? "INSIDE ZONE" : "EXCEEDS ZONE", r.contains ? "ok" : "bad"],
          ["Interpretation (D-045)", r.interpretation_status, "warn"],
        ],
        out.digest,
        out.live ? "WASM fid-gps" : "Verified preset"
      );
    }

    renderBar();
    update();
  }

  function drawZoneSvg(wrap, params, res, scale, draggable, onDrag) {
    const W = 360, H = 300, CX = W / 2, CY = H / 2;
    const { layer } = ensurePersistentSvg(
      wrap,
      "gdt-zone",
      W,
      H,
      "GD&T tolerance zone visualization",
      draggable ? onDrag : null
    );
    layer.appendChild(sel("line", { x1: 16, y1: CY, x2: W - 16, y2: CY, class: "svg-axis" }));
    layer.appendChild(sel("line", { x1: CX, y1: 16, x2: CX, y2: H - 16, class: "svg-axis" }));

    if (res.shape === "cylinder" || res.shape === "circle" || res.shape === "sphere") {
      layer.appendChild(sel("circle", { cx: CX, cy: CY, r: (res.tolerance / 2) * scale, class: "svg-zone" }));
      layer.appendChild(sel("circle", { cx: CX, cy: CY, r: (res.usage_size / 2) * scale, class: res.contains ? "svg-clean" : "svg-bad" }));
      params.points.forEach((p, idx) => {
        const px = CX + p[0] * scale;
        const py = CY - p[1] * scale;
        const drv = idx === res.driving_index;
        const attrs = {
          cx: px,
          cy: py,
          r: drv ? 7 : 5.5,
          class: (drv ? "svg-pt outlier" : "svg-pt") + (draggable ? " draggable" : ""),
        };
        if (draggable) attrs["data-drag-idx"] = String(idx);
        layer.appendChild(sel("circle", attrs));
        layer.appendChild(sel("text", { x: px + 8, y: py - 5, class: "svg-lbl" }, `#${idx}`));
      });
    } else {
      const vals = res.shape === "offset" ? params.deviations : params.points.map((p) => p[2]);
      const shift = params.disposition_shift || 0;
      const yOf = (v) => CY - (v - shift) * scale;
      const halfH = (res.tolerance / 2) * scale;
      layer.appendChild(sel("rect", { x: 30, y: CY - halfH, width: W - 60, height: 2 * halfH, class: "svg-zone" }));
      vals.forEach((v, idx) => {
        const px = 55 + (idx / Math.max(1, vals.length - 1)) * (W - 110);
        const py = yOf(v);
        const drv = idx === res.driving_index;
        const attrs = {
          cx: px,
          cy: py,
          r: drv ? 7 : 5.5,
          class: (drv ? "svg-pt outlier" : "svg-pt") + (draggable ? " draggable" : ""),
        };
        if (draggable) attrs["data-drag-idx"] = String(idx);
        layer.appendChild(sel("circle", attrs));
        layer.appendChild(sel("text", { x: px + 8, y: py - 5, class: "svg-lbl" }, `#${idx}`));
      });
    }
    const hint = draggable ? "Drag points · Red = driving point (#" + res.driving_index + ")" : "Red = driving point (#" + res.driving_index + ")";
    layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, hint));
  }

  // ---------------------------------------------------------------- Uncertainty Lab
  function mountUncLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let trials = presets[0].request.params.trials;
    let s1 = 1.5;

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    // Persistent controls built once.
    const sl = el("input", { type: "range", min: "0.5", max: "12.0", step: "0.5", value: String(s1) });
    sl.disabled = !isLive;
    const sp = el("span", { className: "mono", textContent: fmt(s1, 1) + " um" });
    sl.addEventListener("input", () => {
      s1 = Number(sl.value);
      sp.textContent = fmt(s1, 1) + " um";
      update();
    });
    const trSel = el("select", { className: "lab-select" }, [
      el("option", { value: "4000", textContent: "4,000 trials" }),
      el("option", { value: "8000", textContent: "8,000 trials" }),
      el("option", { value: "16000", textContent: "16,000 trials" }),
    ]);
    trSel.value = String(trials);
    trSel.disabled = !isLive;
    trSel.addEventListener("change", () => {
      trials = Number(trSel.value);
      update();
    });
    controls.append(
      el("label", { className: "lab-slider" }, ["Primary input scale: ", sl, " ", sp]),
      el("label", {}, ["MC trials: ", trSel])
    );

    function syncControls(p) {
      trials = p.request.params.trials;
      const i0 = p.request.params.inputs[0];
      s1 = Number(((i0.sigma != null ? i0.sigma : i0.half_width) * 1e6).toFixed(6));
      sl.value = String(s1);
      sp.textContent = fmt(s1, 1) + " um";
      trSel.value = String(trials);
    }

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (idx === activeIdx ? " active" : ""),
            textContent: p.label,
            onclick() {
              activeIdx = idx;
              syncControls(p);
              renderBar();
              update();
            },
          })
        );
      });
    }

    function update() {
      const preset = presets[activeIdx];
      note.textContent = preset.description;

      const req = JSON.parse(JSON.stringify(preset.request));
      req.params.trials = trials;
      const scaled = Number((s1 * 1e-6).toFixed(9));
      if (req.params.inputs[0].sigma != null) req.params.inputs[0].sigma = scaled;
      else req.params.inputs[0].half_width = scaled;

      const out = evaluate(req, preset);
      if (!out.ok) {
        readouts.textContent = out.error;
        svgWrap.textContent = "";
        return;
      }
      const r = out.result;
      drawHistSvg(svgWrap, r);
      renderKV(
        readouts,
        [
          ["Model", r.model + " (" + r.trials + " trials)"],
          ["LPU Standard u_c", fmt(r.lpu_u_std * 1e6, 3) + " um"],
          ["MCM Standard u", fmt(r.mcm_u_std * 1e6, 3) + " um"],
          ["LPU 95% Interval", "[" + fmt(r.lpu_low * 1e3, 5) + ", " + fmt(r.lpu_high * 1e3, 5) + "] mm"],
          ["MCM 95% Interval", "[" + fmt(r.mcm_sym_low * 1e3, 5) + ", " + fmt(r.mcm_sym_high * 1e3, 5) + "] mm"],
          r.mc_validation === "not_run"
            ? ["JCGM 101 LPU Check", "NOT RUN (LPU gives zero uncertainty)", "warn"]
            : ["JCGM 101 LPU Check", r.lpu_check_passed ? "PASS (LPU adequate)" : "FAIL (use Monte Carlo)", r.lpu_check_passed ? "ok" : "bad"],
          ["Evidence Class", r.evidence_class + (r.statement_method ? " · " + r.statement_method + " statement" : "")],
        ],
        out.digest,
        out.live ? "WASM fid-kunc" : "Verified preset"
      );
    }

    syncControls(presets[0]);
    renderBar();
    update();
  }

  function drawHistSvg(wrap, r) {
    const W = 380, H = 260, padL = 24, padR = 16, padT = 24, padB = 34;
    const { layer } = ensurePersistentSvg(wrap, "unc-hist", W, H, "Monte Carlo distribution histogram", null);
    const bins = r.histogram || [];
    if (!bins.length) return;
    const lo = Math.min(bins[0].low, r.lpu_low);
    const hi = Math.max(bins[bins.length - 1].high, r.lpu_high);
    const span = Math.max(hi - lo, 1e-12);
    const maxC = Math.max(...bins.map((b) => b.count), 1);
    const xOf = (v) => padL + ((v - lo) / span) * (W - padL - padR);
    const chartH = H - padT - padB;

    bins.forEach((b) => {
      const x1 = xOf(b.low);
      const x2 = xOf(b.high);
      const bh = (b.count / maxC) * chartH;
      layer.appendChild(sel("rect", { x: x1, y: padT + chartH - bh, width: Math.max(1, x2 - x1 - 1), height: bh, class: "svg-bar" }));
    });
    [r.lpu_low, r.lpu_high].forEach((v) => {
      layer.appendChild(sel("line", { x1: xOf(v), y1: padT, x2: xOf(v), y2: padT + chartH, class: "svg-lpu" }));
    });
    [r.mcm_sym_low, r.mcm_sym_high].forEach((v) => {
      layer.appendChild(sel("line", { x1: xOf(v), y1: padT, x2: xOf(v), y2: padT + chartH, class: "svg-mcm" }));
    });
    layer.appendChild(sel("text", { x: padL, y: H - 10, class: "svg-cap" }, "Dashed blue = LPU 95% · Solid red = Monte Carlo 95%"));
  }

  // ---------------------------------------------------------------- Decision Lab
  function mountDecisionLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let valMm = 10.045;
    let uUm = 5.0;
    let ruleRef = "dr:simple-acceptance@1";
    let uec0 = false;

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    // Build persistent controls ONCE so range sliders never abort mid-slide.
    const slY = el("input", { type: "range", min: "9.930", max: "10.070", step: "0.001", value: String(valMm) });
    slY.disabled = !isLive;
    const spY = el("span", { className: "mono", textContent: fmt(valMm, 3) + " mm" });
    slY.addEventListener("input", () => {
      valMm = Number(slY.value);
      spY.textContent = fmt(valMm, 3) + " mm";
      update();
    });

    const slU = el("input", { type: "range", min: "1", max: "15", step: "0.5", value: String(uUm) });
    slU.disabled = !isLive;
    const spU = el("span", { className: "mono", textContent: fmt(uUm, 1) + " um" });
    slU.addEventListener("input", () => {
      uUm = Number(slU.value);
      spU.textContent = fmt(uUm, 1) + " um";
      update();
    });

    const rSel = el("select", { className: "lab-select" }, [
      el("option", { value: "dr:simple-acceptance@1", textContent: "Simple acceptance (shared risk)" }),
      el("option", { value: "dr:iso14253-1:2017/default@1", textContent: "ISO 14253-1 default (p_min = 0.95)" }),
      el("option", { value: "dr:guard-band(r=1)@1", textContent: "Guard band r = 1.0 (strict)" }),
      el("option", { value: "dr:guard-band(r=0.5)@1", textContent: "Guard band r = 0.5" }),
      el("option", { value: "dr:as-reported-by-source@1", textContent: "Label only (transcription)" }),
    ]);
    rSel.disabled = !isLive;
    rSel.addEventListener("change", () => {
      ruleRef = rSel.value;
      update();
    });

    const chk0 = el("input", { type: "checkbox" });
    chk0.disabled = !isLive;
    chk0.addEventListener("change", () => {
      uec0 = chk0.checked;
      slU.disabled = !isLive || uec0;
      update();
    });

    controls.append(
      el("label", { className: "lab-slider" }, ["Measured y: ", slY, " ", spY]),
      el("label", { className: "lab-slider" }, ["u_std: ", slU, " ", spU]),
      el("label", {}, ["Rule: ", rSel]),
      el("label", { className: "lab-check" }, [chk0, " UEC-0 (missing U)"])
    );

    function syncFromPreset(p) {
      valMm = Number((p.request.params.value * 1e3).toFixed(6));
      uUm = Number(((p.request.params.u_std || 0.000005) * 1e6).toFixed(6));
      ruleRef = p.request.params.rule_ref;
      uec0 = !!p.request.params.uec0;
      slY.value = String(valMm);
      spY.textContent = fmt(valMm, 3) + " mm";
      slU.value = String(uUm);
      spU.textContent = fmt(uUm, 1) + " um";
      slU.disabled = !isLive || uec0;
      rSel.value = ruleRef;
      chk0.checked = uec0;
    }

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (idx === activeIdx ? " active" : ""),
            textContent: p.label,
            onclick() {
              activeIdx = idx;
              syncFromPreset(p);
              renderBar();
              update();
            },
          })
        );
      });
    }

    function update() {
      const preset = presets[activeIdx];
      note.textContent = preset.description;

      const req = {
        op: "dec.evaluate",
        params: {
          value: Number((valMm * 1e-3).toFixed(9)),
          lsl: "0.009950",
          usl: "0.010050",
          rule_ref: ruleRef,
          uec0,
          prior_mu: 0.01,
          prior_sigma: 0.000018,
        },
      };
      if (!uec0) {
        req.params.u_std = Number((uUm * 1e-6).toFixed(9));
        req.params.k = 2.0;
      }

      const out = evaluate(req, preset);
      if (!out.ok) {
        readouts.textContent = out.error;
        svgWrap.textContent = "";
        return;
      }
      const r = out.result;
      drawDecisionSvg(svgWrap, r);
      // Global risks use a Normal model with an assumed process prior. They are shown only with a
      // decided outcome, and the model and prior are named in the row label.
      const decided = typeof r.outcome === "string" && !r.outcome.startsWith("NOT_DECIDABLE");
      const globalLabel = (who) => `Global ${who} Risk (Normal model, assumed prior N(10.000 mm, 0.018 mm))`;
      const globalRisk = (v) =>
        !decided ? "not shown (outcome is NOT_DECIDABLE)" : v != null ? fmt(v * 100, 3) + "%" : "—";
      const cls = r.outcome === "CONFORMS" ? "ok" : r.outcome === "NONCONFORMS" ? "bad" : "warn";
      const rows = [
        ["Outcome", r.outcome, cls],
        ["Rule", r.rule_ref],
        ["Evidence Class", r.evidence_class],
        [
          "Conformance Prob. p",
          r.p_conformance != null
            ? fmt(r.p_conformance * 100, 2) + "%"
            : r.mc_validation === "not_run"
              ? r.evidence_class === "UEC-0"
                ? "not computed (no uncertainty statement)"
                : "not computed (no Monte Carlo check backs this LPU statement)"
              : "—",
        ],
        ["Specific Consumer Risk", r.specific_consumer_risk != null ? fmt(r.specific_consumer_risk * 100, 2) + "%" : "—"],
        ["Specific Producer Risk", r.specific_producer_risk != null ? fmt(r.specific_producer_risk * 100, 2) + "%" : "—"],
        [globalLabel("Consumer"), globalRisk(r.global_consumer_risk)],
        [globalLabel("Producer"), globalRisk(r.global_producer_risk)],
        ["Flags", r.flags && r.flags.length ? r.flags.join(", ") : "none"],
        ["Interpretation (D-045)", r.interpretation_status, "warn"],
      ];
      renderKV(readouts, rows, out.digest, out.live ? "WASM fid-kdec" : "Verified preset");
    }

    syncFromPreset(presets[0]);
    renderBar();
    update();
  }

  function drawDecisionSvg(wrap, r) {
    const W = 380, H = 250, padL = 22, padR = 22, baseY = 195;
    const { layer } = ensurePersistentSvg(wrap, "dec-curve", W, H, "Tolerance band and expanded uncertainty interval", null);
    const lo = 9.92, hi = 10.08;
    const xOf = (mm) => padL + ((mm - lo) / (hi - lo)) * (W - padL - padR);
    const lsl = Number(r.lsl) * 1e3, usl = Number(r.usl) * 1e3, y = r.value * 1e3;

    layer.appendChild(sel("rect", { x: xOf(lsl), y: 26, width: xOf(usl) - xOf(lsl), height: baseY - 26, class: "svg-zone" }));
    // The acceptance zone is drawn only with a decided outcome: next to NOT_DECIDABLE a green zone
    // would read as a pass or fail region the kernel did not decide. (The p_min rule derives its zone
    // from a Normal model; simple acceptance and guard band use the rule limits themselves.)
    const decided = typeof r.outcome === "string" && !r.outcome.startsWith("NOT_DECIDABLE");
    const zoneOk = r.acceptance_low != null && r.acceptance_high != null && r.acceptance_high > r.acceptance_low;
    const hasZone = decided && zoneOk;
    if (hasZone) {
      layer.appendChild(
        sel("rect", {
          x: xOf(r.acceptance_low * 1e3),
          y: 26,
          width: xOf(r.acceptance_high * 1e3) - xOf(r.acceptance_low * 1e3),
          height: baseY - 26,
          class: "svg-accept",
        })
      );
    }
    layer.appendChild(sel("line", { x1: xOf(lsl), y1: 20, x2: xOf(lsl), y2: baseY, class: "svg-mcm" }));
    layer.appendChild(sel("line", { x1: xOf(usl), y1: 20, x2: xOf(usl), y2: baseY, class: "svg-mcm" }));
    layer.appendChild(sel("text", { x: xOf(lsl) - 12, y: baseY + 15, class: "svg-lbl" }, "LSL"));
    layer.appendChild(sel("text", { x: xOf(usl) - 12, y: baseY + 15, class: "svg-lbl" }, "USL"));

    // Measured value marker. No PDF is ever drawn: fid-kdec does not assume a distribution
    // (mc_validation is "not_run" for dec.evaluate), so the lab shows only what the kernel
    // returned: the expanded interval [y - U, y + U] when U is present.
    layer.appendChild(sel("line", { x1: xOf(y), y1: 35, x2: xOf(y), y2: baseY, class: "svg-center" }));
    if (r.expanded_u != null && r.evidence_class !== "UEC-0") {
      const uMm = r.expanded_u * 1e3;
      const x0 = xOf(Math.max(lo, y - uMm)), x1 = xOf(Math.min(hi, y + uMm)), by = 90;
      layer.appendChild(sel("line", { x1: x0, y1: by, x2: x1, y2: by, class: "svg-fit" }));
      // An end cap is drawn only where that end of the interval is on the axis, never at a clamped position.
      if (y - uMm >= lo) layer.appendChild(sel("line", { x1: x0, y1: by - 8, x2: x0, y2: by + 8, class: "svg-fit" }));
      if (y + uMm <= hi) layer.appendChild(sel("line", { x1: x1, y1: by - 8, x2: x1, y2: by + 8, class: "svg-fit" }));
      layer.appendChild(sel("text", { x: x0, y: by - 12, class: "svg-lbl" }, "y \u00b1 U"));
      const zoneCap = hasZone ? "Green = acceptance zone (rule limits) \u00b7 " : "";
      const capText = zoneCap + "Red = [LSL, USL] \u00b7 Bracket = [y - U, y + U] (no PDF drawn)";
      layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, capText));
    } else if (r.evidence_class === "UEC-0") {
      layer.appendChild(sel("text", { x: 76, y: 112, class: "svg-lbl" }, "UEC-0: uncertainty missing (no PDF fabricated)"));
      layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, "Red = [LSL, USL] \u00b7 Vertical line = y (UEC-0 -> NOT_DECIDABLE)"));
    } else {
      layer.appendChild(sel("text", { x: 76, y: 112, class: "svg-lbl" }, `${r.evidence_class}: no uncertainty interval evaluated`));
      layer.appendChild(sel("text", { x: 10, y: H - 10, class: "svg-cap" }, `Red = [LSL, USL] \u00b7 Vertical line = y (${r.outcome})`));
    }
  }

  // ---------------------------------------------------------------- Canon Lab
  function mountCanonLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    const bar = el("div", { className: "lab-bar" });
    const taA = el("textarea", { className: "lab-ta mono", rows: "4", "aria-label": "JSON Document A" });
    const taB = el("textarea", { className: "lab-ta mono", rows: "4", "aria-label": "JSON Document B (optional)" });
    taA.readOnly = !isLive;
    taB.readOnly = !isLive;
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });

    const editors = el("div", { className: "two" }, [
      el("div", { className: "col" }, [el("h3", { textContent: "Document A" }), taA]),
      el("div", { className: "col" }, [el("h3", { textContent: "Document B (leave blank for single-doc hash)" }), taB]),
    ]);
    host.append(bar, editors, readouts, note);

    function loadPreset(idx) {
      activeIdx = idx;
      const p = presets[idx];
      taA.value = p.request.params.json_a;
      taB.value = p.request.params.json_b || "";
      renderBar();
      update();
    }

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (idx === activeIdx ? " active" : ""),
            textContent: p.label,
            onclick: () => loadPreset(idx),
          })
        );
      });
    }

    function update() {
      const preset = presets[activeIdx];
      note.textContent = preset.description;
      const params = { json_a: taA.value };
      if (taB.value.trim() !== "") params.json_b = taB.value;
      const req = { op: "canon.digest", params };
      const out = evaluate(req, preset);
      if (!out.ok) {
        renderKV(readouts, [["Parse Status", out.error, "bad"]], null);
        return;
      }
      const r = out.result;
      const verdictCls = r.replay_verdict === "IDENTICAL" ? "ok" : r.replay_verdict === "DIVERGENT" ? "bad" : "p";
      const rows = [
        ["Replay Verdict", r.replay_verdict || "SINGLE DOCUMENT", verdictCls],
        ["Canonical A (" + r.byte_length_a + " B)", r.canonical_a],
        ["SHA-256 Digest A", r.digest_a],
      ];
      if (r.canonical_b != null) {
        rows.push(["Canonical B (" + (r.byte_length_b || 0) + " B)", r.canonical_b]);
        rows.push(["SHA-256 Digest B", r.digest_b]);
      }
      renderKV(readouts, rows, out.digest, out.live ? "WASM fid-canon" : "Verified preset");
    }

    taA.addEventListener("input", update);
    taB.addEventListener("input", update);
    loadPreset(0);
  }

  // ---------------------------------------------------------------- Shared Horizontal Metric Bars SVG (Wave 12)
  function drawMetricBarsSvg(wrap, key, title, bars, ariaLabel) {
    const W = 400;
    const rowH = 38;
    const H = Math.max(150, 44 + bars.length * rowH + 22);
    const { layer } = ensurePersistentSvg(wrap, key, W, H, ariaLabel, null);
    layer.appendChild(sel("text", { x: 10, y: 18, class: "svg-lbl" }, title));
    let maxV = 1e-6;
    for (const b of bars) {
      if (typeof b.value === "number" && Number.isFinite(b.value) && Math.abs(b.value) > maxV) {
        maxV = Math.abs(b.value);
      }
    }
    const barX = 128;
    const barMaxW = 160;
    bars.forEach((b, idx) => {
      const y = 36 + idx * rowH;
      const val = typeof b.value === "number" && Number.isFinite(b.value) ? Math.abs(b.value) : 0;
      const w = Math.max(4, (val / maxV) * barMaxW);
      const cls = b.tone === "ok" ? "svg-accept" : b.tone === "bad" ? "svg-hull" : "svg-bar";
      layer.appendChild(sel("text", { x: 10, y: y + 15, class: "svg-cap" }, b.label));
      layer.appendChild(sel("rect", { x: barX, y: y + 2, width: w.toFixed(1), height: 20, class: cls }));
      layer.appendChild(sel("text", { x: W - 8, y: y + 16, "text-anchor": "end", class: "svg-lbl" }, b.text));
    });
  }

  function showStaticHint(controls) {
    controls.appendChild(el("span", { className: "muted", textContent: "Compile fid-guide-wasm to adjust parameters live." }));
  }

  // ---------------------------------------------------------------- Alignment Lab (Chapter 07)
  function mountAlignmentLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let padWear = 35;
    let icpMetric = "point_to_plane";

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(el("button", {
          type: "button",
          className: "lab-btn" + (idx === activeIdx ? " active" : ""),
          "aria-pressed": idx === activeIdx ? "true" : "false",
          textContent: p.label,
          onclick() {
            activeIdx = idx;
            if (p.op === "workbench.align_methods") {
              padWear = p.request.params.pad_wear_um != null ? Number(p.request.params.pad_wear_um) : 35;
            } else if (p.op === "workbench.scan_compare") {
              icpMetric = p.request.params.metric != null ? String(p.request.params.metric) : "point_to_plane";
            }
            renderBar();
            renderControls();
            update();
          },
        }));
      });
    }

    function renderControls() {
      controls.textContent = "";
      const p = presets[activeIdx];
      if (!isLive) { showStaticHint(controls); return; }
      if (p.op === "workbench.align_methods") {
        const lbl = el("span", { className: "mono", textContent: padWear + " um" });
        const inp = el("input", { type: "range", min: "0", max: "150", step: "5", value: String(padWear), "aria-label": "Datum pad wear in micrometres" });
        inp.addEventListener("input", () => { padWear = Number(inp.value); lbl.textContent = padWear + " um"; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Datum pad wear: ", inp, lbl]));
      } else if (p.op === "workbench.scan_compare") {
        const selEl = el("select", { className: "lab-select", "aria-label": "ICP objective metric" }, [
          el("option", { value: "point_to_plane", textContent: "Point-to-Plane SE(3) ICP" }),
          el("option", { value: "point_to_point", textContent: "Point-to-Point SE(3) ICP" }),
        ]);
        selEl.value = icpMetric;
        selEl.addEventListener("change", () => { icpMetric = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["ICP metric: ", selEl]));
      }
    }

    const METHOD_NAMES = { rps321: "3-2-1 Datum", pairs: "Kabsch SVD", rps_vec: "Iterative RPS" };

    function update() {
      const p = presets[activeIdx];
      note.textContent = p.description;
      const req = JSON.parse(JSON.stringify(p.request));
      if (p.op === "workbench.align_methods") req.params.pad_wear_um = padWear;
      else if (p.op === "workbench.scan_compare") req.params.metric = icpMetric;

      const out = evaluate(req, p);
      if (!out.ok) { svgWrap.textContent = ""; renderKV(readouts, [["Status", out.error, "bad"]], null); return; }
      const r = out.result;
      if (p.op === "workbench.align_methods") {
        const methods = r.methods || [];
        const bars = methods.map((m) => ({
          label: METHOD_NAMES[m.id] || String(m.label || m.id).slice(0, 16),
          value: Number(m.rms_3d_um || 0),
          text: fmt(m.rms_3d_um, 1) + " um",
          tone: Number(m.rms_3d_um || 0) < 25 ? "ok" : "bad",
        }));
        drawMetricBarsSvg(svgWrap, "align-bars", "3D Residual RMS by Alignment Method (um)", bars, "Alignment residual comparison chart");
        const kvs = [["Before Alignment RMS", fmt(r.rms_before_um, 1) + " um"]];
        for (const m of methods) {
          const lockedStr = m.locked_dir_rms_um != null ? " · Locked-Axis " + fmt(m.locked_dir_rms_um, 2) + " um" : "";
          kvs.push([m.label, "3D RMS " + fmt(m.rms_3d_um, 2) + " um" + lockedStr, Number(m.rms_3d_um) < 25 ? "ok" : "warn"]);
        }
        renderKV(readouts, kvs, out.digest, out.live ? "WASM fid-align-solve" : "Preset");
      } else {
        const bRms = Number((r.before_stats && r.before_stats.rms_um) || 0);
        const aRms = Number((r.after_stats && r.after_stats.rms_um) || 0);
        drawMetricBarsSvg(svgWrap, "icp-bars", "SE(3) ICP Scan-to-CAD RMS Reduction (um)", [
          { label: "Before ICP", value: bRms, text: fmt(bRms, 1) + " um", tone: "bad" },
          { label: "After ICP", value: aRms, text: fmt(aRms, 2) + " um", tone: "ok" },
        ], "Before and after ICP RMS chart");
        renderKV(readouts, [
          ["ICP Convergence", (r.icp && r.icp.converged ? "CONVERGED" : "STOPPED") + " (" + ((r.icp && r.icp.iterations) || 0) + " iters)", r.icp && r.icp.converged ? "ok" : "warn"],
          ["Before / After RMS", fmt(bRms, 1) + " um -> " + fmt(aRms, 2) + " um", "ok"],
          ["In-Tolerance Hits", fmt(r.after_stats && r.after_stats.in_tol_pct, 1) + "% (tol +/-" + fmt(r.tol_um, 0) + " um)"],
          ["Point Count", String(r.point_count || 0)],
        ], out.digest, out.live ? "WASM fid-scan-cmp" : "Preset");
      }
    }

    renderBar();
    renderControls();
    update();
  }

  // ---------------------------------------------------------------- Scanning Lab (Chapter 08)
  function mountScanningLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let meshPreset = "defective_bracket";
    let burrMm = 0.18;
    let regPreset = "three_view_connected";

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(el("button", {
          type: "button",
          className: "lab-btn" + (idx === activeIdx ? " active" : ""),
          "aria-pressed": idx === activeIdx ? "true" : "false",
          textContent: p.label,
          onclick() {
            activeIdx = idx;
            if (p.op === "workbench.mesh_inspect") meshPreset = p.request.params.preset;
            else if (p.op === "workbench.edge_analyze") burrMm = p.request.params.burr_mm != null ? Number(p.request.params.burr_mm) : 0.18;
            else if (p.op === "workbench.cloud_register") regPreset = p.request.params.preset;
            renderBar();
            renderControls();
            update();
          },
        }));
      });
    }

    function renderControls() {
      controls.textContent = "";
      const p = presets[activeIdx];
      if (!isLive) { showStaticHint(controls); return; }
      if (p.op === "workbench.mesh_inspect") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Mesh fixture preset" }, [
          el("option", { value: "defective_bracket", textContent: "Defective Bracket (open hole & non-manifold)" }),
          el("option", { value: "stepped_housing", textContent: "Stepped Housing (watertight closed shell)" }),
          el("option", { value: "flange_ring", textContent: "Flange Ring (genus-1 torus topology)" }),
        ]);
        selEl.value = meshPreset;
        selEl.addEventListener("change", () => { meshPreset = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Mesh preset: ", selEl]));
      } else if (p.op === "workbench.edge_analyze") {
        const lbl = el("span", { className: "mono", textContent: burrMm.toFixed(2) + " mm" });
        const inp = el("input", { type: "range", min: "0", max: "0.35", step: "0.01", value: String(burrMm), "aria-label": "Burr height in millimetres" });
        inp.addEventListener("input", () => { burrMm = Number(inp.value); lbl.textContent = burrMm.toFixed(2) + " mm"; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Machined burr height: ", inp, lbl]));
      } else if (p.op === "workbench.cloud_register") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Multi-scan graph scenario" }, [
          el("option", { value: "three_view_connected", textContent: "3-View Connected Calibration Artifact" }),
          el("option", { value: "four_view_loop", textContent: "4-View Closed Loop Closure" }),
          el("option", { value: "disconnected_scan", textContent: "Disconnected Island (Fail-Closed)" }),
        ]);
        selEl.value = regPreset;
        selEl.addEventListener("change", () => { regPreset = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Scan graph: ", selEl]));
      }
    }

    function update() {
      const p = presets[activeIdx];
      note.textContent = p.description;
      const req = JSON.parse(JSON.stringify(p.request));
      if (p.op === "workbench.mesh_inspect") req.params.preset = meshPreset;
      else if (p.op === "workbench.edge_analyze") req.params.burr_mm = burrMm;
      else if (p.op === "workbench.cloud_register") req.params.preset = regPreset;

      const out = evaluate(req, p);
      if (!out.ok) { svgWrap.textContent = ""; renderKV(readouts, [["Status", out.error, "bad"]], null); return; }
      const r = out.result;
      if (p.op === "workbench.mesh_inspect") {
        const q = r.quality || {};
        drawMetricBarsSvg(svgWrap, "mesh-bars", "Mesh Topology Counts (edges / faces)", [
          { label: "Triangles", value: Number(q.triangles || 0), text: String(q.triangles || 0), tone: "ok" },
          { label: "Boundary Edges", value: Number(q.boundary_edges || 0), text: String(q.boundary_edges || 0), tone: q.boundary_edges ? "bad" : "ok" },
          { label: "Non-Manifold", value: Number(q.nonmanifold_edges || 0), text: String(q.nonmanifold_edges || 0), tone: q.nonmanifold_edges ? "bad" : "ok" },
          { label: "Degenerate", value: Number(q.degenerate || 0), text: String(q.degenerate || 0), tone: q.degenerate ? "bad" : "ok" },
        ], "Mesh topology counts");
        renderKV(readouts, [
          ["Watertight", q.watertight ? "YES (closed manifold)" : "NO (defects found)", q.watertight ? "ok" : "bad"],
          ["Triangles / Vertices", String(q.triangles || 0) + " / " + String(q.vertices || 0)],
          ["Boundary Loops / Non-Manifold", String(q.boundary_loops || 0) + " loops · " + String(q.nonmanifold_edges || 0) + " edges · " + String(q.degenerate || 0) + " degen", q.watertight ? "ok" : "bad"],
          ["Surface Area / Volume", fmt(r.surface_area_mm2, 1) + " mm^2 · " + fmt(r.signed_volume_mm3, 1) + " mm^3"],
        ], out.digest, out.live ? "WASM fid-scan-mesh" : "Preset");
      } else if (p.op === "workbench.edge_analyze") {
        const silRaw = Number(r.mean_silhouette_x_mm || 0);
        const tanRaw = Number(r.mean_tangency_x_mm || 0);
        const sil = Math.abs(silRaw) < 1e-9 ? 0 : silRaw;
        const tan = Math.abs(tanRaw) < 1e-9 ? 0 : tanRaw;
        const gap = Number(r.method_gap_mm || 0);
        drawMetricBarsSvg(svgWrap, "edge-bars", "Trim-Edge Offset Magnitude |x| & Gap (mm)", [
          { label: "|Silhouette X|", value: Math.abs(sil), text: (sil >= 0 ? "+" : "") + fmt(sil, 3) + " mm", tone: r.silhouette_conforms ? "ok" : "bad" },
          { label: "|Tangency X|", value: Math.abs(tan), text: (tan >= 0 ? "+" : "") + fmt(tan, 3) + " mm", tone: r.tangency_conforms ? "ok" : "bad" },
          { label: "Method Gap", value: gap, text: fmt(gap, 3) + " mm", tone: gap > 0.05 ? "bad" : "ok" },
        ], "Silhouette versus tangency trim edge chart");
        renderKV(readouts, [
          ["Silhouette vs Tangency Gap", fmt(gap, 4) + " mm", gap > 0.05 ? "warn" : "ok"],
          ["Silhouette Conforms", r.silhouette_conforms ? "CONFORMS" : "NONCONFORMS", r.silhouette_conforms ? "ok" : "bad"],
          ["Tangency Conforms", r.tangency_conforms ? "CONFORMS" : "NONCONFORMS", r.tangency_conforms ? "ok" : "bad"],
          ["Stations / Persistence", String(r.station_count || 0) + " · " + String(r.persistence || "—")],
        ], out.digest, out.live ? "WASM fid-scan-edge" : "Preset");
      } else {
        const mat = Array.isArray(r.overlap_matrix_pct) ? r.overlap_matrix_pct : [];
        const gate = Number(r.min_overlap_pct || 15);
        const pairBars = [];
        for (let i = 0; i < mat.length; i++) {
          for (let j = i + 1; j < mat.length; j++) {
            const ov = Math.min(Number(mat[i][j] || 0), Number(mat[j][i] || 0));
            pairBars.push({
              label: "Pair S" + i + "-S" + j,
              value: ov,
              text: fmt(ov, 1) + "%",
              tone: ov >= gate ? "ok" : "bad",
            });
          }
        }
        drawMetricBarsSvg(svgWrap, "reg-bars", "Pairwise View Overlap % (gate >= " + gate + "%)", pairBars.slice(0, 6), "Pairwise multi-view scan overlap chart");
        const rmsStr = r.connected && r.global_rms_um != null ? fmt(r.global_rms_um, 3) + " um" : "Refused (" + String(r.error_code || "disconnected") + ")";
        const detailStr = r.connected ? String(r.stop_reason || "—") : String(r.error_code || "disconnected");
        renderKV(readouts, [
          ["Graph Status", String(r.status || "—"), r.connected ? "ok" : "bad"],
          ["Connected", r.connected ? "YES (" + String(r.scan_count || 0) + " views)" : "NO (fail-closed)", r.connected ? "ok" : "bad"],
          ["Global Alignment RMS", rmsStr, r.connected ? "ok" : "bad"],
          ["Stop Reason / Error", detailStr],
        ], out.digest, out.live ? "WASM fid-scan-cloud" : "Preset");
      }
    }

    renderBar();
    renderControls();
    update();
  }

  // ---------------------------------------------------------------- SPC & MSA Lab (Chapter 09)
  function mountSpcMsaLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let msaPreset = "capable_cmm_bore";
    let capUsl = 0.10;
    let spcRules = "nelson";

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(el("button", {
          type: "button",
          className: "lab-btn" + (idx === activeIdx ? " active" : ""),
          "aria-pressed": idx === activeIdx ? "true" : "false",
          textContent: p.label,
          onclick() {
            activeIdx = idx;
            if (p.op === "workbench.msa_grr") msaPreset = p.request.params.preset;
            else if (p.op === "workbench.cap_nonnormal") capUsl = p.request.params.usl_mm != null ? Number(p.request.params.usl_mm) : 0.10;
            else if (p.op === "workbench.spc_analyze") spcRules = p.request.params.rule_set || "nelson";
            renderBar();
            renderControls();
            update();
          },
        }));
      });
    }

    function renderControls() {
      controls.textContent = "";
      const p = presets[activeIdx];
      if (!isLive) { showStaticHint(controls); return; }
      if (p.op === "workbench.msa_grr") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Gage R&R study preset" }, [
          el("option", { value: "capable_cmm_bore", textContent: "Capable CMM Bore (%Tol GRR < 10%)" }),
          el("option", { value: "marginal_micrometer", textContent: "Marginal Micrometer (10-30% Tol)" }),
          el("option", { value: "operator_bias_caliper", textContent: "Operator-Biased Caliper (>30% Tol)" }),
        ]);
        selEl.value = msaPreset;
        selEl.addEventListener("change", () => { msaPreset = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["MSA study: ", selEl]));
      } else if (p.op === "workbench.cap_nonnormal") {
        const lbl = el("span", { className: "mono", textContent: capUsl.toFixed(3) + " mm" });
        const inp = el("input", { type: "range", min: "0.05", max: "0.18", step: "0.005", value: String(capUsl), "aria-label": "Upper specification limit USL in mm" });
        inp.addEventListener("input", () => { capUsl = Number(inp.value); lbl.textContent = capUsl.toFixed(3) + " mm"; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["USL tolerance: ", inp, lbl]));
      } else if (p.op === "workbench.spc_analyze") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Control chart rule set" }, [
          el("option", { value: "nelson", textContent: "Nelson 8 Rules" }),
          el("option", { value: "western_electric", textContent: "Western Electric Rules" }),
        ]);
        selEl.value = spcRules;
        selEl.addEventListener("change", () => { spcRules = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Rule set: ", selEl]));
      }
    }

    function update() {
      const p = presets[activeIdx];
      note.textContent = p.description;
      const req = JSON.parse(JSON.stringify(p.request));
      if (p.op === "workbench.msa_grr") req.params.preset = msaPreset;
      else if (p.op === "workbench.cap_nonnormal") req.params.usl_mm = capUsl;
      else if (p.op === "workbench.spc_analyze") req.params.rule_set = spcRules;

      const out = evaluate(req, p);
      if (!out.ok) { svgWrap.textContent = ""; renderKV(readouts, [["Status", out.error, "bad"]], null); return; }
      const r = out.result;
      if (p.op === "workbench.msa_grr") {
        const tolGrr = Number(r.pct_tol_grr || 0);
        const svGrr = Number(r.pct_sv_grr || 0);
        const vStr = String(r.verdict || "—");
        const vCls = vStr === "ACCEPTABLE" ? "ok" : vStr === "MARGINAL" ? "warn" : "bad";
        drawMetricBarsSvg(svgWrap, "msa-bars", "ANOVA Gage R&R % of Tolerance Breakdown", [
          { label: "Repeatability EV", value: Number(r.pct_tol_ev || 0), text: fmt(r.pct_tol_ev, 1) + "%", tone: Number(r.pct_tol_ev || 0) < 10 ? "ok" : "bad" },
          { label: "Reprod. AV+Int", value: Number(r.pct_tol_reprod || 0), text: fmt(r.pct_tol_reprod, 1) + "%", tone: Number(r.pct_tol_reprod || 0) < 10 ? "ok" : "bad" },
          { label: "Total GRR %Tol", value: tolGrr, text: fmt(tolGrr, 1) + "%", tone: vCls === "ok" ? "ok" : "bad" },
        ], "Gage R&R percentage of tolerance breakdown");
        renderKV(readouts, [
          ["AIAG MSA Verdict", vStr, vCls],
          ["%Tolerance / %StudyVar GRR", fmt(tolGrr, 2) + "% Tol · " + fmt(svGrr, 2) + "% SV", vCls],
          ["Distinct Categories (ndc)", String(r.ndc || 0) + " (>= 5 target)", Number(r.ndc || 0) >= 5 ? "ok" : "bad"],
          ["Interaction Pooled", r.interaction_pooled ? "YES (F < F_crit)" : "NO (significant)"],
        ], out.digest, out.live ? "WASM fid-stats" : "Preset");
      } else if (p.op === "workbench.cap_nonnormal") {
        const vCls = r.verdict === "CAPABLE" ? "ok" : r.verdict === "MARGINAL" ? "warn" : "bad";
        drawMetricBarsSvg(svgWrap, "cap-bars", "Capability Index: Weibull vs. Naive Normal", [
          { label: "Naive Normal Cpk", value: Number(r.cpk_normal || 0), text: fmt(r.cpk_normal, 3), tone: r.normal_misleads ? "bad" : "ok" },
          { label: "Percentile Ppk", value: Number(r.ppk_percentile || 0), text: fmt(r.ppk_percentile, 3), tone: "ok" },
          { label: "Weibull MLE Ppk", value: Number(r.ppk_weibull || 0), text: fmt(r.ppk_weibull, 3), tone: Number(r.ppk_weibull || 0) >= 1.33 ? "ok" : "bad" },
        ], "Weibull versus Normal capability comparison");
        renderKV(readouts, [
          ["Verdict", String(r.verdict || "—"), vCls],
          ["Weibull Ppk / Normal Cpk", fmt(r.ppk_weibull, 3) + " vs " + fmt(r.cpk_normal, 3), r.normal_misleads ? "warn" : "ok"],
          ["Impossible Normal x < 0 Tail", fmt(r.normal_negative_tail_pct, 2) + "%", Number(r.normal_negative_tail_pct || 0) > 2 ? "warn" : "ok"],
          ["Scrap PPM (Weibull vs Normal)", fmt(r.ppm_weibull, 1) + " vs " + fmt(r.ppm_normal, 1)],
        ], out.digest, out.live ? "WASM fid-stats" : "Preset");
      } else {
        const vioCount = Array.isArray(r.violations) ? r.violations.length : 0;
        drawMetricBarsSvg(svgWrap, "spc-bars", "Process Capability Indices", [
          { label: "Cp (Potential)", value: Number(r.cp || 0), text: fmt(r.cp, 3), tone: Number(r.cp || 0) >= 1.33 ? "ok" : "bad" },
          { label: "Cpk (Centered)", value: Number(r.cpk || 0), text: fmt(r.cpk, 3), tone: Number(r.cpk || 0) >= 1.33 ? "ok" : "bad" },
        ], "Process capability indices");
        renderKV(readouts, [
          ["Cp / Cpk", fmt(r.cp, 3) + " / " + fmt(r.cpk, 3), Number(r.cpk || 0) >= 1.33 ? "ok" : "warn"],
          ["Mean / Center Line", fmt(r.mean, 4) + " mm"],
          ["Rule Violations (" + spcRules + ")", String(vioCount) + " flagged", vioCount === 0 ? "ok" : "bad"],
          ["Spec Limits [LSL, USL]", "[" + fmt(r.lsl, 3) + ", " + fmt(r.usl, 3) + "] mm"],
        ], out.digest, out.live ? "WASM fid-stats" : "Preset");
      }
    }

    renderBar();
    renderControls();
    update();
  }

  // ---------------------------------------------------------------- Trust & Provenance Lab (Chapter 10)
  function mountTrustLab(host, presets, evaluate, isLive) {
    host.textContent = "";
    let activeIdx = 0;
    let dssePreset = "ed25519_valid";
    let tamperPayload = false;
    let chainAttack = "modify_entry";
    let replayDet = "D1";
    let replayDeltaNm = 0.4;

    const bar = el("div", { className: "lab-bar" });
    const controls = el("div", { className: "lab-controls" });
    const svgWrap = el("div", { className: "lab-canvas" });
    const readouts = el("div", { className: "lab-readouts" });
    const note = el("p", { className: "muted" });
    host.append(bar, controls, el("div", { className: "lab-grid" }, [svgWrap, readouts]), note);

    function renderBar() {
      bar.textContent = "";
      presets.forEach((p, idx) => {
        bar.appendChild(el("button", {
          type: "button",
          className: "lab-btn" + (idx === activeIdx ? " active" : ""),
          "aria-pressed": idx === activeIdx ? "true" : "false",
          textContent: p.label,
          onclick() {
            activeIdx = idx;
            if (p.op === "workbench.dsse_verify") { dssePreset = p.request.params.preset; tamperPayload = false; }
            else if (p.op === "workbench.chain_audit") chainAttack = p.request.params.attack;
            else if (p.op === "workbench.replay_compare") {
              replayDet = p.request.params.determinism || "D1";
              replayDeltaNm = p.request.params.delta_nm != null ? Number(p.request.params.delta_nm) : 0.4;
            }
            renderBar();
            renderControls();
            update();
          },
        }));
      });
    }

    function renderControls() {
      controls.textContent = "";
      const p = presets[activeIdx];
      if (!isLive) { showStaticHint(controls); return; }
      if (p.op === "workbench.dsse_verify") {
        const selEl = el("select", { className: "lab-select", "aria-label": "DSSE signature scenario" }, [
          el("option", { value: "ed25519_valid", textContent: "Ed25519 Valid Envelope" }),
          el("option", { value: "p256_valid", textContent: "ECDSA P-256 Valid (Low-S)" }),
          el("option", { value: "p256_high_s", textContent: "ECDSA P-256 High-S Malleable (Refused)" }),
          el("option", { value: "rsa_unsupported", textContent: "RSA Unsupported Algorithm (Refused)" }),
        ]);
        selEl.value = dssePreset;
        selEl.addEventListener("change", () => { dssePreset = selEl.value; update(); });
        const cb = el("input", { type: "checkbox" });
        cb.checked = tamperPayload;
        cb.addEventListener("change", () => { tamperPayload = cb.checked; update(); });
        controls.append(
          el("label", { className: "lab-slider" }, ["Scenario: ", selEl]),
          el("label", { className: "lab-check" }, [cb, "Flip 1 payload byte"])
        );
      } else if (p.op === "workbench.chain_audit") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Journal chain attack scenario" }, [
          el("option", { value: "clean", textContent: "Clean Intact Journal Chain" }),
          el("option", { value: "modify_entry", textContent: "Modify 1 Payload Field" }),
          el("option", { value: "remove_entry", textContent: "Delete Middle Entry" }),
          el("option", { value: "reorder_entries", textContent: "Swap Two Entries" }),
        ]);
        selEl.value = chainAttack;
        selEl.addEventListener("change", () => { chainAttack = selEl.value; update(); });
        controls.appendChild(el("label", { className: "lab-slider" }, ["Audit scenario: ", selEl]));
      } else if (p.op === "workbench.replay_compare") {
        const selEl = el("select", { className: "lab-select", "aria-label": "Determinism class" }, [
          el("option", { value: "D0", textContent: "D0 (Bit-Exact CPU Kernel)" }),
          el("option", { value: "D1", textContent: "D1 (REP-1 1.0 nm Length Bound)" }),
        ]);
        selEl.value = replayDet;
        selEl.addEventListener("change", () => { replayDet = selEl.value; update(); });
        const lbl = el("span", { className: "mono", textContent: replayDeltaNm.toFixed(1) + " nm" });
        const inp = el("input", { type: "range", min: "0", max: "3.0", step: "0.1", value: String(replayDeltaNm), "aria-label": "Replay numeric delta in nanometres" });
        inp.addEventListener("input", () => { replayDeltaNm = Number(inp.value); lbl.textContent = replayDeltaNm.toFixed(1) + " nm"; update(); });
        controls.append(
          el("label", { className: "lab-slider" }, ["Class: ", selEl]),
          el("label", { className: "lab-slider" }, ["Drift delta: ", inp, lbl])
        );
      }
    }

    function update() {
      const p = presets[activeIdx];
      note.textContent = p.description;
      const req = JSON.parse(JSON.stringify(p.request));
      if (p.op === "workbench.dsse_verify") {
        req.params.preset = dssePreset;
        if (tamperPayload) req.params.tamper_payload = true;
        else delete req.params.tamper_payload;
      } else if (p.op === "workbench.chain_audit") {
        req.params.attack = chainAttack;
      } else if (p.op === "workbench.replay_compare") {
        req.params.determinism = replayDet;
        req.params.delta_nm = replayDeltaNm;
      }

      const out = evaluate(req, p);
      if (!out.ok) { svgWrap.textContent = ""; renderKV(readouts, [["Status", out.error, "bad"]], null); return; }
      const r = out.result;
      if (p.op === "workbench.dsse_verify") {
        const ok = String(r.status || "").toLowerCase() === "verified";
        drawMetricBarsSvg(svgWrap, "dsse-bars", "DSSE v1.0 Envelope Byte Sizes", [
          { label: "PAE Bytes", value: Number(r.pae_bytes_len || 0), text: String(r.pae_bytes_len || 0) + " B", tone: ok ? "ok" : "bad" },
          { label: "Payload Bytes", value: Number(r.payload_bytes_len || 0), text: String(r.payload_bytes_len || 0) + " B", tone: ok ? "ok" : "bad" },
        ], "DSSE verification summary");
        renderKV(readouts, [
          ["DSSE Verdict", String(r.status || "—").toUpperCase(), ok ? "ok" : "bad"],
          ["Algorithm", String(r.key_algorithm || "—")],
          ["Error / Note", String(r.error_code || r.note || "Signature verified"), ok ? "ok" : "bad"],
          ["PAE SHA-256", String(r.pae_sha256 || "—").slice(0, 26) + "..."],
        ], out.digest, out.live ? "WASM fid-sign-core" : "Preset");
      } else if (p.op === "workbench.chain_audit") {
        const tot = Number(r.entries_total || 1);
        const ver = Number(r.entries_verified || 0);
        drawMetricBarsSvg(svgWrap, "chain-bars", "SHA-256 Hash-Chain Link Verification", [
          { label: "Total Entries", value: tot, text: String(tot) + " records", tone: "ok" },
          { label: "Verified Prefix", value: ver, text: String(ver) + " intact", tone: r.is_valid ? "ok" : "bad" },
        ], "Journal hash chain verification chart");
        renderKV(readouts, [
          ["Chain Verdict", String(r.verdict || "—"), r.is_valid ? "ok" : "bad"],
          ["Entries Verified", String(ver) + " / " + String(tot), r.is_valid ? "ok" : "bad"],
          ["First Broken Link", r.first_failing_index != null ? "Entry #" + r.first_failing_index : "None (intact)", r.is_valid ? "ok" : "bad"],
          ["Attack Scenario", String(r.attack || "—")],
        ], out.digest, out.live ? "WASM fid-chain" : "Preset");
      } else {
        const outcome = String(r.package_outcome || "—");
        const ok = outcome === "IDENTICAL" || outcome === "EQUIVALENT";
        const lenEntry = Array.isArray(r.rep1_bounds) ? r.rep1_bounds.find((b) => b.kind === "length") : null;
        const d1BoundNm = lenEntry && Number.isFinite(Number(lenEntry.bound)) ? Number(lenEntry.bound) * 1e9 : 1.0;
        const activeBoundNm = String(r.determinism || replayDet) === "D0" ? 0.0 : d1BoundNm;
        const boundTitle = activeBoundNm === 0.0 ? "D0 Bit-Exact (0.0 nm)" : "REP-1 D1 Bound (" + fmt(activeBoundNm, 1) + " nm)";
        drawMetricBarsSvg(svgWrap, "replay-bars", "Replay Drift vs. " + boundTitle, [
          { label: "Observed Delta", value: replayDeltaNm, text: fmt(replayDeltaNm, 1) + " nm", tone: ok ? "ok" : "bad" },
          { label: "Allowed Bound", value: activeBoundNm, text: fmt(activeBoundNm, 1) + " nm", tone: "ok" },
        ], "REP-1 replay drift chart");
        renderKV(readouts, [
          ["Package Outcome", outcome, ok ? "ok" : "bad"],
          ["Determinism Class", String(r.determinism || "—") + " (bound " + fmt(activeBoundNm, 1) + " nm)"],
          ["REP-1 Spec Version", String(r.rep1_version || "—")],
          ["Same Platform Class", r.same_platform_class ? "YES" : "NO (cross-arch)"],
        ], out.digest, out.live ? "WASM fid-vreplay" : "Preset");
      }
    }

    renderBar();
    renderControls();
    update();
  }

  if (typeof document !== "undefined") {
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", initLab);
    } else {
      initLab();
    }
  }
})();
