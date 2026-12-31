/* Metrology Maven Live Workbench — Wave 5 Kernel Registry, QIF 3.0 XML Security,
 * REP-1 Replay Diff, KNP-1 Rounding + ISO 286 Fits, and AS9102/PPAP Batch FAI Pack
 * (strict CSP, zero inline CSS, zero third-party requests).
 * Registers 5 interactive WASM-backed tabs onto window.MMWorkbench:
 *   19. #kernel — Kernel Algorithm Registry & Binary KCI Console (fid-kernel + fid-kci)
 *   20. #qif    — Hardened QIF 3.0 XML Security & Structure Inspector (IO.QIF.XML.PARSE WASM scanner)
 *   21. #replay — REP-1 Replay Equivalence & Package Diff (fid-vreplay)
 *   22. #units  — KNP-1 Side-Preserving Rounding & ISO 286 Hole/Shaft Fits (fid-num)
 *   23. #fai    — AS9102 / PPAP Batch FAI Pack Generator (up to 50 balloons)
 */
(function () {
  "use strict";
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!WB) return;

  const { el, sel, callKernel, renderKV, fmt, triggerDownload, base64ToBytes } = WB;
  const fmtSigned = (v, d) => (v >= 0 ? "+" : "") + fmt(v, d);

  function makeSlider(id, label, min, max, step, val, fmtVal, onInput) {
    const valSpan = el("span", { textContent: fmtVal(val) });
    const inp = el("input", {
      id,
      type: "range",
      min: String(min),
      max: String(max),
      step: String(step),
      value: String(val),
    });
    inp.addEventListener("input", () => {
      const v = Number(inp.value);
      valSpan.textContent = fmtVal(v);
      onInput(v);
    });
    const wrap = el("div", { className: "wb-field" }, [
      el("label", { for: id }, [el("span", { textContent: label }), valSpan]),
      inp,
    ]);
    return {
      wrap,
      inp,
      set(v) {
        inp.value = String(v);
        valSpan.textContent = fmtVal(v);
      },
    };
  }

  function setActiveButton(btnMap, activeKey) {
    for (const [k, btn] of Object.entries(btnMap)) {
      const on = k === activeKey;
      btn.className = "lab-btn" + (on ? " active" : "");
      btn.setAttribute("aria-pressed", on ? "true" : "false");
    }
  }

  // ---------------------------------------------------------------- Tab 19: Kernel Registry & Binary KCI Console
  function mountKernelTab(panel) {
    const st = { algorithm: "fit.cylinder.ls@1.0.0", form_um: 14.0, seed: 2026, tamper_digest: false };

    const algSelect = el("select", { id: "wb-krn-alg", className: "lab-select", "aria-label": "Select registered kernel algorithm" });
    algSelect.addEventListener("change", () => { st.algorithm = algSelect.value; run(); });

    const sForm = makeSlider("wb-krn-form", "Synthetic Form Error", 0, 120, 2, st.form_um, (v) => fmt(v, 0) + " \u00b5m", (v) => { st.form_um = v; run(); });
    const seedInp = el("input", { id: "wb-krn-seed", type: "number", min: "0", max: "999999", step: "1", value: String(st.seed) });
    seedInp.addEventListener("change", () => {
      const n = Math.max(0, Math.floor(Number(seedInp.value) || 0));
      st.seed = n;
      seedInp.value = String(n);
      run();
    });

    const tamperChk = el("input", { id: "wb-krn-tamper", type: "checkbox" });
    tamperChk.addEventListener("change", () => { st.tamper_digest = tamperChk.checked; run(); });

    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const cardBox = el("div", { className: "wb-controls-box" });
    const envPre = el("pre", { className: "wb-pre" });
    const cliPre = el("pre", { className: "wb-pre" });
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });
    const catBtns = {};
    let populated = false;

    function run() {
      const out = callKernel({ op: "workbench.kernel_eval", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Kernel call failed";
        return;
      }
      const r = out.result;

      if (!populated && Array.isArray(r.catalogue)) {
        algSelect.textContent = "";
        tableWrap.textContent = "";
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Algorithm ID" }),
          el("th", { textContent: "Feature" }),
          el("th", { textContent: "Method" }),
          el("th", { textContent: "Class" }),
          el("th", { textContent: "Seeded" }),
        ])]));
        const tb = el("tbody");
        for (const c of r.catalogue) {
          algSelect.appendChild(el("option", { value: c.id, textContent: c.id + " — " + c.title }));
          const btn = el("button", {
            type: "button",
            className: "wb-mini-btn",
            "aria-pressed": "false",
            textContent: c.id,
            onclick: () => {
              st.algorithm = c.id;
              algSelect.value = c.id;
              run();
            },
          });
          catBtns[c.id] = btn;
          tb.appendChild(el("tr", {}, [
            el("td", {}, [btn]),
            el("td", { className: "mono", textContent: c.feature }),
            el("td", { className: "mono", textContent: c.method }),
            el("td", { className: "mono", textContent: c.determinism }),
            el("td", { textContent: c.seeded ? "Yes" : "No" }),
          ]));
        }
        tbl.appendChild(tb);
        tableWrap.appendChild(tbl);
        algSelect.value = r.selected_id;
        populated = true;
      }

      for (const [id, btn] of Object.entries(catBtns)) {
        const on = id === r.selected_id;
        btn.className = "wb-mini-btn" + (on ? " active" : "");
        btn.setAttribute("aria-pressed", on ? "true" : "false");
      }

      if (r.call_status === "evaluated") {
        verdictBox.className = "wb-verdict ok";
        verdictBox.textContent = "";
        verdictBox.appendChild(el("strong", { textContent: "KCI EVALUATED · " + r.selected_id }));
        verdictBox.appendChild(el("span", { className: "mono", textContent: r.points_bytes_len + " B in \u2192 " + r.output_bytes_len + " B out (" + fmt(out.ms, 1) + " ms)" }));
      } else {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = "";
        verdictBox.appendChild(el("strong", { textContent: "KCI REFUSED FAIL-CLOSED · " + (r.error_code || "error") }));
        verdictBox.appendChild(el("span", { className: "mono", textContent: r.error_message || "" }));
      }

      const kvs = [
        ["Registered Algorithms", String(r.algorithm_count) + " in fid-kernel::table()", "ok"],
        ["Input Encoding (points@1)", r.point_count + " pts · " + r.points_bytes_len + " bytes", ""],
        ["Params Encoding (fit-params@1)", r.params_bytes_len + " bytes", ""],
        ["Seed Requirement", r.seeded ? "Required (used " + r.seed_used + ")" : "Not accepted (deterministic closed-form)", ""],
        ["Actual Input SHA-256", (r.actual_input_digest || "").slice(0, 31) + "\u2026", ""],
        ["Output SHA-256", r.output_digest ? r.output_digest.slice(0, 31) + "\u2026" : "Refused before algorithm ran", r.output_digest ? "ok" : "bad"],
      ];
      renderKV(kvWrap, kvs);

      cardBox.textContent = "";
      if (r.selected_card) {
        const sc = r.selected_card;
        cardBox.appendChild(el("strong", { textContent: "Spec Card: " + sc.title }));
        cardBox.appendChild(el("p", { className: "muted", textContent: "Applicability: " + sc.applicability }));
        cardBox.appendChild(el("p", { className: "mono", textContent: "Determinism: " + sc.determinism + " · Input Arity: " + sc.input_arity + " · Refs: " + (sc.references || []).join("; ") }));
        if (sc.failure_modes && sc.failure_modes.length) {
          cardBox.appendChild(el("p", { className: "muted", textContent: "Declared failure modes: " + sc.failure_modes.join(" · ") }));
        }
      }

      envPre.textContent = r.call_status === "evaluated"
        ? "KernelResult canonical JSON preview:\n" + (r.envelope_preview || "") + "\n\nEnvelope SHA-256: " + (r.envelope_digest || "")
        : "Refused by fid_kci::evaluate before algorithm execution:\n" + (r.error_message || "") + "\nClaimed: " + r.claimed_input_digest + "\nActual:  " + r.actual_input_digest;

      cliPre.textContent = "# Reproduce exact binary KCI call locally:\n" + (r.cli_snippet || "");
      digestP.textContent = "Kernel assembly: fid-kernel::table() + fid-kci::evaluate · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { for: "wb-krn-alg", textContent: "Registered Kernel Algorithm" }), algSelect]),
        sForm.wrap,
        el("div", { className: "wb-field" }, [el("label", { for: "wb-krn-seed", textContent: "Deterministic Seed (u64)" }), seedInp]),
      ]),
      el("label", { className: "lab-check", for: "wb-krn-tamper" }, [
        tamperChk,
        el("span", { textContent: "Corrupt claimed input SHA-256 digest (demonstrate fail-closed digest_mismatch refusal)" }),
      ]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Inspect every algorithm registered in "),
      el("code", { textContent: "fid-kernel::table()" }),
      document.createTextNode(" with its spec card and execute live binary "),
      el("code", { textContent: "fid-kci::evaluate" }),
      document.createTextNode(" calls using canonical "),
      el("code", { textContent: "points@1" }),
      document.createTextNode(" and "),
      el("code", { textContent: "fit-params@1" }),
      document.createTextNode(" encodings."),
    ]));
    panel.appendChild(controlsBox);
    panel.appendChild(verdictBox);
    panel.appendChild(kvWrap);
    panel.appendChild(cardBox);
    panel.appendChild(envPre);
    panel.appendChild(cliPre);
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 20: Hardened QIF 3.0 XML Security & Inspector
  function mountQifTab(panel) {
    const st = { preset: "qif3_bearing_fai", xml_text: "" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const xmlTa = el("textarea", { id: "wb-qif-ta", className: "lab-ta mono", rows: "10", "aria-label": "QIF 3.0 XML source input" });
    const fileInp = el("input", { id: "wb-qif-file", type: "file", accept: ".qif,.xml,application/xml,text/xml", className: "wb-file-input" });
    const outlineWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "qif3_bearing_fai", label: "QIF 3.0 Bearing FAI" },
      { id: "qif3_datum_plan", label: "QIF 3.0 3-2-1 DRF" },
      { id: "hostile_xxe_doctype", label: "Attack: XXE DOCTYPE" },
      { id: "hostile_entity_bomb", label: "Attack: Entity Bomb" },
      { id: "hostile_xinclude", label: "Attack: XInclude" },
      { id: "malformed_unclosed", label: "Malformed XML" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => {
          st.preset = p.id;
          st.xml_text = "";
          run(true);
        },
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    fileInp.addEventListener("change", () => {
      const f = fileInp.files && fileInp.files[0];
      if (!f) return;
      const reader = new FileReader();
      reader.onload = () => {
        st.xml_text = String(reader.result || "");
        xmlTa.value = st.xml_text;
        run(false);
      };
      reader.readAsText(f);
    });

    const parseBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Audit XML (Zero-DTD)",
      onclick: () => {
        st.xml_text = xmlTa.value;
        run(false);
      },
    });
    const uploadLbl = el("label", { className: "wb-btn", for: "wb-qif-file", textContent: "Load Local .qif / .xml File" });

    function run(syncTextarea) {
      setActiveButton(presetBtns, st.xml_text ? "" : st.preset);
      const reqParams = st.xml_text ? { xml_text: st.xml_text } : { preset: st.preset };
      const out = callKernel({ op: "workbench.qif_check", params: reqParams });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "QIF check failed";
        return;
      }
      const r = out.result;
      if (syncTextarea && r.xml_source) xmlTa.value = r.xml_source;

      if (r.status === "accepted") {
        verdictBox.className = "wb-verdict ok";
        verdictBox.textContent = "";
        verdictBox.appendChild(el("strong", { textContent: "XML ACCEPTED · <" + r.root_element + "> (QIF " + r.qif_version + ")" }));
        verdictBox.appendChild(el("span", { className: "mono", textContent: r.element_count + " elements · max depth " + r.max_depth + " · " + fmt(out.ms, 1) + " ms" }));

        renderKV(kvWrap, [
          ["QIF 3.0 Namespace", r.is_qif3_namespace ? "Detected (qifstandards.org/xsd/qif3)" : "Other XML namespace", r.is_qif3_namespace ? "ok" : "warn"],
          ["Features / Datums", r.feature_count + " features · " + r.datum_count + " datums", ""],
          ["Characteristics / Results", r.characteristic_count + " defs · " + r.measurement_count + " measurements", ""],
          ["QPId UUIDs Extracted", (r.qpids && r.qpids.length) ? r.qpids.join(", ") : "None found", ""],
          ["Stream Totals", r.event_count + " events · " + r.attribute_count + " attrs · " + r.byte_count + " bytes", ""],
          ["Document SHA-256", (r.source_digest || "").slice(0, 31) + "\u2026", ""],
        ]);

        outlineWrap.textContent = "";
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Depth" }),
          el("th", { textContent: "Element Tag" }),
          el("th", { textContent: "ID Attr" }),
          el("th", { textContent: "Attr Count" }),
        ])]));
        const tb = el("tbody");
        for (const item of r.outline || []) {
          const indent = "\u00b7 ".repeat(Math.min(item.depth || 0, 10));
          tb.appendChild(el("tr", {}, [
            el("td", { className: "n", textContent: String(item.depth) }),
            el("td", { className: "mono", textContent: indent + "<" + item.tag + ">" }),
            el("td", { className: "mono", textContent: item.id == null ? "—" : String(item.id) }),
            el("td", { className: "n", textContent: String(item.attrs) }),
          ]));
        }
        tbl.appendChild(tb);
        outlineWrap.appendChild(tbl);
      } else {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = "";
        verdictBox.appendChild(el("strong", { textContent: "FAIL-CLOSED REFUSAL · " + (r.error_code || "xml_error") }));
        verdictBox.appendChild(el("span", { className: "mono", textContent: "Line " + (r.error_line || "?") + ", Col " + (r.error_col || "?") + " (byte " + (r.error_byte || 0) + ")" }));

        renderKV(kvWrap, [
          ["Stable Error Code", r.error_code || "unknown", "bad"],
          ["Diagnostic (Zero Text Echo)", r.error_message || "", "bad"],
          ["Location", "Line " + (r.error_line || "?") + ", Col " + (r.error_col || "?") + ", Byte " + (r.error_byte || 0), ""],
          ["Security Guarantee", "Zero DTD resolution, zero entity expansion, zero external network fetch", "ok"],
        ]);
        outlineWrap.textContent = "";
      }

      digestP.textContent = "Scanner: IO.QIF.XML.PARSE zero-DTD WASM audit (mirrors native fid-xml rules) · Source SHA-256: " + r.source_digest;
    }

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Audit QIF 3.0 XML files in-browser under "),
      el("code", { textContent: "IO.QIF.XML.PARSE" }),
      document.createTextNode(" security rules (mirrors native "),
      el("code", { textContent: "fid-xml" }),
      document.createTextNode(" without OS filesystem bindings). Click any attack preset or paste hostile XML to verify immediate fail-closed refusal of "),
      el("code", { textContent: "<!DOCTYPE>" }),
      document.createTextNode(", XXE entities, billion-laughs expansion, and XInclude."),
    ]));
    panel.appendChild(presetBar);
    panel.appendChild(verdictBox);
    panel.appendChild(kvWrap);
    panel.appendChild(el("div", { className: "wb-controls-box" }, [
      el("label", { for: "wb-qif-ta", className: "mono", textContent: "XML / QIF 3.0 Input (100% local in WASM, zero bytes uploaded):" }),
      xmlTa,
      el("div", { className: "wb-actions" }, [parseBtn, uploadLbl, fileInp]),
    ]));
    panel.appendChild(outlineWrap);
    panel.appendChild(digestP);

    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 21: REP-1 Replay Equivalence & Diff
  function mountReplayTab(panel) {
    const st = {
      determinism: "D1",
      same_manifest: false,
      same_platform_class: false,
      delta_nm: 0.4,
      flip_decision: false,
      change_uec: false,
    };
    const presetBar = el("div", { className: "lab-bar" });
    const detBar = el("div", { className: "lab-bar" });
    const detBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const tableWrap = el("div", { className: "tbl" });
    const boundsWrap = el("div", { className: "tbl" });
    const jsonPre = el("pre", { className: "wb-pre" });
    const digestP = el("p", { className: "lab-digest mono" });

    const sDelta = makeSlider("wb-rpl-delta", "Recomputed Bore Drift", -50, 50, 0.2, st.delta_nm, (v) => fmtSigned(v, 1) + " nm", (v) => { st.delta_nm = v; run(); });
    const chkManifest = el("input", { id: "wb-rpl-man", type: "checkbox" });
    const chkPlat = el("input", { id: "wb-rpl-plat", type: "checkbox" });
    const chkFlip = el("input", { id: "wb-rpl-flip", type: "checkbox" });
    const chkUec = el("input", { id: "wb-rpl-uec", type: "checkbox" });

    chkManifest.addEventListener("change", () => { st.same_manifest = chkManifest.checked; run(); });
    chkPlat.addEventListener("change", () => { st.same_platform_class = chkPlat.checked; run(); });
    chkFlip.addEventListener("change", () => { st.flip_decision = chkFlip.checked; run(); });
    chkUec.addEventListener("change", () => { st.change_uec = chkUec.checked; run(); });

    function applyScenario(cfg) {
      Object.assign(st, cfg);
      sDelta.set(st.delta_nm);
      chkManifest.checked = st.same_manifest;
      chkPlat.checked = st.same_platform_class;
      chkFlip.checked = st.flip_decision;
      chkUec.checked = st.change_uec;
      run();
    }

    for (const sc of [
      { label: "D0 Bit-Identical", cfg: { determinism: "D0", same_manifest: true, same_platform_class: true, delta_nm: 0.0, flip_decision: false, change_uec: false } },
      { label: "D1 Cross-Platform Equiv (0.4 nm)", cfg: { determinism: "D1", same_manifest: false, same_platform_class: false, delta_nm: 0.4, flip_decision: false, change_uec: false } },
      { label: "D0 0.4 nm Drift (Refused)", cfg: { determinism: "D0", same_manifest: false, same_platform_class: false, delta_nm: 0.4, flip_decision: false, change_uec: false } },
      { label: "Outside REP-1 Bound (25 nm)", cfg: { determinism: "D1", same_manifest: false, same_platform_class: false, delta_nm: 25.0, flip_decision: false, change_uec: false } },
      { label: "Decision Outcome Flip", cfg: { determinism: "D1", same_manifest: false, same_platform_class: false, delta_nm: 0.0, flip_decision: true, change_uec: false } },
    ]) {
      presetBar.appendChild(el("button", { type: "button", className: "lab-btn", textContent: sc.label, onclick: () => applyScenario(sc.cfg) }));
    }

    for (const d of ["D0", "D1", "D2"]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: "Class " + d,
        onclick: () => { st.determinism = d; run(); },
      });
      detBtns[d] = b;
      detBar.appendChild(b);
    }

    function run() {
      setActiveButton(detBtns, st.determinism);
      const out = callKernel({ op: "workbench.replay_compare", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Replay compare failed";
        return;
      }
      const r = out.result;
      const cls = r.package_outcome === "IDENTICAL" ? "ok" : r.package_outcome === "EQUIVALENT" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", { textContent: "PACKAGE REPLAY: " + r.package_outcome }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: r.rep1_version + (r.rep1_production ? " (pinned production digest)" : "") }));

      renderKV(kvWrap, [
        ["Package Outcome", r.package_outcome, cls],
        ["Pinned REP-1 Table", r.rep1_version, "ok"],
        ["REP-1 SHA-256", (r.rep1_digest || "").slice(0, 31) + "\u2026", ""],
        ["Replay Context", "Class " + r.determinism + " · " + (r.same_manifest ? "Same manifest" : "Cross manifest") + " · " + (r.same_platform_class ? "Same platform" : "Cross platform"), ""],
      ]);

      tableWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Record ID" }),
        el("th", { textContent: "Kind / Class" }),
        el("th", { textContent: "Packaged" }),
        el("th", { textContent: "Recomputed" }),
        el("th", { textContent: "Delta" }),
        el("th", { textContent: "Outcome" }),
        el("th", { textContent: "First Diff / Reason" }),
      ])]));
      const tb = el("tbody");
      for (const row of r.results || []) {
        const pcls = row.outcome === "IDENTICAL" ? "pill ok" : row.outcome === "EQUIVALENT" ? "pill p" : "pill red";
        const diffTxt = row.first_diff ? row.first_diff + (row.reason ? " (" + row.reason + ")" : "") : (row.reason || "—");
        tb.appendChild(el("tr", {}, [
          el("td", { className: "mono", textContent: row.record_id }),
          el("td", { className: "mono", textContent: row.quantity_kind + " / " + row.determinism }),
          el("td", { className: "n", textContent: row.packaged }),
          el("td", { className: "n", textContent: row.recomputed }),
          el("td", { className: "n", textContent: row.delta }),
          el("td", {}, [el("span", { className: pcls, textContent: row.outcome })]),
          el("td", { className: "mono", textContent: diffTxt }),
        ]));
      }
      tbl.appendChild(tb);
      tableWrap.appendChild(tbl);

      boundsWrap.textContent = "";
      if (Array.isArray(r.rep1_bounds) && r.rep1_bounds.length) {
        const bt = el("table");
        bt.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "REP-1 Quantity Kind" }),
          el("th", { textContent: "Mode" }),
          el("th", { textContent: "Bound" }),
          el("th", { textContent: "Unit" }),
        ])]));
        const btb = el("tbody");
        for (const b of r.rep1_bounds) {
          btb.appendChild(el("tr", {}, [
            el("td", { className: "mono", textContent: b.kind || "" }),
            el("td", { className: "mono", textContent: b.mode || "" }),
            el("td", { className: "n", textContent: b.bound == null ? "bit-exact" : String(b.bound) }),
            el("td", { className: "mono", textContent: b.unit || "exact" }),
          ]));
        }
        bt.appendChild(btb);
        boundsWrap.appendChild(bt);
      }

      jsonPre.textContent = r.canonical_report_json || "";
      digestP.textContent = "Verifier crate: fid-vreplay::compare (rdl.rep.classify@1.0.0) · Canonical Report SHA-256: " + r.report_digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      detBar,
      sDelta.wrap,
      el("div", { className: "lab-bar" }, [
        el("label", { className: "lab-check", for: "wb-rpl-man" }, [chkManifest, el("span", { textContent: "Same kernel manifest" })]),
        el("label", { className: "lab-check", for: "wb-rpl-plat" }, [chkPlat, el("span", { textContent: "Same platform class" })]),
        el("label", { className: "lab-check", for: "wb-rpl-flip" }, [chkFlip, el("span", { textContent: "Flip decision outcome" })]),
        el("label", { className: "lab-check", for: "wb-rpl-uec" }, [chkUec, el("span", { textContent: "Change UEC level (2 \u2192 1)" })]),
      ]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Test how "),
      el("code", { textContent: "fid-vreplay::compare" }),
      document.createTextNode(" classifies replayed Result Packages against the pinned production "),
      el("code", { textContent: "rep-1@1.0.0" }),
      document.createTextNode(" equivalence table: D0 requires strict bit identity, D1/D2 cross-platform allows bounded numerical tolerance, and any decision or UEC change is always DIVERGENT."),
    ]));
    panel.appendChild(presetBar);
    panel.appendChild(controlsBox);
    panel.appendChild(verdictBox);
    panel.appendChild(kvWrap);
    panel.appendChild(tableWrap);
    panel.appendChild(el("h3", { textContent: "Pinned Production REP-1 Table Bounds (rep-1@1.0.0)" }));
    panel.appendChild(boundsWrap);
    panel.appendChild(jsonPre);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 22: KNP-1 Rounding & ISO 286 Hole/Shaft Fits
  function mountUnitsTab(panel) {
    const st = {
      mode: "length",
      value: 25.00004,
      decimals: 3,
      lower_limit: 24.98,
      upper_limit: 25.0,
      nominal_mm: 25.0,
      fit_code: "H7/g6",
    };

    const modeBar = el("div", { className: "lab-bar" });
    const modeBtns = {};
    const fitBar = el("div", { className: "lab-bar" });
    const fitBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const convTblWrap = el("div", { className: "tbl" });
    const isoSvgBox = el("div", { className: "lab-canvas" });
    const isoKvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const valInp = el("input", { id: "wb-num-val", type: "number", step: "0.00001", value: String(st.value) });
    const loInp = el("input", { id: "wb-num-lo", type: "number", step: "0.001", value: String(st.lower_limit) });
    const hiInp = el("input", { id: "wb-num-hi", type: "number", step: "0.001", value: String(st.upper_limit) });
    valInp.addEventListener("change", () => { st.value = Number(valInp.value); run(); });
    loInp.addEventListener("change", () => { st.lower_limit = loInp.value === "" ? null : Number(loInp.value); run(); });
    hiInp.addEventListener("change", () => { st.upper_limit = hiInp.value === "" ? null : Number(hiInp.value); run(); });

    const sDec = makeSlider("wb-num-dec", "Requested Decimal Places", 0, 8, 1, st.decimals, (v) => String(v) + " dp", (v) => { st.decimals = Math.round(v); run(); });
    const sNom = makeSlider("wb-iso-nom", "ISO 286 Nominal Diameter", 2, 400, 1, st.nominal_mm, (v) => "\u2300" + fmt(v, 0) + " mm", (v) => { st.nominal_mm = v; run(); });

    for (const m of [
      { id: "length", label: "Length (fmt.length@1)", val: 25.00004, lo: 24.98, hi: 25.0, dec: 3 },
      { id: "angle", label: "Angle (fmt.angle@1)", val: 45.0004, lo: 44.5, hi: 45.0, dec: 3 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: m.label,
        onclick: () => {
          st.mode = m.id;
          st.value = m.val;
          st.lower_limit = m.lo;
          st.upper_limit = m.hi;
          st.decimals = m.dec;
          valInp.value = String(m.val);
          loInp.value = String(m.lo);
          hiInp.value = String(m.hi);
          sDec.set(m.dec);
          run();
        },
      });
      modeBtns[m.id] = b;
      modeBar.appendChild(b);
    }

    for (const code of ["H11/c11", "H9/d9", "H8/f7", "H7/g6", "H7/h6", "H7/js6", "H7/k6", "H7/n6", "H7/p6", "H7/s6"]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: code,
        onclick: () => { st.fit_code = code; run(); },
      });
      fitBtns[code] = b;
      fitBar.appendChild(b);
    }

    function drawIso286Svg(iso) {
      isoSvgBox.textContent = "";
      const W = 540, H = 196, padL = 56, padR = 24, padT = 26, padB = 34;
      const minV = Math.min(0, iso.hole_ei_um, iso.hole_es_um, iso.shaft_ei_um, iso.shaft_es_um);
      const maxV = Math.max(0, iso.hole_ei_um, iso.hole_es_um, iso.shaft_ei_um, iso.shaft_es_um);
      const padV = Math.max((maxV - minV) * 0.22, 8);
      const lo = minV - padV, hi = maxV + padV;
      const ty = (um) => padT + ((hi - um) / Math.max(hi - lo, 1)) * (H - padT - padB);
      const fmtUm = (v) => fmtSigned(v, Math.abs(v - Math.round(v)) > 1e-6 ? 1 : 0);

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "ISO 286 Hole and Shaft tolerance zones" });
      const y0 = ty(0);
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: y0.toFixed(1), x2: W - padR, y2: y0.toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: 8, y: (y0 + 4).toFixed(1) }, "0 \u00b5m"));

      // Hole zone rectangle
      const hyTop = ty(iso.hole_es_um), hyBot = ty(iso.hole_ei_um);
      svg.appendChild(sel("rect", { class: "svg-accept", x: "96", y: hyTop.toFixed(1), width: "130", height: Math.max(4, hyBot - hyTop).toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-lbl", x: "98", y: (hyTop - 5).toFixed(1) }, "HOLE " + iso.fit_code.split("/")[0] + " (+" + fmt(iso.hole_es_um, 0) + " / 0 \u00b5m)"));

      // Shaft zone rectangle
      const syTop = ty(iso.shaft_es_um), syBot = ty(iso.shaft_ei_um);
      const shaftCls = iso.fit_class === "Interference Fit" ? "svg-hull" : "svg-zone";
      svg.appendChild(sel("rect", { class: shaftCls, x: "290", y: syTop.toFixed(1), width: "130", height: Math.max(4, syBot - syTop).toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-lbl", x: "292", y: (syTop - 5).toFixed(1) }, "SHAFT " + iso.fit_code.split("/")[1] + " (" + fmtUm(iso.shaft_es_um) + " / " + fmtUm(iso.shaft_ei_um) + " \u00b5m)"));

      svg.appendChild(sel("text", { class: "svg-lbl", x: 12, y: 15 }, "\u2300" + fmt(iso.nominal_mm, 0) + " " + iso.fit_code + " · " + iso.fit_class + " (band " + iso.diameter_band_mm + ")"));
      svg.appendChild(sel("text", { class: "svg-cap", x: 12, y: H - 10 }, "Clearance (+)/Interference (\u2212): min " + fmtSigned(iso.min_clearance_um, 1) + " \u00b5m · max " + fmtSigned(iso.max_clearance_um, 1) + " \u00b5m"));
      isoSvgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(modeBtns, st.mode);
      setActiveButton(fitBtns, st.fit_code);
      const out = callKernel({ op: "workbench.num_convert", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Conversion failed";
        return;
      }
      const r = out.result;
      const cls = r.naive_masks_violation ? "bad" : r.knp1_side === "within" || r.knp1_side === "none" ? "ok" : "warn";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      if (r.naive_masks_violation) {
        verdictBox.appendChild(el("strong", { textContent: "SIDE-PRESERVING RULE ACTIVATED · Naive `" + r.naive_fixed_string + "` hid violation \u2192 KNP-1 prints `" + r.knp1_primary_string + "` (+" + r.knp1_digits_added + " digits)" }));
      } else {
        verdictBox.appendChild(el("strong", { textContent: r.formatter + " \u2192 " + r.knp1_primary_string + " (side: " + r.knp1_side + ")" }));
      }
      verdictBox.appendChild(el("span", { className: "mono", textContent: "IEEE-754 SI: " + r.si_hexbits }));

      convTblWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Display Unit" }),
        el("th", { textContent: "Exact KNP-1 Output" }),
        el("th", { textContent: "Exact Conversion Factor" }),
        el("th", { textContent: "Limit Side" }),
        el("th", { textContent: "Digits Added" }),
      ])]));
      const tb = el("tbody");
      for (const c of r.conversions || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { className: "mono", textContent: c.unit }),
          el("td", { className: "n", textContent: c.formatted + " " + c.unit }),
          el("td", { className: "mono", textContent: c.factor + (c.pi_enclosure != null ? " (pi rung " + c.pi_enclosure + ")" : "") }),
          el("td", { className: "mono", textContent: c.side }),
          el("td", { className: "n", textContent: String(c.digits_added) }),
        ]));
      }
      tbl.appendChild(tb);
      convTblWrap.appendChild(tbl);

      if (r.iso286) {
        const iso = r.iso286;
        drawIso286Svg(iso);
        renderKV(isoKvWrap, [
          ["Fit Classification", iso.fit_class + " (" + iso.fit_code + ")", iso.fit_class === "Clearance Fit" ? "ok" : iso.fit_class === "Interference Fit" ? "bad" : "warn"],
          ["Hole Limits (mm)", fmt(iso.hole_min_mm, 4) + " .. " + fmt(iso.hole_max_mm, 4) + " mm", ""],
          ["Shaft Limits (mm)", fmt(iso.shaft_min_mm, 4) + " .. " + fmt(iso.shaft_max_mm, 4) + " mm", ""],
          ["Min / Max Clearance", fmtSigned(iso.min_clearance_um, 1) + " .. " + fmtSigned(iso.max_clearance_um, 1) + " \u00b5m", ""],
          ["Application Note", iso.description, ""],
          ["Standards Reference", iso.standards_ref, ""],
        ]);
      }

      digestP.textContent = "Kernel formatter: fid-num::fmt (" + r.formatter + " + fmt.hexbits@1) · D0 digest: " + out.digest;
    }

    const fmtControls = el("div", { className: "wb-controls-box" }, [
      modeBar,
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { for: "wb-num-val", textContent: "Measured Value (mm or deg)" }), valInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-num-lo", textContent: "Lower Limit (optional)" }), loInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-num-hi", textContent: "Upper Limit (optional)" }), hiInp]),
        sDec.wrap,
      ]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Part A tests "),
      el("code", { textContent: "fid-num::fmt" }),
      document.createTextNode(" side-preserving rounding (an out-of-tolerance measurement never prints equal to its limit). Part B computes clean-room ISO 286-1/2 Hole/Shaft tolerance zones."),
    ]));
    panel.appendChild(fmtControls);
    panel.appendChild(verdictBox);
    panel.appendChild(convTblWrap);
    panel.appendChild(el("h3", { textContent: "ISO 286 Hole-Basis Limits & Fits Calculator" }));
    panel.appendChild(el("div", { className: "wb-controls-box" }, [sNom.wrap, fitBar]));
    panel.appendChild(isoSvgBox);
    panel.appendChild(isoKvWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 23: AS9102 / PPAP Batch FAI Pack Generator
  function mountFaiTab(panel, ctx) {
    const st = {
      preset: "aerospace_manifold_16",
      rule: "iso_guard_band",
      inputMode: "preset",
      part_number: "",
      revision: "",
      serial_number: "",
      rows_csv: "",
    };
    let lastRes = null;
    let importGen = 0;
    let importPending = false;
    let lastSyncedCsv = "";
    let faiRejected = false;
    let faiRejectedMsg = "";

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const ruleBar = el("div", { className: "lab-bar" });
    const ruleBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const dlBar = el("div", { className: "wb-downloads" });
    const csvTa = el("textarea", { id: "wb-fai-csv", className: "lab-ta mono", rows: "8", "aria-label": "AS9102 batch characteristic CSV rows" });
    const pnInp = el("input", { id: "wb-fai-pn", type: "text", value: "MM-AERO-410" });
    const revInp = el("input", { id: "wb-fai-rev", type: "text", value: "Rev D" });
    const snInp = el("input", { id: "wb-fai-sn", type: "text", value: "SN-2026-041" });
    const fileInp = el("input", { id: "wb-fai-file", type: "file", accept: ".csv,text/csv", className: "wb-file-input" });
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "aerospace_manifold_16", label: "Aerospace Manifold (16 balloons)" },
      { id: "ev_stator_housing_24", label: "EV Stator Housing (24 balloons)" },
      { id: "medical_implant_12", label: "Medical Ti-6Al-4V Implant (12 balloons)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => {
          importGen += 1;
          importPending = false;
          st.preset = p.id;
          st.inputMode = "preset";
          st.part_number = "";
          st.revision = "";
          st.serial_number = "";
          st.rows_csv = "";
          faiRejected = false;
          faiRejectedMsg = "";
          run(true);
        },
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    for (const r of [
      { id: "iso_guard_band", label: "Guard Band (r = 1U, JCGM 106)" },
      { id: "guard_band_0_5", label: "Guard Band (r = 0.5U)" },
      { id: "simple_acceptance", label: "Simple Acceptance (r = 0)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: r.label,
        onclick: () => {
          st.rule = r.id;
          if (importPending) {
            invalidateFai(faiRejectedMsg || "CSV import in progress — wait for import to finish or click a preset.");
            return;
          }
          const liveCsv = csvTa.value;
          const editedLive = liveCsv !== lastSyncedCsv;
          if (st.inputMode === "custom" || editedLive) {
            st.inputMode = "custom";
            st.part_number = pnInp.value;
            st.revision = revInp.value;
            st.serial_number = snInp.value;
            st.rows_csv = liveCsv;
            if (!liveCsv.trim()) {
              faiRejected = true;
              faiRejectedMsg = "Characteristic CSV is empty — enter rows, import a CSV, or click a preset.";
              invalidateFai(faiRejectedMsg);
              return;
            }
            faiRejected = false;
            faiRejectedMsg = "";
          } else {
            st.part_number = pnInp.value;
            st.revision = revInp.value;
            st.serial_number = snInp.value;
          }
          run(false);
        },
      });
      ruleBtns[r.id] = b;
      ruleBar.appendChild(b);
    }

    fileInp.addEventListener("change", () => {
      const f = fileInp.files && fileInp.files[0];
      if (!f) return;
      const gen = ++importGen;
      const snapPn = pnInp.value;
      const snapRev = revInp.value;
      const snapSn = snInp.value;
      // Immediately clear textarea & prior deliverables and enter blocked custom mode so neither
      // pending reads nor failed/aborted imports can ever resurrect previous measurements.
      importPending = true;
      st.inputMode = "custom";
      st.part_number = snapPn;
      st.revision = snapRev;
      st.serial_number = snapSn;
      st.rows_csv = "";
      csvTa.value = "";
      lastSyncedCsv = "";
      faiRejected = true;
      faiRejectedMsg = `Importing ${f.name || "CSV"}\u2026`;
      invalidateFai(faiRejectedMsg);

      if (f.size === 0) {
        importPending = false;
        faiRejectedMsg = "Imported CSV file is empty (0 bytes) — refusing preset fallback.";
        invalidateFai(faiRejectedMsg);
        return;
      }
      if (f.size > 512 * 1024) {
        importPending = false;
        faiRejectedMsg = "Imported CSV exceeds 512 KiB browser cap.";
        invalidateFai(faiRejectedMsg);
        return;
      }
      const reader = new FileReader();
      reader.onload = () => {
        if (gen !== importGen) return;
        importPending = false;
        const rawCsv = String(reader.result || "");
        st.inputMode = "custom";
        st.part_number = snapPn;
        st.revision = snapRev;
        st.serial_number = snapSn;
        st.rows_csv = rawCsv;
        csvTa.value = rawCsv;
        lastSyncedCsv = rawCsv;
        if (!rawCsv.trim()) {
          faiRejected = true;
          faiRejectedMsg = "Imported CSV contains no characteristic rows — refusing preset fallback.";
          invalidateFai(faiRejectedMsg);
          return;
        }
        faiRejected = false;
        faiRejectedMsg = "";
        run(false);
      };
      const failRead = (why) => {
        if (gen !== importGen) return;
        importPending = false;
        st.inputMode = "custom";
        st.part_number = snapPn;
        st.revision = snapRev;
        st.serial_number = snapSn;
        st.rows_csv = "";
        csvTa.value = "";
        lastSyncedCsv = "";
        faiRejected = true;
        faiRejectedMsg = why;
        invalidateFai(faiRejectedMsg);
      };
      reader.onerror = () => failRead("Could not read imported CSV file.");
      reader.onabort = () => failRead("CSV file import was aborted.");
      reader.readAsText(f);
    });

    const evalBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Evaluate Batch & Rebuild PDF + ZIP",
      onclick: () => {
        importGen += 1;
        importPending = false;
        st.inputMode = "custom";
        st.part_number = pnInp.value;
        st.revision = revInp.value;
        st.serial_number = snInp.value;
        st.rows_csv = csvTa.value;
        lastSyncedCsv = st.rows_csv;
        if (!st.rows_csv.trim()) {
          faiRejected = true;
          faiRejectedMsg = "Characteristic CSV is empty — enter rows, import a CSV, or click a preset.";
          invalidateFai(faiRejectedMsg);
          return;
        }
        faiRejected = false;
        faiRejectedMsg = "";
        run(false);
      },
    });
    const uploadLbl = el("label", { className: "wb-btn", for: "wb-fai-file", textContent: "Import Balloon CSV (up to 50)" });

    const btnPdf = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Download Multi-Page PDF",
      onclick: () => {
        if (lastRes && lastRes.pdf_base64) {
          triggerDownload(lastRes.part_number + "-" + lastRes.serial_number + "-AS9102.pdf", base64ToBytes(lastRes.pdf_base64), "application/pdf");
        }
      },
    });
    const btnCsv = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download Form 3 CSV",
      onclick: () => {
        if (lastRes && lastRes.form3_csv) {
          triggerDownload(lastRes.part_number + "-" + lastRes.serial_number + "-form3.csv", lastRes.form3_csv, "text/csv;charset=utf-8");
        }
      },
    });
    const btnJson = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download Canonical JSON",
      onclick: () => {
        if (lastRes && lastRes.records_json) {
          triggerDownload(lastRes.part_number + "-" + lastRes.serial_number + "-records.json", lastRes.records_json, "application/json;charset=utf-8");
        }
      },
    });
    const btnZip = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download Verified Result Package .zip",
      onclick: () => {
        if (lastRes && lastRes.package_base64) {
          triggerDownload(lastRes.part_number + "-" + lastRes.serial_number + "-fai-package.zip", base64ToBytes(lastRes.package_base64), "application/zip");
        }
      },
    });
    const btnVerify = el("button", {
      type: "button",
      className: "wb-btn ok",
      textContent: "Verify FAI .zip in Tab 4",
      onclick: () => {
        if (!lastRes || !lastRes.package_base64 || !ctx || !ctx.sharedState || !ctx.activate) return;
        const zipBytes = base64ToBytes(lastRes.package_base64);
        const zipName = lastRes.part_number + "-" + lastRes.serial_number + "-fai-package.zip";
        if (typeof ctx.sharedState.setActivePackage === "function") {
          ctx.sharedState.setActivePackage({
            bytes: zipBytes,
            name: zipName,
            form3Csv: lastRes.form3_csv,
            source: "fai",
          });
        } else {
          ctx.sharedState.activeZipBytes = zipBytes;
          ctx.sharedState.originalZipBytes = zipBytes.slice();
          ctx.sharedState.originalForm3Csv = lastRes.form3_csv;
          ctx.sharedState.activeZipName = zipName;
          ctx.sharedState.pkgSource = "fai";
          ctx.sharedState.isTampered = false;
        }
        ctx.activate("verify", true);
      },
    });
    dlBar.appendChild(el("strong", { textContent: "Deterministic Deliverables:" }));
    dlBar.appendChild(btnPdf);
    dlBar.appendChild(btnCsv);
    dlBar.appendChild(btnJson);
    dlBar.appendChild(btnZip);
    dlBar.appendChild(btnVerify);

    const faiDeliverableBtns = [btnPdf, btnCsv, btnJson, btnZip, btnVerify];
    function setFaiDeliverablesEnabled(enabled) {
      for (const b of faiDeliverableBtns) b.disabled = !enabled;
    }

    function invalidateFai(errMsg) {
      lastRes = null;
      setFaiDeliverablesEnabled(false);
      kvWrap.textContent = "";
      tableWrap.textContent = "";
      digestP.textContent = "";
      verdictBox.className = "wb-verdict bad";
      verdictBox.textContent = errMsg;
      if (ctx && ctx.sharedState && ctx.sharedState.pkgSource === "fai") {
        if (typeof ctx.sharedState.setActivePackage === "function") {
          ctx.sharedState.setActivePackage(null);
        }
        if (typeof ctx.sharedState.clearVerifyView === "function") {
          ctx.sharedState.clearVerifyView(
            "No active package — previous Batch FAI evaluation failed. Drop a .zip file or click Load Sample Aerospace Package."
          );
        }
      }
    }

    function run(syncInputs) {
      setActiveButton(presetBtns, st.inputMode === "custom" ? "" : st.preset);
      setActiveButton(ruleBtns, st.rule);
      if (faiRejected) {
        invalidateFai(faiRejectedMsg || "Batch FAI input rejected.");
        return;
      }
      const req = { preset: st.preset, rule: st.rule };
      if (st.part_number) req.part_number = st.part_number;
      if (st.revision) req.revision = st.revision;
      if (st.serial_number) req.serial_number = st.serial_number;
      if (st.inputMode === "custom") {
        if (!st.rows_csv.trim()) {
          faiRejected = true;
          faiRejectedMsg = "Characteristic CSV is empty — refusing preset fallback.";
          invalidateFai(faiRejectedMsg);
          return;
        }
        req.rows_csv = st.rows_csv;
      }

      const out = callKernel({ op: "workbench.fai_export", params: req });
      if (!out.ok) {
        faiRejected = true;
        faiRejectedMsg = out.error || "Batch FAI export failed";
        invalidateFai(faiRejectedMsg);
        return;
      }
      const r = out.result;
      lastRes = r;
      faiRejected = false;
      faiRejectedMsg = "";
      setFaiDeliverablesEnabled(true);
      if (syncInputs) {
        pnInp.value = r.part_number;
        revInp.value = r.revision;
        snInp.value = r.serial_number;
        csvTa.value = r.input_csv || "";
        lastSyncedCsv = csvTa.value;
      } else if (st.inputMode === "custom") {
        lastSyncedCsv = csvTa.value;
      }

      const cls = r.overall_verdict === "CONFORMS" ? "ok" : r.overall_verdict === "INDETERMINATE" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      const ndSuffix = r.not_decidable_count ? ", " + r.not_decidable_count + " not decidable" : "";
      verdictBox.appendChild(el("strong", { textContent: r.overall_verdict + " · " + r.balloon_count + " Balloons (" + r.conforms_count + " pass, " + r.nonconforms_count + " fail, " + r.indeterminate_count + " indet" + ndSuffix + ")" }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: r.pdf_pages + " PDF page(s) · " + r.package_bytes + " B ZIP (" + fmt(out.ms, 1) + " ms)" }));

      renderKV(kvWrap, [
        ["Part / Rev / Serial", r.part_number + " / " + r.revision + " / " + r.serial_number, ""],
        ["Decision Rule", r.rule_id, ""],
        ["Deterministic PDF", r.pdf_pages + " page(s) · " + r.pdf_bytes + " bytes · " + r.pdf_digest.slice(0, 23) + "\u2026", "ok"],
        ["Verified Result Package", r.verified_members + " members · " + r.package_bytes + " bytes · " + r.package_digest.slice(0, 23) + "\u2026", "ok"],
      ]);

      tableWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "#" }),
        el("th", { textContent: "Characteristic" }),
        el("th", { textContent: "Limits (mm)" }),
        el("th", { textContent: "Measured (KNP-1)" }),
        el("th", { textContent: "Dev (mm)" }),
        el("th", { textContent: "u (\u00b5m)" }),
        el("th", { textContent: "Outcome" }),
      ])]));
      const tb = el("tbody");
      for (const c of r.characteristics || []) {
        const pcls = c.outcome === "CONFORMS" ? "pill ok" : c.outcome === "INDETERMINATE" ? "pill spec" : "pill red";
        const limStr = (c.nominal_mm === 0 && c.lsl_mm === 0 && c.usl_mm > 0)
          ? ("\u2264 " + fmt(c.usl_mm, 3))
          : (fmt(c.lsl_mm, 3) + " .. " + fmt(c.usl_mm, 3));
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: String(c.balloon) }),
          el("td", { textContent: c.name }),
          el("td", { className: "n", textContent: limStr }),
          el("td", { className: "n", textContent: c.formatted_mm + " mm" }),
          el("td", { className: "n", textContent: fmtSigned(c.deviation_mm, 4) }),
          el("td", { className: "n", textContent: fmt(c.u_um, 1) }),
          el("td", {}, [el("span", { className: pcls, textContent: c.outcome })]),
        ]));
      }
      tbl.appendChild(tb);
      tableWrap.appendChild(tbl);
      digestP.textContent = "Pipeline: fid-num (fmt.length@1) + fid-kdec + fid-report-pdf + fid-pkg · Records SHA-256: " + r.records_digest;
    }

    const editBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { for: "wb-fai-pn", textContent: "Part Number" }), pnInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-fai-rev", textContent: "Revision" }), revInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-fai-sn", textContent: "Serial / Lot" }), snInp]),
      ]),
      el("label", { for: "wb-fai-csv", className: "mono", textContent: "Editable Balloon Table CSV (up to 50 balloons: balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um):" }),
      csvTa,
      el("div", { className: "wb-actions" }, [evalBtn, uploadLbl, fileInp]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Generate a complete AS9102 / PPAP First-Article Inspection pack for up to 50 ballooned characteristics — multi-page deterministic PDF ("),
      el("code", { textContent: "fid-report-pdf" }),
      document.createTextNode("), Form 3 CSV, canonical JSON, and verified "),
      el("code", { textContent: "fid-pkg" }),
      document.createTextNode(" Result Package "),
      el("code", { textContent: ".zip" }),
      document.createTextNode("."),
    ]));
    panel.appendChild(presetBar);
    panel.appendChild(ruleBar);
    panel.appendChild(verdictBox);
    panel.appendChild(dlBar);
    panel.appendChild(kvWrap);
    panel.appendChild(editBox);
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run: () => run(true) };
  }

  WB.registerTab({ id: "kernel", label: "19. Kernel Registry", mount: mountKernelTab });
  WB.registerTab({ id: "qif", label: "20. QIF 3.0 XML Audit", mount: mountQifTab });
  WB.registerTab({ id: "replay", label: "21. REP-1 Replay Diff", mount: mountReplayTab });
  WB.registerTab({ id: "units", label: "22. KNP-1 & ISO 286", mount: mountUnitsTab });
  WB.registerTab({ id: "fai", label: "23. Batch FAI Pack", mount: mountFaiTab });
})();
