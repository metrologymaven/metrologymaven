/* Metrology Maven Live Workbench — Wave 2 3D Scan & Mesh Tabs (strict CSP, zero inline CSS).
 * Registers 4 interactive WASM-backed tabs onto window.MMWorkbench:
 *   5. #mesh    — STL/OBJ Mesh Quality & Defect Inspector (fid-scan-mesh::quality)
 *   6. #section — 3D Cross-Section Slicer + DXF/CSV Export (fid-scan-sect)
 *   7. #edge    — Trim-Edge Silhouette vs Tangency-Break Lab (fid-scan-edge, D-028)
 *   8. #poly    — Point-Cloud to Mesh Polygonizer + STL/OBJ Export (fid-scan-poly)
 */
(function () {
  "use strict";
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (!WB) return;

  const { el, sel, callKernel, renderKV, fmt, OrbitCanvas, triggerDownload, bytesToBase64 } = WB;

  function bboxFrame(verts) {
    if (!verts || !verts.length) return { center: [0, 0, 0], span: 50 };
    let minX = 1e9, maxX = -1e9, minY = 1e9, maxY = -1e9, minZ = 1e9, maxZ = -1e9;
    for (const v of verts) {
      if (v[0] < minX) minX = v[0]; if (v[0] > maxX) maxX = v[0];
      if (v[1] < minY) minY = v[1]; if (v[1] > maxY) maxY = v[1];
      if (v[2] < minZ) minZ = v[2]; if (v[2] > maxZ) maxZ = v[2];
    }
    return {
      center: [(minX + maxX) * 0.5, (minY + maxY) * 0.5, (minZ + maxZ) * 0.5],
      span: Math.max(maxX - minX, maxY - minY, maxZ - minZ) || 50,
    };
  }

  function makeDropBanner(accept, labelText, onFile) {
    const inp = el("input", { type: "file", accept, tabindex: "-1", className: "wb-file-input", "aria-label": labelText });
    const box = el("div", { className: "wb-drop", tabindex: "0", role: "button", "aria-label": labelText }, [
      el("strong", { textContent: labelText }),
      el("p", { className: "muted", textContent: "Processed 100% in browser RAM via Rust WASM — zero network upload (<= 512 KiB)." }),
      inp,
    ]);
    box.addEventListener("click", (ev) => {
      if (ev.target !== inp) inp.click();
    });
    box.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); inp.click(); }
    });
    box.addEventListener("dragover", (ev) => { ev.preventDefault(); box.classList.add("dragover"); });
    box.addEventListener("dragleave", () => box.classList.remove("dragover"));
    box.addEventListener("drop", (ev) => {
      ev.preventDefault(); box.classList.remove("dragover");
      const f = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
      if (f) onFile(f);
    });
    inp.addEventListener("change", () => {
      const f = inp.files && inp.files[0];
      if (f) onFile(f);
    });
    return { box, clear: () => { inp.value = ""; } };
  }

  // ---------------------------------------------------------------- Tab 5: STL / OBJ Mesh Quality Audit
  function mountMeshTab(panel) {
    const presets = [
      { id: "stepped_housing", label: "Stepped Housing (Watertight)" },
      { id: "flange_ring", label: "Machined Flange Ring (Genus-1)" },
      { id: "defective_bracket", label: "Defective Scan (Hole + Fin + Sliver)" },
    ];
    let curPreset = "defective_bracket";
    let customB64 = null;
    let customName = null;
    let unit = "mm";
    let lastRes = null;

    const bar = el("div", { className: "lab-bar" });
    const kpiWrap = el("div", { className: "wb-kpis" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D mesh defect viewer" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes || !lastRes.geometry) return;
      const g = lastRes.geometry;
      const { center, span } = bboxFrame(g.verts_mm);
      const scale = Math.min(w, h) / (span * 1.45);
      const projV = g.verts_mm.map((v) => cam.project(v, center, scale, w, h));

      ctx.strokeStyle = theme.ink2;
      ctx.lineWidth = 1.0;
      for (const [a, b] of g.edges) {
        const pa = projV[a], pb = projV[b];
        if (!pa || !pb) continue;
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      // Highlight open boundary edges in amber
      if (g.boundary_edges && g.boundary_edges.length) {
        ctx.strokeStyle = theme.warn;
        ctx.lineWidth = 2.8;
        for (const [a, b] of g.boundary_edges) {
          const pa = projV[a], pb = projV[b];
          if (!pa || !pb) continue;
          ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
        }
      }
      // Highlight non-manifold edges in ruby
      if (g.nonmanifold_edges && g.nonmanifold_edges.length) {
        ctx.strokeStyle = theme.ruby;
        ctx.lineWidth = 3.4;
        for (const [a, b] of g.nonmanifold_edges) {
          const pa = projV[a], pb = projV[b];
          if (!pa || !pb) continue;
          ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
        }
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Mesh Topology Inspector (drag to orbit)" }),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
      ]),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    const unitSel = el("select", { className: "lab-select", "aria-label": "Uploaded mesh units" }, [
      el("option", { value: "mm", textContent: "mm" }),
      el("option", { value: "in", textContent: "in" }),
      el("option", { value: "m", textContent: "m" }),
    ]);
    unitSel.addEventListener("change", () => { unit = unitSel.value; if (customB64) runMesh(); });

    const drop = makeDropBanner(".stl,.obj", "Drop a binary/ASCII .stl or .obj mesh to audit topology", async (file) => {
      if (file.size > 512 * 1024) {
        renderKV(kpiWrap, [["Upload Error", "File exceeds 512 KiB browser WASM cap.", "bad"]]);
        return;
      }
      customB64 = bytesToBase64(new Uint8Array(await file.arrayBuffer()));
      customName = file.name;
      renderBar();
      runMesh();
    });

    const dlJsonBtn = el("button", {
      type: "button",
      className: "wb-btn ok",
      textContent: "Download Quality JSON",
      onclick: () => {
        if (!lastRes) return;
        triggerDownload("mesh-quality-report.json", lastRes.quality_canonical_json + "\n", "application/json");
      },
    });
    const dlStlBtn = el("button", {
      type: "button",
      className: "wb-btn",
      textContent: "Download ASCII .stl",
      onclick: () => {
        if (!lastRes || !lastRes.ascii_stl) return;
        triggerDownload("audited-mesh.stl", lastRes.ascii_stl, "model/stl");
      },
    });

    const ctrl = el("div", { className: "wb-controls-box" }, [
      drop.box,
      el("div", { className: "lab-controls" }, [
        el("label", { className: "lab-slider" }, ["Upload Units:", unitSel]),
      ]),
      el("div", { className: "wb-actions" }, [dlJsonBtn, dlStlBtn]),
      el("p", {
        className: "muted",
        textContent: "Runs fid-scan-mesh::quality::mesh_quality (D0): exact union-find boundary loops, non-manifold edges/vertices, degenerate slivers, and nearest-rank minimum-angle percentiles.",
      }),
    ]);

    panel.append(bar, kpiWrap, el("div", { className: "wb-split" }, [stage, ctrl]), digestP);

    function renderBar() {
      bar.textContent = "";
      for (const p of presets) {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (!customB64 && curPreset === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => { customB64 = null; customName = null; drop.clear(); curPreset = p.id; renderBar(); runMesh(); },
          })
        );
      }
      if (customName) bar.appendChild(el("span", { className: "pill ok", textContent: "File: " + customName }));
    }

    function runMesh() {
      const params = customB64
        ? { mesh_base64: customB64, unit, file_name: customName || "uploaded.stl", include_stl: true }
        : { preset: curPreset, include_stl: true };
      const res = callKernel({ op: "workbench.mesh_inspect", params });
      if (!res.ok) {
        renderKV(kpiWrap, [["Mesh Audit Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      lastRes = r;
      const q = r.quality;
      dlStlBtn.disabled = !r.ascii_stl;
      const chiStr = q.euler_characteristic != null ? `\u03c7 = ${q.euler_characteristic}` : "\u03c7 = \u2014";
      renderKV(kpiWrap, [
        ["Manifold / Watertight", q.watertight ? "WATERTIGHT MANIFOLD" : "DEFECTS DETECTED", q.watertight ? "ok" : "bad"],
        ["V / E / F (Euler \u03c7)", `${q.vertices} / ${q.edges} / ${q.triangles} (${chiStr})`],
        ["Open Boundary Edges / Loops", `${q.boundary_edges} edges (${q.boundary_loops} loop${q.boundary_loops === 1 ? "" : "s"})`, q.boundary_edges === 0 ? "ok" : "warn"],
        ["Non-Manifold Edges / Slivers", `${q.nonmanifold_edges} non-manifold \u00b7 ${q.degenerate} degenerate`, q.nonmanifold_edges === 0 && q.degenerate === 0 ? "ok" : "bad"],
        ["Min / P5 / Median Angle", q.min_angle_deg != null ? `${fmt(q.min_angle_deg, 1)}\u00b0 / ${fmt(q.p5_angle_deg, 1)}\u00b0 / ${fmt(q.median_angle_deg, 1)}\u00b0` : "\u2014"],
        ["Area / Signed Volume", `${fmt(r.surface_area_mm2, 1)} mm\u00b2 \u00b7 ${fmt(r.signed_volume_mm3, 1)} mm\u00b3 (${res.ms.toFixed(1)} ms)`],
      ]);
      stageFoot.textContent = "";
      stageFoot.append(
        el("span", { textContent: `${r.title} \u00b7 Extent ${fmt(r.extent_mm[0], 1)} \u00d7 ${fmt(r.extent_mm[1], 1)} \u00d7 ${fmt(r.extent_mm[2], 1)} mm` }),
        el("div", { className: "wb-legend" }, [
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot warn" }), "Open boundary"]),
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot ruby" }), "Non-manifold"]),
        ])
      );
      digestP.textContent = `MeshQualityReport SHA-256: ${r.quality_digest} \u00b7 Format: ${r.format}`;
      orbit.render();
    }

    renderBar();
    return { run: runMesh, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 6: 3D Cross-Section Slicer + DXF
  function mountSectionTab(panel) {
    const presets = [
      { id: "stepped_housing", label: "Stepped Housing" },
      { id: "flange_ring", label: "Machined Flange Ring" },
    ];
    let curPreset = "stepped_housing";
    let customB64 = null;
    let customName = null;
    let unit = "mm";
    let mode = "parallel";
    let axis = "y";
    let count = 5;
    let activePlane = 0;
    let lastRes = null;

    const bar = el("div", { className: "lab-bar" });
    const kpiWrap = el("div", { className: "wb-kpis" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "3D cross-section cutting plane preview" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const svgBox = el("div", { className: "wb-chart-box" });
    const planeBar = el("div", { className: "lab-bar" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes || !lastRes.geometry) return;
      const g = lastRes.geometry;
      const { center, span } = bboxFrame(g.verts_mm);
      const scale = Math.min(w, h) / (span * 1.45);
      const projV = g.verts_mm.map((v) => cam.project(v, center, scale, w, h));

      ctx.strokeStyle = theme.rule;
      ctx.lineWidth = 1.0;
      for (const [a, b] of g.edges) {
        const pa = projV[a], pb = projV[b];
        if (!pa || !pb) continue;
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      // Draw all section contours (steel), highlighting active plane in ruby!
      for (const pl of lastRes.planes || []) {
        const isSel = pl.index === activePlane;
        ctx.strokeStyle = isSel ? theme.ruby : theme.steel;
        ctx.lineWidth = isSel ? 2.8 : 1.5;
        for (const [a, b] of pl.segments_3d_mm || []) {
          const pa = cam.project(a, center, scale, w, h);
          const pb = cam.project(b, center, scale, w, h);
          ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
        }
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Section Cut Planes (fid-scan-sect)" }),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
      ]),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    const modeSel = el("select", { className: "lab-select", "aria-label": "Section series mode" }, [
      el("option", { value: "parallel", textContent: "Parallel Series" }),
      el("option", { value: "single", textContent: "Single Plane" }),
      el("option", { value: "radial", textContent: "Radial Fan" }),
    ]);
    modeSel.addEventListener("change", () => { mode = modeSel.value; countInp.disabled = mode === "single"; runSection(); });

    const axisSel = el("select", { className: "lab-select", "aria-label": "Section normal or rotation axis" }, [
      el("option", { value: "y", textContent: "Axis Y" }),
      el("option", { value: "x", textContent: "Axis X" }),
      el("option", { value: "z", textContent: "Axis Z" }),
    ]);
    axisSel.addEventListener("change", () => { axis = axisSel.value; runSection(); });

    const secUnitSel = el("select", { className: "lab-select", "aria-label": "Uploaded mesh units for sectioning" }, [
      el("option", { value: "mm", textContent: "mm" }),
      el("option", { value: "in", textContent: "in" }),
      el("option", { value: "m", textContent: "m" }),
    ]);
    secUnitSel.addEventListener("change", () => { unit = secUnitSel.value; if (customB64) runSection(); });

    const countVal = el("span", { textContent: "5 planes" });
    const countInp = el("input", {
      type: "range", min: 2, max: 12, step: 1, value: 5, "aria-label": "Plane count",
      oninput: () => { count = Number(countInp.value); countVal.textContent = count + " planes"; runSection(); },
    });

    const drop = makeDropBanner(".stl,.obj", "Optional: drop your own .stl / .obj mesh to slice", async (file) => {
      if (file.size > 512 * 1024) {
        renderKV(kpiWrap, [["Upload Error", "File exceeds 512 KiB browser WASM cap.", "bad"]]);
        return;
      }
      customB64 = bytesToBase64(new Uint8Array(await file.arrayBuffer()));
      customName = file.name;
      renderBar();
      runSection();
    });

    const ctrl = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "lab-controls" }, [
        el("label", { className: "lab-slider" }, ["Mode:", modeSel]),
        el("label", { className: "lab-slider" }, ["Axis:", axisSel]),
        el("label", { className: "lab-slider" }, ["Upload Units:", secUnitSel]),
      ]),
      el("div", { className: "wb-field" }, [el("label", {}, [el("span", { textContent: "Plane Count" }), countVal]), countInp]),
      el("div", { className: "wb-actions" }, [
        el("button", {
          type: "button", className: "wb-btn primary", textContent: "Download CAD .dxf (R12)",
          onclick: () => { if (lastRes) triggerDownload("cross-sections.dxf", lastRes.dxf_r12, "application/dxf"); },
        }),
        el("button", {
          type: "button", className: "wb-btn", textContent: "Download Contours .csv",
          onclick: () => { if (lastRes) triggerDownload("cross-sections.csv", lastRes.csv, "text/csv;charset=utf-8"); },
        }),
      ]),
      svgBox,
      planeBar,
      drop.box,
    ]);

    panel.append(bar, kpiWrap, el("div", { className: "wb-split" }, [stage, ctrl]), digestP);

    function renderBar() {
      bar.textContent = "";
      for (const p of presets) {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (!customB64 && curPreset === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => { customB64 = null; customName = null; drop.clear(); curPreset = p.id; renderBar(); runSection(); },
          })
        );
      }
      if (customName) bar.appendChild(el("span", { className: "pill ok", textContent: "File: " + customName }));
    }

    function draw2dContour(plane) {
      svgBox.textContent = "";
      svgBox.appendChild(el("span", {
        className: "wb-chart-title",
        textContent: plane ? `2D Contour — Plane #${plane.index + 1} (${plane.segment_count} segs, perimeter ${fmt(plane.perimeter_mm, 2)} mm)` : "2D Contour",
      }));
      const W = 380, H = 200, pad = 26;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "2D sliced section contour" });
      const segs = (plane && plane.segments_2d_mm) || [];
      if (!segs.length) {
        svg.appendChild(sel("text", { x: pad, y: H / 2, class: "svg-cap" }, "No intersection on this plane"));
        svgBox.appendChild(svg);
        return;
      }
      let minU = 1e9, maxU = -1e9, minV = 1e9, maxV = -1e9;
      for (const [a, b] of segs) {
        for (const pt of [a, b]) {
          if (pt[0] < minU) minU = pt[0]; if (pt[0] > maxU) maxU = pt[0];
          if (pt[1] < minV) minV = pt[1]; if (pt[1] > maxV) maxV = pt[1];
        }
      }
      const span = Math.max(maxU - minU, maxV - minV, 1e-3);
      const sc = Math.min(W - 2 * pad, H - 2 * pad) / span;
      const cu = (minU + maxU) * 0.5, cv = (minV + maxV) * 0.5;
      const xOf = (u) => W * 0.5 + (u - cu) * sc;
      const yOf = (v) => H * 0.5 - (v - cv) * sc;
      for (const [a, b] of segs) {
        svg.appendChild(sel("line", { x1: xOf(a[0]).toFixed(1), y1: yOf(a[1]).toFixed(1), x2: xOf(b[0]).toFixed(1), y2: yOf(b[1]).toFixed(1), class: "svg-fit" }));
      }
      svg.appendChild(sel("text", { x: 8, y: H - 6, class: "svg-cap" }, `Width ${fmt(maxU - minU, 2)} mm \u00d7 Height ${fmt(maxV - minV, 2)} mm`));
      svgBox.appendChild(svg);
    }

    function renderPlaneButtons() {
      planeBar.textContent = "";
      for (const pl of (lastRes && lastRes.planes) || []) {
        planeBar.appendChild(
          el("button", {
            type: "button",
            className: "wb-mini-btn" + (pl.index === activePlane ? " active" : ""),
            textContent: `P${pl.index + 1}`,
            onclick: () => { activePlane = pl.index; renderPlaneButtons(); draw2dContour(pl); orbit.render(); },
          })
        );
      }
    }

    function runSection() {
      const params = { mode, axis, count };
      if (customB64) { params.mesh_base64 = customB64; params.unit = unit; params.file_name = customName || "uploaded.stl"; }
      else { params.preset = curPreset; }
      const res = callKernel({ op: "workbench.section_slice", params });
      if (!res.ok) {
        renderKV(kpiWrap, [["Section Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      lastRes = r;
      if (activePlane >= r.planes.length) activePlane = 0;
      const pl = r.planes[activePlane];
      renderKV(kpiWrap, [
        ["Section Series", `${r.mode} \u00b7 ${r.plane_count} plane(s) along ${r.axis.toUpperCase()}`, "ok"],
        ["Total Cut Segments", `${r.total_segments} exact triangle cuts (${res.ms.toFixed(1)} ms)`],
        ["Active Plane Perimeter", pl ? `${fmt(pl.perimeter_mm, 2)} mm (${pl.segment_count} segs)` : "\u2014"],
        ["Exports Ready", "ASCII DXF R12 + 2D/3D CSV", "ok"],
      ]);
      stageFoot.textContent = `${r.title} \u00b7 Highlighted in ruby: Plane #${activePlane + 1}`;
      digestP.textContent = `SectionDef SHA-256 (fid-scan-sect): ${r.section_def_digest}`;
      renderPlaneButtons();
      draw2dContour(pl);
      orbit.render();
    }

    renderBar();
    return { run: runSection, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 7: Trim-Edge Silhouette vs Tangency-Break (D-028)
  function mountEdgeTab(panel) {
    const profiles = [
      { id: "machined_burr", label: "Stamped / Milled Burr" },
      { id: "rounded_fillet", label: "Rounded Fillet Edge" },
      { id: "chamfer_45", label: "45\u00b0 Bevel Chamfer" },
      { id: "sharp_trim", label: "Sharp Sheared Edge" },
    ];
    let cur = { profile: "machined_burr", radius: 0.45, burr: 0.18, theta: 30, pers: 2, tol: 0.25 };

    const bar = el("div", { className: "lab-bar" });
    const kpiWrap = el("div", { className: "wb-kpis" });
    const svgBox = el("div", { className: "wb-chart-box" });
    const tblWrap = el("div", { className: "tbl" });
    const digestP = el("p", { className: "lab-digest mono" });

    const sGrid = el("div", { className: "wb-slider-grid" });
    const specs = [
      { key: "radius", label: "Fillet / Chamfer Size", unit: "mm", min: 0.10, max: 1.50, step: 0.05 },
      { key: "burr", label: "Burr Protrusion", unit: "mm", min: 0.00, max: 0.60, step: 0.02 },
      { key: "theta", label: "Tangency Threshold \u03b8", unit: "deg", min: 5, max: 75, step: 5 },
      { key: "pers", label: "Run Persistence k", unit: "pts", min: 1, max: 5, step: 1 },
      { key: "tol", label: "Trim Tolerance \u00b1", unit: "mm", min: 0.05, max: 1.00, step: 0.05 },
    ];
    const sliderRefs = {};
    for (const sp of specs) {
      const vs = el("span", { textContent: cur[sp.key] + " " + sp.unit });
      const inp = el("input", {
        type: "range", min: sp.min, max: sp.max, step: sp.step, value: cur[sp.key], "aria-label": sp.label,
        oninput: () => { cur[sp.key] = Number(inp.value); vs.textContent = cur[sp.key] + " " + sp.unit; runEdge(); },
      });
      sliderRefs[sp.key] = inp;
      sGrid.appendChild(el("div", { className: "wb-field" }, [el("label", {}, [el("span", { textContent: sp.label }), vs]), inp]));
    }

    function syncEdgeSliders() {
      sliderRefs.radius.disabled = cur.profile !== "rounded_fillet" && cur.profile !== "chamfer_45";
      sliderRefs.burr.disabled = cur.profile !== "machined_burr";
    }

    const ctrl = el("div", { className: "wb-controls-box" }, [
      sGrid,
      el("p", {
        className: "muted",
        textContent: "D-028 comparison via fid-scan-edge: Projected Silhouette captures what a caliper/gauge sees (including burrs), while Tangency Break locates where the surface normal departs from the sheet plane by > \u03b8 for k consecutive samples.",
      }),
    ]);

    panel.append(bar, kpiWrap, el("div", { className: "wb-split" }, [svgBox, ctrl]), tblWrap, digestP);

    function renderBar() {
      bar.textContent = "";
      for (const p of profiles) {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (cur.profile === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => { cur.profile = p.id; syncEdgeSliders(); renderBar(); runEdge(); },
          })
        );
      }
    }

    function drawProfileSvg(r) {
      svgBox.textContent = "";
      svgBox.appendChild(el("span", { className: "wb-chart-title", textContent: "Trim-Edge Cross-Section (X vs Z mm) — Nominal x = 0" }));
      const W = 500, H = 260, pad = 38;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "Trim edge silhouette vs tangency break profile" });
      const pts = r.profile_2d_mm || [];
      if (!pts.length) { svgBox.appendChild(svg); return; }
      const xs = pts.map((p) => p[0]);
      const zs = pts.map((p) => p[1]);
      const minX = Math.min(...xs, -r.edge_tol_mm - 0.2), maxX = Math.max(...xs, r.edge_tol_mm + 0.25);
      const minZ = Math.min(...zs) - 0.15, maxZ = Math.max(...zs) + 0.35;
      const xOf = (x) => pad + ((x - minX) / Math.max(maxX - minX, 1e-4)) * (W - 2 * pad);
      const yOf = (z) => H - pad - ((z - minZ) / Math.max(maxZ - minZ, 1e-4)) * (H - 2 * pad);

      // Tolerance band +-tol around nominal x = 0
      svg.appendChild(sel("rect", {
        x: xOf(-r.edge_tol_mm), y: pad,
        width: Math.max(2, xOf(r.edge_tol_mm) - xOf(-r.edge_tol_mm)), height: H - 2 * pad,
        class: "svg-accept",
      }));
      // Nominal edge line x = 0
      svg.appendChild(sel("line", { x1: xOf(0), y1: pad, x2: xOf(0), y2: H - pad, class: "svg-center" }));

      let d = "";
      pts.forEach((p, i) => { d += (i === 0 ? "M" : "L") + xOf(p[0]).toFixed(1) + "," + yOf(p[1]).toFixed(1); });
      svg.appendChild(sel("path", { d, class: "svg-fit" }));

      const stMid = r.stations && r.stations[2];
      if (stMid && stMid.silhouette_x_mm != null) {
        const sx = xOf(stMid.silhouette_x_mm), sz = yOf(stMid.silhouette_z_mm);
        svg.appendChild(sel("line", { x1: sx, y1: pad, x2: sx, y2: H - pad, class: "svg-dash" }));
        svg.appendChild(sel("circle", { cx: sx, cy: sz, r: 5.5, class: "svg-pt outlier" }));
        svg.appendChild(sel("text", { x: Math.min(W - 145, sx + 6), y: pad + 14, class: "svg-cap" }, `Silhouette: ${fmt(stMid.silhouette_x_mm, 3)} mm`));
      }
      if (stMid && stMid.tangency_x_mm != null) {
        const tx = xOf(stMid.tangency_x_mm), tz = yOf(stMid.tangency_z_mm);
        svg.appendChild(sel("circle", { cx: tx, cy: tz, r: 5.5, class: "svg-pt" }));
        svg.appendChild(sel("text", { x: Math.max(pad + 4, tx - 140), y: pad + 30, class: "svg-cap" }, `Tangency: ${fmt(stMid.tangency_x_mm, 3)} mm`));
      }
      svg.appendChild(sel("text", { x: pad, y: H - 8, class: "svg-cap" }, `Nominal x = 0 \u00b7 Tol \u00b1${fmt(r.edge_tol_mm, 2)} mm \u00b7 Method gap: ${r.method_gap_mm != null ? fmt(r.method_gap_mm, 3) + " mm" : "\u2014"}`));
      svgBox.appendChild(svg);
    }

    function runEdge() {
      const res = callKernel({
        op: "workbench.edge_analyze",
        params: {
          profile: cur.profile,
          radius_mm: cur.radius,
          burr_mm: cur.burr,
          theta_deg: cur.theta,
          persistence: cur.pers,
          edge_tol_mm: cur.tol,
        },
      });
      if (!res.ok) {
        renderKV(kpiWrap, [["Edge Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      renderKV(kpiWrap, [
        ["Projected Silhouette (D-028 C)", r.mean_silhouette_x_mm != null ? `${fmt(r.mean_silhouette_x_mm, 4)} mm (${r.silhouette_conforms ? "CONFORMS" : "OUT OF TOL"})` : "NO_MATCH", r.silhouette_conforms ? "ok" : "bad"],
        ["Tangency Break (D-028 A)", r.mean_tangency_x_mm != null ? `${fmt(r.mean_tangency_x_mm, 4)} mm (${r.tangency_conforms ? "CONFORMS" : "OUT OF TOL"})` : "NO_MATCH", r.tangency_conforms ? "ok" : "warn"],
        ["Method Divergence (\u0394x)", r.method_gap_mm != null ? `${fmt(r.method_gap_mm, 4)} mm` : "\u2014"],
        ["Valid Stations", `Silh ${r.silhouette_valid_count}/${r.station_count} \u00b7 Tang ${r.tangency_valid_count}/${r.station_count} (${res.ms.toFixed(1)} ms)`, "ok"],
      ]);
      drawProfileSvg(r);

      const tb = el("tbody");
      for (const s of r.stations || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: String(s.station + 1) }),
          el("td", { className: "n", textContent: fmt(s.y_mm, 2) + " mm" }),
          el("td", { className: "n", textContent: s.silhouette_x_mm != null ? fmt(s.silhouette_x_mm, 4) + " mm" : s.silhouette_status }),
          el("td", { className: "n", textContent: s.tangency_x_mm != null ? fmt(s.tangency_x_mm, 4) + " mm" : s.tangency_status }),
          el("td", { className: "n", textContent: s.method_gap_mm != null ? fmt(s.method_gap_mm, 4) + " mm" : "\u2014" }),
        ]));
      }
      tblWrap.textContent = "";
      tblWrap.appendChild(el("table", {}, [
        el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Station" }), el("th", { textContent: "Arc Y" }),
          el("th", { textContent: "Silhouette X" }), el("th", { textContent: "Tangency X" }),
          el("th", { textContent: "\u0394 (Silh - Tang)" }),
        ])]),
        tb,
      ]));
      digestP.textContent = `Edge Analysis SHA-256: ${res.digest} \u00b7 fid-scan-edge (D0)`;
    }

    syncEdgeSliders();
    renderBar();
    return { run: runEdge };
  }

  // ---------------------------------------------------------------- Tab 8: Point-Cloud to Mesh Polygonizer (fid-scan-poly)
  function mountPolyTab(panel) {
    const presets = [
      { id: "curved_dome", label: "Optical Reflector Dome" },
      { id: "machined_saddle", label: "Hyperbolic Saddle" },
      { id: "wing_panel", label: "Aero Skin Panel (Cutout)" },
    ];
    let cur = { preset: "wing_panel", h: 3.0, g: 11.0, smooth: true, sharp: false };
    let lastRes = null;

    const bar = el("div", { className: "lab-bar" });
    const kpiWrap = el("div", { className: "wb-kpis" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Reconstructed 3D Delaunay surface mesh" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const digestP = el("p", { className: "lab-digest mono" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes || !lastRes.geometry) return;
      const g = lastRes.geometry;
      const { center, span } = bboxFrame(g.verts_mm);
      const scale = Math.min(w, h) / (span * 1.45);
      const projV = g.verts_mm.map((v) => cam.project(v, center, scale, w, h));

      ctx.strokeStyle = theme.steel;
      ctx.lineWidth = 1.1;
      for (const [a, b] of g.edges) {
        const pa = projV[a], pb = projV[b];
        if (!pa || !pb) continue;
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
      ctx.strokeStyle = theme.ruby;
      ctx.lineWidth = 2.0;
      for (const [a, b] of g.boundary_edges || []) {
        const pa = projV[a], pb = projV[b];
        if (!pa || !pb) continue;
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "Tangent-Plane Delaunay Stitch (fid-scan-poly)" }),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
      ]),
    ]);
    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    const hVal = el("span", { textContent: "3.0 mm" });
    const hInp = el("input", {
      type: "range", min: 1.5, max: 10.0, step: 0.5, value: cur.h, "aria-label": "Grid cell size h",
      oninput: () => { cur.h = Number(hInp.value); hVal.textContent = cur.h.toFixed(1) + " mm"; if (cur.g < cur.h) { cur.g = cur.h; gInp.value = String(cur.g); gVal.textContent = cur.g.toFixed(1) + " mm"; } runPoly(); },
    });
    const gVal = el("span", { textContent: "11.0 mm" });
    const gInp = el("input", {
      type: "range", min: 4.0, max: 25.0, step: 0.5, value: cur.g, "aria-label": "Max gap edge length g",
      oninput: () => {
        cur.g = Number(gInp.value);
        if (cur.g < cur.h) { cur.h = cur.g; hInp.value = String(cur.h); hVal.textContent = cur.h.toFixed(1) + " mm"; }
        gVal.textContent = cur.g.toFixed(1) + " mm";
        runPoly();
      },
    });
    const smoothChk = el("input", { type: "checkbox", checked: cur.smooth, onchange: () => { cur.smooth = smoothChk.checked; runPoly(); } });
    const sharpChk = el("input", { type: "checkbox", checked: cur.sharp, onchange: () => { cur.sharp = sharpChk.checked; runPoly(); } });

    const ctrl = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", {}, [el("span", { textContent: "PREP Grid Cell h" }), hVal]), hInp]),
        el("div", { className: "wb-field" }, [el("label", {}, [el("span", { textContent: "FAN Max Gap g" }), gVal]), gInp]),
      ]),
      el("div", { className: "lab-controls" }, [
        el("label", { className: "lab-check" }, [smoothChk, "Planar LSQ smoothing (clamped <= h/2)"]),
        el("label", { className: "lab-check" }, [sharpChk, "Preserve sharp edges"]),
      ]),
      el("div", { className: "wb-actions" }, [
        el("button", {
          type: "button", className: "wb-btn primary", textContent: "Download Mesh .stl",
          onclick: () => { if (lastRes) triggerDownload(`${cur.preset}-mesh.stl`, lastRes.ascii_stl, "model/stl"); },
        }),
        el("button", {
          type: "button", className: "wb-btn", textContent: "Download Mesh .obj",
          onclick: () => { if (lastRes) triggerDownload(`${cur.preset}-mesh.obj`, lastRes.obj, "text/plain"); },
        }),
      ]),
      el("p", {
        className: "muted",
        textContent: "Runs fid-scan-poly::reconstruct_in_memory (PREP -> exact-sign tangent-plane Delaunay FAN -> 2/3-vote manifold STITCH), then verifies 0 non-manifold edges with fid-scan-mesh.",
      }),
    ]);

    panel.append(bar, kpiWrap, el("div", { className: "wb-split" }, [stage, ctrl]), digestP);

    function renderBar() {
      bar.textContent = "";
      for (const p of presets) {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (cur.preset === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => { cur.preset = p.id; renderBar(); runPoly(); },
          })
        );
      }
    }

    function runPoly() {
      const res = callKernel({
        op: "workbench.cloud_mesh",
        params: { preset: cur.preset, grid_h_mm: cur.h, max_gap_mm: cur.g, smoothing: cur.smooth, sharp_edges: cur.sharp },
      });
      if (!res.ok) {
        renderKV(kpiWrap, [["Polygonizer Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      lastRes = r;
      const rep = r.report;
      renderKV(kpiWrap, [
        ["Reconstructed Triangles", `${rep.output_triangles} tris from ${rep.input_points} pts (${res.ms.toFixed(1)} ms)`, "ok"],
        ["Vote Consensus (3v / 2v)", `${rep.kept_three_vote} 3-vote \u00b7 ${rep.kept_two_vote} 2-vote \u00b7 ${rep.rejected_count} rejected`],
        ["Manifold / Boundary Loops", `${rep.nonmanifold_edges} non-manifold \u00b7 ${rep.boundary_loops} boundary loop(s)`, rep.nonmanifold_edges === 0 ? "ok" : "bad"],
        ["Smoothed Vertices / Area", `${rep.moved_vertices} moved \u00b7 ${fmt(rep.surface_area_mm2, 1)} mm\u00b2`],
      ]);
      stageFoot.textContent = `${r.title} \u00b7 Boundary loops highlighted in ruby (outer perimeter + cutout hole)`;
      digestP.textContent = `MeshQuality SHA-256: ${r.quality_digest} \u00b7 fid-scan-poly (D0)`;
      orbit.render();
    }

    renderBar();
    return { run: runPoly, renderCanvas: () => orbit.render() };
  }

  WB.registerTab({ id: "mesh", label: "5. STL/OBJ Mesh Audit", mount: mountMeshTab });
  WB.registerTab({ id: "section", label: "6. Section Slicer + DXF", mount: mountSectionTab });
  WB.registerTab({ id: "edge", label: "7. Trim-Edge & Burr", mount: mountEdgeTab });
  WB.registerTab({ id: "poly", label: "8. Cloud \u2192 Mesh", mount: mountPolyTab });
})();
