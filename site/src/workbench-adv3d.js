/* Metrology Maven Live Workbench — Wave 9 Multi-Scan Registration, Selection Algebra,
 * Bounded CAD Export, Deterministic NLLS/Multi-Start Solver, and Device HAL IDL (Tabs 34-38).
 * Strict CSP (`style-src 'self'`, zero inline style writes, zero raw HTML injection).
 * Registers tabs via `window.MMWorkbench.registerTab(...)`.
 */
(function () {
  "use strict";

  const wb = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!wb) return;
  const { el, sel, callKernel, renderKV, fmt, OrbitCanvas, triggerDownload } = wb;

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

  function makeSelectField(id, labelText, options, value, onChange) {
    const s = el(
      "select",
      { id, className: "lab-select" },
      options.map(([v, lbl]) => el("option", { value: v, textContent: lbl }))
    );
    s.value = value;
    s.addEventListener("change", () => onChange(s.value));
    return {
      select: s,
      wrap: el("div", { className: "wb-field" }, [el("label", { for: id, textContent: labelText }), s]),
    };
  }

  function bboxFrame3d(pts) {
    if (!pts || !pts.length) return { center: [0, 0, 0], span: 100 };
    let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity, z0 = Infinity, z1 = -Infinity;
    for (const p of pts) {
      if (p[0] < x0) x0 = p[0];
      if (p[0] > x1) x1 = p[0];
      if (p[1] < y0) y0 = p[1];
      if (p[1] > y1) y1 = p[1];
      if (p[2] < z0) z0 = p[2];
      if (p[2] > z1) z1 = p[2];
    }
    const cx = (x0 + x1) * 0.5, cy = (y0 + y1) * 0.5, cz = (z0 + z1) * 0.5;
    const span = Math.max(x1 - x0, y1 - y0, z1 - z0, 10);
    return { center: [cx, cy, cz], span };
  }

  // ---------------------------------------------------------------- Tab 34: Multi-Scan Global Registration
  function mountMultiRegTab(panel) {
    const st = {
      preset: "three_view_connected",
      misalignMm: 1.8,
      misalignDeg: 2.4,
      minOverlap: 0.15,
      viewMode: "after",
    };
    let lastRes = null;

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const viewBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D multi-scan registration viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const kvWrap = el("div");
    const matrixWrap = el("div", { className: "tbl" });
    const posesWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes) return;
      const pts = st.viewMode === "before" ? lastRes.points_before_mm : lastRes.points_after_mm;
      if (!pts || !pts.length) return;
      const { center, span } = bboxFrame3d(pts);
      const scale = Math.min(w, h) / (span * 1.45);
      const palette = [theme.steel, theme.ok, theme.warn, theme.ruby];
      const projected = pts.map((p) => {
        const pr = cam.project([p[0], p[1], p[2]], center, scale, w, h);
        return { x: pr[0], y: pr[1], z: pr[2], cls: p[3] || 0 };
      });
      projected.sort((a, b) => a.z - b.z);
      for (const q of projected) {
        ctx.fillStyle = palette[q.cls % palette.length];
        ctx.beginPath();
        ctx.arc(q.x, q.y, 3.0, 0, Math.PI * 2);
        ctx.fill();
      }
    });

    const mmField = makeNumField("wb-mreg-mm", "Initial shift (mm)", st.misalignMm, 0.2, 0, 6, (v) => {
      if (Number.isFinite(v) && v >= 0 && v <= 6) {
        st.misalignMm = v;
        run();
      }
    });
    const degField = makeNumField("wb-mreg-deg", "Initial rotation (deg)", st.misalignDeg, 0.2, 0, 8, (v) => {
      if (Number.isFinite(v) && v >= 0 && v <= 8) {
        st.misalignDeg = v;
        run();
      }
    });
    const ovField = makeNumField("wb-mreg-ov", "Min overlap fraction", st.minOverlap, 0.05, 0.05, 0.8, (v) => {
      if (Number.isFinite(v) && v >= 0.05 && v <= 0.8) {
        st.minOverlap = v;
        run();
      }
    });

    for (const pr of [
      { id: "three_view_connected", label: "3-View Connected", mm: 1.8, deg: 2.4 },
      { id: "four_view_loop", label: "4-View Loop Closure", mm: 2.2, deg: 2.8 },
      { id: "disconnected_scan", label: "Disconnected Scan (Refusal)", mm: 1.5, deg: 1.5 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          st.misalignMm = pr.mm;
          st.misalignDeg = pr.deg;
          mmField.input.value = String(pr.mm);
          degField.input.value = String(pr.deg);
          run();
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    for (const vm of [
      { id: "after", label: "Aligned Cloud (After SE(3))" },
      { id: "before", label: "Initial Cloud (Misaligned)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "wb-mini-btn",
        "aria-pressed": vm.id === st.viewMode ? "true" : "false",
        textContent: vm.label,
        onclick: () => {
          st.viewMode = vm.id;
          setActiveButton(viewBtns, st.viewMode);
          orbit.render();
        },
      });
      viewBtns[vm.id] = b;
    }
    setActiveButton(viewBtns, st.viewMode);

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Multi-Scan Registration (drag to orbit)" }),
      el("div", { className: "lab-bar" }, [
        ...Object.values(viewBtns),
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
      ]),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    function run() {
      setActiveButton(presetBtns, st.preset);
      const out = callKernel({
        op: "workbench.cloud_register",
        params: {
          preset: st.preset,
          misalign_mm: st.misalignMm,
          misalign_deg: st.misalignDeg,
          min_overlap: st.minOverlap,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Multi-scan registration failed";
        return;
      }
      const r = out.result;
      lastRes = r;
      const ok = r.connected && r.status === "Converged";
      const cls = !r.connected ? "bad" : ok ? "ok" : "warn";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", {
            textContent: r.connected
              ? r.status + " · " + r.scan_count + " Scans (" + (r.edges || []).length + " Overlap Edges)"
              : "FAIL-CLOSED REFUSAL · Disconnected Overlap Graph",
          }),
          el("div", {
            className: "mono",
            textContent: r.connected
              ? "Global RMS = " + fmt(r.global_rms_um, 4) + " um · Stop = " + r.stop_reason + " · Components = " + (r.components || []).length + " (" + out.ms.toFixed(1) + " ms)"
              : "Error " + r.error_code + " · " + (r.components || []).length + " disconnected components detected before solving (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", {
          className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red",
          textContent: r.connected ? fmt(r.global_rms_um, 2) + " um RMS" : "DISCONNECTED",
        })
      );

      stageFoot.textContent = "Colors: Scan 0 (Fixed Gauge, Blue) · Scan 1 (Green) · Scan 2 (Amber)" + (r.scan_count > 3 ? " · Scan 3 (Ruby)" : "");
      orbit.render();

      renderKV(kvWrap, [
        ["Graph Connectivity", r.connected ? "Connected (1 component)" : "Disconnected (" + (r.components || []).length + " components)", r.connected ? "ok" : "bad"],
        ["Overlap Edges Accepted", String((r.edges || []).length) + " pairs (>= " + fmt(r.min_overlap_pct, 1) + "% mutual overlap)"],
        ["Global Point-to-Plane RMS", r.global_rms_um == null ? "—" : fmt(r.global_rms_um, 4) + " um", ok ? "ok" : cls],
        ["Registration Group ID", r.group_id ? String(r.group_id).slice(0, 28) + "…" : "— (refused)"],
      ]);

      // Overlap matrix table
      matrixWrap.textContent = "";
      const mRows = r.overlap_matrix_pct || [];
      if (mRows.length) {
        const tbl = el("table");
        const hdr = [el("th", { textContent: "Overlap Matrix (%)" })];
        for (let j = 0; j < mRows.length; j++) hdr.push(el("th", { textContent: "Scan " + j }));
        tbl.appendChild(el("thead", {}, [el("tr", {}, hdr)]));
        const tb = el("tbody");
        mRows.forEach((row, i) => {
          const tds = [el("td", { className: "mono", textContent: "Scan " + i })];
          row.forEach((v, j) => {
            tds.push(el("td", { className: "n mono", textContent: i === j ? "—" : fmt(v, 1) + "%" }));
          });
          tb.appendChild(el("tr", {}, tds));
        });
        tbl.appendChild(tb);
        matrixWrap.appendChild(tbl);
      }

      // Solved poses table
      posesWrap.textContent = "";
      const poses = r.poses || [];
      if (poses.length) {
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Scan" }),
          el("th", { textContent: "Points" }),
          el("th", { textContent: "Applied Shift (mm)" }),
          el("th", { textContent: "Solved Shift (mm)" }),
          el("th", { textContent: "Applied Rot (deg)" }),
          el("th", { textContent: "Solved Rot (deg)" }),
        ])]));
        const tb = el("tbody");
        for (const p of poses) {
          tb.appendChild(el("tr", {}, [
            el("td", { className: "mono", textContent: p.scan_index === 0 ? "Scan 0 (Fixed)" : "Scan " + p.scan_index }),
            el("td", { className: "n", textContent: String(p.point_count) }),
            el("td", { className: "n mono", textContent: fmt(p.initial_shift_mm, 4) }),
            el("td", { className: "n mono", textContent: fmt(p.solved_shift_mm, 4) }),
            el("td", { className: "n mono", textContent: fmt(p.initial_rot_deg, 4) }),
            el("td", { className: "n mono", textContent: fmt(p.solved_rot_deg, 4) }),
          ]));
        }
        tbl.appendChild(tb);
        posesWrap.appendChild(tbl);
      }

      digestP.textContent = "Kernel: fid-scan-cloud::{pair_graph, register_global} · Report: " + (r.report_digest || "none") + " · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [mmField.wrap, degField.wrap, ovField.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Build pairwise scan overlap graphs and run joint multi-view SE(3) registration with fixed gauge locking and fail-closed disconnected-component refusal via "),
      el("code", { textContent: "fid-scan-cloud" }),
      document.createTextNode("."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, stage, kvWrap, matrixWrap, posesWrap, digestP);
    return { run, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 35: 3D Point-Cloud Selection Algebra
  function mountSelectTab(panel) {
    const st = { operation: "intersection", boxHalfMm: 28, normalConeDeg: 35, growRadiusMm: 0 };
    let lastRes = null;

    const opBar = el("div", { className: "lab-bar" });
    const opBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D point-cloud selection viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const kvWrap = el("div");
    const rangePre = el("pre", { className: "mono" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes || !lastRes.points_mm) return;
      const pts = lastRes.points_mm;
      const { center, span } = bboxFrame3d(pts);
      const scale = Math.min(w, h) / (span * 1.45);
      const projected = pts.map((p) => {
        const pr = cam.project([p[0], p[1], p[2]], center, scale, w, h);
        return { x: pr[0], y: pr[1], z: pr[2], cls: p[3] || 0 };
      });
      projected.sort((a, b) => a.z - b.z);
      for (const q of projected) {
        if (q.cls === 3) {
          ctx.fillStyle = theme.steel;
          ctx.beginPath();
          ctx.arc(q.x, q.y, 3.6, 0, Math.PI * 2);
          ctx.fill();
        } else if (q.cls === 2) {
          ctx.fillStyle = theme.ok;
          ctx.beginPath();
          ctx.arc(q.x, q.y, 2.4, 0, Math.PI * 2);
          ctx.fill();
        } else if (q.cls === 1) {
          ctx.fillStyle = theme.warn;
          ctx.beginPath();
          ctx.arc(q.x, q.y, 2.4, 0, Math.PI * 2);
          ctx.fill();
        } else {
          ctx.fillStyle = theme.ink2;
          ctx.beginPath();
          ctx.arc(q.x, q.y, 1.8, 0, Math.PI * 2);
          ctx.fill();
        }
      }
    });

    const boxField = makeNumField("wb-sel-box", "Predicate A: XY Box half-width (mm)", st.boxHalfMm, 2, 5, 60, (v) => {
      if (Number.isFinite(v) && v >= 5 && v <= 60) {
        st.boxHalfMm = v;
        run();
      }
    });
    const coneField = makeNumField("wb-sel-cone", "Predicate B: +Z Normal cone (deg)", st.normalConeDeg, 5, 5, 89, (v) => {
      if (Number.isFinite(v) && v >= 5 && v <= 89) {
        st.normalConeDeg = v;
        run();
      }
    });
    const growField = makeNumField("wb-sel-grow", "3D KD-Tree grow radius (mm)", st.growRadiusMm, 1, 0, 20, (v) => {
      if (Number.isFinite(v) && v >= 0 && v <= 20) {
        st.growRadiusMm = v;
        run();
      }
    });

    for (const op of [
      { id: "intersection", label: "Intersection (A ∩ B)" },
      { id: "union", label: "Union (A ∪ B)" },
      { id: "difference", label: "Difference (A \\ B)" },
      { id: "sym_difference", label: "Sym. Diff (A Δ B)" },
      { id: "invert_a", label: "Invert (¬A)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: op.label,
        onclick: () => {
          st.operation = op.id;
          run();
        },
      });
      opBtns[op.id] = b;
      opBar.appendChild(b);
    }

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Dome-on-Flange Selection Cloud (480 pts — drag to orbit)" }),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
      ]),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    function run() {
      setActiveButton(opBtns, st.operation);
      const out = callKernel({
        op: "workbench.cloud_select",
        params: {
          operation: st.operation,
          box_half_mm: st.boxHalfMm,
          normal_cone_deg: st.normalConeDeg,
          grow_radius_mm: st.growRadiusMm,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Selection evaluation failed";
        return;
      }
      const r = out.result;
      lastRes = r;
      verdictBox.className = "wb-verdict ok";
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: "SELECTED " + r.selected_count + " / " + r.total_points + " points (" + r.operation + ")" }),
          el("div", {
            className: "mono",
            textContent: "|A|=" + r.set_a_count + " · |B|=" + r.set_b_count + " · Base=" + r.base_result_count + " · After Grow=" + r.selected_count + " · Coalesced Ranges=" + r.coalesced_range_count + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: "pill ok", textContent: r.stale_check_passed ? "STALE CHECK PASS" : "STALE" })
      );

      stageFoot.textContent = "Legend: Blue = Final Selected · Green = Box A only · Amber = Normal Cone B only · Muted = Unselected";
      orbit.render();

      const ratio = r.stored_bytes > 0 ? r.raw_index_bytes / r.stored_bytes : 1;
      renderKV(kvWrap, [
        ["Selected / Total Points", r.selected_count + " / " + r.total_points + " (" + fmt((100 * r.selected_count) / r.total_points, 1) + "%)", "ok"],
        ["Set A (Box) / Set B (Normal)", r.set_a_count + " / " + r.set_b_count + " pts"],
        ["Canonical Range Compression", r.coalesced_range_count + " ranges (" + r.stored_bytes + " B vs " + r.raw_index_bytes + " B raw · " + fmt(ratio, 2) + "x)"],
        ["Stale-Selection Digest Guard", r.stale_check_passed ? "ElementDigest matched (apply ok)" : "Mismatch", "ok"],
        ["Selection Digest", String(r.selection_digest || "").slice(0, 34) + "…"],
        ["Element Digest", String(r.element_digest || "").slice(0, 34) + "…"],
      ]);

      const preview = (r.ranges_preview || []).map(([lo, hi]) => "[" + lo + ".." + hi + ")").join(", ");
      rangePre.textContent = "Coalesced IndexSet half-open ranges (first 24):\n" + (preview || "(empty set)");
      digestP.textContent = "Kernel: fid-geo-sel::{IndexSet, grow_points, apply} + fid-geo-index::PointIndex · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [boxField.wrap, coneField.wrap, growField.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Evaluate canonical half-open range boolean algebra, 3D KD-tree radius growth and element-digest stale-selection guards via "),
      el("code", { textContent: "fid-geo-sel" }),
      document.createTextNode(" and "),
      el("code", { textContent: "fid-geo-index" }),
      document.createTextNode("."),
    ]));
    panel.append(opBar, controlsBox, verdictBox, stage, kvWrap, rangePre, digestP);
    return { run, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 36: Bounded CAD Export Planner
  function mountCadExportTab(panel) {
    const st = { preset: "datum_frame_assembly", marginMm: 2.5, frameRotDeg: 30 };
    let lastDxf = "";

    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const itemsWrap = el("div", { className: "tbl" });
    const dxfPre = el("pre", { className: "mono" });
    const digestP = el("p", { className: "lab-digest mono" });

    const marginField = makeNumField("wb-cadx-margin", "Fitted-point margin (mm)", st.marginMm, 0.5, 0, 50, (v) => {
      if (Number.isFinite(v) && v >= 0 && v <= 50) {
        st.marginMm = v;
        run();
      }
    });
    const rotField = makeNumField("wb-cadx-rot", "Fixture -> World Z-rotation (deg)", st.frameRotDeg, 5, -180, 180, (v) => {
      if (Number.isFinite(v) && v >= -180 && v <= 180) {
        st.frameRotDeg = v;
        run();
      }
    });

    for (const pr of [
      { id: "datum_frame_assembly", label: "Datum Frame Assembly (5 items)" },
      { id: "caller_extents_explicit", label: "Explicit Caller Extents (3 items)" },
      { id: "refusal_cone_apex", label: "Refusal: Cone Crosses Apex" },
      { id: "refusal_bidi_name", label: "Refusal: BiDi Name Spoof" },
      { id: "refusal_missing_extent", label: "Refusal: Missing Extent" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: pr.label,
        onclick: () => {
          st.preset = pr.id;
          run();
        },
      });
      presetBtns[pr.id] = b;
      presetBar.appendChild(b);
    }

    const dlBtn = el("button", {
      type: "button",
      className: "wb-btn ok",
      textContent: "Download R12 .dxf",
      onclick: () => {
        if (lastDxf) triggerDownload("metrologymaven-cad-export.dxf", lastDxf, "application/dxf");
      },
    });

    function run() {
      setActiveButton(presetBtns, st.preset);
      const out = callKernel({
        op: "workbench.cad_export_plan",
        params: { preset: st.preset, margin_mm: st.marginMm, frame_rot_deg: st.frameRotDeg },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "CAD export planning failed";
        return;
      }
      const r = out.result;
      lastDxf = r.dxf_r12 || "";
      dlBtn.disabled = !lastDxf;

      const planned = r.status === "PLANNED";
      verdictBox.className = "wb-verdict " + (planned ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.status + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: planned
              ? "Transformed " + r.planned_count + " elements into " + r.target_frame + " with margin " + fmt(r.margin_mm, 2) + " mm (" + out.ms.toFixed(1) + " ms)"
              : "Fail-closed PlanError [" + r.error_code + "]: " + r.error_message + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: planned ? "pill ok" : "pill red", textContent: planned ? r.planned_count + " ITEMS" : (r.error_code || "REFUSED") })
      );

      renderKV(kvWrap, [
        ["Target Export Frame", r.target_frame + " (World -> Fixture_Plate -> Datum_ABC)"],
        ["FrameTree Digest", String(r.frame_tree_digest || "").slice(0, 34) + "…"],
        ["Plan Status", planned ? "PLANNED (" + r.planned_count + " items)" : "REFUSED (" + r.error_code + ")", planned ? "ok" : "bad"],
        ["DXF R12 Output Size", lastDxf ? lastDxf.length + " bytes" : "0 bytes (blocked on refusal)"],
      ]);

      itemsWrap.textContent = "";
      const items = r.items || [];
      if (items.length) {
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Element Name" }),
          el("th", { textContent: "Kind" }),
          el("th", { textContent: "Target Origin (mm)" }),
          el("th", { textContent: "Bounds Source" }),
          el("th", { textContent: "Computed Bounds" }),
          el("th", { textContent: "UUIDv5" }),
        ])]));
        const tb = el("tbody");
        for (const it of items) {
          const origStr = Array.isArray(it.origin_mm)
            ? "[" + it.origin_mm.map((v) => fmt(v, 2)).join(", ") + "]"
            : "—";
          tb.appendChild(el("tr", {}, [
            el("td", { className: "mono", textContent: it.name }),
            el("td", { className: "mono", textContent: it.kind }),
            el("td", { className: "mono", textContent: origStr }),
            el("td", {}, [el("span", { className: it.bounds_source === "intrinsic" ? "pill p" : "pill ok", textContent: it.bounds_source })]),
            el("td", { className: "mono", textContent: it.bounds_summary }),
            el("td", { className: "mono", textContent: String(it.element_id || "").slice(0, 18) + "…" }),
          ]));
        }
        tbl.appendChild(tb);
        itemsWrap.appendChild(tbl);
      }

      dxfPre.textContent = lastDxf
        ? lastDxf.split("\n").slice(0, 28).join("\n") + (lastDxf.split("\n").length > 28 ? "\n... (truncated preview)" : "")
        : "No DXF emitted — fid-io-cad-export refused invalid input fail-closed.";
      digestP.textContent = "Kernel: fid-io-cad-export::bound::plan + fid-geo-frame::FrameTree · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [marginField.wrap, rotField.wrap]),
      el("div", { className: "wb-actions" }, [dlBtn]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Resolve multi-frame rigid transforms, bound unbounded planes/lines/cylinders/cones from fitted points or explicit extents, and catch apex crossings or BiDi name spoofing fail-closed via "),
      el("code", { textContent: "fid-io-cad-export" }),
      document.createTextNode("."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, kvWrap, itemsWrap, dxfPre, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 37: Deterministic NLLS & Multi-Start Lab
  function mountSolverTab(panel) {
    const st = { benchmark: "circle_ls_eccentric", method: "lm", starts: 8, seed: 2026 };
    const benchBar = el("div", { className: "lab-bar" });
    const benchBtns = {};
    const methodBar = el("div", { className: "lab-bar" });
    const methodBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const startsWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const startsField = makeNumField("wb-solv-starts", "Seeded starts (2..16)", st.starts, 1, 2, 16, (v) => {
      if (Number.isFinite(v) && v >= 2 && v <= 16) {
        st.starts = Math.round(v);
        run();
      }
    });
    const seedField = makeNumField("wb-solv-seed", "Philox PRNG seed", st.seed, 1, 0, 999999, (v) => {
      if (Number.isFinite(v) && v >= 0) {
        st.seed = Math.round(v);
        run();
      }
    });

    for (const bm of [
      { id: "circle_ls_eccentric", label: "2D Circle Fit (24 pts)" },
      { id: "rosenbrock_valley", label: "Rosenbrock Valley" },
      { id: "double_well_local_min", label: "Double-Well Multimodal" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: bm.label,
        onclick: () => {
          st.benchmark = bm.id;
          run();
        },
      });
      benchBtns[bm.id] = b;
      benchBar.appendChild(b);
    }

    for (const m of [
      { id: "lm", label: "Levenberg-Marquardt (LM)" },
      { id: "gn", label: "Gauss-Newton (GN)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "wb-mini-btn",
        "aria-pressed": "false",
        textContent: m.label,
        onclick: () => {
          st.method = m.id;
          run();
        },
      });
      methodBtns[m.id] = b;
      methodBar.appendChild(b);
    }

    function drawStartsSvg(r) {
      svgBox.textContent = "";
      const rows = r.start_summaries || [];
      if (!rows.length) return;
      const W = 720, H = 200, padL = 62, padR = 24, padT = 28, padB = 34;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const conv = rows.filter((x) => x.status === "CONVERGED" && typeof x.objective === "number");
      // Map log10(objective + 1e-16) to bar height so both 1e-16 and 1e+0 basins stay clearly visible
      const logVal = (v) => Math.log10(Math.max(v, 1e-16));
      const vals = conv.map((x) => logVal(x.objective));
      const lo = vals.length ? Math.min(-16, ...vals) : -16;
      const hi = vals.length ? Math.max(lo + 1, ...vals) : 0;

      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Multi-start objective comparison" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Per-Start Final Cost log10(cost) — green best, blue global-basin, red local"));
      svg.appendChild(sel("line", { class: "svg-axis", x1: String(padL), y1: String(H - padB), x2: String(W - padR), y2: String(H - padB) }));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: String(padT + 8) }, "1e" + Math.round(hi)));
      svg.appendChild(sel("text", { class: "svg-cap", x: "6", y: String(H - padB) }, "1e" + Math.round(lo)));

      const bestObj = typeof r.best_objective === "number" ? r.best_objective : Infinity;
      const peerTol = Math.max(1e-6, Math.abs(bestObj) * 0.01 + 1e-6);
      const bw = Math.max(12, Math.min(44, (plotW / rows.length) - 8));
      rows.forEach((row, i) => {
        const cx = padL + ((i + 0.5) / rows.length) * plotW;
        svg.appendChild(sel("text", { class: "svg-cap", x: (cx - 6).toFixed(1), y: String(H - 12) }, "S" + row.start_index));
        if (row.status !== "CONVERGED" || row.objective == null) {
          svg.appendChild(sel("rect", { class: "svg-hull", x: (cx - bw * 0.5).toFixed(1), y: String(padT), width: bw.toFixed(1), height: String(plotH) }));
          return;
        }
        const frac = (logVal(row.objective) - lo) / (hi - lo);
        const bh = Math.max(6, frac * plotH);
        const y = H - padB - bh;
        const nearBest = Math.abs(row.objective - bestObj) <= peerTol;
        const barCls = row.is_best ? "svg-accept" : (r.agreement || nearBest) ? "svg-bar" : "svg-hull";
        svg.appendChild(sel("rect", { class: barCls, x: (cx - bw * 0.5).toFixed(1), y: y.toFixed(1), width: bw.toFixed(1), height: bh.toFixed(1) }));
      });
      svgBox.appendChild(svg);
    }

    function run() {
      setActiveButton(benchBtns, st.benchmark);
      setActiveButton(methodBtns, st.method);
      const out = callKernel({
        op: "workbench.solver_bench",
        params: { benchmark: st.benchmark, method: st.method, starts: st.starts, seed: st.seed },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Solver benchmark failed";
        return;
      }
      const r = out.result;
      const cls = r.status === "GLOBAL_AGREEMENT" ? "ok" : r.status === "LOCAL_OPTIMUM_ONLY" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.status + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: r.status === "ALL_FAILED"
              ? "All starts failed: " + (r.error_message || "non-convergent") + " (" + out.ms.toFixed(1) + " ms)"
              : "Best Start #" + r.best_start + " · Cost = " + Number(r.best_objective).toExponential(4) + " · Converged " + r.converged_count + "/" + r.starts + " · Iters = " + r.best_iterations + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", {
          className: cls === "ok" ? "pill ok" : cls === "warn" ? "pill spec" : "pill red",
          textContent: r.agreement ? "ALL STARTS AGREE" : r.status === "LOCAL_OPTIMUM_ONLY" ? "MULTI-BASIN" : "ALL FAILED",
        })
      );

      drawStartsSvg(r);
      const pNames = r.param_names || [];
      const bestP = (r.best_params || []).map((v, i) => (pNames[i] || "p" + i) + "=" + fmt(v, 5)).join(", ");
      renderKV(kvWrap, [
        ["Global Agreement", r.agreement ? "YES (all converged starts within tol)" : "NO (local_optimum_only = true)", cls],
        ["Best Solution Vector", bestP || "—"],
        ["Best Cost / Grad Norm", r.best_objective != null ? Number(r.best_objective).toExponential(3) + " / " + Number(r.best_grad_norm).toExponential(3) : "—"],
        ["Condition / Stop Reason", r.best_cond != null ? Number(r.best_cond).toExponential(2) + " · " + r.best_stop_reason : "—"],
      ]);

      startsWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Start" }),
        el("th", { textContent: "Status" }),
        el("th", { textContent: "Final Cost" }),
        el("th", { textContent: "Solution Vector" }),
      ])]));
      const tb = el("tbody");
      for (const s of r.start_summaries || []) {
        const pStr = (s.params || []).map((v) => fmt(v, 5)).join(", ");
        tb.appendChild(el("tr", {}, [
          el("td", { className: "mono", textContent: "#" + s.start_index + (s.is_best ? " (BEST)" : "") }),
          el("td", {}, [el("span", { className: s.status === "CONVERGED" ? (s.is_best ? "pill ok" : "pill p") : "pill red", textContent: s.status })]),
          el("td", { className: "n mono", textContent: s.objective == null ? "—" : Number(s.objective).toExponential(4) }),
          el("td", { className: "mono", textContent: s.status === "CONVERGED" ? "[" + pStr + "]" : (s.error || "failed") }),
        ]));
      }
      tbl.appendChild(tb);
      startsWrap.appendChild(tbl);
      digestP.textContent = "Kernel: fid-solv::{nlls::solve, mstart::run} (Philox seeded starts) · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      methodBar,
      el("div", { className: "wb-slider-grid" }, [startsField.wrap, seedField.wrap]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Compare deterministic Levenberg-Marquardt vs Gauss-Newton nonlinear least squares with Philox-seeded multi-start agreement detection via "),
      el("code", { textContent: "fid-solv" }),
      document.createTextNode("."),
    ]));
    panel.append(benchBar, controlsBox, verdictBox, svgBox, kvWrap, startsWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 38: Device HAL IDL & Health FSM
  function mountHalTab(panel) {
    const st = {
      scenario: "cmm_full_session",
      rawCounts: 250018,
      scale: 1e-7,
      offset: 0,
      unit: "m",
      numeric: "i32",
      healthFrom: "WARMING_UP",
      healthTo: "READY",
      healthActor: "Device",
    };

    const scenBar = el("div", { className: "lab-bar" });
    const scenBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const capsWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const countsField = makeNumField("wb-hal-raw", "Raw encoder counts", st.rawCounts, 1000, -2000000000, 2000000000, (v) => {
      if (Number.isFinite(v)) { st.rawCounts = v; run(); }
    });
    const scaleField = makeNumField("wb-hal-scale", "SI scale factor (0 = fail-closed)", st.scale, 1e-7, -1000, 1000, (v) => {
      if (Number.isFinite(v)) { st.scale = v; run(); }
    });
    const offField = makeNumField("wb-hal-off", "SI offset", st.offset, 0.001, -1000, 1000, (v) => {
      if (Number.isFinite(v)) { st.offset = v; run(); }
    });
    const unitField = makeSelectField(
      "wb-hal-unit",
      "SI Unit",
      [
        ["m", "m (metre)"],
        ["rad", "rad (radian)"],
        ["s", "s (second)"],
        ["K", "K (kelvin)"],
        ["Pa", "Pa (pascal)"],
        ["1", "1 (dimensionless)"],
        ["mm", "mm (non-SI -> fail-closed)"],
      ],
      st.unit,
      (v) => { st.unit = v; run(); }
    );
    const numField = makeSelectField(
      "wb-hal-num",
      "Wire Numeric Type",
      [["i32", "i32"], ["i16", "i16"], ["i64", "i64"], ["u16", "u16"], ["u32", "u32"], ["f32", "f32"], ["f64", "f64"]],
      st.numeric,
      (v) => { st.numeric = v; run(); }
    );

    const healthStates = [
      ["OFFLINE", "OFFLINE"],
      ["CONNECTING", "CONNECTING"],
      ["INITIALIZING", "INITIALIZING"],
      ["WARMING_UP", "WARMING_UP"],
      ["READY", "READY"],
      ["BUSY", "BUSY"],
      ["FAULT", "FAULT"],
      ["SAFETY_STOPPED", "SAFETY_STOPPED"],
      ["MAINTENANCE", "MAINTENANCE"],
      ["INTERRUPTED", "INTERRUPTED"],
    ];
    const hFromField = makeSelectField("wb-hal-hfrom", "Health FSM: From", healthStates, st.healthFrom, (v) => { st.healthFrom = v; run(); });
    const hToField = makeSelectField("wb-hal-hto", "Health FSM: To", healthStates, st.healthTo, (v) => { st.healthTo = v; run(); });
    const hActField = makeSelectField(
      "wb-hal-hact",
      "Health FSM: Actor",
      [["Device", "Device"], ["Runtime", "Runtime"]],
      st.healthActor,
      (v) => { st.healthActor = v; run(); }
    );

    for (const sc of [
      { id: "cmm_full_session", label: "CMM + LineScan Full", hFrom: "WARMING_UP", hTo: "READY", act: "Device", scale: 1e-7 },
      { id: "deprecated_major_compat", label: "Legacy LineScan@1 Compat", hFrom: "READY", hTo: "BUSY", act: "Device", scale: 1e-7 },
      { id: "refusal_no_device_base", label: "Refusal: Device@3 Major", hFrom: "SAFETY_STOPPED", hTo: "INITIALIZING", act: "Runtime", scale: 1e-7 },
      { id: "refusal_frame_cycle", label: "Refusal: Cyclic FrameGraph", hFrom: "SAFETY_STOPPED", hTo: "INITIALIZING", act: "Device", scale: 1e-7 },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: sc.label,
        onclick: () => {
          st.scenario = sc.id;
          st.healthFrom = sc.hFrom;
          st.healthTo = sc.hTo;
          st.healthActor = sc.act;
          st.scale = sc.scale;
          hFromField.select.value = sc.hFrom;
          hToField.select.value = sc.hTo;
          hActField.select.value = sc.act;
          scaleField.input.value = String(sc.scale);
          run();
        },
      });
      scenBtns[sc.id] = b;
      scenBar.appendChild(b);
    }

    function run() {
      setActiveButton(scenBtns, st.scenario);
      const out = callKernel({
        op: "workbench.hal_encode",
        params: {
          scenario: st.scenario,
          raw_counts: st.rawCounts,
          scale: st.scale,
          offset: st.offset,
          unit: st.unit,
          numeric: st.numeric,
          health_from: st.healthFrom,
          health_to: st.healthTo,
          health_actor: st.healthActor,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "HAL validation failed";
        return;
      }
      const r = out.result;
      const enc = r.encoding || {};
      const neg = r.negotiation || {};
      const fg = r.frame_graph || {};
      const hf = r.health_fsm || {};
      const ok = r.verdict === "SESSION_READY";

      verdictBox.className = "wb-verdict " + (ok ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: r.verdict + " · " + r.title }),
          el("div", {
            className: "mono",
            textContent: "Encode=" + enc.status + " · Negotiate=" + neg.status + " · FrameGraph=" + (fg.valid ? "ACYCLIC" : fg.error_code) + " · FSM=" + (hf.transition_allowed ? "ALLOWED" : "ILLEGAL") + " (" + out.ms.toFixed(1) + " ms)",
          }),
        ]),
        el("span", { className: ok ? "pill ok" : "pill red", textContent: r.verdict })
      );

      renderKV(kvWrap, [
        [
          "SI Encoding Decode",
          enc.status === "DECODED"
            ? fmt(enc.decoded_value, 9) + " " + enc.unit + " (" + enc.decoded_bits + ")"
            : "REFUSED [" + enc.error_code + "]: " + enc.error_message,
          enc.status === "DECODED" ? "ok" : "bad",
        ],
        [
          "Capability Negotiation",
          neg.status === "NEGOTIATED"
            ? (neg.capabilities || []).length + " caps negotiated" + ((neg.ignored_features || []).length ? " · ignored: " + neg.ignored_features.join(", ") : "")
            : "REFUSED [" + neg.error_code + "]: " + neg.error_message,
          neg.status === "NEGOTIATED" ? "ok" : "bad",
        ],
        [
          "Kinematic FrameGraph",
          fg.valid
            ? "VALID DAG (" + fg.frame_count + " frames, " + fg.edge_count + " edges)"
            : "REFUSED [" + fg.error_code + "]: " + fg.error_message,
          fg.valid ? "ok" : "bad",
        ],
        [
          "Health FSM (" + hf.actor + ")",
          hf.from + " -> " + hf.to + ": " + (hf.transition_allowed ? "ALLOWED" : "REFUSED (" + hf.error_code + ")") + " · Acq at target: " + (hf.acquisition_allowed_at_target ? "YES" : "NO"),
          hf.transition_allowed ? "ok" : "warn",
        ],
      ]);

      capsWrap.textContent = "";
      const caps = neg.capabilities || [];
      if (caps.length) {
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Capability" }),
          el("th", { textContent: "Outcome" }),
          el("th", { textContent: "Negotiated Version" }),
          el("th", { textContent: "Active Features" }),
        ])]));
        const tb = el("tbody");
        for (const c of caps) {
          tb.appendChild(el("tr", {}, [
            el("td", { className: "mono", textContent: c.capability }),
            el("td", {}, [el("span", { className: c.status === "negotiated" ? (c.deprecated ? "pill spec" : "pill ok") : "pill red", textContent: c.deprecated ? "DEPRECATED" : c.status.toUpperCase() })]),
            el("td", { className: "mono", textContent: c.version || c.reason || "—" }),
            el("td", { className: "mono", textContent: (c.features || []).join(", ") || "—" }),
          ]));
        }
        tbl.appendChild(tb);
        capsWrap.appendChild(tbl);
      }

      digestP.textContent = "Kernel: fid-hal-idl::{EncodingDescriptor, negotiate, FrameGraph, base::health} · D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        countsField.wrap,
        scaleField.wrap,
        offField.wrap,
        unitField.wrap,
        numField.wrap,
        hFromField.wrap,
        hToField.wrap,
        hActField.wrap,
      ]),
    ]);
    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Decode raw sensor counts to bit-exact SI quantities, negotiate HAL capabilities, reject cyclic kinematic FrameGraphs, and test closed "),
      el("code", { textContent: "SAFETY_STOPPED" }),
      document.createTextNode(" health FSM transitions via "),
      el("code", { textContent: "fid-hal-idl" }),
      document.createTextNode("."),
    ]));
    panel.append(scenBar, controlsBox, verdictBox, kvWrap, capsWrap, digestP);
    return { run };
  }

  wb.registerTab({ id: "multireg", label: "34. Multi-Scan Reg", mount: mountMultiRegTab });
  wb.registerTab({ id: "select", label: "35. Cloud Selection", mount: mountSelectTab });
  wb.registerTab({ id: "cadexport", label: "36. CAD Export Plan", mount: mountCadExportTab });
  wb.registerTab({ id: "solv", label: "37. NLLS Solver Lab", mount: mountSolverTab });
  wb.registerTab({ id: "hal", label: "38. Device HAL IDL", mount: mountHalTab });
})();
