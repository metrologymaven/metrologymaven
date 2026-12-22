/* Metrology Maven Live Workbench — Wave 8 Shop-Floor MSA, Calibration & Stack-Up Tools (Tabs 29-33).
 * Strict CSP (`style-src 'self'`, zero inline style writes, zero raw HTML injection).
 * Registers tabs via `window.MMWorkbench.registerTab(...)`.
 */
(function () {
  "use strict";

  const wb = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!wb) return;
  const { el, sel, callKernel, renderKV, fmt, triggerDownload } = wb;

  function setActiveButton(btnMap, activeKey) {
    for (const [k, btn] of Object.entries(btnMap)) {
      const on = k === activeKey;
      btn.classList.toggle("active", on);
      btn.setAttribute("aria-pressed", on ? "true" : "false");
    }
  }

  function makeNumField(id, labelText, value, step, min, max, onChange) {
    const inp = el("input", {
      type: "number",
      id,
      value: String(value),
      step: String(step),
      min: String(min),
      max: String(max),
    });
    inp.addEventListener("change", () => onChange(Number(inp.value)));
    return {
      input: inp,
      wrap: el("div", { className: "wb-field" }, [el("label", { for: id, textContent: labelText }), inp]),
    };
  }

  // ---------------------------------------------------------------- Tab 29: Gage R&R Study (ANOVA + X-bar/R)
  function mountMsaTab(panel) {
    const st = { preset: "capable_cmm_bore", tolMm: 0.100, customCsv: "" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const anovaWrap = el("div", { className: "tbl" });
    const csvTa = el("textarea", { id: "wb-msa-csv", className: "lab-ta mono", rows: "6", "aria-label": "Gage R&R CSV data (part,operator,trial,value_mm)" });
    const digestP = el("p", { className: "lab-digest mono" });
    let lastSummaryCsv = "";

    const tolField = makeNumField("wb-msa-tol", "Tolerance width (mm)", st.tolMm, 0.01, 0.001, 100, (v) => {
      if (Number.isFinite(v) && v > 0) {
        st.tolMm = v;
        run(false);
      }
    });

    for (const pr of [
      { id: "capable_cmm_bore", label: "Capable CMM Bore (<10%)", tol: 0.100 },
      { id: "marginal_micrometer", label: "Marginal Micrometer (10-30%)", tol: 0.080 },
      { id: "operator_bias_caliper", label: "High-Repro Caliper (>30%)", tol: 0.100 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          st.tolMm = pr.tol;
          tolField.input.value = String(pr.tol);
          st.customCsv = "";
          run(true);
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    const runCustomBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Evaluate Custom CSV",
      onclick: () => {
        st.customCsv = csvTa.value;
        run(false);
      },
    });

    const dlBtn = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download Variance CSV",
      onclick: () => {
        if (lastSummaryCsv) triggerDownload("gage-rr-summary.csv", lastSummaryCsv, "text/csv;charset=utf-8");
      },
    });

    function drawInteractionSvg(r) {
      svgBox.textContent = "";
      const parts = r.part_labels || [];
      const series = r.operator_series || [];
      if (!parts.length || !series.length) return;
      const W = 720, H = 210, padL = 62, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;

      let vmin = Infinity, vmax = -Infinity;
      for (const s of series) {
        for (const v of s.part_means_mm || []) {
          if (v < vmin) vmin = v;
          if (v > vmax) vmax = v;
        }
      }
      if (!Number.isFinite(vmin)) {
        vmin = 0;
        vmax = 1;
      } else if (vmax <= vmin) {
        vmin -= 0.001;
        vmax += 0.001;
      } else {
        const margin = (vmax - vmin) * 0.15;
        vmin -= margin;
        vmax += margin;
      }

      const xOf = (i) => padL + (parts.length > 1 ? (i / (parts.length - 1)) * plotW : plotW * 0.5);
      const yOf = (v) => padT + (1 - (v - vmin) / (vmax - vmin)) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Operator by part interaction chart" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Operator x Part Means (mm) — overlapping lines show low reproducibility error"));

      const ym = yOf(r.grand_mean_mm);
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: ym.toFixed(1), x2: String(W - padR), y2: ym.toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (padT + 8).toFixed(1) }, fmt(vmax, 4)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (H - padB).toFixed(1) }, fmt(vmin, 4)));

      // All classes below explicitly enforce fill:none in style.css (safe for up to 5 operators).
      const lineClasses = ["svg-fit", "svg-clean", "svg-bad", "svg-dash"];
      series.forEach((s, si) => {
        const pts = (s.part_means_mm || []).map((v, pi) => xOf(pi).toFixed(1) + "," + yOf(v).toFixed(1)).join(" ");
        svg.appendChild(sel("polyline", { class: lineClasses[si % lineClasses.length], points: pts }));
        (s.part_means_mm || []).forEach((v, pi) => {
          svg.appendChild(sel("circle", { class: si === 2 ? "svg-pt outlier" : "svg-pt", cx: xOf(pi).toFixed(1), cy: yOf(v).toFixed(1), r: "3.2" }));
        });
      });

      parts.forEach((lbl, pi) => {
        svg.appendChild(sel("text", { class: "svg-cap", x: (xOf(pi) - 9).toFixed(1), y: String(H - 12) }, lbl));
      });
      svgBox.appendChild(svg);
    }

    function run(syncCsv) {
      setActiveButton(presetBtns, st.customCsv ? "" : st.preset);
      const req = { preset: st.preset, tolerance_mm: st.tolMm };
      if (st.customCsv) req.data_csv = st.customCsv;
      const out = callKernel({ op: "workbench.msa_grr", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "MSA study failed";
        return;
      }
      const r = out.result;
      lastSummaryCsv = r.summary_csv || "";
      if (syncCsv && r.data_csv) csvTa.value = r.data_csv;

      const cls = r.verdict === "ACCEPTABLE" ? "ok" : r.verdict === "MARGINAL" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "ANOVA %Tol GRR = " + fmt(r.pct_tol_grr, 2) + "% · %SV = " + fmt(r.pct_sv_grr, 2) + "% · ndc = " + r.ndc + " · X-bar/R %Tol = " + fmt(r.xbar_pct_tol_grr, 2) + "% (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: fmt(r.pct_tol_grr, 1) + "% TOL" })
      );

      drawInteractionSvg(r);
      renderKV(kvWrap, [
        ["ANOVA %GRR of Tolerance", fmt(r.pct_tol_grr, 2) + "% (6s = " + fmt(6 * r.sigma_grr_mm, 5) + " mm)", cls],
        ["Repeatability (EV) / Repro (AV+Int)", fmt(r.pct_tol_ev, 2) + "% / " + fmt(r.pct_tol_reprod, 2) + "% Tol"],
        ["Number of Distinct Categories (ndc)", String(r.ndc) + (r.ndc >= 5 ? " (>= 5 adequate)" : " (< 5 coarse)"), r.ndc >= 5 ? "ok" : "warn"],
        ["Interaction F (alpha=0.25 pooling)", fmt(r.interaction_f, 3) + " vs F_crit " + fmt(r.interaction_f_crit_025, 3) + (r.interaction_pooled ? " (pooled)" : " (kept)")],
        ["X-bar/R Cross-Check (asymptotic d2)", fmt(r.xbar_pct_tol_grr, 2) + "% Tol · d2=" + r.spc_d2_trials + ", D4=" + r.spc_d4_trials + " [" + r.constants_review_status + "]"],
        ["R-Chart Out-of-Control Cells", String(r.r_chart_oob_cells) + " (UCL_R = " + fmt(r.ucl_r_mm, 5) + " mm)", r.r_chart_oob_cells === 0 ? "ok" : "warn"],
      ]);

      anovaWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "ANOVA Source" }),
        el("th", { textContent: "df" }),
        el("th", { textContent: "Sum of Squares (SS)" }),
        el("th", { textContent: "Mean Square (MS)" }),
        el("th", { textContent: "F-Statistic" }),
      ])]));
      const tb = el("tbody");
      for (const row of r.anova_table || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { textContent: row.source }),
          el("td", { className: "n", textContent: String(row.df) }),
          el("td", { className: "n mono", textContent: Number(row.ss).toExponential(4) }),
          el("td", { className: "n mono", textContent: Number(row.ms).toExponential(4) }),
          el("td", { className: "n mono", textContent: row.f_stat == null ? "—" : fmt(row.f_stat, 3) }),
        ]));
      }
      tbl.appendChild(tb);
      anovaWrap.appendChild(tbl);
      digestP.textContent = "Kernel: Two-Way Crossed ANOVA + fid-stats::spc::constants (spc.constants.normal@1.0.0) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [tolField.wrap]),
      el("label", { for: "wb-msa-csv", className: "mono", textContent: "Balanced Study CSV (part,operator,trial,value_mm — up to 15 parts x 5 ops x 5 trials):" }),
      csvTa,
      el("div", { className: "wb-actions" }, [runCustomBtn, dlBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Run crossed Parts x Operators x Trials Gage R&R studies with Two-Way ANOVA (alpha=0.25 interaction pooling) cross-checked against asymptotic X-bar/R constants from "),
      el("code", { textContent: "fid-stats::spc::constants" }),
      document.createTextNode("."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, svgBox, kvWrap, anovaWrap, digestP);
    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 30: Gage Bias & Linearity
  function mountBiasTab(panel) {
    const st = { preset: "linear_grade0_cmm", procVarMm: 0.060, customCsv: "" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const refTableWrap = el("div", { className: "tbl" });
    const csvTa = el("textarea", { id: "wb-bias-csv", className: "lab-ta mono", rows: "6", "aria-label": "Bias & linearity CSV (ref_mm,measured_mm)" });
    const digestP = el("p", { className: "lab-digest mono" });

    const pvField = makeNumField("wb-bias-pv", "Process variation 6s (mm)", st.procVarMm, 0.01, 0.001, 100, (v) => {
      if (Number.isFinite(v) && v > 0) {
        st.procVarMm = v;
        run(false);
      }
    });

    for (const pr of [
      { id: "linear_grade0_cmm", label: "Grade 0 CMM (Linear)", pv: 0.060 },
      { id: "slope_drift_scale", label: "Scale Slope Drift", pv: 0.060 },
      { id: "offset_bias_micrometer", label: "Constant Offset Bias", pv: 0.050 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          st.procVarMm = pr.pv;
          pvField.input.value = String(pr.pv);
          st.customCsv = "";
          run(true);
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    const evalBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Fit Linearity Regression",
      onclick: () => {
        st.customCsv = csvTa.value;
        run(false);
      },
    });

    function drawLinearitySvg(r) {
      svgBox.textContent = "";
      const refs = r.references || [];
      const pts = r.points || [];
      if (!refs.length) return;
      const W = 720, H = 220, padL = 62, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;

      const xMin = refs[0].ref_mm, xMax = refs[refs.length - 1].ref_mm;
      let yMin = 0, yMax = 0;
      for (const p of pts) {
        if (p.bias_um < yMin) yMin = p.bias_um;
        if (p.bias_um > yMax) yMax = p.bias_um;
      }
      for (const rf of refs) {
        if (rf.ci95_low_um < yMin) yMin = rf.ci95_low_um;
        if (rf.ci95_high_um > yMax) yMax = rf.ci95_high_um;
      }
      const yPad = (yMax - yMin) * 0.18 || 1.0;
      yMin -= yPad;
      yMax += yPad;

      const xOf = (x) => padL + ((x - xMin) / Math.max(1e-9, xMax - xMin)) * plotW;
      const yOf = (y) => padT + (1 - (y - yMin) / Math.max(1e-9, yMax - yMin)) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Gage bias and linearity regression plot with 95% confidence band" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Bias vs Reference Length (um) — shaded 95% Student-t CI band vs zero-bias line"));

      const upper = refs.map((rf) => xOf(rf.ref_mm).toFixed(1) + "," + yOf(rf.ci95_high_um).toFixed(1));
      const lower = refs.slice().reverse().map((rf) => xOf(rf.ref_mm).toFixed(1) + "," + yOf(rf.ci95_low_um).toFixed(1));
      svg.appendChild(sel("polygon", { class: "svg-zone", points: upper.concat(lower).join(" ") }));

      const y0 = yOf(0);
      svg.appendChild(sel("line", { class: "svg-center", x1: String(padL), y1: y0.toFixed(1), x2: String(W - padR), y2: y0.toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: "8", y: (y0 + 4).toFixed(1) }, "0.0 um"));
      svg.appendChild(sel("text", { class: "svg-cap", x: "8", y: (padT + 8).toFixed(1) }, "+" + fmt(yMax, 1)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "8", y: (H - padB).toFixed(1) }, fmt(yMin, 1)));

      const x1 = xOf(xMin), x2 = xOf(xMax);
      const y1 = yOf(refs[0].fit_bias_um), y2 = yOf(refs[refs.length - 1].fit_bias_um);
      svg.appendChild(sel("line", { class: "svg-fit", x1: x1.toFixed(1), y1: y1.toFixed(1), x2: x2.toFixed(1), y2: y2.toFixed(1) }));

      for (const p of pts) {
        svg.appendChild(sel("circle", { class: "svg-pt", cx: xOf(p.ref_mm).toFixed(1), cy: yOf(p.bias_um).toFixed(1), r: "2.3" }));
      }
      for (const rf of refs) {
        svg.appendChild(sel("circle", { class: rf.zero_in_ci95 ? "svg-pt" : "svg-pt outlier", cx: xOf(rf.ref_mm).toFixed(1), cy: yOf(rf.mean_bias_um).toFixed(1), r: "4.6" }));
        svg.appendChild(sel("text", { class: "svg-cap", x: (xOf(rf.ref_mm) - 12).toFixed(1), y: String(H - 12) }, fmt(rf.ref_mm, 0) + "mm"));
      }
      svgBox.appendChild(svg);
    }

    function run(syncCsv) {
      setActiveButton(presetBtns, st.customCsv ? "" : st.preset);
      const req = { preset: st.preset, process_var_mm: st.procVarMm };
      if (st.customCsv) req.data_csv = st.customCsv;
      const out = callKernel({ op: "workbench.msa_linearity", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Linearity study failed";
        return;
      }
      const r = out.result;
      if (syncCsv && r.data_csv) csvTa.value = r.data_csv;
      const cls = r.verdict === "ACCEPTABLE" ? "ok" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Slope = " + fmt(r.slope_um_per_mm, 4) + " um/mm (|t|=" + fmt(r.t_slope, 2) + " vs " + fmt(r.t_crit_95, 2) + ") · Mean bias = " + fmt(r.mean_bias_um, 2) + " um · R^2 = " + fmt(r.r_squared, 3) + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : "pill red", textContent: r.verdict })
      );

      drawLinearitySvg(r);
      renderKV(kvWrap, [
        ["Regression Equation", "bias(um) = " + fmt(r.intercept_um, 3) + " + " + fmt(r.slope_um_per_mm, 4) + " * L(mm)"],
        ["Slope t-Stat vs t_95 (df=" + r.df + ")", fmt(r.t_slope, 3) + " vs " + fmt(r.t_crit_95, 3), r.slope_significant ? "bad" : "ok"],
        ["%Linearity / %Bias of 6s", fmt(r.pct_linearity, 4) + "% / " + fmt(r.pct_bias, 2) + "%"],
        ["Zero Bias Inside 95% CI Across Range", r.zero_inside_ci95_all ? "YES (all references)" : "NO (outside 95% CI)", r.zero_inside_ci95_all ? "ok" : "bad"],
      ]);

      refTableWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Ref (mm)" }),
        el("th", { textContent: "n" }),
        el("th", { textContent: "Mean Bias (um)" }),
        el("th", { textContent: "Repeatability s (um)" }),
        el("th", { textContent: "95% CI Band (um)" }),
        el("th", { textContent: "0 in CI?" }),
      ])]));
      const tb = el("tbody");
      for (const rf of r.references || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: fmt(rf.ref_mm, 2) }),
          el("td", { className: "n", textContent: String(rf.count) }),
          el("td", { className: "n mono", textContent: fmt(rf.mean_bias_um, 3) }),
          el("td", { className: "n mono", textContent: fmt(rf.repeatability_um, 3) }),
          el("td", { className: "n mono", textContent: "[" + fmt(rf.ci95_low_um, 2) + ", " + fmt(rf.ci95_high_um, 2) + "]" }),
          el("td", {}, [el("span", { className: rf.zero_in_ci95 ? "pill ok" : "pill red", textContent: rf.zero_in_ci95 ? "YES" : "NO" })]),
        ]));
      }
      tbl.appendChild(tb);
      refTableWrap.appendChild(tbl);
      digestP.textContent = "Kernel: OLS Bias & Linearity + fid-kunc::dist::coverage_factor (95% Student-t) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [pvField.wrap]),
      el("label", { for: "wb-bias-csv", className: "mono", textContent: "Reference Readings CSV (ref_mm,measured_mm — >= 3 distinct gauge blocks):" }),
      csvTa,
      el("div", { className: "wb-actions" }, [evalBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted", textContent: "Evaluate calibration bias and scale linearity across Grade 0 reference standards with Student-t 95% confidence bands." }));
    panel.append(presetBar, controlsBox, verdictBox, svgBox, kvWrap, refTableWrap, digestP);
    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 31: ISO 1 Thermal Expansion
  function mountThermalTab(panel) {
    const st = {
      partMaterial: "aluminum_6061",
      scaleMaterial: "zerodur",
      lengthMm: 250,
      tPartC: 24.0,
      tScaleC: 22.0,
      tolMm: 0.050,
    };
    const matOpts = [
      { id: "steel_11_5", label: "Carbon / Tool Steel (11.5 ppm/C)" },
      { id: "aluminum_6061", label: "Aluminum 6061-T6 (23.6 ppm/C)" },
      { id: "titanium_6al4v", label: "Titanium Ti-6Al-4V (8.6 ppm/C)" },
      { id: "cast_iron", label: "Gray Cast Iron (10.8 ppm/C)" },
      { id: "brass_360", label: "Brass 360 (19.0 ppm/C)" },
      { id: "invar_36", label: "Invar 36 (1.2 ppm/C)" },
      { id: "ceramic_al2o3", label: "Alumina Ceramic Scale (7.8 ppm/C)" },
      { id: "zerodur", label: "Zerodur Scale (0.05 ppm/C)" },
      { id: "pom_delrin", label: "Acetal Polymer POM (110.0 ppm/C)" },
    ];

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};

    const partSel = el("select", { id: "wb-th-pmat", className: "lab-select" });
    const scaleSel = el("select", { id: "wb-th-smat", className: "lab-select" });
    for (const m of matOpts) {
      partSel.appendChild(el("option", { value: m.id, textContent: m.label }));
      scaleSel.appendChild(el("option", { value: m.id, textContent: m.label }));
    }
    partSel.value = st.partMaterial;
    scaleSel.value = st.scaleMaterial;
    partSel.addEventListener("change", () => { st.partMaterial = partSel.value; setActiveButton(presetBtns, ""); run(); });
    scaleSel.addEventListener("change", () => { st.scaleMaterial = scaleSel.value; setActiveButton(presetBtns, ""); run(); });

    const lenField = makeNumField("wb-th-len", "Nominal Length L (mm)", st.lengthMm, 10, 1, 10000, (v) => { if (v > 0) { st.lengthMm = v; setActiveButton(presetBtns, ""); run(); } });
    const tpField = makeNumField("wb-th-tp", "Part Temp (C)", st.tPartC, 0.5, -20, 60, (v) => { if (Number.isFinite(v)) { st.tPartC = v; setActiveButton(presetBtns, ""); run(); } });
    const tsField = makeNumField("wb-th-ts", "CMM Scale Temp (C)", st.tScaleC, 0.5, -20, 60, (v) => { if (Number.isFinite(v)) { st.tScaleC = v; setActiveButton(presetBtns, ""); run(); } });
    const tolField = makeNumField("wb-th-tol", "Drawing Tolerance (mm)", st.tolMm, 0.01, 0.005, 50, (v) => { if (v > 0) { st.tolMm = v; setActiveButton(presetBtns, ""); run(); } });

    for (const pr of [
      { id: "al_shop", label: "250 mm Al @ 24C vs Zerodur", pm: "aluminum_6061", sm: "zerodur", l: 250, tp: 24, ts: 22, tol: 0.050 },
      { id: "steel_lab", label: "250 mm Steel @ 20.5C Lab", pm: "steel_11_5", sm: "steel_11_5", l: 250, tp: 20.5, ts: 20.3, tol: 0.050 },
      { id: "pom_hot", label: "100 mm POM Polymer @ 25C", pm: "pom_delrin", sm: "ceramic_al2o3", l: 100, tp: 25, ts: 23, tol: 0.100 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.partMaterial = pr.pm; st.scaleMaterial = pr.sm; st.lengthMm = pr.l;
          st.tPartC = pr.tp; st.tScaleC = pr.ts; st.tolMm = pr.tol;
          partSel.value = pr.pm; scaleSel.value = pr.sm; lenField.input.value = String(pr.l);
          tpField.input.value = String(pr.tp); tsField.input.value = String(pr.ts); tolField.input.value = String(pr.tol);
          setActiveButton(presetBtns, pr.id);
          run();
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    function drawThermalSvg(r) {
      svgBox.textContent = "";
      const sweep = r.sweep || [];
      if (!sweep.length) return;
      const W = 720, H = 220, padL = 62, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const halfTolUm = (r.tolerance_mm * 1e3) * 0.5;
      let yMax = halfTolUm * 1.15;
      for (const s of sweep) {
        const a = Math.abs(s.error_um) + s.u95_um;
        if (a > yMax) yMax = a * 1.1;
      }
      const xOf = (t) => padL + ((t - 16.0) / 12.0) * plotW;
      const yOf = (u) => padT + (1 - (u + yMax) / (2 * yMax)) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "ISO 1 differential thermal expansion sweep from 16 C to 28 C" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Thermal Drift 16-28 C (um) — red: uncompensated, green: residual +-U95 band"));

      const uTop = sweep.map((s) => xOf(s.t_scale_c).toFixed(1) + "," + yOf(s.u95_um).toFixed(1));
      const uBot = sweep.slice().reverse().map((s) => xOf(s.t_scale_c).toFixed(1) + "," + yOf(-s.u95_um).toFixed(1));
      svg.appendChild(sel("polygon", { class: "svg-accept", points: uTop.concat(uBot).join(" ") }));

      const yTolHi = yOf(halfTolUm), yTolLo = yOf(-halfTolUm), yZero = yOf(0), x20 = xOf(20.0);
      svg.appendChild(sel("line", { class: "svg-dash", x1: String(padL), y1: yTolHi.toFixed(1), x2: String(W - padR), y2: yTolHi.toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-dash", x1: String(padL), y1: yTolLo.toFixed(1), x2: String(W - padR), y2: yTolLo.toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: yZero.toFixed(1), x2: String(W - padR), y2: yZero.toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: x20.toFixed(1), y1: String(padT), x2: x20.toFixed(1), y2: String(H - padB) }));

      const driftPts = sweep.map((s) => xOf(s.t_scale_c).toFixed(1) + "," + yOf(s.error_um).toFixed(1)).join(" ");
      svg.appendChild(sel("polyline", { class: "svg-bad", points: driftPts }));

      if (r.t_scale_c >= 16 && r.t_scale_c <= 28) {
        svg.appendChild(sel("circle", { class: "svg-pt outlier", cx: xOf(r.t_scale_c).toFixed(1), cy: yOf(r.differential_error_um).toFixed(1), r: "5" }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (padT + 8).toFixed(1) }, "+" + fmt(yMax, 0) + " um"));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (H - padB).toFixed(1) }, "-" + fmt(yMax, 0) + " um"));
      for (const t of [16, 18, 20, 22, 24, 26, 28]) {
        svg.appendChild(sel("text", { class: "svg-cap", x: (xOf(t) - 10).toFixed(1), y: String(H - 12) }, t + "C"));
      }
      svgBox.appendChild(svg);
    }

    function run() {
      const out = callKernel({
        op: "workbench.thermal_comp",
        params: {
          part_material: st.partMaterial,
          scale_material: st.scaleMaterial,
          length_mm: st.lengthMm,
          t_part_c: st.tPartC,
          t_scale_c: st.tScaleC,
          tolerance_mm: st.tolMm,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Thermal calculation failed";
        return;
      }
      const r = out.result;
      const cls = r.verdict === "LOW_THERMAL_RISK" ? "ok" : r.verdict === "COMPENSATION_REQUIRED" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · Differential Thermal Error = " + (r.differential_error_um >= 0 ? "+" : "") + fmt(r.differential_error_um, 2) + " um" }),
          el("div", {
            className: "mono",
            textContent: "Uncompensated consumes " + fmt(r.uncompensated_tol_pct, 1) + "% of tolerance · Residual compensated 2U95 = " + fmt(r.compensated_u95_tol_pct, 1) + "% (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: "U95 = " + fmt(r.u95_um, 2) + " um" })
      );

      drawThermalSvg(r);
      renderKV(kvWrap, [
        ["ISO 1 (20 C) Differential Error", (r.differential_error_um >= 0 ? "+" : "") + fmt(r.differential_error_um, 3) + " um", cls],
        ["Compensated Length at 20 C", fmt(r.compensated_length_mm, 5) + " mm"],
        ["Expanded Compensation Uncertainty U (k=2)", "+/- " + fmt(r.u95_um, 3) + " um (uc = " + fmt(r.uc_um, 3) + " um)"],
        ["Part Temp / CTE Contributions", fmt(r.contrib_part_temp_um, 2) + " um / " + fmt(r.contrib_part_cte_um, 2) + " um"],
        ["Scale Temp / CTE Contributions", fmt(r.contrib_scale_temp_um, 2) + " um / " + fmt(r.contrib_scale_cte_um, 2) + " um"],
        ["Tolerance Consumed (Uncomp vs Comp 2U)", fmt(r.uncompensated_tol_pct, 1) + "% vs " + fmt(r.compensated_u95_tol_pct, 1) + "%"],
      ]);
      digestP.textContent = "Kernel: fid-kunc::contrib::thermal::{length_deviation, length_partials} (ISO 1:2022 20 C) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { for: "wb-th-pmat", textContent: "Workpiece Material" }), partSel]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-th-smat", textContent: "CMM Scale Material" }), scaleSel]),
        lenField.wrap,
        tpField.wrap,
        tsField.wrap,
        tolField.wrap,
      ]),
    ]);

    setActiveButton(presetBtns, "al_shop");
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Compute exact ISO 1 (20 C) workpiece-vs-scale differential thermal expansion and GUM uncertainty partials directly via "),
      el("code", { textContent: "fid-kunc::contrib::thermal" }),
      document.createTextNode("."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, svgBox, kvWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 32: CMM ISO 10360-2 E0,MPE Checker
  function mountCmmTab(panel) {
    const st = { preset: "bridge_cmm_pass", mpeA: 1.8, mpeK: 350, uCal: 0.35, rule: "iso_guard_band" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const ruleBar = el("div", { className: "lab-bar" });
    const ruleBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const tblWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });
    let lastCsv = "";

    const aField = makeNumField("wb-cmm-a", "MPE A (um)", st.mpeA, 0.1, 0.1, 50, (v) => { if (v > 0) { st.mpeA = v; run(); } });
    const kField = makeNumField("wb-cmm-k", "MPE K (mm/um)", st.mpeK, 25, 20, 5000, (v) => { if (v >= 20) { st.mpeK = v; run(); } });
    const uField = makeNumField("wb-cmm-u", "Test U_cal (um)", st.uCal, 0.05, 0.02, 15, (v) => { if (v > 0) { st.uCal = v; run(); } });

    for (const pr of [
      { id: "bridge_cmm_pass", label: "Precision Bridge CMM (Pass)", a: 1.8, k: 350, u: 0.35 },
      { id: "bridge_cmm_diagonal_fail", label: "Out-of-Square Diagonal (Fail)", a: 1.8, k: 350, u: 0.35 },
      { id: "shopfloor_cmm_guardband", label: "Borderline Guard-Band Case", a: 2.5, k: 250, u: 0.85 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id; st.mpeA = pr.a; st.mpeK = pr.k; st.uCal = pr.u;
          aField.input.value = String(pr.a); kField.input.value = String(pr.k); uField.input.value = String(pr.u);
          run();
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    for (const rl of [
      { id: "iso_guard_band", label: "ISO 14253-1 Guard Band (r = 1U)" },
      { id: "simple_acceptance", label: "Simple Acceptance (Shared Risk)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: rl.label,
        onclick: () => {
          st.rule = rl.id;
          run();
        },
      });
      ruleBtns[rl.id] = b;
      ruleBar.appendChild(b);
    }

    const dlBtn = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download 35-Point ISO 10360 CSV",
      onclick: () => {
        if (lastCsv) triggerDownload("cmm-iso10360-mpe.csv", lastCsv, "text/csv;charset=utf-8");
      },
    });

    function drawTrumpetSvg(r) {
      svgBox.textContent = "";
      const pts = r.measurements || [];
      if (!pts.length) return;
      const W = 720, H = 230, padL = 62, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const maxL = 620;
      let yMax = (r.mpe_a_um + maxL / r.mpe_k) * 1.35;
      for (const p of pts) {
        if (Math.abs(p.error_um) * 1.15 > yMax) yMax = Math.abs(p.error_um) * 1.15;
      }
      const xOf = (l) => padL + (l / maxL) * plotW;
      const yOf = (u) => padT + (1 - (u + yMax) / (2 * yMax)) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "ISO 10360-2 E0,MPE trumpet plot across 7 orientations" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "ISO 10360-2 E0 vs Length L (mm) — red: +-E0,MPE, green: fid-kdec acceptance zone"));

      // Draw guard-banded acceptance polygon starting at true non-empty onset L0 (omit if empty at 600 mm)
      const gb = r.rule === "iso_guard_band" ? r.u_cal_um : 0;
      const acc6 = (r.mpe_a_um + 600 / r.mpe_k) - gb;
      if (acc6 > 0) {
        const l0 = r.mpe_a_um >= gb ? 0 : Math.min(600, (gb - r.mpe_a_um) * r.mpe_k);
        const acc0 = Math.max(0, (r.mpe_a_um + l0 / r.mpe_k) - gb);
        const accPoly = [
          xOf(l0).toFixed(1) + "," + yOf(acc0).toFixed(1),
          xOf(600).toFixed(1) + "," + yOf(acc6).toFixed(1),
          xOf(600).toFixed(1) + "," + yOf(-acc6).toFixed(1),
          xOf(l0).toFixed(1) + "," + yOf(-acc0).toFixed(1),
        ].join(" ");
        svg.appendChild(sel("polygon", { class: "svg-accept", points: accPoly }));
      }

      const mpe0 = r.mpe_a_um, mpe6 = r.mpe_a_um + 600 / r.mpe_k;
      svg.appendChild(sel("line", { class: "svg-bad", x1: xOf(0).toFixed(1), y1: yOf(mpe0).toFixed(1), x2: xOf(600).toFixed(1), y2: yOf(mpe6).toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-bad", x1: xOf(0).toFixed(1), y1: yOf(-mpe0).toFixed(1), x2: xOf(600).toFixed(1), y2: yOf(-mpe6).toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: yOf(0).toFixed(1), x2: String(W - padR), y2: yOf(0).toFixed(1) }));

      for (const p of pts) {
        const cls = p.status === "CONFORMS" ? "svg-pt" : "svg-pt outlier";
        svg.appendChild(sel("circle", { class: cls, cx: xOf(p.length_mm).toFixed(1), cy: yOf(p.error_um).toFixed(1), r: p.status === "CONFORMS" ? "3.4" : "4.8" }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (padT + 8).toFixed(1) }, "+" + fmt(yMax, 1) + " um"));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (H - padB).toFixed(1) }, "-" + fmt(yMax, 1) + " um"));
      for (const l of [0, 150, 300, 450, 600]) {
        svg.appendChild(sel("text", { class: "svg-cap", x: (xOf(l) - 12).toFixed(1), y: String(H - 12) }, l + "mm"));
      }
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(presetBtns, st.preset);
      setActiveButton(ruleBtns, st.rule);
      const out = callKernel({
        op: "workbench.cmm_mpe",
        params: { preset: st.preset, mpe_a_um: st.mpeA, mpe_k: st.mpeK, u_cal_um: st.uCal, rule: st.rule },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "CMM verification failed";
        return;
      }
      const r = out.result;
      lastCsv = r.csv || "";
      const cls = r.verdict === "CONFORMS" ? "ok" : r.verdict === "INDETERMINATE" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: r.conforms_count + " conforms / " + r.indeterminate_count + " indeterminate / " + r.nonconforms_count + " nonconforms · Max MPE ratio = " + fmt(r.max_mpe_ratio_pct, 1) + "% (" + r.worst_orientation + ") · " + out.ms.toFixed(1) + " ms",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: r.verdict })
      );

      drawTrumpetSvg(r);
      renderKV(kvWrap, [
        ["Active Specification", "E0,MPE = " + fmt(r.mpe_a_um, 2) + " + L / " + fmt(r.mpe_k, 0) + " um"],
        ["Decision Rule (fid-kdec)", r.rule_ref + " (U_cal = " + fmt(r.u_cal_um, 2) + " um)"],
        ["Worst Reading", fmt(r.worst_error_um, 3) + " um on " + r.worst_orientation + " (" + fmt(r.max_mpe_ratio_pct, 1) + "% of MPE)", cls],
        ["35-Point Summary", r.conforms_count + " / 35 conforms, " + r.indeterminate_count + " indeterminate, " + r.nonconforms_count + " nonconforms"],
      ]);

      tblWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Orientation" }),
        el("th", { textContent: "L (mm)" }),
        el("th", { textContent: "Error (um)" }),
        el("th", { textContent: "E0,MPE (um)" }),
        el("th", { textContent: "Guard Limit (um)" }),
        el("th", { textContent: "Status" }),
      ])]));
      const tb = el("tbody");
      const ranked = (r.measurements || []).slice().sort((a, b) => b.mpe_ratio_pct - a.mpe_ratio_pct).slice(0, 12);
      for (const m of ranked) {
        const sc = m.status === "CONFORMS" ? "pill ok" : m.status === "INDETERMINATE" ? "pill spec" : "pill red";
        tb.appendChild(el("tr", {}, [
          el("td", { textContent: m.orientation }),
          el("td", { className: "n", textContent: fmt(m.length_mm, 0) }),
          el("td", { className: "n mono", textContent: fmt(m.error_um, 3) }),
          el("td", { className: "n mono", textContent: fmt(m.e0_mpe_um, 3) }),
          el("td", { className: "n mono", textContent: m.acceptance_zone_empty ? "EMPTY (0.000)" : fmt(m.guard_limit_um, 3) }),
          el("td", {}, [el("span", { className: sc, textContent: m.status })]),
        ]));
      }
      tbl.appendChild(tb);
      tblWrap.appendChild(tbl);
      digestP.textContent = "Kernel: ISO 10360-2 E0,MPE + fid-kdec::risk::acceptance_zone_for_rule · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [aField.wrap, kField.wrap, uField.wrap]),
      ruleBar,
      el("div", { className: "wb-actions" }, [dlBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Audit 35-point CMM length-error verification (7 spatial orientations x 5 calibrated lengths) against E0,MPE = A + L/K using real "),
      el("code", { textContent: "fid-kdec" }),
      document.createTextNode(" guard-band zones."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, svgBox, kvWrap, tblWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 33: 1D Tolerance Stack-Up Studio
  function mountStackupTab(panel) {
    const st = { preset: "gearbox_shaft_endplay", lslMm: 0.080, uslMm: 0.420, seed: 2026, customCsv: "" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const compWrap = el("div", { className: "tbl" });
    const csvTa = el("textarea", { id: "wb-stk-csv", className: "lab-ta mono", rows: "6", "aria-label": "Tolerance stack-up components CSV (name,sign,nominal_mm,tol_mm,dist)" });
    const digestP = el("p", { className: "lab-digest mono" });

    const lslField = makeNumField("wb-stk-lsl", "Gap LSL (mm)", st.lslMm, 0.01, -100, 100, (v) => { if (Number.isFinite(v)) { st.lslMm = v; run(false); } });
    const uslField = makeNumField("wb-stk-usl", "Gap USL (mm)", st.uslMm, 0.01, -100, 100, (v) => { if (Number.isFinite(v)) { st.uslMm = v; run(false); } });
    const seedField = makeNumField("wb-stk-seed", "Philox Seed", st.seed, 1, 1, 999999, (v) => { if (Number.isFinite(v) && v >= 0) { st.seed = Math.floor(v); run(false); } });

    for (const pr of [
      { id: "gearbox_shaft_endplay", label: "Gearbox Shaft End-Play", lsl: 0.080, usl: 0.420 },
      { id: "bearing_housing_gap", label: "Tight Bearing Preload", lsl: 0.020, usl: 0.180 },
      { id: "sensor_bracket_stack", label: "Sensor Air-Gap (Mixed Dists)", lsl: 0.350, usl: 0.850 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id; st.lslMm = pr.lsl; st.uslMm = pr.usl; st.customCsv = "";
          lslField.input.value = String(pr.lsl); uslField.input.value = String(pr.usl);
          run(true);
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    const runBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Run 5,000-Trial Philox Stack-Up",
      onclick: () => {
        st.customCsv = csvTa.value;
        run(false);
      },
    });

    function drawHistogramSvg(r) {
      svgBox.textContent = "";
      const h = r.histogram;
      if (!h || !h.edges_mm || !h.counts || !h.counts.length) return;
      const W = 720, H = 220, padL = 56, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const edges = h.edges_mm, counts = h.counts;
      const rawMin = Math.min(edges[0], r.wc_min_mm, r.rss_min_mm, r.gap_lsl_mm);
      const rawMax = Math.max(edges[edges.length - 1], r.wc_max_mm, r.rss_max_mm, r.gap_usl_mm);
      const xPad = (rawMax - rawMin) * 0.06 || 0.01;
      const xMin = rawMin - xPad;
      const xMax = rawMax + xPad;
      const cMax = Math.max(1, ...counts);

      const xOf = (x) => padL + ((x - xMin) / Math.max(1e-9, xMax - xMin)) * plotW;
      const yOf = (c) => padT + (1 - c / cMax) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "5000-trial Philox Monte Carlo assembly gap histogram" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "5,000-Trial Philox Gap Histogram (mm) — red: LSL/USL, grey: WC, green: RSS +-3s"));

      for (let i = 0; i < counts.length; i++) {
        const bx1 = xOf(edges[i]), bx2 = xOf(edges[i + 1]);
        const by = yOf(counts[i]);
        const bw = Math.max(1, bx2 - bx1 - 1);
        svg.appendChild(sel("rect", { class: "svg-bar", x: bx1.toFixed(1), y: by.toFixed(1), width: bw.toFixed(1), height: (H - padB - by).toFixed(1) }));
      }
      for (const [val, lbl] of [[r.gap_lsl_mm, "LSL"], [r.gap_usl_mm, "USL"]]) {
        const xv = xOf(val);
        svg.appendChild(sel("line", { class: "svg-bad", x1: xv.toFixed(1), y1: String(padT), x2: xv.toFixed(1), y2: String(H - padB) }));
        svg.appendChild(sel("text", { class: "svg-lbl", x: (xv - 10).toFixed(1), y: String(H - 12) }, lbl));
      }
      for (const xw of [r.wc_min_mm, r.wc_max_mm]) {
        svg.appendChild(sel("line", { class: "svg-dash", x1: xOf(xw).toFixed(1), y1: String(padT + 8), x2: xOf(xw).toFixed(1), y2: String(H - padB) }));
      }
      for (const xr of [r.rss_min_mm, r.rss_max_mm]) {
        svg.appendChild(sel("line", { class: "svg-clean", x1: xOf(xr).toFixed(1), y1: String(padT + 14), x2: xOf(xr).toFixed(1), y2: String(H - padB) }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (padT + 10).toFixed(1) }, String(cMax)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: (H - padB).toFixed(1) }, "0"));
      svgBox.appendChild(svg);
    }

    function run(syncCsv) {
      setActiveButton(presetBtns, st.customCsv ? "" : st.preset);
      const req = { preset: st.preset, gap_lsl_mm: st.lslMm, gap_usl_mm: st.uslMm, seed: st.seed };
      if (st.customCsv) req.components_csv = st.customCsv;
      const out = callKernel({ op: "workbench.tol_stackup", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Stack-up failed";
        return;
      }
      const r = out.result;
      if (syncCsv && r.components_csv) csvTa.value = r.components_csv;
      const cls = r.verdict === "WORST_CASE_PASS" ? "ok" : r.verdict === "STATISTICAL_PASS" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Nominal = " + fmt(r.nominal_gap_mm, 4) + " mm · WC [" + fmt(r.wc_min_mm, 3) + ", " + fmt(r.wc_max_mm, 3) + "] · RSS +-3s [" + fmt(r.rss_min_mm, 3) + ", " + fmt(r.rss_max_mm, 3) + "] · MCM OOS = " + fmt(r.mcm_ppm, 0) + " PPM (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: "Cpk " + fmt(r.rss_cpk, 2) })
      );

      drawHistogramSvg(r);
      renderKV(kvWrap, [
        ["Worst-Case Span", "[" + fmt(r.wc_min_mm, 4) + ", " + fmt(r.wc_max_mm, 4) + "] mm (+/-" + fmt(r.wc_half_tol_mm, 4) + ")", r.wc_pass ? "ok" : "bad"],
        ["RSS +-3s Span (Cpk / PPM)", "[" + fmt(r.rss_min_mm, 4) + ", " + fmt(r.rss_max_mm, 4) + "] mm (Cpk=" + fmt(r.rss_cpk, 2) + ", " + fmt(r.rss_ppm, 0) + " PPM)", r.rss_pass ? "ok" : "warn"],
        ["Philox MCM 99.73% Interval", "[" + fmt(r.mcm_low_9973_mm, 4) + ", " + fmt(r.mcm_high_9973_mm, 4) + "] mm (s=" + fmt(r.mcm_sigma_mm, 4) + ")", r.mcm_pass ? "ok" : "bad"],
        ["Empirical OOS (" + r.trials + " draws, seed=" + r.seed + ")", r.mcm_oos_count + " / " + r.trials + " (" + fmt(r.mcm_ppm, 0) + " PPM)"],
      ]);

      compWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Component" }),
        el("th", { textContent: "Sign" }),
        el("th", { textContent: "Nominal (mm)" }),
        el("th", { textContent: "+/- Tol (mm)" }),
        el("th", { textContent: "Distribution" }),
        el("th", { textContent: "Variance Share" }),
      ])]));
      const tb = el("tbody");
      for (const c of r.components || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { textContent: c.name }),
          el("td", { className: "n mono", textContent: c.sign > 0 ? "+1" : "-1" }),
          el("td", { className: "n mono", textContent: fmt(c.nominal_mm, 4) }),
          el("td", { className: "n mono", textContent: fmt(c.tol_mm, 4) }),
          el("td", { className: "mono", textContent: c.dist }),
          el("td", { className: "n mono", textContent: fmt(c.variance_share_pct, 1) + "%" }),
        ]));
      }
      tbl.appendChild(tb);
      compWrap.appendChild(tbl);
      digestP.textContent = "Kernel: fid-kunc::dist::Distribution::sample (Philox4x32-10) + fid-stats::histogram · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [lslField.wrap, uslField.wrap, seedField.wrap]),
      el("label", { for: "wb-stk-csv", className: "mono", textContent: "Stack Loop CSV (name,sign,nominal_mm,tol_mm,dist — normal | uniform | triangular):" }),
      csvTa,
      el("div", { className: "wb-actions" }, [runBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Compare Worst-Case, analytical RSS, and 5,000-trial deterministic Philox4x32-10 Monte Carlo tolerance stack-ups via "),
      el("code", { textContent: "fid-kunc" }),
      document.createTextNode(" and "),
      el("code", { textContent: "fid-stats" }),
      document.createTextNode("."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, svgBox, kvWrap, compWrap, digestP);
    return { run: () => run(true) };
  }

  // Register Wave 8 tabs (Tabs 29-33)
  wb.registerTab({ id: "msa", label: "29. Gage R&R (MSA)", mount: mountMsaTab });
  wb.registerTab({ id: "bias", label: "30. Bias & Linearity", mount: mountBiasTab });
  wb.registerTab({ id: "thermal", label: "31. ISO 1 Thermal Comp", mount: mountThermalTab });
  wb.registerTab({ id: "cmm10360", label: "32. CMM ISO 10360 MPE", mount: mountCmmTab });
  wb.registerTab({ id: "stackup", label: "33. 1D Tolerance Stack-Up", mount: mountStackupTab });
})();
