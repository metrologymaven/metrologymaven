/* Metrology Maven Live Workbench — Wave 3 GD&T Standards, MMC Bonus, Bolt Patterns,
 * GUM+MCM Uncertainty, and ISO 14253-1 Decision Risk Tabs (strict CSP, zero inline CSS).
 * Registers 5 interactive WASM-backed tabs onto window.MMWorkbench:
 *   9.  #dmt     — ASME Y14.5-2018 vs ISO 1101 / ISO 8015 Comparator (fid-gps::dmt)
 *   10. #fcf     — FCF + MMC/LMC Bonus, Virtual Condition & Datum Shift (fid-gps)
 *   11. #pattern — Multi-Hole Bolt Pattern PLTZF vs Floating FRTZF (fid-gps)
 *   12. #unc     — GUM LPU vs Seeded Philox Monte Carlo Thermal Budget (fid-kunc + fid-stats)
 *   13. #risk    — ISO 14253-1 Guard-Band Acceptance Zones & PFA/PFR Risk Curves (fid-kdec)
 */
(function () {
  "use strict";
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!WB) return;

  const { el, sel, callKernel, renderKV, fmt, triggerDownload } = WB;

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
      setDisabled(dis) {
        inp.disabled = !!dis;
      },
    };
  }

  function clearAndAppend(parent, node) {
    parent.textContent = "";
    parent.appendChild(node);
  }

  function setActiveButton(btnMap, activeKey) {
    for (const [k, btn] of Object.entries(btnMap)) {
      const on = k === activeKey;
      btn.className = "lab-btn" + (on ? " active" : "");
      btn.setAttribute("aria-pressed", on ? "true" : "false");
    }
  }

  // ---------------------------------------------------------------- Tab 9: ASME vs ISO GD&T
  function mountDmtTab(panel) {
    let selectedId = "size_envelope";
    let builtCalloutControls = false;
    const calloutBtns = {};
    const tableRowBtns = {};

    const bar = el("div", { className: "lab-bar" });
    const headerRow = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const colsWrap = el("div", { className: "two" });
    const divergeBox = el("div", { className: "notice" });
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    function ensureStaticCalloutDom(callouts) {
      if (builtCalloutControls) return;
      builtCalloutControls = true;
      for (const c of callouts) {
        const b = el("button", {
          type: "button",
          className: "lab-btn",
          "aria-pressed": "false",
          textContent: c.symbol + " " + c.title,
          onclick: () => {
            selectedId = c.id;
            run();
          },
        });
        calloutBtns[c.id] = b;
        bar.appendChild(b);
      }

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Callout" }),
            el("th", { textContent: "ASME Clause" }),
            el("th", { textContent: "ISO Clause" }),
            el("th", { textContent: "Kernel Algorithm" }),
            el("th", { textContent: "Action" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          callouts.map((c) => {
            const rb = el("button", {
              type: "button",
              className: "wb-mini-btn",
              textContent: "Compare",
              onclick: () => {
                selectedId = c.id;
                run();
              },
            });
            tableRowBtns[c.id] = rb;
            return el("tr", {}, [
              el("td", { textContent: c.symbol + " " + c.title }),
              el("td", { className: "mono", textContent: c.asme_clause }),
              el("td", { className: "mono", textContent: c.iso_clause }),
              el("td", { className: "mono", textContent: c.mm_algorithm }),
              el("td", {}, [rb]),
            ]);
          })
        ),
      ]);
      clearAndAppend(tableWrap, tbl);
    }

    function render(res) {
      ensureStaticCalloutDom(res.callouts);
      setActiveButton(calloutBtns, selectedId);
      for (const [id, rb] of Object.entries(tableRowBtns)) {
        const on = id === selectedId;
        rb.className = "wb-mini-btn" + (on ? " active" : "");
        rb.textContent = on ? "Viewing" : "Compare";
      }

      const s = res.selected;
      headerRow.className = "wb-verdict";
      headerRow.textContent = "";
      headerRow.appendChild(el("strong", { textContent: s.symbol + "  " + s.title }));
      headerRow.appendChild(
        el("div", { className: "wb-actions" }, [
          el("span", { className: "pill p", textContent: s.mm_algorithm }),
          el("span", { className: "pill spec", textContent: s.interpretation }),
        ])
      );

      const fixtureTag = res.dmt_table_synthetic ? "synthetic schema fixture: " : "table status: ";
      colsWrap.textContent = "";
      colsWrap.appendChild(
        el("div", { className: "col" }, [
          el("span", { className: "pill p", textContent: s.asme_clause }),
          el("h3", { textContent: "ASME Y14.5-2018 Semantics" }),
          el("p", { textContent: s.asme_semantics }),
          el("p", {
            className: "mono muted",
            textContent: "DMT key: " + s.asme_key + " (" + fixtureTag + s.asme_table_status + ")",
          }),
        ])
      );
      colsWrap.appendChild(
        el("div", { className: "col" }, [
          el("span", { className: "pill ok", textContent: s.iso_clause }),
          el("h3", { textContent: "ISO 1101 / ISO 8015 Semantics" }),
          el("p", { textContent: s.iso_semantics }),
          el("p", {
            className: "mono muted",
            textContent: "DMT key: " + s.iso_key + " (" + fixtureTag + s.iso_table_status + ")",
          }),
        ])
      );

      divergeBox.textContent = "";
      divergeBox.appendChild(el("b", { textContent: "Key inspection divergence: " }));
      divergeBox.appendChild(document.createTextNode(s.key_divergence));

      digestP.textContent =
        "DMT schema: " +
        res.dmt_table_version +
        " (synthetic schema fixture · " +
        res.dmt_table_row_count +
        " rows) · table SHA-256: " +
        res.dmt_table_digest +
        " · Clean-room paraphrase (clause citations only, D-045 provisional).";
    }

    function run() {
      const out = callKernel({ op: "workbench.dmt_compare", params: { callout: selectedId } });
      if (!out.ok) {
        headerRow.className = "wb-verdict bad";
        headerRow.textContent = out.error || "DMT resolution failed";
        return;
      }
      render(out.result);
    }

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Compare ASME Y14.5-2018 vs ISO 1101 / ISO 8015 callout semantics backed by Metrology Maven's canonical Dialect Mapping Table ("),
        el("code", { textContent: "fid-gps::dmt::DmtTable" }),
        document.createTextNode(")."),
      ])
    );
    panel.appendChild(bar);
    panel.appendChild(headerRow);
    panel.appendChild(colsWrap);
    panel.appendChild(divergeBox);
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 10: FCF & MMC/LMC Bonus
  function mountFcfTab(panel) {
    const st = {
      feature_kind: "hole",
      modifier: "MMC",
      nominal_dia_mm: 10.0,
      size_tol_plus_mm: 0.10,
      size_tol_minus_mm: 0.10,
      actual_dia_mm: 10.06,
      geo_tol_mm: 0.10,
      dx_mm: 0.055,
      dy_mm: -0.042,
      datum_b_modifier: "MMB",
      datum_b_mmc_mm: 20.00,
      datum_b_actual_mm: 20.04,
    };
    let activePresetId = "mmc_rescue";

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const fcfStrip = el("div", { className: "fcf" });
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const kindSel = el("select", { className: "lab-select", "aria-label": "Feature kind" }, [
      el("option", { value: "hole", textContent: "Internal Feature (Hole)" }),
      el("option", { value: "pin", textContent: "External Feature (Pin / Shaft)" }),
    ]);
    const modSel = el("select", { className: "lab-select", "aria-label": "Material condition modifier" }, [
      el("option", { value: "MMC", textContent: "MMC (M) — Bonus as feature departs MMC" }),
      el("option", { value: "LMC", textContent: "LMC (L) — Bonus as feature departs LMC" }),
      el("option", { value: "RFS", textContent: "RFS / Regardless of Feature Size (0 bonus)" }),
    ]);
    const dbSel = el("select", { className: "lab-select", "aria-label": "Datum B modifier" }, [
      el("option", { value: "MMB", textContent: "Datum B at MMB (M) — Hole shift" }),
      el("option", { value: "RMB", textContent: "Datum B at RMB — Rigid datum" }),
    ]);

    const clearPresetMark = () => {
      activePresetId = "";
      setActiveButton(presetBtns, "");
    };
    const sActual = makeSlider("wb-fcf-dia", "Actual Diameter", 9.85, 10.15, 0.005, st.actual_dia_mm, (v) => fmt(v, 3) + " mm", (v) => { clearPresetMark(); st.actual_dia_mm = v; run(); });
    const sGeoTol = makeSlider("wb-fcf-tol", "Base Position Tol (\u2300)", 0.02, 0.30, 0.01, st.geo_tol_mm, (v) => "\u2300" + fmt(v, 3) + " mm", (v) => { clearPresetMark(); st.geo_tol_mm = v; run(); });
    const sDx = makeSlider("wb-fcf-dx", "Measured \u0394X", -0.15, 0.15, 0.005, st.dx_mm, (v) => (v >= 0 ? "+" : "") + fmt(v, 3) + " mm", (v) => { clearPresetMark(); st.dx_mm = v; run(); });
    const sDy = makeSlider("wb-fcf-dy", "Measured \u0394Y", -0.15, 0.15, 0.005, st.dy_mm, (v) => (v >= 0 ? "+" : "") + fmt(v, 3) + " mm", (v) => { clearPresetMark(); st.dy_mm = v; run(); });
    const sDbActual = makeSlider("wb-fcf-db", "Datum B Hole Actual \u2300 (MMB 20.00)", 19.98, 20.12, 0.005, st.datum_b_actual_mm, (v) => fmt(v, 3) + " mm", (v) => { clearPresetMark(); st.datum_b_actual_mm = v; run(); });

    kindSel.addEventListener("change", () => { clearPresetMark(); st.feature_kind = kindSel.value; run(); });
    modSel.addEventListener("change", () => { clearPresetMark(); st.modifier = modSel.value; run(); });
    dbSel.addEventListener("change", () => {
      clearPresetMark();
      st.datum_b_modifier = dbSel.value;
      sDbActual.setDisabled(st.datum_b_modifier !== "MMB");
      run();
    });

    function applyPreset(id, p) {
      activePresetId = id;
      setActiveButton(presetBtns, activePresetId);
      Object.assign(st, p);
      kindSel.value = st.feature_kind;
      modSel.value = st.modifier;
      dbSel.value = st.datum_b_modifier;
      sActual.set(st.actual_dia_mm);
      sGeoTol.set(st.geo_tol_mm);
      sDx.set(st.dx_mm);
      sDy.set(st.dy_mm);
      sDbActual.set(st.datum_b_actual_mm);
      sDbActual.setDisabled(st.datum_b_modifier !== "MMB");
      run();
    }

    const presets = [
      { id: "mmc_rescue", label: "Hole Rescued by MMC Bonus", cfg: { feature_kind: "hole", modifier: "MMC", actual_dia_mm: 10.06, geo_tol_mm: 0.10, dx_mm: 0.055, dy_mm: -0.042, datum_b_modifier: "MMB", datum_b_actual_mm: 20.04 } },
      { id: "rfs_fail", label: "Same Hit Under RFS (Fails)", cfg: { feature_kind: "hole", modifier: "RFS", actual_dia_mm: 10.06, geo_tol_mm: 0.10, dx_mm: 0.055, dy_mm: -0.042, datum_b_modifier: "RMB", datum_b_actual_mm: 20.00 } },
      { id: "oos_fail", label: "Out-of-Size Hole (No Bonus)", cfg: { feature_kind: "hole", modifier: "MMC", actual_dia_mm: 10.13, geo_tol_mm: 0.10, dx_mm: 0.030, dy_mm: 0.020, datum_b_modifier: "RMB", datum_b_actual_mm: 20.00 } },
      { id: "pin_lmc", label: "Pin at LMC (Wall Control)", cfg: { feature_kind: "pin", modifier: "LMC", actual_dia_mm: 10.04, geo_tol_mm: 0.08, dx_mm: 0.048, dy_mm: 0.036, datum_b_modifier: "RMB", datum_b_actual_mm: 20.00 } },
    ];
    for (const p of presets) {
      const b = el("button", {
        type: "button",
        className: "lab-btn" + (p.id === activePresetId ? " active" : ""),
        "aria-pressed": p.id === activePresetId ? "true" : "false",
        textContent: p.label,
        onclick: () => applyPreset(p.id, p.cfg),
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    function drawBullseye(r) {
      const W = 420, H = 300, cx = 210, cy = 148;
      const rBase = 0.5 * r.base_tol_mm;
      const rEff = 0.5 * r.effective_tol_mm;
      const rAct = r.radial_dev_mm;
      const maxR = Math.max(rBase, rEff, rAct, 0.05) * 1.28;
      const pxPerMm = 112 / maxR;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Position tolerance zone bullseye diagram" });
      svg.appendChild(sel("line", { class: "svg-axis", x1: 30, y1: cy, x2: W - 30, y2: cy }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: cx, y1: 24, x2: cx, y2: H - 28 }));

      // Expanded MMC/LMC tolerance zone circle
      svg.appendChild(sel("circle", {
        class: r.bonus_tol_mm > 1e-9 ? "svg-accept" : "svg-zone",
        cx, cy, r: (rEff * pxPerMm).toFixed(2),
      }));
      // Base RFS tolerance zone circle
      svg.appendChild(sel("circle", {
        class: "svg-dash",
        cx, cy, r: (rBase * pxPerMm).toFixed(2),
      }));

      // Deviation vector & measured axis center
      const mx = cx + r.dx_mm * pxPerMm;
      const my = cy - r.dy_mm * pxPerMm;
      const posOk = r.position_conforms !== undefined ? r.position_conforms : r.margin_mm >= 0;
      svg.appendChild(sel("line", { class: posOk ? "svg-fit" : "svg-bad", x1: cx, y1: cy, x2: mx.toFixed(2), y2: my.toFixed(2) }));
      svg.appendChild(sel("circle", { class: "svg-pt", cx, cy, r: "3.5" }));
      svg.appendChild(sel("circle", { class: posOk ? "svg-pt" : "svg-pt outlier", cx: mx.toFixed(2), cy: my.toFixed(2), r: "5.5" }));

      svg.appendChild(sel("text", { class: "svg-lbl", x: 14, y: 20 }, "Base RFS \u2300" + fmt(r.base_tol_mm, 3) + " mm  |  Effective \u2300" + fmt(r.effective_tol_mm, 3) + " mm"));
      svg.appendChild(sel("text", { class: "svg-cap", x: 14, y: H - 10 }, "Actual Pos \u2300" + fmt(r.actual_pos_mm, 4) + " mm  (\u0394X=" + fmt(r.dx_mm, 3) + ", \u0394Y=" + fmt(r.dy_mm, 3) + " mm)"));
      clearAndAppend(svgBox, svg);
    }

    function run() {
      const out = callKernel({ op: "workbench.gdt_fcf", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "FCF evaluation failed";
        return;
      }
      const r = out.result;
      fcfStrip.textContent = "";
      for (const seg of r.fcf_text.split(" | ")) {
        fcfStrip.appendChild(el("span", { className: seg.startsWith("\u2316") ? "sym" : "", textContent: seg }));
      }

      const posOk = r.position_conforms !== undefined ? r.position_conforms : r.margin_mm >= 0;
      const vCls = r.overall_conforms ? "ok" : "bad";
      verdictBox.className = "wb-verdict " + vCls;
      verdictBox.textContent = "";
      const vTitle = !r.size_conforms
        ? "NONCONFORMS — OUT OF SIZE LIMITS"
        : r.datum_b_violates_mmb
          ? (!posOk ? "NONCONFORMS — POSITION & DATUM B MMB" : "NONCONFORMS — DATUM B VIOLATES MMB")
          : r.rescued_by_bonus
            ? "CONFORMS — RESCUED BY " + r.modifier + " BONUS (+" + fmt(r.bonus_tol_mm, 3) + " mm)"
            : r.overall_conforms
              ? "CONFORMS — INSIDE TOLERANCE ZONE"
              : "NONCONFORMS — EXCEEDS EFFECTIVE ZONE";
      verdictBox.appendChild(el("strong", { textContent: vTitle }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: "Actual \u2300" + r.actual_pos_formatted + " mm vs \u2300" + fmt(r.effective_tol_mm, 4) + " mm" }));

      drawBullseye(r);

      const dbText = r.datum_b_violates_mmb
        ? "0.0000 mm (violates MMB!)"
        : fmt(r.datum_shift_mm, 4) + " mm";
      const dbCls = r.datum_b_violates_mmb ? "bad" : r.datum_shift_mm > 0 ? "warn" : "";

      renderKV(kvWrap, [
        ["Actual Position (fid-gps)", "\u2300" + r.actual_pos_formatted + " mm", posOk ? "ok" : "bad"],
        ["Bonus Tolerance", "+" + fmt(r.bonus_tol_mm, 4) + " mm", r.bonus_tol_mm > 0 ? "ok" : ""],
        ["Effective Zone", "\u2300" + fmt(r.effective_tol_mm, 4) + " mm", ""],
        ["Remaining Margin", (r.margin_mm >= 0 ? "+" : "") + fmt(r.margin_mm, 4) + " mm", posOk ? "ok" : "bad"],
        ["Size Status", fmt(r.actual_dia_mm, 3) + " mm [" + fmt(r.size_min_mm, 2) + ".." + fmt(r.size_max_mm, 2) + "]", r.size_conforms ? "ok" : "bad"],
        ["Virtual Condition (VC)", "\u2300" + fmt(r.virtual_condition_mm, 4) + " mm", ""],
        ["Resultant Condition (RC)", "\u2300" + fmt(r.resultant_condition_mm, 4) + " mm", ""],
        ["Datum B Shift (" + st.datum_b_modifier + ")", dbText, dbCls],
      ]);

      digestP.textContent =
        "Kernel op: workbench.gdt_fcf · Zone evaluator: " +
        r.algorithm_id +
        " · Formatter: fmt.length@1 · RFS pass: " +
        (r.rfs_conforms ? "yes" : "no") +
        " · MMC=" + fmt(r.mmc_mm, 2) + " mm · LMC=" + fmt(r.lmc_mm, 2) + " mm";
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "lab-bar" }, [kindSel, modSel, dbSel]),
      el("div", { className: "wb-slider-grid" }, [sActual.wrap, sGeoTol.wrap, sDx.wrap, sDy.wrap, sDbActual.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Evaluate True Position under RFS, MMC, or LMC with exact Virtual Condition, Resultant Condition, Datum B MMB shift, and "),
        el("code", { textContent: "fid-gps::ZoneShape::Cylinder" }),
        document.createTextNode(" usage."),
      ])
    );
    panel.appendChild(presetBar);
    panel.appendChild(fcfStrip);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [svgBox, controlsBox]));
    panel.appendChild(kvWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 11: Bolt Pattern (PLTZF vs FRTZF)
  function mountPatternTab(panel) {
    const st = {
      preset: "bolt_circle_6",
      modifier: "MMC",
      pltzf_tol_mm: 0.25,
      frtzf_tol_mm: 0.08,
      fixture_dx_mm: 0.085,
      fixture_dy_mm: -0.060,
      fixture_rot_deg: 0.14,
    };
    let viewMode = "frtzf";
    let lastCsv = "";

    const presetBar = el("div", { className: "lab-bar" });
    const modeBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const modeBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const tableWrap = el("div", { className: "tbl" });
    const dlBar = el("div", { className: "wb-downloads" });

    const sPl = makeSlider("wb-pat-pl", "PLTZF [A|B|C] Tol", 0.05, 0.60, 0.01, st.pltzf_tol_mm, (v) => "\u2300" + fmt(v, 2) + " mm", (v) => { st.pltzf_tol_mm = v; run(); });
    const sFr = makeSlider("wb-pat-fr", "FRTZF [A] Tol", 0.02, 0.30, 0.01, st.frtzf_tol_mm, (v) => "\u2300" + fmt(v, 2) + " mm", (v) => { st.frtzf_tol_mm = v; run(); });
    const sFx = makeSlider("wb-pat-dx", "Fixture Shift \u0394X", -0.20, 0.20, 0.005, st.fixture_dx_mm, (v) => (v >= 0 ? "+" : "") + fmt(v, 3) + " mm", (v) => { st.fixture_dx_mm = v; run(); });
    const sFy = makeSlider("wb-pat-dy", "Fixture Shift \u0394Y", -0.20, 0.20, 0.005, st.fixture_dy_mm, (v) => (v >= 0 ? "+" : "") + fmt(v, 3) + " mm", (v) => { st.fixture_dy_mm = v; run(); });
    const sRot = makeSlider("wb-pat-rot", "Fixture Twist", -0.40, 0.40, 0.02, st.fixture_rot_deg, (v) => (v >= 0 ? "+" : "") + fmt(v, 2) + "\u00b0", (v) => { st.fixture_rot_deg = v; run(); });

    const modSel = el("select", { className: "lab-select", "aria-label": "Pattern modifier" }, [
      el("option", { value: "MMC", textContent: "MMC (M) — Per-hole bonus active" }),
      el("option", { value: "RFS", textContent: "RFS — Zero bonus" }),
    ]);
    modSel.addEventListener("change", () => { st.modifier = modSel.value; run(); });

    for (const p of [
      { id: "bolt_circle_6", label: "6-Hole Flange Bolt Circle" },
      { id: "manifold_grid_8", label: "8-Hole Manifold Grid" },
      { id: "bracket_4", label: "4-Hole Mounting Bracket" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => { st.preset = p.id; run(); },
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    for (const m of [
      { id: "pltzf", label: "View Datum-Locked PLTZF [A|B|C]" },
      { id: "frtzf", label: "View Floating FRTZF SE(2) Best-Fit" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: m.label,
        onclick: () => { viewMode = m.id; run(); },
      });
      modeBtns[m.id] = b;
      modeBar.appendChild(b);
    }
    modeBar.appendChild(modSel);

    function drawPatternSvg(res) {
      const W = 460, H = 310;
      let minX = 1e9, maxX = -1e9, minY = 1e9, maxY = -1e9;
      for (const h of res.holes) {
        if (h.nom_x_mm < minX) minX = h.nom_x_mm;
        if (h.nom_x_mm > maxX) maxX = h.nom_x_mm;
        if (h.nom_y_mm < minY) minY = h.nom_y_mm;
        if (h.nom_y_mm > maxY) maxY = h.nom_y_mm;
      }
      const span = Math.max(maxX - minX, maxY - minY, 20);
      const cx0 = 0.5 * (minX + maxX);
      const cy0 = 0.5 * (minY + maxY);
      const scale = Math.min(W - 120, H - 100) / span;
      const toSvg = (x, y) => [W * 0.5 + (x - cx0) * scale, H * 0.5 - (y - cy0) * scale];

      // Compute one consistent deviation magnification (px per mm) across all holes so
      // every zone circle radius (0.5 * effTol * devPxPerMm) and measured offset vector
      // share the exact same scale (point lies inside circle IFF actual_pos <= eff_tol).
      let maxEffR = 0.01;
      for (const h of res.holes) {
        const effR = 0.5 * (viewMode === "frtzf" ? h.frtzf_eff_tol_mm : h.pltzf_eff_tol_mm);
        if (effR > maxEffR) maxEffR = effR;
      }
      const devPxPerMm = 20.0 / maxEffR;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Bolt pattern PLTZF and FRTZF deviation plot" });
      svg.appendChild(sel("line", { class: "svg-axis", x1: 24, y1: H * 0.5, x2: W - 24, y2: H * 0.5 }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: W * 0.5, y1: 24, x2: W * 0.5, y2: H - 24 }));

      for (const h of res.holes) {
        const [nx, ny] = toSvg(h.nom_x_mm, h.nom_y_mm);
        const mxMm = viewMode === "frtzf" ? h.frtzf_x_mm : h.meas_x_mm;
        const myMm = viewMode === "frtzf" ? h.frtzf_y_mm : h.meas_y_mm;
        const ok = viewMode === "frtzf" ? h.frtzf_ok : h.pltzf_ok;
        const effTol = viewMode === "frtzf" ? h.frtzf_eff_tol_mm : h.pltzf_eff_tol_mm;
        const zonePx = 0.5 * effTol * devPxPerMm;
        const rawDx = (mxMm - h.nom_x_mm) * devPxPerMm;
        const rawDy = -(myMm - h.nom_y_mm) * devPxPerMm;
        const vecLen = Math.hypot(rawDx, rawDy);
        const maxVecPx = 46.0;
        const clampK = vecLen > maxVecPx ? maxVecPx / vecLen : 1.0;
        const dxPx = rawDx * clampK;
        const dyPx = rawDy * clampK;

        svg.appendChild(sel("circle", { class: ok ? "svg-accept" : "svg-hull", cx: nx.toFixed(1), cy: ny.toFixed(1), r: zonePx.toFixed(1) }));
        svg.appendChild(sel("line", { class: ok ? "svg-fit" : "svg-bad", x1: nx.toFixed(1), y1: ny.toFixed(1), x2: (nx + dxPx).toFixed(1), y2: (ny + dyPx).toFixed(1) }));
        svg.appendChild(sel("circle", { class: ok ? "svg-pt" : "svg-pt outlier", cx: (nx + dxPx).toFixed(1), cy: (ny + dyPx).toFixed(1), r: "4.2" }));
        svg.appendChild(sel("text", { class: "svg-lbl", x: (nx + zonePx + 5).toFixed(1), y: (ny - 4).toFixed(1) }, h.id));
      }

      svg.appendChild(sel("text", { class: "svg-lbl", x: 14, y: 19 }, (viewMode === "frtzf" ? "FRTZF Floating Pattern" : "PLTZF Datum-Locked [A|B|C]") + " · " + res.title));
      svg.appendChild(sel("text", { class: "svg-cap", x: 14, y: H - 10 }, "SE(2) best-fit shift: tx=" + fmt(res.bestfit_tx_mm, 4) + " mm, ty=" + fmt(res.bestfit_ty_mm, 4) + " mm, rot=" + fmt(res.bestfit_rot_deg, 3) + "\u00b0"));
      clearAndAppend(svgBox, svg);
    }

    function run() {
      setActiveButton(presetBtns, st.preset);
      setActiveButton(modeBtns, viewMode);
      const out = callKernel({ op: "workbench.pattern_eval", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Pattern evaluation failed";
        return;
      }
      const r = out.result;
      lastCsv = r.csv || "";

      const bothOk = r.pltzf_conforms && r.frtzf_conforms;
      verdictBox.className = "wb-verdict " + (bothOk ? "ok" : r.frtzf_conforms ? "warn" : "bad");
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: bothOk
            ? "COMPOSITE PATTERN CONFORMS (PLTZF + FRTZF)"
            : r.frtzf_conforms
              ? "FRTZF CONFORMS / PLTZF NONCONFORMS (FIXTURE OFFSET)"
              : "PATTERN NONCONFORMS",
        })
      );
      verdictBox.appendChild(
        el("span", {
          className: "mono",
          textContent: "Max PLTZF \u2300" + fmt(r.max_pltzf_pos_mm, 4) + " mm · Max FRTZF \u2300" + fmt(r.max_frtzf_pos_mm, 4) + " mm",
        })
      );

      drawPatternSvg(r);

      renderKV(kvWrap, [
        ["Holes Evaluated", String(r.hole_count), ""],
        ["Max PLTZF Position", "\u2300" + fmt(r.max_pltzf_pos_mm, 4) + " mm", r.pltzf_conforms ? "ok" : "bad"],
        ["Max FRTZF Position", "\u2300" + fmt(r.max_frtzf_pos_mm, 4) + " mm", r.frtzf_conforms ? "ok" : "bad"],
        ["SE(2) Shift \u0394X / \u0394Y", fmt(r.bestfit_tx_mm, 4) + " / " + fmt(r.bestfit_ty_mm, 4) + " mm", ""],
        ["SE(2) Rotation", fmt(r.bestfit_rot_deg, 4) + "\u00b0", ""],
      ]);

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Hole" }),
            el("th", { textContent: "Actual \u2300 (mm)" }),
            el("th", { textContent: "Bonus (mm)" }),
            el("th", { textContent: "PLTZF Pos" }),
            el("th", { textContent: "PLTZF" }),
            el("th", { textContent: "FRTZF Pos" }),
            el("th", { textContent: "FRTZF" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          r.holes.map((h) =>
            el("tr", {}, [
              el("td", { className: "mono", textContent: h.id }),
              el("td", { className: "n", textContent: fmt(h.actual_dia_mm, 4) }),
              el("td", { className: "n", textContent: "+" + fmt(h.bonus_mm, 4) }),
              el("td", { className: "n", textContent: fmt(h.pltzf_pos_mm, 4) + " / " + fmt(h.pltzf_eff_tol_mm, 3) }),
              el("td", {}, [el("span", { className: "pill " + (h.pltzf_ok ? "ok" : "red"), textContent: h.pltzf_ok ? "PASS" : "FAIL" })]),
              el("td", { className: "n", textContent: fmt(h.frtzf_pos_mm, 4) + " / " + fmt(h.frtzf_eff_tol_mm, 3) }),
              el("td", {}, [el("span", { className: "pill " + (h.frtzf_ok ? "ok" : "red"), textContent: h.frtzf_ok ? "PASS" : "FAIL" })]),
            ])
          )
        ),
      ]);
      clearAndAppend(tableWrap, tbl);
    }

    dlBar.appendChild(el("strong", { textContent: "Pattern Inspection Export:" }));
    dlBar.appendChild(
      el("button", {
        type: "button",
        className: "wb-btn primary",
        textContent: "Download Bolt Pattern Form 3 CSV",
        onclick: () => {
          if (lastCsv) triggerDownload("bolt-pattern-pltzf-frtzf.csv", lastCsv, "text/csv;charset=utf-8");
        },
      })
    );

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sPl.wrap, sFr.wrap, sFx.wrap, sFy.wrap, sRot.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Compare Composite Position Pattern-Locating ("),
        el("code", { textContent: "PLTZF [A|B|C]" }),
        document.createTextNode(") vs Feature-Relating ("),
        el("code", { textContent: "FRTZF [A]" }),
        document.createTextNode(", exact 2D SE(2) Kabsch rigid fit) with per-hole MMC bonus tolerance."),
      ])
    );
    panel.appendChild(presetBar);
    panel.appendChild(modeBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [svgBox, controlsBox]));
    panel.appendChild(kvWrap);
    panel.appendChild(dlBar);
    panel.appendChild(tableWrap);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 12: GUM vs Monte Carlo Thermal Uncertainty
  function mountUncTab(panel) {
    // Exact parity with Rust `unc_preset` defaults in `crates/fid-guide-wasm/src/workbench/gdt_unc.rs`.
    const presetDefaults = {
      cmm_aluminum: { length_mm: 250, part_alpha_ppm_k: 23.1, scale_alpha_ppm_k: 8.5, delta_t_k: 0.4, temp_half_k: 1.5, mpe_half_um: 2.8, repeat_sigma_um: 0.65, stylus_sigma_um: 0.50, cal_cert_sigma_um: 0.40 },
      laser_tracker_steel: { length_mm: 3500, part_alpha_ppm_k: 11.5, scale_alpha_ppm_k: 0.0, delta_t_k: 1.2, temp_half_k: 2.0, mpe_half_um: 24.0, repeat_sigma_um: 6.5, stylus_sigma_um: 4.0, cal_cert_sigma_um: 3.5 },
      gauge_block_lab: { length_mm: 100, part_alpha_ppm_k: 11.5, scale_alpha_ppm_k: 11.5, delta_t_k: 0.05, temp_half_k: 0.2, mpe_half_um: 0.35, repeat_sigma_um: 0.08, stylus_sigma_um: 0.06, cal_cert_sigma_um: 0.05 },
    };
    const st = Object.assign({ preset: "cmm_aluminum", temp_dist: "arcsine", seed: 2026 }, presetDefaults.cmm_aluminum);

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const chartsWrap = el("div", { className: "wb-charts" });
    const histBox = el("div", { className: "wb-chart-box" });
    const tornadoBox = el("div", { className: "wb-chart-box" });
    chartsWrap.appendChild(histBox);
    chartsWrap.appendChild(tornadoBox);
    const kvWrap = el("div");
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const distSel = el("select", { className: "lab-select", "aria-label": "Temperature fluctuation distribution" }, [
      el("option", { value: "arcsine", textContent: "Temperature PDF: Arcsine (U-shaped HVAC cycle)" }),
      el("option", { value: "rect", textContent: "Temperature PDF: Rectangular (uniform bounds)" }),
      el("option", { value: "normal", textContent: "Temperature PDF: Normal (Gaussian)" }),
    ]);
    distSel.addEventListener("change", () => { st.temp_dist = distSel.value; run(); });

    const sLen = makeSlider("wb-unc-len", "Part Length", 10, 4000, 10, st.length_mm, (v) => fmt(v, 0) + " mm", (v) => { st.length_mm = v; run(); });
    const sCte = makeSlider("wb-unc-cte", "Part CTE (\u03b1)", 0.5, 35, 0.1, st.part_alpha_ppm_k, (v) => fmt(v, 1) + " ppm/K", (v) => { st.part_alpha_ppm_k = v; run(); });
    const sDt = makeSlider("wb-unc-dt", "Mean Offset from 20\u00b0C", -5, 5, 0.05, st.delta_t_k, (v) => (v >= 0 ? "+" : "") + fmt(v, 2) + " K", (v) => { st.delta_t_k = v; run(); });
    const sThalf = makeSlider("wb-unc-th", "Temp Swing (\u00b1K)", 0.1, 5.0, 0.05, st.temp_half_k, (v) => "\u00b1" + fmt(v, 2) + " K", (v) => { st.temp_half_k = v; run(); });
    const sMpe = makeSlider("wb-unc-mpe", "Instrument MPE (\u00b1\u00b5m)", 0.1, 50, 0.05, st.mpe_half_um, (v) => "\u00b1" + fmt(v, 2) + " \u00b5m", (v) => { st.mpe_half_um = v; run(); });
    const sRep = makeSlider("wb-unc-rep", "Repeatability \u03c3", 0.02, 15, 0.01, st.repeat_sigma_um, (v) => fmt(v, 2) + " \u00b5m", (v) => { st.repeat_sigma_um = v; run(); });

    function loadPreset(id) {
      const d = presetDefaults[id];
      st.preset = id;
      Object.assign(st, d);
      sLen.set(st.length_mm);
      sCte.set(st.part_alpha_ppm_k);
      sDt.set(st.delta_t_k);
      sThalf.set(st.temp_half_k);
      sMpe.set(st.mpe_half_um);
      sRep.set(st.repeat_sigma_um);
      run();
    }

    for (const p of [
      { id: "cmm_aluminum", label: "CMM Aluminum (250 mm)" },
      { id: "laser_tracker_steel", label: "Laser Tracker Steel (3.5 m)" },
      { id: "gauge_block_lab", label: "Gauge Block Lab (100 mm)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => loadPreset(p.id),
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }
    presetBar.appendChild(distSel);

    function drawHistogram(r) {
      histBox.textContent = "";
      histBox.appendChild(el("div", { className: "wb-chart-title", textContent: "Philox Monte Carlo (" + r.trials + " trials) vs GUM LPU 95% Interval" }));
      const W = 420, H = 220, padL = 32, padR = 16, padT = 22, padB = 34;
      const edges = r.histogram.edges_um;
      const counts = r.histogram.counts;
      const xMin = Math.min(edges[0], r.lpu_low_um, r.mcm_shortest_low_um);
      const xMax = Math.max(edges[edges.length - 1], r.lpu_high_um, r.mcm_shortest_high_um);
      const span = Math.max(xMax - xMin, 1e-6);
      const maxC = Math.max(1, ...counts);
      const tx = (x) => padL + ((x - xMin) / span) * (W - padL - padR);
      const ty = (c) => H - padB - (c / maxC) * (H - padT - padB);

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Monte Carlo distribution histogram with GUM LPU and MCM coverage intervals" });
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: H - padB, x2: W - padR, y2: H - padB }));

      for (let i = 0; i < counts.length; i++) {
        const x0 = tx(edges[i]);
        const x1 = tx(edges[i + 1]);
        const y = ty(counts[i]);
        svg.appendChild(sel("rect", {
          class: "svg-bar",
          x: x0.toFixed(1),
          y: y.toFixed(1),
          width: Math.max(1, x1 - x0 - 1).toFixed(1),
          height: Math.max(0, H - padB - y).toFixed(1),
        }));
      }
      // GUM LPU 95% brackets (dashed steel)
      for (const xv of [r.lpu_low_um, r.lpu_high_um]) {
        const px = tx(xv).toFixed(1);
        svg.appendChild(sel("line", { class: "svg-lpu", x1: px, y1: padT, x2: px, y2: H - padB }));
      }
      // MCM shortest 95% brackets (solid ruby)
      for (const xv of [r.mcm_shortest_low_um, r.mcm_shortest_high_um]) {
        const px = tx(xv).toFixed(1);
        svg.appendChild(sel("line", { class: "svg-mcm", x1: px, y1: padT + 4, x2: px, y2: H - padB }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: padL, y: 14 }, "Dashed = GUM LPU 95%  |  Solid = MCM Shortest 95%"));
      svg.appendChild(sel("text", { class: "svg-cap", x: padL, y: H - 10 }, fmt(xMin, 2) + " \u00b5m"));
      svg.appendChild(sel("text", { class: "svg-cap", x: W - padR, y: H - 10, "text-anchor": "end" }, fmt(xMax, 2) + " \u00b5m"));
      histBox.appendChild(svg);
    }

    function drawTornado(r) {
      tornadoBox.textContent = "";
      tornadoBox.appendChild(el("div", { className: "wb-chart-title", textContent: "Variance Contribution Breakdown (% of u_c\u00b2)" }));
      const W = 440, rowH = 30, padL = 192, padR = 54, padT = 12;
      const H = padT + r.contributors.length * rowH + 14;
      const barMaxW = W - padL - padR;
      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Uncertainty variance contribution bar chart" });

      r.contributors.forEach((c, idx) => {
        const y = padT + idx * rowH;
        const bw = Math.max(2, (Math.min(100, c.variance_share_pct) / 100) * barMaxW);
        svg.appendChild(sel("text", { class: "svg-cap", x: 6, y: y + 16 }, c.name));
        svg.appendChild(sel("rect", { class: idx === 0 ? "svg-hull" : "svg-bar", x: padL, y: y + 5, width: bw.toFixed(1), height: "16" }));
        svg.appendChild(sel("text", { class: "svg-lbl", x: (padL + bw + 6).toFixed(1), y: y + 17 }, fmt(c.variance_share_pct, 1) + "%"));
      });
      tornadoBox.appendChild(svg);
    }

    function run() {
      setActiveButton(presetBtns, st.preset);
      const out = callKernel({ op: "workbench.unc_budget", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Uncertainty propagation failed";
        return;
      }
      const r = out.result;
      verdictBox.className = "wb-verdict " + (r.lpu_validated_by_mcm ? "ok" : "warn");
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: r.lpu_validated_by_mcm
            ? "GUM LPU PASSED MONTE CARLO CHECK (JCGM 101:2008 \u00a78)"
            : "GUM LPU REJECTED BY MCM — NON-GAUSSIAN DOMINANCE",
        })
      );
      verdictBox.appendChild(el("span", { className: "pill spec", textContent: r.evidence_class }));

      drawHistogram(r);
      drawTornado(r);

      renderKV(kvWrap, [
        ["Thermal Bias (20\u00b0C ref)", (r.thermal_bias_um >= 0 ? "+" : "") + fmt(r.thermal_bias_um, 3) + " \u00b5m", ""],
        ["GUM LPU U95 (k=1.96)", "\u00b1" + fmt(r.lpu_u95_um, 3) + " \u00b5m", ""],
        ["MCM Shortest 95% Half-Width", "\u00b1" + fmt(r.mcm_half_width_um, 3) + " \u00b5m", r.lpu_validated_by_mcm ? "ok" : "warn"],
        ["LPU vs MCM Endpoint Diff", "d_lo=" + fmt(r.lpu_d_low_um, 3) + " / d_hi=" + fmt(r.lpu_d_high_um, 3) + " \u00b5m", r.lpu_validated_by_mcm ? "ok" : "warn"],
        ["MCM Std Uncertainty u", fmt(r.mcm_u_um, 3) + " \u00b5m", ""],
        ["Deterministic Philox Seed", String(r.seed) + " (" + r.trials + " trials)", ""],
      ]);

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Uncertainty Contributor" }),
            el("th", { textContent: "PDF" }),
            el("th", { textContent: "|c_i \u00b7 u_i| (\u00b5m)" }),
            el("th", { textContent: "Variance Share" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          r.contributors.map((c) =>
            el("tr", {}, [
              el("td", { textContent: c.name }),
              el("td", { className: "mono", textContent: c.distribution }),
              el("td", { className: "n", textContent: fmt(c.u_contrib_um, 3) }),
              el("td", { className: "n", textContent: fmt(c.variance_share_pct, 1) + "%" }),
            ])
          )
        ),
      ]);
      clearAndAppend(tableWrap, tbl);

      digestP.textContent =
        "Kernel crates: fid-kunc (thermal + Philox MCM + JCGM 101:2008 check) + fid-stats::histogram · " +
        "LPU 95% = [" + fmt(r.lpu_low_um, 2) + ", " + fmt(r.lpu_high_um, 2) + "] \u00b5m · " +
        "MCM 95% = [" + fmt(r.mcm_shortest_low_um, 2) + ", " + fmt(r.mcm_shortest_high_um, 2) + "] \u00b5m";
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sLen.wrap, sCte.wrap, sDt.wrap, sThalf.wrap, sMpe.wrap, sRep.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Compare linear GUM LPU propagation against 4,000-trial deterministic Philox Monte Carlo with nonlinear thermal expansion ("),
        el("code", { textContent: "fid-kunc" }),
        document.createTextNode("). Switch the temperature PDF to Arcsine to watch JCGM 101:2008 check flag non-Gaussian tails."),
      ])
    );
    panel.appendChild(presetBar);
    panel.appendChild(verdictBox);
    panel.appendChild(controlsBox);
    panel.appendChild(chartsWrap);
    panel.appendChild(kvWrap);
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 13: ISO 14253-1 Decision Risk Explorer
  function mountRiskTab(panel) {
    const st = {
      half_tol_um: 50.0,
      u_std_um: 6.25,
      prior_mu_off_um: 0.0,
      prior_sigma_um: 22.0,
      guard_r: 1.0,
    };
    let activePresetId = "tur4";

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const tableWrap = el("div", { className: "tbl" });

    const clearPresetMark = () => {
      activePresetId = "";
      setActiveButton(presetBtns, "");
    };
    const sTol = makeSlider("wb-rk-tol", "Tolerance Half-Span (\u00b1T)", 10, 200, 5, st.half_tol_um, (v) => "\u00b1" + fmt(v, 0) + " \u00b5m", (v) => { clearPresetMark(); st.half_tol_um = v; run(); });
    const sU = makeSlider("wb-rk-u", "Std Uncertainty u", 1.0, 35.0, 0.25, st.u_std_um, (v) => fmt(v, 2) + " \u00b5m", (v) => { clearPresetMark(); st.u_std_um = v; run(); });
    const sSig = makeSlider("wb-rk-sig", "Process Prior \u03c3", 5.0, 80.0, 1.0, st.prior_sigma_um, (v) => fmt(v, 0) + " \u00b5m", (v) => { clearPresetMark(); st.prior_sigma_um = v; run(); });
    const sOff = makeSlider("wb-rk-off", "Process Mean Shift", -40.0, 40.0, 1.0, st.prior_mu_off_um, (v) => (v >= 0 ? "+" : "") + fmt(v, 0) + " \u00b5m", (v) => { clearPresetMark(); st.prior_mu_off_um = v; run(); });
    const sR = makeSlider("wb-rk-r", "Active Guard-Band r", 0.0, 2.0, 0.05, st.guard_r, (v) => "r = " + fmt(v, 2), (v) => { clearPresetMark(); st.guard_r = v; run(); });

    function applyPreset(id, cfg) {
      activePresetId = id;
      setActiveButton(presetBtns, activePresetId);
      Object.assign(st, cfg);
      sTol.set(st.half_tol_um);
      sU.set(st.u_std_um);
      sSig.set(st.prior_sigma_um);
      sOff.set(st.prior_mu_off_um);
      sR.set(st.guard_r);
      run();
    }

    for (const p of [
      { id: "tur4", label: "TUR 4:1 Standard CMM", cfg: { half_tol_um: 50, u_std_um: 6.25, prior_mu_off_um: 0, prior_sigma_um: 22, guard_r: 1.0 } },
      { id: "tur2", label: "TUR 2:1 Marginal (High PFA)", cfg: { half_tol_um: 40, u_std_um: 10.0, prior_mu_off_um: 8, prior_sigma_um: 25, guard_r: 1.0 } },
      { id: "tur10", label: "TUR 10:1 Precision Gauge", cfg: { half_tol_um: 50, u_std_um: 2.5, prior_mu_off_um: 0, prior_sigma_um: 18, guard_r: 0.75 } },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn" + (p.id === activePresetId ? " active" : ""),
        "aria-pressed": p.id === activePresetId ? "true" : "false",
        textContent: p.label,
        onclick: () => applyPreset(p.id, p.cfg),
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    function drawOcCurve(r) {
      const W = 460, H = 250, padL = 44, padR = 18, padT = 24, padB = 34;
      const pts = r.oc_curve;
      const xMin = pts[0].x_mm;
      const xMax = pts[pts.length - 1].x_mm;
      const span = Math.max(xMax - xMin, 1e-9);
      const tx = (x) => padL + ((x - xMin) / span) * (W - padL - padR);
      const ty = (p) => H - padB - (p / 100.0) * (H - padT - padB);

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Specific conformance probability curve and acceptance zone" });

      // Tolerance band [LSL, USL]
      const xLsl = tx(r.lsl_mm), xUsl = tx(r.usl_mm);
      svg.appendChild(sel("rect", { class: "svg-zone", x: xLsl.toFixed(1), y: padT, width: Math.max(1, xUsl - xLsl).toFixed(1), height: H - padT - padB }));

      // Active guard-band acceptance zone [AL, AU] (4th rule row)
      const activeRule = r.rules[3];
      if (activeRule && !activeRule.empty_zone) {
        const xAl = tx(activeRule.al_mm), xAu = tx(activeRule.au_mm);
        svg.appendChild(sel("rect", { class: "svg-accept", x: xAl.toFixed(1), y: padT, width: Math.max(1, xAu - xAl).toFixed(1), height: H - padT - padB }));
      }

      // 95% reference line & axis
      const y95 = ty(95);
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: y95.toFixed(1), x2: W - padR, y2: y95.toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: H - padB, x2: W - padR, y2: H - padB }));

      const d = pts.map((pt, i) => (i === 0 ? "M" : "L") + tx(pt.x_mm).toFixed(1) + "," + ty(pt.p_conformance_pct).toFixed(1)).join(" ");
      svg.appendChild(sel("path", { class: "svg-fit", d }));

      svg.appendChild(sel("text", { class: "svg-cap", x: 6, y: y95 + 4 }, "95%"));
      svg.appendChild(sel("text", { class: "svg-cap", x: 6, y: H - padB + 4 }, "0%"));
      svg.appendChild(sel("text", { class: "svg-lbl", x: padL, y: 15 }, "P(Conforms | x_meas) · Blue = [LSL, USL] · Green = Active [AL, AU]"));
      // Keep LSL and USL labels separated even when tolerance span is narrow relative to u_std.
      const narrow = xUsl - xLsl < 96;
      svg.appendChild(sel("text", {
        class: "svg-cap",
        x: (narrow ? Math.max(padL, xLsl - 4) : xLsl).toFixed(1),
        y: H - 10,
        "text-anchor": narrow ? "end" : "middle",
      }, "LSL " + fmt(r.lsl_mm, 3)));
      svg.appendChild(sel("text", {
        class: "svg-cap",
        x: (narrow ? Math.min(W - padR, xUsl + 4) : xUsl).toFixed(1),
        y: H - 10,
        "text-anchor": narrow ? "start" : "middle",
      }, "USL " + fmt(r.usl_mm, 3)));
      clearAndAppend(svgBox, svg);
    }

    function run() {
      const lsl_mm = 20.0 - st.half_tol_um * 1e-3;
      const usl_mm = 20.0 + st.half_tol_um * 1e-3;
      const out = callKernel({
        op: "workbench.decision_risk",
        params: {
          lsl_mm,
          usl_mm,
          u_std_um: st.u_std_um,
          prior_mu_mm: 20.0 + st.prior_mu_off_um * 1e-3,
          prior_sigma_um: st.prior_sigma_um,
          guard_r: st.guard_r,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Decision risk evaluation failed";
        return;
      }
      const r = out.result;
      const active = r.rules[3];
      const cls = active && active.empty_zone ? "bad" : r.tur >= 4.0 ? "ok" : r.tur >= 2.0 ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: active && active.empty_zone
            ? "ACCEPTANCE ZONE COLLAPSED (EMPTY — UNCERTAINTY TOO LARGE)"
            : "TUR " + fmt(r.tur, 2) + " : 1 · Active PFA = " + fmt(active.global_pfa_pct, 3) + "%",
        })
      );
      verdictBox.appendChild(el("span", { className: "mono", textContent: "U95 = \u00b1" + fmt(r.u95_um, 2) + " \u00b5m vs Tol \u00b1" + fmt(st.half_tol_um, 1) + " \u00b5m" }));

      drawOcCurve(r);

      const simple = r.rules[0];
      const iso = r.rules[2];
      renderKV(kvWrap, [
        ["Test Uncertainty Ratio (TUR)", fmt(r.tur, 2) + " : 1", r.tur >= 4 ? "ok" : r.tur >= 2 ? "warn" : "bad"],
        ["Simple Acceptance PFA", fmt(simple.global_pfa_pct, 3) + "%", simple.global_pfa_pct <= 2.0 ? "ok" : "bad"],
        ["ISO 14253-1 PFA / PFR", fmt(iso.global_pfa_pct, 3) + "% / " + fmt(iso.global_pfr_pct, 2) + "%", ""],
        ["Active Guard-Band (" + fmt(r.guard_r, 2) + "U)", active.empty_zone ? "EMPTY" : fmt(active.guard_band_um, 2) + " \u00b5m (" + fmt(active.zone_shrink_pct, 1) + "% shrink)", active.empty_zone ? "bad" : "ok"],
      ]);

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Decision Rule (fid-kdec)" }),
            el("th", { textContent: "Guard Band" }),
            el("th", { textContent: "Acceptance Zone [AL, AU]" }),
            el("th", { textContent: "Zone Shrink" }),
            el("th", { textContent: "Global PFA" }),
            el("th", { textContent: "Global PFR" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          r.rules.map((row) =>
            el("tr", {}, [
              el("td", {}, [
                el("strong", { textContent: row.label }),
                el("div", { className: "mono muted", textContent: row.rule_ref }),
              ]),
              el("td", { className: "n", textContent: fmt(row.guard_band_um, 2) + " \u00b5m" }),
              el("td", { className: "n", textContent: row.empty_zone ? "EMPTY" : "[" + fmt(row.al_mm, 4) + ", " + fmt(row.au_mm, 4) + "]" }),
              el("td", { className: "n", textContent: fmt(row.zone_shrink_pct, 1) + "%" }),
              el("td", { className: "n", textContent: fmt(row.global_pfa_pct, 3) + "%" }),
              el("td", { className: "n", textContent: fmt(row.global_pfr_pct, 3) + "%" }),
            ])
          )
        ),
      ]);
      clearAndAppend(tableWrap, tbl);
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sTol.wrap, sU.wrap, sSig.wrap, sOff.wrap, sR.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Trade consumer risk (Global PFA) against producer risk (Global PFR) across Simple Acceptance, ISO 14253-1 ("),
        el("code", { textContent: "p_min = 0.95" }),
        document.createTextNode("), and configurable ILAC G8 / ASME B89.7.3.1 guard bands ("),
        el("code", { textContent: "fid-kdec" }),
        document.createTextNode(")."),
      ])
    );
    panel.appendChild(presetBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [svgBox, controlsBox]));
    panel.appendChild(kvWrap);
    panel.appendChild(tableWrap);

    return { run };
  }

  WB.registerTab({ id: "dmt", label: "9. ASME vs ISO GD&T", mount: mountDmtTab });
  WB.registerTab({ id: "fcf", label: "10. FCF & MMC Bonus", mount: mountFcfTab });
  WB.registerTab({ id: "pattern", label: "11. Bolt Patterns", mount: mountPatternTab });
  WB.registerTab({ id: "unc", label: "12. GUM vs Monte Carlo", mount: mountUncTab });
  WB.registerTab({ id: "risk", label: "13. ISO 14253-1 Risk", mount: mountRiskTab });
})();
