/* Metrology Maven Live Workbench — Wave 4 Geometry, Filtering, Constructions, Alignment
 * and NURBS Freeform Profile Tabs (strict CSP, zero inline CSS).
 * Registers 5 interactive WASM-backed tabs onto window.MMWorkbench:
 *   14. #primitives — 8-Primitive Exact Fitting Studio (fid-fit)
 *   15. #filter     — Outlier Rejection & Impact Disclosure Lab (fid-filter)
 *   16. #construct  — Geometric Constructions & Relations (fid-construct)
 *   17. #align      — 3-2-1 vs Kabsch Pairs vs RPS Vector Alignment (fid-align-solve)
 *   18. #nurbs      — B-Spline / NURBS Freeform Profile & Curvature Comb (fid-geo-nurbs)
 */
(function () {
  "use strict";
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!WB) return;

  const { el, sel, callKernel, renderKV, fmt, OrbitCanvas, triggerDownload } = WB;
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

  function bbox3(pts) {
    if (!pts || !pts.length) return { center: [0, 0, 0], span: 60 };
    let minX = 1e9, maxX = -1e9, minY = 1e9, maxY = -1e9, minZ = 1e9, maxZ = -1e9;
    for (const p of pts) {
      if (p[0] < minX) minX = p[0]; if (p[0] > maxX) maxX = p[0];
      if (p[1] < minY) minY = p[1]; if (p[1] > maxY) maxY = p[1];
      if (p[2] < minZ) minZ = p[2]; if (p[2] > maxZ) maxZ = p[2];
    }
    return {
      center: [(minX + maxX) * 0.5, (minY + maxY) * 0.5, (minZ + maxZ) * 0.5],
      span: Math.max(maxX - minX, maxY - minY, maxZ - minZ, 12),
    };
  }

  // ---------------------------------------------------------------- Tab 14: 8-Primitive Fitting Studio
  function mountPrimitivesTab(panel) {
    const st = { primitive: "cone", form_error_um: 18.0, noise_um: 3.0 };
    let lastRes = null;
    let lastCsv = "";

    const primBar = el("div", { className: "lab-bar" });
    const primBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D primitive fit viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const kvWrap = el("div");
    const dlBar = el("div", { className: "wb-downloads" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes) return;
      const allPts = [];
      for (const p of lastRes.points_mm || []) allPts.push(p);
      for (const e of lastRes.wire_edges_mm || []) { allPts.push(e[0], e[1]); }
      const { center, span } = bbox3(allPts);
      const scale = Math.min(w, h) / (span * 1.45);

      ctx.strokeStyle = theme.steel;
      ctx.lineWidth = 1.8;
      for (const [a, b] of lastRes.wire_edges_mm || []) {
        const pa = cam.project(a, center, scale, w, h);
        const pb = cam.project(b, center, scale, w, h);
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }

      const maxR = Math.max(1e-3, ...(lastRes.residuals_um || []).map((v) => Math.abs(v)));
      for (let i = 0; i < (lastRes.points_mm || []).length; i++) {
        const pt = lastRes.points_mm[i];
        const r = Math.abs(lastRes.residuals_um[i] || 0);
        const p2 = cam.project(pt, center, scale, w, h);
        const ratio = r / maxR;
        ctx.fillStyle = ratio > 0.78 ? theme.ruby : ratio > 0.45 ? theme.warn : theme.ok;
        ctx.beginPath();
        ctx.arc(p2[0], p2[1], 4.0, 0, Math.PI * 2);
        ctx.fill();
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Primitive Fit & Residual Cloud (drag to orbit)" }),
      el("div", { className: "lab-bar" }, ["iso", "top", "front", "side"].map((v) =>
        el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
      )),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    for (const p of [
      { id: "line3", label: "Line 3D" },
      { id: "plane", label: "Plane" },
      { id: "circle2", label: "Circle 2D" },
      { id: "circle3", label: "Circle 3D" },
      { id: "sphere", label: "Sphere" },
      { id: "cylinder", label: "Cylinder" },
      { id: "cone", label: "Cone" },
      { id: "ellipse", label: "Ellipse 2D" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => { st.primitive = p.id; run(); },
      });
      primBtns[p.id] = b;
      primBar.appendChild(b);
    }

    const sForm = makeSlider("wb-prim-form", "Synthetic Form Error", 0, 120, 2, st.form_error_um, (v) => fmt(v, 0) + " \u00b5m", (v) => { st.form_error_um = v; run(); });
    const sNoise = makeSlider("wb-prim-noise", "Probe Noise", 0, 30, 1, st.noise_um, (v) => fmt(v, 0) + " \u00b5m", (v) => { st.noise_um = v; run(); });

    dlBar.appendChild(el("strong", { textContent: "Fit Residual Export:" }));
    dlBar.appendChild(
      el("button", {
        type: "button",
        className: "wb-btn primary",
        textContent: "Download Per-Point Residuals CSV",
        onclick: () => {
          if (lastCsv) triggerDownload("primitive-" + st.primitive + "-residuals.csv", lastCsv, "text/csv;charset=utf-8");
        },
      })
    );

    function run() {
      setActiveButton(primBtns, st.primitive);
      const out = callKernel({ op: "workbench.primitive_fit", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Primitive fit failed";
        return;
      }
      const r = out.result;
      lastRes = r;
      lastCsv = r.csv || "";

      verdictBox.className = "wb-verdict ok";
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", { textContent: r.lsq_algorithm + " · " + r.point_count + " points fitted" }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: "LSQ RMS " + fmt(r.lsq_rms_um, 3) + " \u00b5m · Form " + fmt(r.lsq_form_um, 3) + " \u00b5m" }));

      const items = [
        ["LSQ RMS Residual", fmt(r.lsq_rms_um, 3) + " \u00b5m", ""],
        ["LSQ Form Error", fmt(r.lsq_form_um, 3) + " \u00b5m", ""],
        ["Residual Range", fmtSigned(r.lsq_min_um, 2) + " .. " + fmtSigned(r.lsq_max_um, 2) + " \u00b5m", ""],
      ];
      if (r.companion_solver) {
        const cs = r.companion_solver;
        const unit = cs.unit ? " " + cs.unit : " \u00b5m";
        items.push([cs.label, fmt(cs.value, 3) + unit + " (" + cs.detail + ")", "ok"]);
      }
      for (const s of r.summary || []) items.push([s.k, s.v, ""]);
      renderKV(kvWrap, items);

      stageFoot.textContent = "Blue wireframe = LSQ feature · Green/Amber/Ruby points = low/medium/peak residual (" + fmt(out.ms, 1) + " ms)";
      digestP.textContent = "Algorithm: " + r.lsq_algorithm + " · Canonical D0 digest: " + out.digest;
      orbit.render();
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sForm.wrap, sNoise.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Fit all 8 core geometric primitives using "),
        el("code", { textContent: "fid-fit" }),
        document.createTextNode(" Gaussian least-squares alongside exact Minimum-Zone, Maximum Inscribed (MIC), and Minimum Circumscribed (MCC) companion solvers."),
      ])
    );
    panel.appendChild(primBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [stage, controlsBox]));
    panel.appendChild(kvWrap);
    panel.appendChild(dlBar);
    panel.appendChild(digestP);

    return { run, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 15: Outlier Rejection & Impact Disclosure
  function mountFilterTab(panel) {
    const st = { feature: "circle2", spike_count: 4, spike_um: 140.0, k: 2.5 };

    const featBar = el("div", { className: "lab-bar" });
    const featBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const f of [
      { id: "circle2", label: "2D Bore Circle (36 hits)" },
      { id: "plane", label: "3D Datum Plane (36 hits)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: f.label,
        onclick: () => { st.feature = f.id; run(); },
      });
      featBtns[f.id] = b;
      featBar.appendChild(b);
    }

    const sSpikes = makeSlider("wb-flt-sp", "Planted Outlier Spikes", 0, 8, 1, st.spike_count, (v) => String(v) + " hits", (v) => { st.spike_count = Math.round(v); run(); });
    const sAmp = makeSlider("wb-flt-amp", "Spike Amplitude", 15, 400, 5, st.spike_um, (v) => "\u00b1" + fmt(v, 0) + " \u00b5m", (v) => { st.spike_um = v; run(); });
    const sK = makeSlider("wb-flt-k", "Cutoff Multiplier k", 1.5, 4.5, 0.1, st.k, (v) => "k = " + fmt(v, 1), (v) => { st.k = v; run(); });

    function drawResidualSvg(r) {
      const W = 460, H = 230, padL = 44, padR = 16, padT = 24, padB = 30;
      const pts = r.points;
      const maxAbs = Math.max(15, ...pts.map((p) => Math.abs(p.residual_before_um))) * 1.15;
      const tx = (i) => padL + (i / Math.max(1, pts.length - 1)) * (W - padL - padR);
      const ty = (val) => H * 0.5 - (val / maxAbs) * ((H - padT - padB) * 0.5);

      const qnExcluded = new Set((r.policies[2] && r.policies[2].excluded_indices) || []);
      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Pre-filter residuals with robust Qn outlier exclusions" });
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: (H * 0.5).toFixed(1), x2: W - padR, y2: (H * 0.5).toFixed(1) }));

      for (const p of pts) {
        const x = tx(p.index), y = ty(p.residual_before_um);
        const rejected = qnExcluded.has(p.index);
        svg.appendChild(sel("line", {
          class: rejected ? "svg-bad" : "svg-fit",
          x1: x.toFixed(1), y1: (H * 0.5).toFixed(1), x2: x.toFixed(1), y2: y.toFixed(1),
        }));
        svg.appendChild(sel("circle", {
          class: rejected ? "svg-pt outlier" : "svg-pt",
          cx: x.toFixed(1), cy: y.toFixed(1), r: rejected ? "4.8" : "3.2",
        }));
      }

      svg.appendChild(sel("text", { class: "svg-lbl", x: padL, y: 15 }, "Initial Fit Residuals (\u00b5m) · Ruby = Excluded by Robust Qn"));
      svg.appendChild(sel("text", { class: "svg-cap", x: 4, y: padT + 4 }, "+" + fmt(maxAbs, 0)));
      svg.appendChild(sel("text", { class: "svg-cap", x: 4, y: H - padB + 4 }, "-" + fmt(maxAbs, 0)));
      svg.appendChild(sel("text", { class: "svg-cap", x: padL, y: H - 8 }, "Hit #0 .. #" + (pts.length - 1) + " · Unfiltered RMS = " + fmt(r.rms_before_um, 2) + " \u00b5m"));
      clearAndAppend(svgBox, svg);
    }

    function run() {
      setActiveButton(featBtns, st.feature);
      const out = callKernel({ op: "workbench.filter_points", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Outlier filtering failed";
        return;
      }
      const r = out.result;
      const nsig = r.policies[0], mad = r.policies[1], qn = r.policies[2];
      const maskingOccurred = st.spike_count >= 2 && nsig.caught_planted < qn.caught_planted;
      verdictBox.className = "wb-verdict " + (maskingOccurred ? "warn" : "ok");
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: maskingOccurred
            ? "MASKING DETECTED: N-Sigma caught " + nsig.caught_planted + "/" + r.planted_spikes + " · Robust Qn caught " + qn.caught_planted + "/" + r.planted_spikes
            : "ROBUST Qn CAUGHT " + qn.caught_planted + "/" + r.planted_spikes + " SPIKES · RMS " + fmt(r.rms_before_um, 2) + " \u2192 " + fmt(qn.rms_after_um, 2) + " \u00b5m",
        })
      );
      verdictBox.appendChild(el("span", { className: "mono", textContent: "MAD caught " + mad.caught_planted + "/" + r.planted_spikes }));

      drawResidualSvg(r);

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Outlier Policy (fid-filter)" }),
            el("th", { textContent: "Caught Spikes" }),
            el("th", { textContent: "False Pos" }),
            el("th", { textContent: "RMS After (\u00b5m)" }),
            el("th", { textContent: "Form After (\u00b5m)" }),
            el("th", { textContent: "ExclusionRecord Digest" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          r.policies.map((p) =>
            el("tr", {}, [
              el("td", {}, [
                el("strong", { textContent: p.label }),
                el("div", { className: "mono muted", textContent: p.algorithm }),
              ]),
              el("td", { className: "n", textContent: p.caught_planted + " / " + r.planted_spikes }),
              el("td", { className: "n", textContent: String(p.false_positives) }),
              el("td", { className: "n", textContent: fmt(p.rms_after_um, 3) }),
              el("td", { className: "n", textContent: fmt(p.form_after_um, 3) }),
              el("td", { className: "mono", textContent: p.mask_digest.slice(0, 22) + "\u2026" }),
            ])
          )
        ),
      ]);
      clearAndAppend(tableWrap, tbl);

      digestP.textContent = "Every exclusion carries a signed-ready fid-filter::disclose::ExclusionRecord with before/after ImpactDisclosure · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sSpikes.wrap, sAmp.wrap, sK.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Compare classical N-Sigma against robust MAD and Rousseeuw-Croux Qn outlier filters via "),
        el("code", { textContent: "fid-filter" }),
        document.createTextNode(" with audit-ready "),
        el("code", { textContent: "ExclusionRecord" }),
        document.createTextNode(" impact disclosures. Raise spikes to 5+ to watch classical N-Sigma suffer from outlier masking."),
      ])
    );
    panel.appendChild(featBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [svgBox, controlsBox]));
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run };
  }

  // ---------------------------------------------------------------- Tab 16: Geometric Constructions
  function mountConstructTab(panel) {
    const st = { kind: "plane_plane_int", angle_deg: 60.0, offset_mm: 18.0 };
    let lastRes = null;

    const kindBar = el("div", { className: "lab-bar" });
    const kindBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D geometric construction viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes) return;
      const allPts = [];
      for (const e of lastRes.input_edges_mm || []) { allPts.push(e[0], e[1]); }
      for (const e of lastRes.result_edges_mm || []) { allPts.push(e[0], e[1]); }
      for (const p of lastRes.result_points_mm || []) allPts.push(p);
      const { center, span } = bbox3(allPts);
      const scale = Math.min(w, h) / (span * 1.45);

      ctx.strokeStyle = theme.ink2;
      ctx.lineWidth = 1.4;
      for (const [a, b] of lastRes.input_edges_mm || []) {
        const pa = cam.project(a, center, scale, w, h);
        const pb = cam.project(b, center, scale, w, h);
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      ctx.strokeStyle = theme.ruby;
      ctx.lineWidth = 3.2;
      for (const [a, b] of lastRes.result_edges_mm || []) {
        const pa = cam.project(a, center, scale, w, h);
        const pb = cam.project(b, center, scale, w, h);
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      for (let i = 0; i < (lastRes.result_points_mm || []).length; i++) {
        const p2 = cam.project(lastRes.result_points_mm[i], center, scale, w, h);
        ctx.fillStyle = i === lastRes.result_points_mm.length - 1 ? theme.ruby : theme.steel;
        ctx.beginPath(); ctx.arc(p2[0], p2[1], 6.0, 0, Math.PI * 2); ctx.fill();
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Construction Scene (gray = inputs, ruby = constructed element)" }),
      el("div", { className: "lab-bar" }, ["iso", "top", "front", "side"].map((v) =>
        el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
      )),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    for (const k of [
      { id: "plane_plane_int", label: "Plane \u2229 Plane" },
      { id: "line_plane_pierce", label: "Line \u2229 Plane" },
      { id: "three_planes_corner", label: "3-Plane Corner" },
      { id: "mid_plane", label: "Symmetry Mid-Plane" },
      { id: "project_point_plane", label: "Point \u2192 Plane" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: k.label,
        onclick: () => { st.kind = k.id; run(); },
      });
      kindBtns[k.id] = b;
      kindBar.appendChild(b);
    }

    const sAng = makeSlider("wb-con-ang", "Feature Angle (0\u00b0 tests singularity)", 0, 175, 5, st.angle_deg, (v) => fmt(v, 0) + "\u00b0", (v) => { st.angle_deg = v; run(); });
    const sOff = makeSlider("wb-con-off", "Feature Offset / Width", -40, 40, 2, st.offset_mm, (v) => fmt(v, 0) + " mm", (v) => { st.offset_mm = v; run(); });

    function run() {
      setActiveButton(kindBtns, st.kind);
      const out = callKernel({ op: "workbench.construct_geom", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Construction failed";
        return;
      }
      const r = out.result;
      lastRes = r;
      const ok = r.status === "defined";
      verdictBox.className = "wb-verdict " + (ok ? "ok" : "warn");
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", { textContent: ok ? r.title + " · DEFINED" : r.title + " · REFUSED (SINGULAR / ILL-CONDITIONED)" }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: r.companion_metric || "" }));

      const items = [
        ["Status", ok ? "Defined (canonical D0)" : "Refused fail-closed", ok ? "ok" : "warn"],
        ["Companion Relation", r.companion_metric || "n/a", ""],
      ];
      if (r.algorithm) items.push(["Algorithm ID", r.algorithm, ""]);
      for (const s of r.summary || []) items.push([s.k, s.v, ok ? "" : "warn"]);
      renderKV(kvWrap, items);

      stageFoot.textContent = ok
        ? "Constructed output SHA-256: " + r.output_digest.slice(0, 28) + "\u2026"
        : "Fail-closed ConstructError: " + (r.refusal_reason || "singular geometry");
      digestP.textContent = "Kernel crate: fid-construct (DependencyDecl + ConstructParams + Relate) · D0 digest: " + out.digest;
      orbit.render();
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sAng.wrap, sOff.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Run deterministic geometric constructions and relations via "),
        el("code", { textContent: "fid-construct" }),
        document.createTextNode(". Drag Angle to 0\u00b0 on Plane \u2229 Plane or Line \u2229 Plane to watch the kernel refuse parallel singularities fail-closed."),
      ])
    );
    panel.appendChild(kindBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [stage, controlsBox]));
    panel.appendChild(kvWrap);
    panel.appendChild(digestP);

    return { run, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 17: Multi-Method Alignment Lab
  function mountAlignTab(panel) {
    const st = { shift_mm: 14.0, rot_deg: 8.5, pad_wear_um: 35.0 };
    let activeView = "rps_vec";
    let lastRes = null;

    const viewBar = el("div", { className: "lab-bar" });
    const viewBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D multi-method alignment viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const tableWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes) return;
      const nom = lastRes.nominal_mm || [];
      let curPts = lastRes.measured_mm || [];
      if (activeView !== "before") {
        const found = (lastRes.methods || []).find((m) => m.id === activeView);
        if (found) curPts = found.aligned_mm;
      }
      const { center, span } = bbox3(nom.concat(curPts));
      const scale = Math.min(w, h) / (span * 1.45);

      // Draw nominal bracket outline between pads A1-A2-A3 and B1-B2
      ctx.strokeStyle = theme.ok;
      ctx.lineWidth = 1.6;
      const edges = [[0, 1], [0, 2], [1, 2], [3, 4], [0, 5]];
      for (const [a, b] of edges) {
        if (!nom[a] || !nom[b]) continue;
        const pa = cam.project(nom[a], center, scale, w, h);
        const pb = cam.project(nom[b], center, scale, w, h);
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      for (let i = 0; i < nom.length; i++) {
        const pn = cam.project(nom[i], center, scale, w, h);
        const pm = cam.project(curPts[i], center, scale, w, h);
        ctx.strokeStyle = activeView === "before" ? theme.ruby : theme.steel;
        ctx.lineWidth = 2.0;
        ctx.beginPath(); ctx.moveTo(pn[0], pn[1]); ctx.lineTo(pm[0], pm[1]); ctx.stroke();

        ctx.fillStyle = theme.ok;
        ctx.beginPath(); ctx.arc(pn[0], pn[1], 4.5, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = activeView === "before" ? theme.ruby : theme.steel;
        ctx.beginPath(); ctx.arc(pm[0], pm[1], 4.0, 0, Math.PI * 2); ctx.fill();
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "6-Pad Datum Fixture (green = nominal, blue/ruby = aligned/raw hits)" }),
      el("div", { className: "lab-bar" }, ["iso", "top", "front", "side"].map((v) =>
        el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
      )),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    for (const v of [
      { id: "before", label: "Before Alignment" },
      { id: "rps321", label: "Classic 3-2-1" },
      { id: "pairs", label: "Kabsch Point-Pairs" },
      { id: "rps_vec", label: "RPS Vector Points" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: v.label,
        onclick: () => {
          activeView = v.id;
          setActiveButton(viewBtns, activeView);
          orbit.render();
        },
      });
      viewBtns[v.id] = b;
      viewBar.appendChild(b);
    }

    const sShift = makeSlider("wb-aln-sh", "Fixture Shift", -40, 40, 2, st.shift_mm, (v) => fmt(v, 0) + " mm", (v) => { st.shift_mm = v; run(); });
    const sRot = makeSlider("wb-aln-rot", "Fixture Rotation", -25, 25, 0.5, st.rot_deg, (v) => fmt(v, 1) + "\u00b0", (v) => { st.rot_deg = v; run(); });
    const sWear = makeSlider("wb-aln-wear", "Datum Pad Wear", 0, 150, 5, st.pad_wear_um, (v) => fmt(v, 0) + " \u00b5m", (v) => { st.pad_wear_um = v; run(); });

    function run() {
      setActiveButton(viewBtns, activeView);
      const out = callKernel({ op: "workbench.align_methods", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Alignment comparison failed";
        return;
      }
      const r = out.result;
      lastRes = r;
      const pairs = r.methods[1], rps = r.methods[2];
      verdictBox.className = "wb-verdict ok";
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: "BEFORE " + fmt(r.rms_before_um / 1000, 2) + " mm \u2192 KABSCH " + fmt(pairs.rms_3d_um, 2) + " \u00b5m · RPS LOCKED-DIR " + fmt(rps.locked_dir_rms_um, 3) + " \u00b5m",
        })
      );
      verdictBox.appendChild(el("span", { className: "mono", textContent: "3 solvers · D0 verified" }));

      const tbl = el("table", {}, [
        el("thead", {}, [
          el("tr", {}, [
            el("th", { textContent: "Alignment Method (fid-align-solve)" }),
            el("th", { textContent: "3D RMS (\u00b5m)" }),
            el("th", { textContent: "Locked-Dir RMS (\u00b5m)" }),
            el("th", { textContent: "Max Err (\u00b5m)" }),
            el("th", { textContent: "Recovered Pose" }),
            el("th", { textContent: "Iters" }),
          ]),
        ]),
        el(
          "tbody",
          {},
          r.methods.map((m) =>
            el("tr", {}, [
              el("td", {}, [
                el("strong", { textContent: m.label }),
                el("div", { className: "mono muted", textContent: m.algorithm }),
              ]),
              el("td", { className: "n", textContent: fmt(m.rms_3d_um, 3) }),
              el("td", { className: "n", textContent: fmt(m.locked_dir_rms_um, 3) }),
              el("td", { className: "n", textContent: fmt(m.max_3d_um, 3) }),
              el("td", { className: "n", textContent: fmt(m.translation_mm, 2) + " mm / " + fmt(m.rot_deg, 2) + "\u00b0" }),
              el("td", { className: "n", textContent: String(m.iterations) }),
            ])
          )
        ),
      ]);
      clearAndAppend(tableWrap, tbl);

      stageFoot.textContent = "Notice how Iterative RPS Vector drives locked-direction datum pad error to ~0.000 \u00b5m even under pad wear, whereas Kabsch minimizes isotropic 3D RMS.";
      digestP.textContent = "Kernel crate: fid-align-solve (rps321 + pairs + rps_vector) · D0 digest: " + out.digest;
      orbit.render();
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sShift.wrap, sRot.wrap, sWear.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Compare Classic 3-2-1 datum frames, Kabsch/Umeyama rigid point-pairs, and Iterative RPS locked-vector alignment side by side via "),
        el("code", { textContent: "fid-align-solve" }),
        document.createTextNode("."),
      ])
    );
    panel.appendChild(viewBar);
    panel.appendChild(verdictBox);
    panel.appendChild(el("div", { className: "wb-split" }, [stage, controlsBox]));
    panel.appendChild(tableWrap);
    panel.appendChild(digestP);

    return { run, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 18: NURBS Freeform Profile Lab
  function mountNurbsTab(panel) {
    const st = { preset: "airfoil_suction", profile_tol_mm: 0.12, bump_um: 42.0, noise_um: 6.0 };

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const chartsWrap = el("div", { className: "wb-charts" });
    const profBox = el("div", { className: "wb-chart-box" });
    const curvBox = el("div", { className: "wb-chart-box" });
    chartsWrap.appendChild(profBox);
    chartsWrap.appendChild(curvBox);
    const kvWrap = el("div");
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "airfoil_suction", label: "Turbine Airfoil Suction" },
      { id: "cam_lobe", label: "Rational NURBS Cam Lobe" },
      { id: "s_duct_flange", label: "S-Duct Inflection Flange" },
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

    const sTol = makeSlider("wb-nrb-tol", "Profile Tolerance (Bilateral)", 0.02, 0.50, 0.01, st.profile_tol_mm, (v) => fmt(v, 2) + " mm (\u00b1" + fmt(v * 500, 0) + " \u00b5m)", (v) => { st.profile_tol_mm = v; run(); });
    const sBump = makeSlider("wb-nrb-bmp", "Localized Machining Bump", 0, 220, 4, st.bump_um, (v) => "+" + fmt(v, 0) + " \u00b5m", (v) => { st.bump_um = v; run(); });
    const sNoise = makeSlider("wb-nrb-ns", "Scan Ripple", 0, 40, 2, st.noise_um, (v) => "\u00b1" + fmt(v, 0) + " \u00b5m", (v) => { st.noise_um = v; run(); });

    function drawProfileSvg(r) {
      profBox.textContent = "";
      const halfTolMm = 0.5 * r.profile_tol_mm;
      const peakMm = Math.max(halfTolMm, r.bilateral_profile_mm * 0.5, 0.04);
      const mag = Math.min(60.0, Math.max(12.0, 5.5 / peakMm));
      profBox.appendChild(el("div", { className: "wb-chart-title", textContent: "NURBS Profile + \u00b1Tol/2 Band & Global invert_curve Whiskers (" + Math.round(mag) + "\u00d7 magnified)" }));
      const W = 440, H = 240, padX = 24, padTop = 28, padBot = 26;
      const nom = r.nominal_samples;
      let minX = 1e9, maxX = -1e9, minY = 1e9, maxY = -1e9;
      const expand = (x, y) => {
        if (x < minX) minX = x; if (x > maxX) maxX = x;
        if (y < minY) minY = y; if (y > maxY) maxY = y;
      };
      const upperWorld = [], lowerWorld = [];
      for (const s of nom) {
        expand(s.xy_mm[0], s.xy_mm[1]);
        const ux = s.xy_mm[0] + s.normal[0] * halfTolMm * mag;
        const uy = s.xy_mm[1] + s.normal[1] * halfTolMm * mag;
        const lx = s.xy_mm[0] - s.normal[0] * halfTolMm * mag;
        const ly = s.xy_mm[1] - s.normal[1] * halfTolMm * mag;
        upperWorld.push([ux, uy]);
        lowerWorld.push([lx, ly]);
        expand(ux, uy);
        expand(lx, ly);
      }
      for (const h of r.measured_hits) {
        expand(h.foot_mm[0], h.foot_mm[1]);
        expand(h.foot_mm[0] + (h.meas_mm[0] - h.foot_mm[0]) * mag, h.foot_mm[1] + (h.meas_mm[1] - h.foot_mm[1]) * mag);
      }
      const spanX = Math.max(maxX - minX, 10);
      const spanY = Math.max(maxY - minY, 10);
      const scale = Math.min((W - 2 * padX) / spanX, (H - padTop - padBot) / spanY);
      const ox = W * 0.5 - 0.5 * (minX + maxX) * scale;
      const oy = padTop + (H - padTop - padBot) * 0.5 + 0.5 * (minY + maxY) * scale;
      const toSvg = (x, y) => [ox + x * scale, oy - y * scale];

      const upperPts = upperWorld.map(([x, y]) => toSvg(x, y));
      const lowerPts = lowerWorld.map(([x, y]) => toSvg(x, y));
      const polyPts = upperPts.concat(lowerPts.reverse()).map((p) => p[0].toFixed(1) + "," + p[1].toFixed(1)).join(" ");
      const nomD = nom.map((s, i) => {
        const [px, py] = toSvg(s.xy_mm[0], s.xy_mm[1]);
        return (i === 0 ? "M" : "L") + px.toFixed(1) + "," + py.toFixed(1);
      }).join(" ");

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "NURBS freeform profile tolerance band and scan deviations" });
      svg.appendChild(sel("polygon", { class: "svg-accept", points: polyPts }));
      svg.appendChild(sel("path", { class: "svg-fit", d: nomD }));

      for (const h of r.measured_hits) {
        const [fx, fy] = toSvg(h.foot_mm[0], h.foot_mm[1]);
        const dx = (h.meas_mm[0] - h.foot_mm[0]) * mag;
        const dy = (h.meas_mm[1] - h.foot_mm[1]) * mag;
        const [mx, my] = toSvg(h.foot_mm[0] + dx, h.foot_mm[1] + dy);
        svg.appendChild(sel("line", { class: h.in_tol ? "svg-clean" : "svg-bad", x1: fx.toFixed(1), y1: fy.toFixed(1), x2: mx.toFixed(1), y2: my.toFixed(1) }));
        svg.appendChild(sel("circle", { class: h.in_tol ? "svg-pt" : "svg-pt outlier", cx: mx.toFixed(1), cy: my.toFixed(1), r: "3.5" }));
      }
      svg.appendChild(sel("text", { class: "svg-lbl", x: 10, y: 16 }, r.title));
      svg.appendChild(sel("text", { class: "svg-cap", x: 10, y: H - 8 }, "Green band = \u00b1" + fmt(r.profile_tol_mm * 500, 0) + " \u00b5m · " + r.out_of_tol_count + " / " + r.measured_hits.length + " hits out of tolerance"));
      profBox.appendChild(svg);
    }

    function drawCurvatureSvg(r) {
      curvBox.textContent = "";
      curvBox.appendChild(el("div", { className: "wb-chart-title", textContent: "Exact Analytical Curvature Comb \u03ba(u) (1/m)" }));
      const W = 440, H = 240, padL = 44, padR = 16, padT = 24, padB = 30;
      const nom = r.nominal_samples;
      const maxK = Math.max(1.0, r.max_kappa_per_m) * 1.12;
      const tx = (u) => padL + u * (W - padL - padR);
      const ty = (k) => H - padB - (k / maxK) * (H - padT - padB);

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Analytical curvature plot kappa(u)" });
      svg.appendChild(sel("line", { class: "svg-axis", x1: padL, y1: H - padB, x2: W - padR, y2: H - padB }));

      const d = nom.map((s, i) => (i === 0 ? "M" : "L") + tx(s.u).toFixed(1) + "," + ty(s.kappa_per_m).toFixed(1)).join(" ");
      svg.appendChild(sel("path", { class: "svg-fit", d }));
      for (let i = 0; i < nom.length; i += 2) {
        const x = tx(nom[i].u).toFixed(1);
        svg.appendChild(sel("line", { class: "svg-axis", x1: x, y1: (H - padB).toFixed(1), x2: x, y2: ty(nom[i].kappa_per_m).toFixed(1) }));
      }
      svg.appendChild(sel("text", { class: "svg-cap", x: 4, y: padT + 4 }, fmt(maxK, 0)));
      svg.appendChild(sel("text", { class: "svg-cap", x: 4, y: H - padB + 4 }, "0"));
      svg.appendChild(sel("text", { class: "svg-lbl", x: padL, y: 15 }, "Peak \u03ba = " + fmt(r.max_kappa_per_m, 1) + " m\u207b\u00b9 (min radius " + fmt(1000.0 / Math.max(r.max_kappa_per_m, 1e-6), 2) + " mm)"));
      svg.appendChild(sel("text", { class: "svg-cap", x: padL, y: H - 8 }, "Parameter u \u2208 [0, 1] · Degree " + r.degree + (r.is_rational ? " Rational NURBS" : " Non-Rational B-Spline")));
      curvBox.appendChild(svg);
    }

    function run() {
      setActiveButton(presetBtns, st.preset);
      const out = callKernel({ op: "workbench.nurbs_eval", params: st });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "NURBS evaluation failed";
        return;
      }
      const r = out.result;
      verdictBox.className = "wb-verdict " + (r.conforms ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.appendChild(
        el("strong", {
          textContent: r.conforms
            ? "PROFILE CONFORMS · Bilateral 2\u00d7max|d| = " + fmt(r.bilateral_profile_mm, 4) + " mm \u2264 " + fmt(r.profile_tol_mm, 3) + " mm"
            : "PROFILE NONCONFORMS · Bilateral " + fmt(r.bilateral_profile_mm, 4) + " mm > " + fmt(r.profile_tol_mm, 3) + " mm (" + r.out_of_tol_count + " hits out)",
        })
      );
      verdictBox.appendChild(el("span", { className: "mono", textContent: r.is_rational ? "Rational NURBS" : "B-Spline" }));

      drawProfileSvg(r);
      drawCurvatureSvg(r);

      renderKV(kvWrap, [
        ["Bilateral Profile (2\u00d7max|d|)", fmt(r.bilateral_profile_mm, 4) + " mm", r.conforms ? "ok" : "bad"],
        ["Signed Deviation Range", fmtSigned(r.min_dev_um, 2) + " .. " + fmtSigned(r.max_dev_um, 2) + " \u00b5m", ""],
        ["RMS Profile Deviation", fmt(r.rms_dev_um, 2) + " \u00b5m", ""],
        ["Peak Curvature \u03ba", fmt(r.max_kappa_per_m, 2) + " m\u207b\u00b9", ""],
        ["Curve Specification", "Degree " + r.degree + " · " + r.control_points + " control points", ""],
      ]);
      digestP.textContent = "Kernel crate: fid-geo-nurbs (NurbsCurve + Curve::geometry + global B\u00e9zier branch-and-bound invert_curve) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [sTol.wrap, sBump.wrap, sNoise.wrap]),
    ]);

    panel.appendChild(
      el("p", { className: "muted" }, [
        document.createTextNode("Inspect freeform B-spline and rational NURBS profiles with exact analytical curvature and global closest-point inversion ("),
        el("code", { textContent: "fid-geo-nurbs::invert_curve" }),
        document.createTextNode(")."),
      ])
    );
    panel.appendChild(presetBar);
    panel.appendChild(verdictBox);
    panel.appendChild(controlsBox);
    panel.appendChild(chartsWrap);
    panel.appendChild(kvWrap);
    panel.appendChild(digestP);

    return { run };
  }

  WB.registerTab({ id: "primitives", label: "14. 8-Primitive Fitting", mount: mountPrimitivesTab });
  WB.registerTab({ id: "filter", label: "15. Outlier Filtering", mount: mountFilterTab });
  WB.registerTab({ id: "construct", label: "16. Constructions", mount: mountConstructTab });
  WB.registerTab({ id: "align", label: "17. Alignment Lab", mount: mountAlignTab });
  WB.registerTab({ id: "nurbs", label: "18. NURBS Freeform", mount: mountNurbsTab });
})();
