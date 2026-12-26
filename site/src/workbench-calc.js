/* Metrology Maven Live Workbench — Wave 10 Precision Metrology Calculators (Tabs 39-43):
 * #thread (3-Wire Pitch Dia), #surface (ISO 16610-21 Roughness & BAC), #taper (Two-Balls & Sine Bar),
 * #nonnormal (ISO 22514-2 Percentile & Weibull vs Normal), #sampling (Nyquist & Stylus Dilation).
 * Strict CSP (`style-src 'self'`, zero inline style writes, zero raw HTML injection).
 */
(function () {
  "use strict";

  const wb = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!wb) return;
  const { el, sel, callKernel, renderKV, fmt } = wb;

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

  // ---------------------------------------------------------------- Tab 39: 3-Wire Thread Pitch Diameter
  function mountThreadTab(panel) {
    const presets = {
      m10x1_5_6g: { label: "M10x1.5-6g", major: 10.0, pitch: 1.5, angle: 60, wire: 0.895, m: 10.340, starts: 1, pmin: 8.862, pmax: 8.994 },
      m6x1_0_6g: { label: "M6x1.0-6g", major: 6.0, pitch: 1.0, angle: 60, wire: 0.577, m: 6.188, starts: 1, pmin: 5.212, pmax: 5.324 },
      unc_1_4_20_2a: { label: "1/4-20 UNC-2A", major: 6.35, pitch: 1.27, angle: 60, wire: 0.7366, m: 6.592, starts: 1, pmin: 5.405, pmax: 5.499 },
      acme_29deg_trapezoid: { label: "29-deg ACME (2-Start)", major: 20.0, pitch: 4.0, angle: 29, wire: 2.065, m: 20.620, starts: 2, pmin: 17.850, pmax: 18.020 },
    };
    const st = { preset: "m10x1_5_6g", ...presets.m10x1_5_6g };
    const bar = el("div", { className: "lab-bar" });
    const btns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const fMajor = makeNumField("wb-thr-maj", "Major Dia D (mm)", st.major, 0.1, 1, 500, (v) => { if (Number.isFinite(v)) { st.major = v; run(); } });
    const fPitch = makeNumField("wb-thr-p", "Pitch P (mm)", st.pitch, 0.05, 0.2, 25, (v) => { if (Number.isFinite(v)) { st.pitch = v; run(); } });
    const fAngle = makeNumField("wb-thr-ang", "Flank Angle (deg)", st.angle, 1, 14, 90, (v) => { if (Number.isFinite(v)) { st.angle = v; run(); } });
    const fWire = makeNumField("wb-thr-w", "Wire Dia w (mm)", st.wire, 0.005, 0.05, 50, (v) => { if (Number.isFinite(v)) { st.wire = v; run(); } });
    const fM = makeNumField("wb-thr-m", "Over-Wires M (mm)", st.m, 0.005, 1, 600, (v) => { if (Number.isFinite(v)) { st.m = v; run(); } });
    const fStarts = makeNumField("wb-thr-st", "Thread Starts (1..6)", st.starts, 1, 1, 6, (v) => { if (Number.isFinite(v)) { st.starts = Math.round(v); run(); } });

    for (const [id, pr] of Object.entries(presets)) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = id;
          Object.assign(st, pr);
          fMajor.input.value = String(pr.major);
          fPitch.input.value = String(pr.pitch);
          fAngle.input.value = String(pr.angle);
          fWire.input.value = String(pr.wire);
          fM.input.value = String(pr.m);
          fStarts.input.value = String(pr.starts);
          run();
        },
      });
      btns[id] = b;
      bar.appendChild(b);
    }

    function drawThreadSvg(r) {
      svgBox.textContent = "";
      const W = 720, H = 200;
      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Three-wire thread groove geometry diagram" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "3-Wire Groove Contact — Pitch Dia E = " + fmt(r.pitch_dia_mm, 4) + " mm (Best w = " + fmt(r.best_wire_mm, 4) + " mm)"));

      // Draw 3 V-thread teeth along x in [90, 420]
      const pitchPx = 110;
      const yCrest = 96;
      const halfRad = (r.flank_angle_deg * 0.5) * Math.PI / 180;
      const toothH = Math.min(72, Math.max(36, (pitchPx * 0.42) / Math.tan(halfRad)));
      const yRoot = yCrest + toothH;
      const yPitch = yCrest + toothH * 0.46;

      let pts = [];
      for (let i = 0; i < 3; i++) {
        const x0 = 90 + i * pitchPx;
        pts.push([x0, yCrest], [x0 + pitchPx * 0.12, yCrest], [x0 + pitchPx * 0.5, yRoot], [x0 + pitchPx * 0.88, yCrest], [x0 + pitchPx, yCrest]);
      }
      svg.appendChild(sel("polyline", { class: "svg-fit", points: pts.map((p) => p[0].toFixed(1) + "," + p[1].toFixed(1)).join(" ") }));
      svg.appendChild(sel("line", { class: "svg-clean", x1: "72", y1: yPitch.toFixed(1), x2: "438", y2: yPitch.toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: "14", y: (yPitch + 4).toFixed(1) }, "Pitch E"));

      // Wire circle seated in drawn groove, bounded cleanly within [30, 155]
      const ratio = Math.min(1.6, Math.max(0.65, r.wire_dia_mm / r.best_wire_mm));
      const gHalf = pitchPx * 0.38;
      const drawHalf = Math.atan2(gHalf, toothH);
      const bestDrawR = Math.min(28, (gHalf * 0.55) / Math.cos(drawHalf));
      const wireR = Math.min(34, Math.max(11, bestDrawR * ratio));
      const cx = 90 + 1.5 * pitchPx;
      let cy = yRoot - wireR / Math.sin(drawHalf);
      if (r.protrusion_above_major_mm > 0 && cy - wireR > yCrest - 4) cy = yCrest - 4 + wireR;
      const yAnvil = Math.max(30, Math.min(155, cy - wireR));
      cy = yAnvil + wireR;
      svg.appendChild(sel("circle", { class: r.wire_in_range ? "svg-accept" : "svg-hull", cx: cx.toFixed(1), cy: cy.toFixed(1), r: wireR.toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-mcm", x1: (cx - 60).toFixed(1), y1: yAnvil.toFixed(1), x2: (cx + 60).toFixed(1), y2: yAnvil.toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-lbl", x: (cx + 66).toFixed(1), y: (yAnvil + 4).toFixed(1) }, "Anvil M = " + fmt(r.m_over_wires_mm, 3) + " mm"));

      // Right-hand tolerance gauge bar
      const gx0 = 490, gx1 = 690, gy = 112;
      const span = Math.max(r.pitch_max_mm - r.pitch_min_mm, 0.01);
      const lo = r.pitch_min_mm - span * 0.35;
      const hi = r.pitch_max_mm + span * 0.35;
      const xOf = (v) => gx0 + Math.min(1, Math.max(0, (v - lo) / (hi - lo))) * (gx1 - gx0);
      svg.appendChild(sel("rect", { class: "svg-accept", x: xOf(r.pitch_min_mm).toFixed(1), y: String(gy - 18), width: (xOf(r.pitch_max_mm) - xOf(r.pitch_min_mm)).toFixed(1), height: "36" }));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(gx0), y1: String(gy), x2: String(gx1), y2: String(gy) }));
      svg.appendChild(sel("circle", { class: r.conforms ? "svg-pt" : "svg-pt outlier", cx: xOf(r.pitch_dia_mm).toFixed(1), cy: String(gy), r: "5.5" }));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(gx0), y: "82" }, "Pitch Dia Tolerance Band (mm)"));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(gx0), y: String(gy + 34) }, fmt(r.pitch_min_mm, 3)));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(gx1 - 44), y: String(gy + 34) }, fmt(r.pitch_max_mm, 3)));
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(btns, st.preset);
      const out = callKernel({
        op: "workbench.thread_3wire",
        params: {
          preset: st.preset,
          major_dia_mm: st.major,
          pitch_mm: st.pitch,
          flank_angle_deg: st.angle,
          wire_dia_mm: st.wire,
          m_over_wires_mm: st.m,
          starts: st.starts,
          pitch_min_mm: st.pmin,
          pitch_max_mm: st.pmax,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Thread calculation failed";
        return;
      }
      const r = out.result;
      const cls = r.verdict === "CONFORMS" ? "ok" : r.verdict === "WIRE_OUT_OF_RANGE" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Pitch Dia E = " + fmt(r.pitch_dia_mm, 4) + " mm (Tol [" + fmt(r.pitch_min_mm, 3) + ", " + fmt(r.pitch_max_mm, 3) + "]) · Helix Corr = -" + fmt(r.helix_correction_um, 2) + " um (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: fmt(r.pitch_dia_mm, 4) + " mm" })
      );

      drawThreadSvg(r);
      const protSign = r.protrusion_above_major_mm >= 0 ? "+" : "";
      renderKV(kvWrap, [
        ["Pitch Diameter E (Helix-Corrected)", fmt(r.pitch_dia_mm, 4) + " mm (E0 = " + fmt(r.pitch_dia_zero_lead_mm, 4) + " mm)", cls],
        ["Best Wire / Acceptable Range", fmt(r.best_wire_mm, 4) + " mm ([" + fmt(r.min_wire_mm, 3) + ", " + fmt(r.max_wire_mm, 3) + "] mm)", r.wire_in_range ? "ok" : "warn"],
        ["Lead Angle / Vogel Helix Correction", fmt(r.lead_angle_deg, 3) + " deg · -" + fmt(r.helix_correction_um, 2) + " um on E (" + r.starts + "-start)"],
        ["Expected Over-Wires M Band", "[" + fmt(r.expected_m_min_mm, 4) + ", " + fmt(r.expected_m_max_mm, 4) + "] mm"],
        ["Wire Constant C / Protrusion", fmt(r.wire_constant_c_mm, 4) + " mm · " + protSign + fmt(r.protrusion_above_major_mm, 3) + " mm vs D"],
        ["Reference Standards", r.standard_ref],
      ]);
      digestP.textContent = "Kernel: fid-num::f (exact 3-wire geometry + Vogel helix correction) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [fMajor.wrap, fPitch.wrap, fAngle.wrap, fWire.wrap, fM.wrap, fStarts.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Compute external thread pitch diameter from 3-wire micrometer readings with exact best-wire limits and multi-start Vogel lead-angle helix correction via "),
      el("code", { textContent: "fid-num::f" }),
      document.createTextNode("."),
    ]));
    panel.append(bar, controlsBox, verdictBox, svgBox, kvWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 40: Surface Roughness & ISO 16610-21 Filter
  function mountSurfaceTab(panel) {
    const st = { preset: "honed_plateau_bore", cutoffMm: 0.8, raLim: 0.8, rzLim: 5.5, customCsv: "" };
    const bar = el("div", { className: "lab-bar" });
    const btns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const csvTa = el("textarea", { id: "wb-surf-csv", className: "lab-ta mono", rows: "3", placeholder: "Optional: paste >= 25 stylus height samples in um (comma or newline separated)", "aria-label": "Custom stylus profile heights in micrometres" });
    const digestP = el("p", { className: "lab-digest mono" });

    const fCut = makeNumField("wb-surf-lc", "Gaussian Cutoff lc (mm)", st.cutoffMm, 0.1, 0.08, 8.0, (v) => { if (Number.isFinite(v) && v >= 0.08) { st.cutoffMm = v; run(); } });
    const fRa = makeNumField("wb-surf-ra", "Ra Limit (um)", st.raLim, 0.1, 0.01, 100, (v) => { if (Number.isFinite(v) && v > 0) { st.raLim = v; run(); } });
    const fRz = makeNumField("wb-surf-rz", "Rz Limit (um)", st.rzLim, 0.2, 0.05, 500, (v) => { if (Number.isFinite(v) && v > 0) { st.rzLim = v; run(); } });

    for (const pr of [
      { id: "ground_bearing_journal", label: "Ground Journal (Ra<=0.4)", ra: 0.4, rz: 2.8 },
      { id: "turned_shaft_feedmarks", label: "Turned Feed Marks", ra: 1.6, rz: 8.0 },
      { id: "honed_plateau_bore", label: "Plateau-Honed Bore (-Rsk)", ra: 0.8, rz: 5.5 },
      { id: "chatter_milled_face", label: "Chatter Milled (Fail)", ra: 0.8, rz: 4.5 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          st.raLim = pr.ra;
          st.rzLim = pr.rz;
          st.customCsv = "";
          csvTa.value = "";
          fRa.input.value = String(pr.ra);
          fRz.input.value = String(pr.rz);
          run();
        },
      });
      btns[pr.id] = b;
      bar.appendChild(b);
    }

    const runCsvBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Filter Custom Profile CSV",
      onclick: () => { st.customCsv = csvTa.value; run(); },
    });

    function drawSurfaceSvg(r) {
      svgBox.textContent = "";
      const xs = r.x_mm || [], raw = r.raw_um || [], wav = r.waviness_um || [], rough = r.roughness_um || [], bac = r.bac_curve || [];
      if (!xs.length) return;
      const W = 720, H = 220, padL = 56, padT = 26, padB = 30;
      const leftEnd = 470, rightStart = 515, rightEnd = 700;
      const plotH = H - padT - padB;

      let ymin = Infinity, ymax = -Infinity;
      for (const arr of [raw, wav, rough]) {
        for (const v of arr) { if (v < ymin) ymin = v; if (v > ymax) ymax = v; }
      }
      const padY = Math.max(0.2, (ymax - ymin) * 0.12);
      ymin -= padY; ymax += padY;
      const xMax = Math.max(xs[xs.length - 1] || 1, 1e-6);
      const xOf = (x) => padL + (x / xMax) * (leftEnd - padL);
      const yOf = (y) => padT + (1 - (y - ymin) / (ymax - ymin)) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "ISO 16610-21 roughness profile and Abbott-Firestone curve" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Left: Raw (dashed), Waviness (green), Roughness R(x) (blue) · Right: Bearing Curve"));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: yOf(0).toFixed(1), x2: String(leftEnd), y2: yOf(0).toFixed(1) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: "4", y: String(padT + 8) }, fmt(ymax, 1)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "4", y: String(H - padB) }, fmt(ymin, 1)));

      const polyPts = (arr) => arr.map((v, i) => xOf(xs[i]).toFixed(1) + "," + yOf(v).toFixed(1)).join(" ");
      svg.appendChild(sel("polyline", { class: "svg-dash", points: polyPts(raw) }));
      svg.appendChild(sel("polyline", { class: "svg-clean", points: polyPts(wav) }));
      svg.appendChild(sel("polyline", { class: "svg-fit", points: polyPts(rough) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(padL), y: String(H - 10) }, "0 mm"));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(leftEnd - 44), y: String(H - 10) }, fmt(xMax, 1) + " mm"));

      // Right pane: Abbott-Firestone Bearing Area Curve Rmr(c) (0..100%)
      if (bac.length) {
        let bmin = Infinity, bmax = -Infinity;
        for (const [, h] of bac) { if (h < bmin) bmin = h; if (h > bmax) bmax = h; }
        if (bmax <= bmin) { bmin -= 0.5; bmax += 0.5; }
        const bx = (pct) => rightStart + (pct / 100) * (rightEnd - rightStart);
        const by = (h) => padT + (1 - (h - bmin) / (bmax - bmin)) * plotH;
        svg.appendChild(sel("line", { class: "svg-axis", x1: String(rightStart), y1: String(H - padB), x2: String(rightEnd), y2: String(H - padB) }));
        svg.appendChild(sel("line", { class: "svg-axis", x1: String(rightStart), y1: String(padT), x2: String(rightStart), y2: String(H - padB) }));
        svg.appendChild(sel("polyline", { class: "svg-bad", points: bac.map(([p, h]) => bx(p).toFixed(1) + "," + by(h).toFixed(1)).join(" ") }));
        svg.appendChild(sel("text", { class: "svg-cap", x: String(rightStart), y: String(H - 10) }, "0% MR"));
        svg.appendChild(sel("text", { class: "svg-cap", x: String(rightEnd - 34), y: String(H - 10) }, "100%"));
      }
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(btns, st.customCsv.trim() ? "" : st.preset);
      const params = { preset: st.preset, cutoff_mm: st.cutoffMm, ra_limit_um: st.raLim, rz_limit_um: st.rzLim };
      if (st.customCsv.trim()) params.profile_csv = st.customCsv;
      const out = callKernel({ op: "workbench.surface_roughness", params });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Roughness filtering failed";
        return;
      }
      const r = out.result;
      const ok = r.verdict === "CONFORMS";
      verdictBox.className = "wb-verdict " + (ok ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Ra = " + fmt(r.ra_um, 3) + " um (<= " + fmt(r.ra_limit_um, 2) + ") · Rz = " + fmt(r.rz_um, 3) + " um (<= " + fmt(r.rz_limit_um, 2) + ") · Rsk = " + fmt(r.rsk, 2) + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: ok ? "pill ok" : "pill red", textContent: "Ra " + fmt(r.ra_um, 2) + " um" })
      );
      drawSurfaceSvg(r);
      renderKV(kvWrap, [
        ["Ra / Rq (RMS)", fmt(r.ra_um, 3) + " / " + fmt(r.rq_um, 3) + " um", r.ra_pass ? "ok" : "bad"],
        ["Rz (5-Segment Mean) / Rt (Total)", fmt(r.rz_um, 3) + " / " + fmt(r.rt_um, 3) + " um", r.rz_pass ? "ok" : "bad"],
        ["Rp (5-Seg Peak) / Rv (5-Seg Valley)", fmt(r.rp_um, 3) + " / " + fmt(r.rv_um, 3) + " um"],
        ["Skewness Rsk / Kurtosis Rku", fmt(r.rsk, 3) + " / " + fmt(r.rku, 3) + (r.rsk < -0.3 ? " (oil-retaining plateau)" : "")],
        ["Core Drop (10%-80% MR)", fmt(r.core_drop_10_80_um, 3) + " um · alpha=" + fmt(r.filter_alpha, 5)],
        ["Evaluation Length / Cutoff", fmt(r.eval_length_mm, 2) + " mm (5 x lc=" + fmt(r.cutoff_mm, 2) + " mm)"],
      ]);
      digestP.textContent = "Kernel: ISO 16610-21 Gaussian L-Filter + ISO 21920-2 (fid-num::f) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [fCut.wrap, fRa.wrap, fRz.wrap]),
      csvTa,
      el("div", { className: "wb-actions" }, [runCsvBtn]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Separate waviness from 1D roughness using the discrete ISO 16610-21 Gaussian L-filter and evaluate "),
      el("code", { textContent: "Ra, Rq, Rz, Rt, Rsk, Rku" }),
      document.createTextNode(" plus the Abbott-Firestone Bearing Area Curve."),
    ]));
    panel.append(bar, controlsBox, verdictBox, svgBox, kvWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 41: Taper & Sine-Bar Stack Calculator
  function mountTaperTab(panel) {
    const presets = {
      iso_7_24_cat40: { label: "ISO 7/24 CAT40", ratio: 7 / 24, ball: 10, h: 40, m1: 40.2, m2: 51.872, bar: 127, tol: 60 },
      morse_mt3: { label: "Morse MT3", ratio: 1 / 19.922, ball: 8, h: 50, m1: 27.6, m2: 30.114, bar: 100, tol: 45 },
      jacobs_jt33: { label: "Jacobs JT33 (Out of Tol)", ratio: 0.76194 / 12, ball: 6, h: 22, m1: 19.8, m2: 21.238, bar: 100, tol: 60 },
      steep_sine_50deg: { label: "Steep 50-deg Sine Bar", ratio: 0.9326153, ball: 10, h: 25, m1: 48.0, m2: 71.315, bar: 127, tol: 60 },
    };
    const st = { preset: "iso_7_24_cat40", ...presets.iso_7_24_cat40, uGauge: 0.5, uBar: 2.0 };
    const bar = el("div", { className: "lab-bar" });
    const btns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const fRatio = makeNumField("wb-tap-r", "Nominal Taper Ratio", Number(st.ratio.toFixed(6)), 0.005, 0.005, 3.5, (v) => { if (Number.isFinite(v)) { st.ratio = v; run(); } });
    const fBall = makeNumField("wb-tap-d", "Ball/Roller Dia (mm)", st.ball, 0.5, 1, 50, (v) => { if (Number.isFinite(v)) { st.ball = v; run(); } });
    const fH = makeNumField("wb-tap-h", "Step Height H (mm)", st.h, 1, 2, 250, (v) => { if (Number.isFinite(v)) { st.h = v; run(); } });
    const fM1 = makeNumField("wb-tap-m1", "Lower M1 (mm)", st.m1, 0.01, 2, 500, (v) => { if (Number.isFinite(v)) { st.m1 = v; run(); } });
    const fM2 = makeNumField("wb-tap-m2", "Upper M2 (mm)", st.m2, 0.01, 2, 600, (v) => { if (Number.isFinite(v)) { st.m2 = v; run(); } });
    const fBar = makeNumField("wb-tap-l", "Sine Bar L (mm)", st.bar, 1, 25, 500, (v) => { if (Number.isFinite(v)) { st.bar = v; run(); } });

    for (const [id, pr] of Object.entries(presets)) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = id;
          Object.assign(st, pr);
          fRatio.input.value = String(Number(pr.ratio.toFixed(6)));
          fBall.input.value = String(pr.ball);
          fH.input.value = String(pr.h);
          fM1.input.value = String(pr.m1);
          fM2.input.value = String(pr.m2);
          fBar.input.value = String(pr.bar);
          run();
        },
      });
      btns[id] = b;
      bar.appendChild(b);
    }

    function drawTaperSvg(r) {
      svgBox.textContent = "";
      const W = 720, H = 205;
      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Over-two-balls taper and sine bar setup diagram" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Left: Over-Two-Balls Gage Setup (M1, M2, H) · Right: Sine Bar Stack H = L sin(a)"));

      // Left: Taper frustum + 2 pairs of balls (spaced cleanly from left labels)
      const cx = 195, yBot = 172, yTop = 52;
      const halfBot = 46;
      const slopePx = Math.min(30, Math.max(8, (r.measured_taper_ratio || 0.2) * 32));
      const halfTop = halfBot + slopePx;
      svg.appendChild(sel("polygon", {
        class: "svg-zone",
        points: (cx - halfBot) + "," + yBot + " " + (cx + halfBot) + "," + yBot + " " + (cx + halfTop) + "," + yTop + " " + (cx - halfTop) + "," + yTop,
      }));
      // Lower & upper gauge balls
      const br = 12;
      for (const side of [-1, 1]) {
        svg.appendChild(sel("circle", { class: "svg-accept", cx: String(cx + side * (halfBot + br)), cy: String(yBot - br), r: String(br) }));
        svg.appendChild(sel("circle", { class: "svg-accept", cx: String(cx + side * (halfTop - 6 + br)), cy: String(yTop + 18), r: String(br) }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: "14", y: String(yBot - 8) }, "M1=" + fmt(r.m1_mm, 2)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "14", y: String(yTop + 22) }, "M2=" + fmt(r.m2_mm, 2)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "146", y: "192" }, "Step H = " + fmt(r.step_h_mm, 1) + " mm"));

      // Right: Sine bar right triangle (barPx scaled so sy1 >= 34 never clips top caption)
      const sx0 = 400, sy0 = 172;
      const angRad = Math.min(72, Math.max(4, r.sine_target_deg)) * Math.PI / 180;
      const barPx = Math.min(200, (sy0 - 34) / Math.max(Math.sin(angRad), 0.15));
      const sx1 = sx0 + barPx * Math.cos(angRad);
      const sy1 = sy0 - barPx * Math.sin(angRad);
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(sx0 - 10), y1: String(sy0), x2: String(sx0 + 250), y2: String(sy0) }));
      svg.appendChild(sel("rect", { class: "svg-zone", x: (sx1 - 12).toFixed(1), y: sy1.toFixed(1), width: "24", height: (sy0 - sy1).toFixed(1) }));
      svg.appendChild(sel("line", { class: "svg-fit", x1: String(sx0), y1: String(sy0), x2: sx1.toFixed(1), y2: sy1.toFixed(1) }));
      svg.appendChild(sel("circle", { class: "svg-pt", cx: String(sx0), cy: String(sy0), r: "5" }));
      svg.appendChild(sel("circle", { class: "svg-pt", cx: sx1.toFixed(1), cy: sy1.toFixed(1), r: "5" }));
      svg.appendChild(sel("text", { class: "svg-lbl", x: (sx1 + 18).toFixed(1), y: ((sy0 + sy1) * 0.5).toFixed(1) }, "H=" + fmt(r.sine_stack_height_mm, 3)));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(sx0 + 18), y: "192" }, "L=" + fmt(r.sine_bar_len_mm, 0) + " mm · a=" + fmt(r.sine_target_deg, 3) + " deg · U=" + fmt(r.sine_u_k2_arcsec, 2) + "\""));
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(btns, st.preset);
      const out = callKernel({
        op: "workbench.taper_sine",
        params: {
          preset: st.preset,
          taper_ratio: st.ratio,
          ball_dia_mm: st.ball,
          step_h_mm: st.h,
          m1_mm: st.m1,
          m2_mm: st.m2,
          sine_bar_len_mm: st.bar,
          u_gauge_um: st.uGauge,
          u_bar_um: st.uBar,
          angle_tol_arcsec: st.tol,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Taper calculation failed";
        return;
      }
      const r = out.result;
      const cls = r.verdict === "CONFORMS" ? "ok" : r.verdict === "CONFORMS_STEEP_SINE_WARN" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Half-Angle Err = " + fmt(r.half_angle_error_arcsec, 1) + "\" (Tol +/-" + fmt(r.angle_tol_arcsec, 0) + "\") · Sine Stack = " + fmt(r.sine_stack_height_mm, 4) + " mm · U(k=2) = " + fmt(r.sine_u_k2_arcsec, 2) + "\" (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: fmt(r.half_angle_error_arcsec, 1) + " arcsec" })
      );
      drawTaperSvg(r);
      renderKV(kvWrap, [
        ["Nominal / Measured Taper Ratio", fmt(r.nominal_taper_ratio, 6) + " / " + fmt(r.measured_taper_ratio, 6), cls],
        ["Half-Angle (Nom / Meas)", fmt(r.nominal_half_deg, 4) + " deg / " + fmt(r.measured_half_deg, 4) + " deg"],
        ["Included Angle Error", fmt(r.included_angle_error_arcsec, 1) + " arcsec (half: " + fmt(r.half_angle_error_arcsec, 1) + "\")"],
        ["Inferred Base Diameter", fmt(r.inferred_base_dia_mm, 4) + " mm (ball dia " + fmt(r.ball_dia_mm, 2) + " mm)"],
        ["Sine-Bar Stack (" + r.sine_target_kind + ")", fmt(r.sine_stack_height_mm, 4) + " mm at " + fmt(r.sine_target_deg, 4) + " deg"],
        ["Sine-Bar GUM Angular U (k=2)", fmt(r.sine_u_k2_arcsec, 2) + " arcsec" + (r.steep_angle_warn ? " (>45 deg high sensitivity)" : ""), r.steep_angle_warn ? "warn" : "ok"],
      ]);
      digestP.textContent = "Kernel: fid-num::f (2-ball frustum contact + GUM sine-bar propagation) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [fRatio.wrap, fBall.wrap, fH.wrap, fM1.wrap, fM2.wrap, fBar.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Verify precision machine tapers over two gauge balls/rollers and compute sine-bar gauge-block stacks with exact GUM "),
      el("code", { textContent: "sec(alpha)" }),
      document.createTextNode(" angular uncertainty propagation."),
    ]));
    panel.append(bar, controlsBox, verdictBox, svgBox, kvWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 42: Non-Normal GD&T Capability (ISO 22514-2)
  function mountNonNormalTab(panel) {
    const st = { preset: "unilateral_true_pos", uslMm: 0.100, customCsv: "" };
    const bar = el("div", { className: "lab-bar" });
    const btns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const cmpWrap = el("div", { className: "tbl" });
    const csvTa = el("textarea", { id: "wb-nn-csv", className: "lab-ta mono", rows: "3", placeholder: "Optional: paste >= 15 positive GD&T readings (mm)", "aria-label": "Custom positive GD&T capability readings" });
    const digestP = el("p", { className: "lab-digest mono" });

    const fUsl = makeNumField("wb-nn-usl", "Upper Spec Limit USL (mm)", st.uslMm, 0.005, 0.001, 100, (v) => { if (Number.isFinite(v) && v > 0) { st.uslMm = v; run(); } });

    for (const pr of [
      { id: "unilateral_true_pos", label: "True Position (k=1.9)", usl: 0.100 },
      { id: "flatness_skewed_cast", label: "Cast Flatness (k=1.35)", usl: 0.150 },
      { id: "roundness_weibull_bore", label: "Bore Roundness (k=1.6)", usl: 0.025 },
      { id: "near_normal_symmetric", label: "Near-Symmetric (k=3.6)", usl: 0.100 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          st.uslMm = pr.usl;
          st.customCsv = "";
          csvTa.value = "";
          fUsl.input.value = String(pr.usl);
          run();
        },
      });
      btns[pr.id] = b;
      bar.appendChild(b);
    }

    const runCsvBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Fit Custom Readings",
      onclick: () => { st.customCsv = csvTa.value; run(); },
    });

    function drawWeibullSvg(r) {
      svgBox.textContent = "";
      const bins = r.histogram_bins || [], curves = r.pdf_curves || [];
      if (!bins.length || !curves.length) return;
      const W = 720, H = 215, padL = 52, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const xMax = Math.max(r.usl_mm * 1.15, curves[curves.length - 1][0], bins[bins.length - 1].upper);
      let dMax = 0;
      for (const b of bins) if (b.density > dMax) dMax = b.density;
      for (const [, w, n] of curves) { if (w > dMax) dMax = w; if (n > dMax) dMax = n; }
      dMax = Math.max(dMax * 1.12, 1e-6);

      const xOf = (x) => padL + (x / xMax) * plotW;
      const yOf = (d) => padT + (1 - d / dMax) * plotH;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Histogram with Weibull and Normal density overlays" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Histogram + Weibull MLE (solid blue) vs Naive Normal (dashed red) · USL line"));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: String(H - padB), x2: String(W - padR), y2: String(H - padB) }));

      for (const b of bins) {
        const bx = xOf(b.lower), bw = Math.max(2, xOf(b.upper) - bx - 1), by = yOf(b.density);
        svg.appendChild(sel("rect", { class: "svg-bar", x: bx.toFixed(1), y: by.toFixed(1), width: bw.toFixed(1), height: (H - padB - by).toFixed(1) }));
      }
      svg.appendChild(sel("polyline", { class: "svg-fit", points: curves.map(([x, w]) => xOf(x).toFixed(1) + "," + yOf(w).toFixed(1)).join(" ") }));
      svg.appendChild(sel("polyline", { class: "svg-bad", points: curves.map(([x, , n]) => xOf(x).toFixed(1) + "," + yOf(n).toFixed(1)).join(" ") }));

      const xu = xOf(r.usl_mm);
      svg.appendChild(sel("line", { class: "svg-mcm", x1: xu.toFixed(1), y1: String(padT), x2: xu.toFixed(1), y2: String(H - padB) }));
      svg.appendChild(sel("text", { class: "svg-lbl", x: Math.min(W - 86, xu + 4).toFixed(1), y: String(padT + 14) }, "USL " + fmt(r.usl_mm, 3)));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(padL), y: String(H - 12) }, "0.000 mm"));
      svg.appendChild(sel("text", { class: "svg-cap", x: String(W - padR - 58), y: String(H - 12) }, fmt(xMax, 3) + " mm"));
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(btns, st.customCsv.trim() ? "" : st.preset);
      const params = { preset: st.preset, usl_mm: st.uslMm };
      if (st.customCsv.trim()) params.values_csv = st.customCsv;
      const out = callKernel({ op: "workbench.cap_nonnormal", params });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Capability calculation failed";
        return;
      }
      const r = out.result;
      const cls = r.verdict === "CAPABLE" ? "ok" : r.verdict === "MARGINAL" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Weibull Ppk = " + fmt(r.ppk_weibull, 3) + " · Percentile Ppk = " + fmt(r.ppk_percentile, 3) + " vs Naive Normal Cpk = " + fmt(r.cpk_normal, 3) + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: r.normal_misleads ? "pill spec" : "pill ok", textContent: r.normal_misleads ? "NORMAL MISLEADS" : "ALIGNED" })
      );
      drawWeibullSvg(r);
      renderKV(kvWrap, [
        ["Weibull MLE (k, lambda)", "k = " + fmt(r.weibull_shape_k, 3) + ", lambda = " + fmt(r.weibull_scale_mm, 5) + " mm"],
        ["Sample Skewness", fmt(r.skewness, 3) + (r.skewness > 0.5 ? " (right-skewed GD&T)" : " (near symmetric)")],
        ["Impossible Normal x < 0 Tail", fmt(r.normal_negative_tail_pct, 2) + "% of bell curve falls below zero!", r.normal_negative_tail_pct > 2 ? "warn" : "ok"],
        ["Predicted Scrap PPM (Weibull vs Normal)", fmt(r.ppm_weibull, 1) + " vs " + fmt(r.ppm_normal, 1) + " PPM", cls],
      ]);

      cmpWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Method" }),
        el("th", { textContent: "Center (Mean / P50)" }),
        el("th", { textContent: "Upper 99.865% Tail" }),
        el("th", { textContent: "Index (Cpk / Ppk)" }),
        el("th", { textContent: "Expected PPM > USL" }),
      ])]));
      const tb = el("tbody");
      for (const row of [
        ["Weibull MLE (ISO 22514-2)", fmt(r.weibull_p50_mm, 5), fmt(r.weibull_p99865_mm, 5), fmt(r.ppk_weibull, 3), fmt(r.ppm_weibull, 1)],
        ["Non-Parametric Percentile", fmt(r.p50_mm, 5), fmt(r.p99865_mm, 5), fmt(r.ppk_percentile, 3), "empirical"],
        ["Naive Normal Assumption", fmt(r.mean_mm, 5), fmt(r.mean_mm + 3 * r.sd_mm, 5), fmt(r.cpk_normal, 3), fmt(r.ppm_normal, 1)],
      ]) {
        tb.appendChild(el("tr", {}, row.map((cell, ci) => el("td", { className: ci > 0 ? "n mono" : "", textContent: cell }))));
      }
      tbl.appendChild(tb);
      cmpWrap.appendChild(tbl);
      digestP.textContent = "Kernel: fid-stats::histogram + Weibull MLE + ISO 22514-2 percentiles (fid-num::f) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [fUsl.wrap]),
      csvTa,
      el("div", { className: "wb-actions" }, [runCsvBtn]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Compare naive symmetric Normal "),
      el("code", { textContent: "Cpk" }),
      document.createTextNode(" against ISO 22514-2 non-parametric percentile and 2-parameter Weibull MLE capability on unilateral skewed GD&T data via "),
      el("code", { textContent: "fid-stats::histogram" }),
      document.createTextNode("."),
    ]));
    panel.append(bar, controlsBox, verdictBox, svgBox, kvWrap, cmpWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 43: CMM Sampling, Nyquist & Stylus Dilation
  function mountSamplingTab(panel) {
    const presets = {
      trilobe_under_sampled: { label: "3-Lobe 6-pt Blind Spot", bore: 40, stylus: 3.0, lobes: 3, amp: 25, n: 6, phase: 30 },
      trilobe_nyquist_safe: { label: "3-Lobe 15-pt Safe", bore: 40, stylus: 3.0, lobes: 3, amp: 25, n: 15, phase: 12 },
      seven_lobe_centerless: { label: "7-Lobe 12-pt Aliased", bore: 30, stylus: 2.0, lobes: 7, amp: 18, n: 12, phase: 5 },
      stylus_valley_bridging: { label: "12-UPR 10mm Stylus Bridge", bore: 16, stylus: 10.0, lobes: 12, amp: 160, n: 48, phase: 0 },
    };
    const st = { preset: "trilobe_under_sampled", ...presets.trilobe_under_sampled };
    const bar = el("div", { className: "lab-bar" });
    const btns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const fBore = makeNumField("wb-smp-b", "Bore Dia (mm)", st.bore, 1, 2, 500, (v) => { if (Number.isFinite(v)) { st.bore = v; run(); } });
    const fSty = makeNumField("wb-smp-s", "Stylus Tip Dia (mm)", st.stylus, 0.5, 0.2, 25, (v) => { if (Number.isFinite(v)) { st.stylus = v; run(); } });
    const fLob = makeNumField("wb-smp-k", "Lobing Harmonics (UPR)", st.lobes, 1, 2, 15, (v) => { if (Number.isFinite(v)) { st.lobes = Math.round(v); run(); } });
    const fAmp = makeNumField("wb-smp-a", "Lobe Amplitude (um)", st.amp, 2, 1, 500, (v) => { if (Number.isFinite(v)) { st.amp = v; run(); } });
    const fN = makeNumField("wb-smp-n", "Probe Points N (4..72)", st.n, 1, 4, 72, (v) => { if (Number.isFinite(v)) { st.n = Math.round(v); run(); } });
    const fPh = makeNumField("wb-smp-ph", "Start Phase (deg)", st.phase, 5, 0, 360, (v) => { if (Number.isFinite(v)) { st.phase = v; run(); } });

    for (const [id, pr] of Object.entries(presets)) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = id;
          Object.assign(st, pr);
          fBore.input.value = String(pr.bore);
          fSty.input.value = String(pr.stylus);
          fLob.input.value = String(pr.lobes);
          fAmp.input.value = String(pr.amp);
          fN.input.value = String(pr.n);
          fPh.input.value = String(pr.phase);
          run();
        },
      });
      btns[id] = b;
      bar.appendChild(b);
    }

    function drawPolarSvg(r) {
      svgBox.textContent = "";
      const tDev = r.viz_true_dev_um || [], eDev = r.viz_eff_dev_um || [], hits = r.probe_hits_polar || [];
      if (!tDev.length) return;
      const W = 720, H = 240, cx = 210, cy = 128, baseR = 68, maxAmpPx = 28;
      const ampScale = maxAmpPx / Math.max(r.lobe_amp_um || 1, 1);

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Polar roundness lobing and CMM probe sampling chart" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Polar Form (magnified): True Bore (green), Stylus Envelope (blue), Probe Hits"));
      svg.appendChild(sel("circle", { class: "svg-axis", cx: String(cx), cy: String(cy), r: String(baseR) }));

      const toRing = (arr) => arr.map((d, i) => {
        const th = 2 * Math.PI * (i / arr.length);
        const rad = baseR + d * ampScale;
        return (cx + rad * Math.cos(th)).toFixed(1) + "," + (cy - rad * Math.sin(th)).toFixed(1);
      }).concat([(cx + (baseR + arr[0] * ampScale)).toFixed(1) + "," + cy.toFixed(1)]).join(" ");

      svg.appendChild(sel("polyline", { class: "svg-clean", points: toRing(tDev) }));
      svg.appendChild(sel("polyline", { class: "svg-fit", points: toRing(eDev) }));

      for (const [deg, dev] of hits) {
        const th = deg * Math.PI / 180;
        const rad = baseR + dev * ampScale;
        svg.appendChild(sel("circle", {
          class: r.nyquist_safe ? "svg-pt" : "svg-pt outlier",
          cx: (cx + rad * Math.cos(th)).toFixed(1),
          cy: (cy - rad * Math.sin(th)).toFixed(1),
          r: "3.6",
        }));
      }

      // Right-hand capture bar comparison: True vs Stylus-Filtered vs Measured MZ
      const bx0 = 400, bwMax = 250;
      const rows = [
        { lbl: "True Bore Form", val: r.true_roundness_um, cls: "svg-accept" },
        { lbl: "Stylus Envelope", val: r.stylus_filtered_roundness_um, cls: "svg-bar" },
        { lbl: "Measured MZ (" + r.probe_count + " pts)", val: r.measured_mz_roundness_um, cls: r.capture_pct >= 85 ? "svg-accept" : "svg-hull" },
      ];
      const vMax = Math.max(r.true_roundness_um, 1e-6);
      rows.forEach((row, idx) => {
        const y = 66 + idx * 52;
        const w = Math.max(3, (row.val / vMax) * bwMax);
        svg.appendChild(sel("text", { class: "svg-cap", x: String(bx0), y: String(y - 6) }, row.lbl + ": " + fmt(row.val, 2) + " um"));
        svg.appendChild(sel("rect", { class: row.cls, x: String(bx0), y: String(y), width: w.toFixed(1), height: "22" }));
      });
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(btns, st.preset);
      const out = callKernel({
        op: "workbench.cmm_sampling",
        params: {
          preset: st.preset,
          bore_dia_mm: st.bore,
          stylus_dia_mm: st.stylus,
          lobes_upr: st.lobes,
          lobe_amp_um: st.amp,
          probe_count: st.n,
          phase_deg: st.phase,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Sampling simulation failed";
        return;
      }
      const r = out.result;
      const cls = r.verdict === "SAMPLING_ADEQUATE" ? "ok" : r.verdict === "COARSE_SAMPLING_LOSS" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Measured MZ = " + fmt(r.measured_mz_roundness_um, 2) + " um vs True = " + fmt(r.true_roundness_um, 2) + " um (" + fmt(r.capture_pct, 1) + "% captured · " + fmt(r.under_report_pct, 1) + "% missed · " + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red", textContent: fmt(r.capture_pct, 1) + "% CAPTURE" })
      );
      drawPolarSvg(r);
      renderKV(kvWrap, [
        ["Nyquist Minimum / Recommended", r.nyquist_min_points + " pts / " + r.recommended_points + " pts (current N=" + r.probe_count + ")", r.nyquist_safe ? "ok" : "bad"],
        ["True vs Measured MZ / LSQ Form", fmt(r.true_roundness_um, 2) + " vs " + fmt(r.measured_mz_roundness_um, 2) + " / " + fmt(r.measured_lsq_roundness_um, 2) + " um", cls],
        ["Stylus Tip vs Min Valley Radius", fmt(r.stylus_dia_mm * 0.5, 3) + " mm vs " + fmt(r.min_valley_curv_radius_mm, 3) + " mm", r.stylus_bridges_valley ? "bad" : "ok"],
        ["Morphological Bridging Loss", fmt(r.bridging_loss_pct, 1) + "% (envelope " + fmt(r.stylus_filtered_roundness_um, 2) + " um)"],
      ]);
      digestP.textContent = "Kernel: fid-fit::{Circle2Ls, fit_mz_circle2} + 2D morphological ball dilation · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [fBore.wrap, fSty.wrap, fLob.wrap, fAmp.wrap, fN.wrap, fPh.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Simulate touch-probe circle sampling over lobed bores with exact 2D morphological stylus-ball contact and real "),
      el("code", { textContent: "fid-fit" }),
      document.createTextNode(" LSQ + Minimum-Zone roundness solvers to expose Nyquist aliasing and valley bridging."),
    ]));
    panel.append(bar, controlsBox, verdictBox, svgBox, kvWrap, digestP);
    return { run };
  }

  wb.registerTab({ id: "thread", label: "39. 3-Wire Thread", mount: mountThreadTab });
  wb.registerTab({ id: "surface", label: "40. Surface Roughness", mount: mountSurfaceTab });
  wb.registerTab({ id: "taper", label: "41. Taper & Sine Bar", mount: mountTaperTab });
  wb.registerTab({ id: "nonnormal", label: "42. Non-Normal Cpk", mount: mountNonNormalTab });
  wb.registerTab({ id: "sampling", label: "43. CMM Sampling", mount: mountSamplingTab });
})();
