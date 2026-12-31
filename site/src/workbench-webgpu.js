/* Metrology Maven Live Workbench — Wave 3 Native WebGPU 3D Viewport & Studio Tab (D-069).
 * Presentation-only 3D renderer (CONSTITUTION C1/C2; never computes values of record):
 *   - Reversed-Z depth (depth32float, clear 0.0, depthCompare "greater") matching fid-render.
 *   - Instanced circular point-splat WGSL pipeline (up to 250,000+ coloured 3D points at 60–120 FPS).
 *   - 3-point linear-RGB Studio GGX microfacet + clearcoat WGSL mesh shader + Z-section clipping.
 *   - Seamless Canvas2D fallback when navigator.gpu or adapter creation is unavailable.
 *   - Registers Tab 44 (#webgpu3d) onto window.MMWorkbench backed by off-thread callKernelAsync.
 * Zero third-party origins; strict style-src 'self' (zero inline style writes).
 */
(function () {
  "use strict";

  const POINT_WGSL = `
struct Uniforms {
  mvp: mat4x4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  screen_clip: vec4<f32>, // width, height, point_px, clip_z
}
@group(0) @binding(0) var<uniform> u: Uniforms;

struct Out {
  @builtin(position) pos: vec4<f32>,
  @location(0) rgb: vec3<f32>,
  @location(1) corner: vec2<f32>,
}

@vertex fn vs(
  @location(0) p: vec3<f32>,
  @location(1) rgb: vec3<f32>,
  @location(2) pt_surf: vec4<f32>,
  @builtin(vertex_index) vid: u32
) -> Out {
  var o: Out;
  o.rgb = rgb;
  var corners = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0)
  );
  let c = corners[vid];
  o.corner = c;
  if (p.z > u.screen_clip.w) {
    o.pos = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    return o;
  }
  var clip = u.mvp * vec4<f32>(p, 1.0);
  let near = u.mvp[3][2];
  if (clip.w <= max(0.05, near)) {
    o.pos = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    return o;
  }
  let px_ndc = (vec2<f32>(u.screen_clip.z) / max(u.screen_clip.xy, vec2<f32>(1.0))) * clip.w;
  clip.x += c.x * px_ndc.x;
  clip.y += c.y * px_ndc.y;
  // Reversed-Z (near=1, far=0): lift downhill billboard corners onto front-facing CAD surface tangent planes
  // (zero lift on back-facing walls) plus small rotation-invariant coplanar epsilon (or Before-stage pull) in pt_surf.w.
  let n_surf = pt_surf.xyz;
  let ndotf = dot(u.forward.xyz, n_surf);
  var tangent_lift: f32 = 0.0;
  if (ndotf < -0.15) {
    let world_r = (u.screen_clip.z / max(u.screen_clip.y, 1.0)) * (clip.w / max(u.right.w, 0.001));
    let world_off = (c.x * world_r) * u.right.xyz + (c.y * world_r) * u.up.xyz;
    let dz = -dot(world_off, n_surf) / ndotf;
    tangent_lift = clamp(-dz, 0.0, world_r * 3.0);
  }
  let pull = max(pt_surf.w, u.forward.w) + tangent_lift;
  let z_eff = max(near, clip.w - pull);
  clip.z = min(clip.w, (near / z_eff) * clip.w);
  o.pos = clip;
  return o;
}

@fragment fn fs(v: Out) -> @location(0) vec4<f32> {
  let r2 = dot(v.corner, v.corner);
  if (r2 > 1.0) { discard; }
  let rim = smoothstep(0.68, 1.0, r2);
  let col = mix(v.rgb, v.rgb * 0.72, rim);
  return vec4<f32>(col, 1.0);
}
`;

  const MESH_WGSL = `
struct Uniforms {
  mvp: mat4x4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  screen_clip: vec4<f32>, // width, height, point_px, clip_z
}
@group(0) @binding(0) var<uniform> u: Uniforms;

struct Out {
  @builtin(position) pos: vec4<f32>,
  @location(0) normal_v: vec3<f32>,
  @location(1) rgb: vec3<f32>,
  @location(2) world_z: f32,
}

@vertex fn vs(
  @location(0) p: vec3<f32>,
  @location(1) n: vec3<f32>,
  @location(2) rgb: vec3<f32>
) -> Out {
  var o: Out;
  o.pos = u.mvp * vec4<f32>(p, 1.0);
  o.normal_v = vec3<f32>(dot(n, u.right.xyz), dot(n, u.up.xyz), -dot(n, u.forward.xyz));
  o.rgb = rgb;
  o.world_z = p.z;
  return o;
}

fn ggx_light(albedo: vec3<f32>, n: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
  let v = vec3<f32>(0.0, 0.0, 1.0);
  let ndotl = max(dot(n, l), 0.0);
  if (ndotl <= 0.0) { return vec3<f32>(0.0); }
  let ndotv = max(n.z, 0.001);
  let h = normalize(v + l);
  let ndoth = max(dot(n, h), 0.0);
  let vdoth = max(dot(v, h), 0.0);
  let metallic = 0.35;
  let a2 = 0.00614656; // (0.28^2)^2
  let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
  let d = a2 / (3.14159265 * denom * denom + 0.00001);
  let gv = ndotl * sqrt(ndotv * ndotv * (1.0 - a2) + a2);
  let gl = ndotv * sqrt(ndotl * ndotl * (1.0 - a2) + a2);
  let vis = 0.5 / max(gv + gl, 0.0001);
  let f0 = mix(vec3<f32>(0.04), albedo, metallic);
  let om = 1.0 - vdoth;
  let om5 = om * om * om * om * om;
  let f = f0 + (vec3<f32>(1.0) - f0) * om5;
  let spec = d * vis * f;
  let diff = (vec3<f32>(1.0) - f) * (1.0 - metallic) * albedo * 0.31830989;
  let ca2 = 0.00038416;
  let cden = ndoth * ndoth * (ca2 - 1.0) + 1.0;
  let cd = ca2 / (3.14159265 * cden * cden + 0.00001);
  let coat = vec3<f32>(0.045 * cd * (0.04 + 0.96 * om5));
  return (diff + spec + coat) * radiance * ndotl;
}

@fragment fn fs(v: Out) -> @location(0) vec4<f32> {
  if (v.world_z > u.screen_clip.w) { discard; }
  let n_raw = normalize(v.normal_v);
  let n = select(n_raw, -n_raw, n_raw.z < 0.0);
  let key = ggx_light(v.rgb, n, normalize(vec3<f32>(0.45, 0.55, 0.70)), vec3<f32>(2.40, 2.38, 2.34));
  let rim = ggx_light(v.rgb, n, normalize(vec3<f32>(-0.65, 0.35, 0.45)), vec3<f32>(0.95, 1.05, 1.25));
  let fill = ggx_light(v.rgb, n, normalize(vec3<f32>(0.0, -0.60, 0.80)), vec3<f32>(0.55, 0.58, 0.65));
  let hemi = mix(vec3<f32>(0.14, 0.15, 0.17), vec3<f32>(0.28, 0.30, 0.33), 0.5 * n.y + 0.5) * v.rgb;
  let hdr = hemi + key + rim + fill;
  let lin = hdr / (vec3<f32>(1.0) + hdr * 0.25);
  // Linear -> sRGB gamma encode for standard swapchain formats.
  let srgb = pow(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
  return vec4<f32>(srgb, 1.0);
}
`;

  const LINE_WGSL = `
struct Uniforms {
  mvp: mat4x4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  screen_clip: vec4<f32>,
}
@group(0) @binding(0) var<uniform> u: Uniforms;

struct Out {
  @builtin(position) pos: vec4<f32>,
  @location(0) rgb: vec3<f32>,
}

@vertex fn vs(@location(0) p: vec3<f32>, @location(1) rgb: vec3<f32>) -> Out {
  var o: Out;
  o.pos = u.mvp * vec4<f32>(p, 1.0);
  o.rgb = rgb;
  return o;
}

@fragment fn fs(v: Out) -> @location(0) vec4<f32> {
  return vec4<f32>(v.rgb, 1.0);
}
`;

  // Perceptual blue -> teal -> amber -> crimson deviation colour ramp (Okabe-Ito/Viridis inspired).
  function deviationColor(t) {
    const u = Math.max(-1, Math.min(1, t));
    if (u < -0.5) {
      const k = (u + 1) * 2;
      return [0.10 + 0.05 * k, 0.24 + 0.36 * k, 0.80 + 0.08 * k];
    }
    if (u < 0) {
      const k = (u + 0.5) * 2;
      return [0.15 + 0.05 * k, 0.60 + 0.16 * k, 0.88 - 0.48 * k];
    }
    if (u < 0.5) {
      const k = u * 2;
      return [0.20 + 0.72 * k, 0.76 - 0.04 * k, 0.40 - 0.28 * k];
    }
    const k = (u - 0.5) * 2;
    return [0.92 - 0.04 * k, 0.72 - 0.56 * k, 0.12 + 0.06 * k];
  }

  function cssColorToRgba(str) {
    if (typeof str !== "string") return [0.96, 0.96, 0.95, 1.0];
    const s = str.trim();
    const rgbm = /^rgba?\(\s*([0-9.]+)\s*,\s*([0-9.]+)\s*,\s*([0-9.]+)/i.exec(s);
    if (rgbm) {
      return [
        Math.max(0, Math.min(255, Number(rgbm[1]))) / 255,
        Math.max(0, Math.min(255, Number(rgbm[2]))) / 255,
        Math.max(0, Math.min(255, Number(rgbm[3]))) / 255,
        1.0,
      ];
    }
    const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(s);
    if (!m) return [0.96, 0.96, 0.95, 1.0];
    let h = m[1];
    if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
    const r = parseInt(h.slice(0, 2), 16) / 255;
    const g = parseInt(h.slice(2, 4), 16) / 255;
    const b = parseInt(h.slice(4, 6), 16) / 255;
    return [r, g, b, 1.0];
  }

  function cross3(a, b) {
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  }
  function dot3(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }
  function norm3(v) {
    const l = Math.hypot(v[0], v[1], v[2]) || 1;
    return [v[0] / l, v[1] / l, v[2] / l];
  }

  // Builds reversed-Z perspective view-projection matrix (column-major Float32Array(16)) + basis.
  function buildCameraUniforms(cam, width, height, clipZ, pointPx, pointPull) {
    const cy = Math.cos(cam.yaw), sy = Math.sin(cam.yaw);
    const cp = Math.cos(cam.pitch), sp = Math.sin(cam.pitch);
    const dist = cam.radius / Math.max(0.25, cam.zoom);
    const eye = [
      cam.target[0] + dist * cp * Math.sin(cam.yaw),
      cam.target[1] - dist * cp * Math.cos(cam.yaw),
      cam.target[2] + dist * sp,
    ];
    const forward = norm3([cam.target[0] - eye[0], cam.target[1] - eye[1], cam.target[2] - eye[2]]);
    let right = cross3(forward, [0, 0, 1]);
    if (Math.hypot(right[0], right[1], right[2]) < 1e-5) right = [cy, sy, 0];
    right = norm3(right);
    const up = cross3(right, forward);

    const aspect = Math.max(0.1, width / Math.max(1, height));
    const f = 1.0 / Math.tan((42 * Math.PI / 180) * 0.5);
    const near = Math.max(0.05, dist * 0.01);
    const ex = -dot3(right, eye);
    const ey = -dot3(up, eye);
    const ez = -dot3(forward, eye);

    // Reversed-Z infinite far plane: clip.z = near, clip.w = z_cam -> ndc.z = near / z_cam in (0, 1].
    const mvp = new Float32Array([
      (f / aspect) * right[0], f * up[0], 0.0, forward[0],
      (f / aspect) * right[1], f * up[1], 0.0, forward[1],
      (f / aspect) * right[2], f * up[2], 0.0, forward[2],
      (f / aspect) * ex,       f * ey,    near, ez,
    ]);

    const pull = Number.isFinite(pointPull) && pointPull > 0 ? pointPull : 0.0;
    const buf = new Float32Array(32);
    buf.set(mvp, 0);
    buf.set([right[0], right[1], right[2], f], 16);
    buf.set([up[0], up[1], up[2], aspect], 20);
    buf.set([forward[0], forward[1], forward[2], pull], 24);
    buf.set([width, height, pointPx, clipZ], 28);
    return { buf, mvp, eye, right, up, forward, near, f, aspect, pointPull: pull };
  }

  // Deterministic depth-tie priority shared across WebGPU (severe drawn first with depthCompare "greater"),
  // Canvas2D & offline HTML (severe drawn last on top), and pickHoverPoint (severe picked first).
  // Non-conforming defects strictly outrank conforming points even at sub-micrometre tolerance boundaries.
  function pointSeverityKey(pt) {
    if (!pt || !pt.valid || !Number.isFinite(pt.devUm)) return -1;
    return (pt.inTol === false ? 1e9 : 0) + Math.abs(pt.devUm);
  }

  function compareSplatPriority(a, b) {
    if (a.zKey !== b.zKey) return b.zKey - a.zKey; // Reversed-Z float32: larger = closer
    const sa = a.sev != null ? a.sev : -1;
    const sb = b.sev != null ? b.sev : -1;
    if (sa !== sb) return sb - sa; // Larger |deviation| dominates on equal depth
    return (a.idx || 0) - (b.idx || 0);
  }

  // Matches POINT_WGSL per-vertex tangent-plane lift and exact 2-triangle reversed-Z depth interpolation across the billboard quad.
  function tangentLiftAt(pt, cw, rectH, pointPx, f, right, up, forward, cxOff, cyOff) {
    if (!pt || !pt.surfNormal) return 0.0;
    const nx = pt.surfNormal[0], ny = pt.surfNormal[1], nz = pt.surfNormal[2];
    const ndotf = forward[0] * nx + forward[1] * ny + forward[2] * nz;
    if (!(ndotf < -0.15)) return 0.0;
    const worldR = (pointPx / Math.max(rectH, 1.0)) * (cw / Math.max(f, 0.001));
    const ox = (cxOff * worldR) * right[0] + (cyOff * worldR) * up[0];
    const oy = (cxOff * worldR) * right[1] + (cyOff * worldR) * up[1];
    const oz = (cxOff * worldR) * right[2] + (cyOff * worldR) * up[2];
    const dz = -(ox * nx + oy * ny + oz * nz) / ndotf;
    return Math.max(0.0, Math.min(worldR * 3.0, -dz));
  }

  function interpolatedSplatDepth(pt, cw, ptPull, near, rectH, pointPx, f, right, up, forward, cxOff, cyOff) {
    const cornerNdcZ = (cx, cy) => {
      const lift = tangentLiftAt(pt, cw, rectH, pointPx, f, right, up, forward, cx, cy);
      const zEff = Math.max(near, cw - (ptPull + lift));
      return Math.min(1.0, near / zEff);
    };
    const zBL = cornerNdcZ(-1.0, -1.0);
    const zTR = cornerNdcZ(1.0, 1.0);
    let ndcZ;
    if (cxOff >= cyOff) {
      // Triangle 0 in POINT_WGSL: (-1,-1), (1,-1), (1,1)
      const zBR = cornerNdcZ(1.0, -1.0);
      ndcZ = ((1.0 - cxOff) * 0.5) * zBL + ((cxOff - cyOff) * 0.5) * zBR + ((1.0 + cyOff) * 0.5) * zTR;
    } else {
      // Triangle 1 in POINT_WGSL: (-1,-1), (1,1), (-1,1)
      const zTL = cornerNdcZ(-1.0, 1.0);
      ndcZ = ((1.0 - cyOff) * 0.5) * zBL + ((cxOff + 1.0) * 0.5) * zTR + ((cyOff - cxOff) * 0.5) * zTL;
    }
    return near / Math.max(1e-12, ndcZ);
  }

  // Small rotation-invariant depth epsilon matching POINT_WGSL @location(2) pt_pull.
  // Minus-material defects in aligned scans are projected onto their owning CAD face along the outward normal,
  // so no large camera pull is needed and thin/rotated sheets never expose opposite walls.
  const MAX_OCCLUSION_TRIS = 50000;

  function scenePointPull(scene) {
    if (scene && Number.isFinite(scene.pointPull) && scene.pointPull >= 0) return scene.pointPull;
    return 0.005;
  }

  function pointPullFor(scene, pt, idx) {
    if (pt && Number.isFinite(pt.pull) && pt.pull >= 0) return pt.pull;
    if (scene && scene.pointPulls && idx != null && idx >= 0 && idx < scene.pointPulls.length) {
      const v = scene.pointPulls[idx];
      if (Number.isFinite(v) && v >= 0) return v;
    }
    return scenePointPull(scene);
  }

  // Exact closest point on triangle (a, b, c) to query point p (Ericson, Real-Time Collision Detection §5.1.5).
  function closestPointOnTri(px, py, pz, ax, ay, az, bx, by, bz, cx, cy, cz) {
    const abx = bx - ax, aby = by - ay, abz = bz - az;
    const acx = cx - ax, acy = cy - ay, acz = cz - az;
    const apx = px - ax, apy = py - ay, apz = pz - az;
    const d1 = abx * apx + aby * apy + abz * apz;
    const d2 = acx * apx + acy * apy + acz * apz;
    if (d1 <= 0 && d2 <= 0) return [ax, ay, az];

    const bpx = px - bx, bpy = py - by, bpz = pz - bz;
    const d3 = abx * bpx + aby * bpy + abz * bpz;
    const d4 = acx * bpx + acy * bpy + acz * bpz;
    if (d3 >= 0 && d4 <= d3) return [bx, by, bz];

    const vc = d1 * d4 - d3 * d2;
    if (vc <= 0 && d1 >= 0 && d3 <= 0) {
      const v = d1 / (d1 - d3);
      return [ax + v * abx, ay + v * aby, az + v * abz];
    }

    const cpx = px - cx, cpy = py - cy, cpz = pz - cz;
    const d5 = abx * cpx + aby * cpy + abz * cpz;
    const d6 = acx * cpx + acy * cpy + acz * cpz;
    if (d6 >= 0 && d5 <= d6) return [cx, cy, cz];

    const vb = d5 * d2 - d1 * d6;
    if (vb <= 0 && d2 >= 0 && d6 <= 0) {
      const w = d2 / (d2 - d6);
      return [ax + w * acx, ay + w * acy, az + w * acz];
    }

    const va = d3 * d6 - d5 * d4;
    if (va <= 0 && (d4 - d3) >= 0 && (d5 - d6) >= 0) {
      const w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
      return [bx + w * (cx - bx), by + w * (cy - by), bz + w * (cz - bz)];
    }

    const denom = 1.0 / (va + vb + vc);
    const v = vb * denom;
    const w = vc * denom;
    return [ax + abx * v + acx * w, ay + aby * v + acy * w, az + abz * v + acz * w];
  }

  // Uniform 3D grid index over CAD triangles for fast O(1)-cell closest-point projection of inward defects.
  function buildTriGrid(verts, triIdx, bboxMin, bboxMax) {
    const nTris = triIdx.length;
    const minX = bboxMin[0], minY = bboxMin[1], minZ = bboxMin[2];
    const spanX = Math.max(1e-6, bboxMax[0] - minX);
    const spanY = Math.max(1e-6, bboxMax[1] - minY);
    const spanZ = Math.max(1e-6, bboxMax[2] - minZ);
    const useGrid = nTris > 64;
    const gN = useGrid ? 16 : 1;
    const cells = useGrid ? new Map() : null;
    const triBounds = new Float64Array(nTris * 6);
    for (let t = 0; t < nTris; t++) {
      const tr = triIdx[t];
      const a = verts[tr[0]], b = verts[tr[1]], c = verts[tr[2]];
      if (!a || !b || !c) continue;
      const x0 = Math.min(a[0], b[0], c[0]), x1 = Math.max(a[0], b[0], c[0]);
      const y0 = Math.min(a[1], b[1], c[1]), y1 = Math.max(a[1], b[1], c[1]);
      const z0 = Math.min(a[2], b[2], c[2]), z1 = Math.max(a[2], b[2], c[2]);
      const bo = t * 6;
      triBounds[bo] = x0; triBounds[bo + 1] = y0; triBounds[bo + 2] = z0;
      triBounds[bo + 3] = x1; triBounds[bo + 4] = y1; triBounds[bo + 5] = z1;
      if (useGrid) {
        const ix0 = Math.max(0, Math.min(gN - 1, Math.floor(((x0 - minX) / spanX) * gN)));
        const ix1 = Math.max(0, Math.min(gN - 1, Math.floor(((x1 - minX) / spanX) * gN)));
        const iy0 = Math.max(0, Math.min(gN - 1, Math.floor(((y0 - minY) / spanY) * gN)));
        const iy1 = Math.max(0, Math.min(gN - 1, Math.floor(((y1 - minY) / spanY) * gN)));
        const iz0 = Math.max(0, Math.min(gN - 1, Math.floor(((z0 - minZ) / spanZ) * gN)));
        const iz1 = Math.max(0, Math.min(gN - 1, Math.floor(((z1 - minZ) / spanZ) * gN)));
        for (let ix = ix0; ix <= ix1; ix++) {
          for (let iy = iy0; iy <= iy1; iy++) {
            for (let iz = iz0; iz <= iz1; iz++) {
              const key = (ix * gN + iy) * gN + iz;
              let bucket = cells.get(key);
              if (!bucket) { bucket = []; cells.set(key, bucket); }
              bucket.push(t);
            }
          }
        }
      }
    }
    const seen = useGrid ? new Int32Array(nTris) : null;
    let stamp = 0;

    return function findClosest(px, py, pz, maxDist) {
      let bestD2 = maxDist * maxDist;
      let bestQ = null;
      let bestTri = -1;
      const checkTri = (t) => {
        const bo = t * 6;
        const dx = px < triBounds[bo] ? triBounds[bo] - px : (px > triBounds[bo + 3] ? px - triBounds[bo + 3] : 0);
        const dy = py < triBounds[bo + 1] ? triBounds[bo + 1] - py : (py > triBounds[bo + 4] ? py - triBounds[bo + 4] : 0);
        const dz = pz < triBounds[bo + 2] ? triBounds[bo + 2] - pz : (pz > triBounds[bo + 5] ? pz - triBounds[bo + 5] : 0);
        if (dx * dx + dy * dy + dz * dz >= bestD2) return;
        const tr = triIdx[t];
        const a = verts[tr[0]], b = verts[tr[1]], c = verts[tr[2]];
        if (!a || !b || !c) return;
        const q = closestPointOnTri(px, py, pz, a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]);
        const qx = q[0] - px, qy = q[1] - py, qz = q[2] - pz;
        const d2 = qx * qx + qy * qy + qz * qz;
        if (d2 < bestD2) {
          bestD2 = d2;
          bestQ = q;
          bestTri = t;
        }
      };
      if (!useGrid) {
        for (let t = 0; t < nTris; t++) checkTri(t);
      } else {
        stamp += 1;
        const ix0 = Math.max(0, Math.min(gN - 1, Math.floor(((px - maxDist - minX) / spanX) * gN)));
        const ix1 = Math.max(0, Math.min(gN - 1, Math.floor(((px + maxDist - minX) / spanX) * gN)));
        const iy0 = Math.max(0, Math.min(gN - 1, Math.floor(((py - maxDist - minY) / spanY) * gN)));
        const iy1 = Math.max(0, Math.min(gN - 1, Math.floor(((py + maxDist - minY) / spanY) * gN)));
        const iz0 = Math.max(0, Math.min(gN - 1, Math.floor(((pz - maxDist - minZ) / spanZ) * gN)));
        const iz1 = Math.max(0, Math.min(gN - 1, Math.floor(((pz + maxDist - minZ) / spanZ) * gN)));
        for (let ix = ix0; ix <= ix1; ix++) {
          for (let iy = iy0; iy <= iy1; iy++) {
            for (let iz = iz0; iz <= iz1; iz++) {
              const bucket = cells.get((ix * gN + iy) * gN + iz);
              if (!bucket) continue;
              for (let k = 0; k < bucket.length; k++) {
                const t = bucket[k];
                if (seen[t] === stamp) continue;
                seen[t] = stamp;
                checkTri(t);
              }
            }
          }
        }
      }
      if (!bestQ) return null;
      const tr = triIdx[bestTri];
      const a = verts[tr[0]], b = verts[tr[1]], c = verts[tr[2]];
      const triNormal = computeTriNormal(a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]);
      return { q: bestQ, dist: Math.sqrt(bestD2), triNormal };
    };
  }

  // Exact forward-depth raycast against unclipped mesh triangles along a ray with dot(rayDir, forward) === 1.
  function raycastMeshForwardDepth(eye, rayDir, near, clipZ, mesh, triCount) {
    const clipZf32 = Math.fround(clipZ);
    const dx = rayDir[0], dy = rayDir[1], dz = rayDir[2];
    let bestT = Infinity;
    for (let tr = 0; tr < triCount; tr++) {
      const o = tr * 27;
      const ax = mesh[o], ay = mesh[o + 1], az = mesh[o + 2];
      const bx = mesh[o + 9], by = mesh[o + 10], bz = mesh[o + 11];
      const cx = mesh[o + 18], cy = mesh[o + 19], cz = mesh[o + 20];
      if (az > clipZf32 && bz > clipZf32 && cz > clipZf32) continue;

      const e1x = bx - ax, e1y = by - ay, e1z = bz - az;
      const e2x = cx - ax, e2y = cy - ay, e2z = cz - az;
      const px = dy * e2z - dz * e2y;
      const py = dz * e2x - dx * e2z;
      const pz = dx * e2y - dy * e2x;
      const det = e1x * px + e1y * py + e1z * pz;
      const detScale = Math.sqrt((e1x * e1x + e1y * e1y + e1z * e1z) * (px * px + py * py + pz * pz));
      if (det === 0 || Math.abs(det) <= 1e-12 * detScale) continue;

      const invDet = 1.0 / det;
      const tx = eye[0] - ax, ty = eye[1] - ay, tz = eye[2] - az;
      const u = (tx * px + ty * py + tz * pz) * invDet;
      if (u < -1e-6 || u > 1.0 + 1e-6) continue;

      const qx = ty * e1z - tz * e1y;
      const qy = tz * e1x - tx * e1z;
      const qz = tx * e1y - ty * e1x;
      const v = (dx * qx + dy * qy + dz * qz) * invDet;
      if (v < -1e-6 || u + v > 1.0 + 1e-6) continue;

      const t = (e2x * qx + e2y * qy + e2z * qz) * invDet;
      if (t >= near && t < bestT) {
        const hitZf32 = (az === bz && bz === cz) ? az : Math.fround((1 - u - v) * az + u * bz + v * cz);
        if (hitZf32 <= clipZf32) bestT = t;
      }
    }
    return bestT;
  }

  function isPointOccludedByMesh(eye, pt, depth, near, clipZ, mesh, triCount, pointPull) {
    const pull = Number.isFinite(pointPull) && pointPull >= 0 ? pointPull : 0.005;
    const tMin = near / depth;
    const tMax = Math.max(tMin, (depth - pull) / depth);
    const clipZf32 = Math.fround(clipZ);
    const dx = pt.x - eye[0], dy = pt.y - eye[1], dz = pt.z - eye[2];

    const sMinX = eye[0] < pt.x ? eye[0] : pt.x;
    const sMaxX = eye[0] > pt.x ? eye[0] : pt.x;
    const sMinY = eye[1] < pt.y ? eye[1] : pt.y;
    const sMaxY = eye[1] > pt.y ? eye[1] : pt.y;
    const sMinZ = eye[2] < pt.z ? eye[2] : pt.z;
    const sMaxZ = eye[2] > pt.z ? eye[2] : pt.z;

    for (let tr = 0; tr < triCount; tr++) {
      const o = tr * 27;
      const ax = mesh[o], ay = mesh[o + 1], az = mesh[o + 2];
      const bx = mesh[o + 9], by = mesh[o + 10], bz = mesh[o + 11];
      const cx = mesh[o + 18], cy = mesh[o + 19], cz = mesh[o + 20];
      if (az > clipZf32 && bz > clipZf32 && cz > clipZf32) continue;
      if ((ax < sMinX && bx < sMinX && cx < sMinX) || (ax > sMaxX && bx > sMaxX && cx > sMaxX)) continue;
      if ((ay < sMinY && by < sMinY && cy < sMinY) || (ay > sMaxY && by > sMaxY && cy > sMaxY)) continue;
      if ((az < sMinZ && bz < sMinZ && cz < sMinZ) || (az > sMaxZ && bz > sMaxZ && cz > sMaxZ)) continue;

      const e1x = bx - ax, e1y = by - ay, e1z = bz - az;
      const e2x = cx - ax, e2y = cy - ay, e2z = cz - az;
      const px = dy * e2z - dz * e2y;
      const py = dz * e2x - dx * e2z;
      const pz = dx * e2y - dy * e2x;
      const det = e1x * px + e1y * py + e1z * pz;
      const detScale = Math.sqrt((e1x * e1x + e1y * e1y + e1z * e1z) * (px * px + py * py + pz * pz));
      if (det === 0 || Math.abs(det) <= 1e-12 * detScale) continue;

      const invDet = 1.0 / det;
      const tx = eye[0] - ax, ty = eye[1] - ay, tz = eye[2] - az;
      const u = (tx * px + ty * py + tz * pz) * invDet;
      if (u < -1e-6 || u > 1.0 + 1e-6) continue;

      const qx = ty * e1z - tz * e1y;
      const qy = tz * e1x - tx * e1z;
      const qz = tx * e1y - ty * e1x;
      const v = (dx * qx + dy * qy + dz * qz) * invDet;
      if (v < -1e-6 || u + v > 1.0 + 1e-6) continue;

      const t = (e2x * qx + e2y * qy + e2z * qz) * invDet;
      if (t >= tMin && t <= tMax) {
        const hitZf32 = (az === bz && bz === cz) ? az : Math.fround((1 - u - v) * az + u * bz + v * cz);
        if (hitZf32 <= clipZf32) return true;
      }
    }
    return false;
  }

  function isWorstCalloutVisible(scene, cam, rectW, rectH, clipZ, pointPx) {
    if (!scene || !scene.worstPoint || !scene.worstPoint.valid || !cam) return false;
    if (!(rectW >= 10) || !(rectH >= 10)) return false;
    const wp = scene.worstPoint;
    const wpx = Math.fround(wp.x), wpy = Math.fround(wp.y), wpz = Math.fround(wp.z);
    const clipZf32 = Math.fround(clipZ);
    if (wpz > clipZf32) return false;
    const px = Number.isFinite(pointPx) && pointPx > 0 ? pointPx : 5.5;
    const { mvp, eye, near } = buildCameraUniforms(cam, rectW, rectH, clipZ, px, 0.0);
    const minDepth = Math.max(0.05, near);
    const cw = mvp[3] * wpx + mvp[7] * wpy + mvp[11] * wpz + mvp[15];
    if (cw <= minDepth) return false;
    const triCount = scene.triCount || 0;
    const mesh = scene.mesh;
    const wpPull = pointPullFor(scene, wp);
    if (triCount > 0 && triCount <= MAX_OCCLUSION_TRIS && mesh && mesh.length >= triCount * 27) {
      if (isPointOccludedByMesh(eye, { x: wpx, y: wpy, z: wpz }, cw, near, clipZ, mesh, triCount, wpPull)) return false;
    }
    // Also hide a non-conforming worst callout if a passing dot sits strictly in front of its center pixel.
    if (!wp.inTol && Array.isArray(scene.hoverPoints) && scene.hoverPoints.length > 1) {
      const cx = mvp[0] * wpx + mvp[4] * wpy + mvp[8] * wpz + mvp[12];
      const cy = mvp[1] * wpx + mvp[5] * wpy + mvp[9] * wpz + mvp[13];
      const wx = (cx / cw * 0.5 + 0.5) * rectW;
      const wy = (0.5 - cy / cw * 0.5) * rectH;
      const splatR = Math.max(1.5, px * 0.5);
      const splatR2 = splatR * splatR;
      const wpZKey = Math.fround(near / Math.max(near, cw - wpPull));
      const hp = scene.hoverPoints;
      for (let i = 0; i < hp.length; i++) {
        const other = hp[i];
        if (other === wp || !other.valid || !other.inTol) continue;
        const opx = Math.fround(other.x), opy = Math.fround(other.y), opz = Math.fround(other.z);
        if (opz > clipZf32) continue;
        const ocw = mvp[3] * opx + mvp[7] * opy + mvp[11] * opz + mvp[15];
        if (ocw <= minDepth) continue;
        const oPull = pointPullFor(scene, other, i);
        const oZKey = Math.fround(near / Math.max(near, ocw - oPull));
        if (oZKey <= wpZKey) continue;
        const ocx = mvp[0] * opx + mvp[4] * opy + mvp[8] * opz + mvp[12];
        const ocy = mvp[1] * opx + mvp[5] * opy + mvp[9] * opz + mvp[13];
        const ox = (ocx / ocw * 0.5 + 0.5) * rectW;
        const oy = (0.5 - ocy / ocw * 0.5) * rectH;
        const d2 = (ox - wx) * (ox - wx) + (oy - wy) * (oy - wy);
        if (d2 <= splatR2) {
          if (triCount > 0 && triCount <= MAX_OCCLUSION_TRIS && mesh && mesh.length >= triCount * 27
              && isPointOccludedByMesh(eye, { x: opx, y: opy, z: opz }, ocw, near, clipZ, mesh, triCount, oPull)) {
            continue;
          }
          return false;
        }
      }
    }
    return true;
  }

  // Depth-aware, mesh-occlusion-tested hover picker with deterministic severity tie-breaking matching rendering.
  // In WebGPU mode (default), direct splat hits test the exact fragment ray (with tangent-plane lift) through cursor pixel (mx, my),
  // retrying center-visible splat hits nearest-first before near-cursor assist; in Canvas2D mode, uses center-ray occlusion.
  function pickHoverPoint(scene, cam, rectW, rectH, clipZ, pointPx, mx, my, opts) {
    if (!scene || !Array.isArray(scene.hoverPoints) || !scene.hoverPoints.length || !cam) return null;
    if (!(rectW >= 10) || !(rectH >= 10)) return null;
    const isCanvas2d = Boolean(opts && opts.mode === "canvas2d");
    const px = Number.isFinite(pointPx) && pointPx > 0 ? pointPx : 5.5;
    const { mvp, eye, right, up, forward, near, f, aspect } = buildCameraUniforms(cam, rectW, rectH, clipZ, px, 0.0);
    const minDepth = Math.max(0.05, near);
    const clipZf32 = Math.fround(clipZ);
    const hp = scene.hoverPoints;
    const splatR = Math.max(1.5, px * 0.5); // Exact rendered circular splat radius (2.75 px at pointPx = 5.5)
    const splatR2 = splatR * splatR;
    const nearR = Math.max(8.0, px * 1.5);  // Tight near-cursor assist (8.25 px at pointPx = 5.5)
    const nearR2 = nearR * nearR;
    const inSplat = [];
    const nearHits = [];
    for (let i = 0; i < hp.length; i++) {
      const pt = hp[i];
      // Project exact Float32 coordinates matching scene.points (used identically by WebGPU vertex buffers and Canvas2D).
      const ptx = Math.fround(pt.x), pty = Math.fround(pt.y), ptz = Math.fround(pt.z);
      if (ptz > clipZf32) continue;
      const cw = mvp[3] * ptx + mvp[7] * pty + mvp[11] * ptz + mvp[15];
      if (cw <= minDepth) continue;
      const cx = mvp[0] * ptx + mvp[4] * pty + mvp[8] * ptz + mvp[12];
      const cy = mvp[1] * ptx + mvp[5] * pty + mvp[9] * ptz + mvp[13];
      const sx = (cx / cw * 0.5 + 0.5) * rectW;
      const sy = (0.5 - cy / cw * 0.5) * rectH;
      const d2 = (sx - mx) * (sx - mx) + (sy - my) * (sy - my);
      if (d2 >= nearR2) continue;
      const ptPull = pointPullFor(scene, pt, i);
      const zEff = Math.max(near, cw - ptPull);
      const zKey = Math.fround(near / zEff);
      const sev = pointSeverityKey(pt);
      const idx = pt.idx != null ? pt.idx : (i + 1);
      const pos = { x: ptx, y: pty, z: ptz };
      if (d2 <= splatR2) {
        const cxOff = (mx - sx) / splatR;
        const cyOff = (sy - my) / splatR;
        const zFrag = isCanvas2d
          ? zEff
          : interpolatedSplatDepth(pt, cw, ptPull, near, rectH, px, f, right, up, forward, cxOff, cyOff);
        const zFragKey = Math.fround(near / Math.max(near, zFrag));
        inSplat.push({ pt, pos, d2, depth: cw, pull: ptPull, zEff, zKey, zFrag, zFragKey, sev, idx });
      } else {
        nearHits.push({ pt, pos, d2, depth: cw, pull: ptPull, zEff, zKey, sev, idx });
      }
    }
    if (!inSplat.length && !nearHits.length) return null;

    const triCount = scene.triCount || 0;
    const mesh = scene.mesh;
    const testOcclusion = triCount > 0 && triCount <= MAX_OCCLUSION_TRIS && mesh && mesh.length >= triCount * 27;

    // 1. Direct hits inside a dot's drawn circular disc.
    if (inSplat.length) {
      if (isCanvas2d) {
        inSplat.sort(compareSplatPriority);
        for (let i = 0; i < inSplat.length; i++) {
          const cand = inSplat[i];
          if (testOcclusion && isPointOccludedByMesh(eye, cand.pos, cand.depth, near, clipZ, mesh, triCount, cand.pull)) {
            continue;
          }
          return cand.pt;
        }
      } else {
        // WebGPU tests fragments along the camera ray through cursor pixel (mx, my), matching POINT_WGSL depth32float reversed-Z.
        inSplat.sort((a, b) => {
          if (a.zFragKey !== b.zFragKey) return b.zFragKey - a.zFragKey;
          if (a.sev !== b.sev) return b.sev - a.sev;
          return a.idx - b.idx;
        });
        let meshDepthAtCursor = Infinity;
        if (testOcclusion) {
          const ndcX = (mx / rectW) * 2.0 - 1.0;
          const ndcY = 1.0 - (my / rectH) * 2.0;
          const rScaleX = (ndcX * aspect) / f;
          const rScaleY = ndcY / f;
          const rayDir = [
            forward[0] + right[0] * rScaleX + up[0] * rScaleY,
            forward[1] + right[1] * rScaleX + up[1] * rScaleY,
            forward[2] + right[2] * rScaleX + up[2] * rScaleY,
          ];
          meshDepthAtCursor = raycastMeshForwardDepth(eye, rayDir, near, clipZ, mesh, triCount);
        }
        const rejected = [];
        for (let i = 0; i < inSplat.length; i++) {
          const cand = inSplat[i];
          if (testOcclusion && meshDepthAtCursor <= cand.zFrag) {
            rejected.push(cand);
            continue;
          }
          return cand.pt;
        }
        // If every splat fragment at pixel (mx, my) was clipped by an edge/bevel, retry center-visible splat hits nearest-first
        // BEFORE falling through to distant near-cursor neighbors (avoids dropping 1-2 px off-center hovers).
        if (rejected.length) {
          rejected.sort((a, b) => {
            if (a.d2 !== b.d2) return a.d2 - b.d2;
            return compareSplatPriority(a, b);
          });
          for (let i = 0; i < rejected.length; i++) {
            const cand = rejected[i];
            if (testOcclusion && isPointOccludedByMesh(eye, cand.pos, cand.depth, near, clipZ, mesh, triCount, cand.pull)) {
              continue;
            }
            return cand.pt;
          }
        }
      }
    }

    // 2. Near-cursor assist (cursor outside any visible dot disc): nearest unoccluded dot in screen space.
    if (nearHits.length) {
      nearHits.sort((a, b) => {
        if (a.d2 !== b.d2) return a.d2 - b.d2;
        return compareSplatPriority(a, b);
      });
      for (let i = 0; i < nearHits.length; i++) {
        const cand = nearHits[i];
        if (testOcclusion && isPointOccludedByMesh(eye, cand.pos, cand.depth, near, clipZ, mesh, triCount, cand.pull)) {
          continue;
        }
        return cand.pt;
      }
    }
    return null;
  }

  // Deterministic PRNG (Mulberry32) so synthetic 100k+ display clouds are reproducible.
  function mulberry32(seed) {
    let a = seed >>> 0;
    return () => {
      a = (a + 0x6D2B79F5) >>> 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  function buildAxesAndGridLines(halfSpan, zFloor) {
    const verts = [];
    const pushLine = (a, b, c) => {
      verts.push(a[0], a[1], a[2], c[0], c[1], c[2], b[0], b[1], b[2], c[0], c[1], c[2]);
    };
    const gridCol = [0.46, 0.50, 0.56];
    const step = halfSpan / 5;
    for (let i = -5; i <= 5; i++) {
      const p = i * step;
      pushLine([-halfSpan, p, zFloor], [halfSpan, p, zFloor], gridCol);
      pushLine([p, -halfSpan, zFloor], [p, halfSpan, zFloor], gridCol);
    }
    const axisLen = halfSpan * 0.45;
    pushLine([0, 0, zFloor], [axisLen, 0, zFloor], [0.88, 0.18, 0.24]); // X ruby
    pushLine([0, 0, zFloor], [0, axisLen, zFloor], [0.14, 0.72, 0.36]); // Y emerald
    pushLine([0, 0, zFloor], [0, 0, zFloor + axisLen], [0.18, 0.46, 0.90]); // Z cobalt
    return new Float32Array(verts);
  }

  function buildSceneGeometry(presetId, pointCount, kernelParams) {
    const rng = mulberry32(20280304);
    const kp = kernelParams || {};
    const dx = (kp.dx || 6) * 0.001;
    const dy = (kp.dy || 3) * 0.001;
    const dr = (kp.dr || 2) * 0.001;
    const saddleAmp = (kp.saddle || 2) * 0.004;

    if (presetId === "bore_cloud") {
      // Aerospace precision bore (R = 12 mm, H = 26 mm) + mounting flange plane.
      const n = Math.max(500, Math.min(250000, pointCount || 25000));
      const pts = new Float32Array(n * 6);
      const R = 12.0;
      const boreN = Math.floor(n * 0.72);
      for (let i = 0; i < n; i++) {
        let x, y, z, devNorm;
        if (i < boreN) {
          const theta = rng() * Math.PI * 2;
          const h = (rng() - 0.5) * 26.0;
          const lobe = 0.22 * Math.cos(3 * theta) + 0.14 * Math.sin(2 * theta + h * 0.12);
          const noise = (rng() - 0.5) * 0.06;
          const radialErr = dr * 120 + lobe + noise;
          const r = R + radialErr;
          x = dx * 80 + r * Math.cos(theta);
          y = dy * 80 + r * Math.sin(theta);
          z = h;
          devNorm = radialErr / 0.45;
        } else {
          // Top datum mounting flange plane around the bore.
          const ang = rng() * Math.PI * 2;
          const rr = R + 1.2 + rng() * 14.0;
          x = rr * Math.cos(ang);
          y = rr * Math.sin(ang);
          const flatErr = saddleAmp * 20 * (Math.cos(2 * ang) * ((rr - R) / 14.0)) + (rng() - 0.5) * 0.04;
          z = 13.0 + flatErr;
          devNorm = flatErr / 0.35;
        }
        const c = deviationColor(devNorm);
        const o = i * 6;
        pts[o] = x; pts[o + 1] = y; pts[o + 2] = z;
        pts[o + 3] = c[0]; pts[o + 4] = c[1]; pts[o + 5] = c[2];
      }
      // Nominal cylinder reference rings + axes.
      const baseLines = Array.from(buildAxesAndGridLines(30, -14));
      for (const zRing of [-13, 0, 13]) {
        const segs = 48;
        for (let s = 0; s < segs; s++) {
          const a0 = (s / segs) * Math.PI * 2;
          const a1 = ((s + 1) / segs) * Math.PI * 2;
          baseLines.push(
            R * Math.cos(a0), R * Math.sin(a0), zRing, 0.22, 0.85, 0.72,
            R * Math.cos(a1), R * Math.sin(a1), zRing, 0.22, 0.85, 0.72
          );
        }
      }
      return {
        points: pts,
        pointCount: n,
        mesh: new Float32Array(0),
        triCount: 0,
        lines: new Float32Array(baseLines),
        target: [0, 0, 0],
        radius: 62,
        zRange: [-14, 15],
      };
    }

    if (presetId === "freeform_saddle") {
      // Machined aerospace freeform saddle & recessed pocket (Studio GGX mesh + scan overlay).
      const gridN = 64;
      const span = 44.0;
      const evalZ = (x, y) => {
        const nx = x / 22, ny = y / 22;
        const r2 = nx * nx + ny * ny;
        const pocket = r2 < 0.28 ? -4.2 * Math.cos((Math.sqrt(r2) / Math.sqrt(0.28)) * Math.PI * 0.5) : 0;
        const saddle = 3.2 * (nx * nx - ny * ny) + 1.1 * Math.sin(nx * 3.1) * Math.cos(ny * 2.6);
        return saddle + pocket;
      };
      const evalDev = (x, y) => {
        const nx = x / 22, ny = y / 22;
        return 0.65 * Math.sin(nx * 4.5 + ny * 2.0) * Math.exp(-0.4 * (nx * nx + ny * ny)) + 0.35 * (nx * ny);
      };
      const verts = [];
      const eps = 0.15;
      const sample = (ix, iy) => {
        const x = (ix / gridN - 0.5) * span;
        const y = (iy / gridN - 0.5) * span;
        const z = evalZ(x, y);
        const dzdx = (evalZ(x + eps, y) - evalZ(x - eps, y)) / (2 * eps);
        const dzdy = (evalZ(x, y + eps) - evalZ(x, y - eps)) / (2 * eps);
        const n = norm3([-dzdx, -dzdy, 1.0]);
        const dev = evalDev(x, y);
        const c = deviationColor(dev);
        return [x, y, z, n[0], n[1], n[2], c[0], c[1], c[2]];
      };
      const grid = [];
      for (let iy = 0; iy <= gridN; iy++) {
        for (let ix = 0; ix <= gridN; ix++) grid.push(sample(ix, iy));
      }
      const stride = gridN + 1;
      for (let iy = 0; iy < gridN; iy++) {
        for (let ix = 0; ix < gridN; ix++) {
          const a = grid[iy * stride + ix];
          const b = grid[iy * stride + ix + 1];
          const c = grid[(iy + 1) * stride + ix + 1];
          const d = grid[(iy + 1) * stride + ix];
          verts.push(...a, ...b, ...c, ...a, ...c, ...d);
        }
      }
      // Sparse CMM probe hits hovering slightly above the freeform surface.
      const nPts = Math.min(8000, Math.max(500, Math.floor((pointCount || 4000) * 0.25)));
      const pts = new Float32Array(nPts * 6);
      for (let i = 0; i < nPts; i++) {
        const x = (rng() - 0.5) * span * 0.94;
        const y = (rng() - 0.5) * span * 0.94;
        const dev = evalDev(x, y);
        const z = evalZ(x, y) + 0.18 + dev * 0.35;
        const c = deviationColor(dev);
        const o = i * 6;
        pts[o] = x; pts[o + 1] = y; pts[o + 2] = z;
        pts[o + 3] = c[0]; pts[o + 4] = c[1]; pts[o + 5] = c[2];
      }
      return {
        points: pts,
        pointCount: nPts,
        mesh: new Float32Array(verts),
        triCount: gridN * gridN * 2,
        lines: buildAxesAndGridLines(28, -9),
        target: [0, 0, 0],
        radius: 66,
        zRange: [-9, 9],
      };
    }

    // Default / multi_datum: CMM assembly (metallic stepped block + calibration sphere + bore cloud).
    const verts = [];
    const pushQuad = (a, b, c, d, n, col) => {
      verts.push(
        ...a, ...n, ...col, ...b, ...n, ...col, ...c, ...n, ...col,
        ...a, ...n, ...col, ...c, ...n, ...col, ...d, ...n, ...col
      );
    };
    const steel = [0.64, 0.68, 0.74];
    const brass = [0.80, 0.66, 0.36];
    // Base block [-22..22, -16..16, -6..0]
    pushQuad([-22, -16, 0], [22, -16, 0], [22, 16, 0], [-22, 16, 0], [0, 0, 1], steel);
    pushQuad([-22, -16, -6], [22, -16, -6], [22, -16, 0], [-22, -16, 0], [0, -1, 0], steel);
    pushQuad([22, -16, -6], [22, 16, -6], [22, 16, 0], [22, -16, 0], [1, 0, 0], steel);
    pushQuad([22, 16, -6], [-22, 16, -6], [-22, 16, 0], [22, 16, 0], [0, 1, 0], steel);
    pushQuad([-22, 16, -6], [-22, -16, -6], [-22, -16, 0], [-22, 16, 0], [-1, 0, 0], steel);
    // Calibration sphere (centre [11, 0, 8], radius 6.5 mm)
    const uSeg = 28, vSeg = 18, sr = 6.5, sc = [11, 0, 8];
    const spPt = (iu, iv) => {
      const th = (iu / uSeg) * Math.PI * 2;
      const ph = (iv / vSeg) * Math.PI;
      const nx = Math.sin(ph) * Math.cos(th), ny = Math.sin(ph) * Math.sin(th), nz = Math.cos(ph);
      return [sc[0] + sr * nx, sc[1] + sr * ny, sc[2] + sr * nz, nx, ny, nz];
    };
    for (let iv = 0; iv < vSeg; iv++) {
      for (let iu = 0; iu < uSeg; iu++) {
        const a = spPt(iu, iv), b = spPt(iu + 1, iv), c = spPt(iu + 1, iv + 1), d = spPt(iu, iv + 1);
        verts.push(
          ...a, ...brass, ...b, ...brass, ...c, ...brass,
          ...a, ...brass, ...c, ...brass, ...d, ...brass
        );
      }
    }
    const n = Math.max(1000, Math.min(250000, pointCount || 15000));
    const pts = new Float32Array(n * 6);
    for (let i = 0; i < n; i++) {
      const th = rng() * Math.PI * 2;
      const z = rng() * 14.0;
      const dev = 0.25 * Math.sin(4 * th) + (rng() - 0.5) * 0.05;
      const r = 7.5 + dev;
      const c = deviationColor(dev / 0.35);
      const o = i * 6;
      pts[o] = -10 + r * Math.cos(th); pts[o + 1] = r * Math.sin(th); pts[o + 2] = z;
      pts[o + 3] = c[0]; pts[o + 4] = c[1]; pts[o + 5] = c[2];
    }
    return {
      points: pts,
      pointCount: n,
      mesh: new Float32Array(verts),
      triCount: Math.floor(verts.length / 27),
      lines: buildAxesAndGridLines(28, -6.2),
      target: [0, 0, 3],
      radius: 68,
      zRange: [-7, 16],
    };
  }

  async function probeWebGpu() {
    if (typeof navigator === "undefined" || !navigator.gpu) {
      return { supported: false, backend: "canvas2d", adapterName: "Canvas2D fallback (no navigator.gpu)" };
    }
    try {
      const adapter = await navigator.gpu.requestAdapter({ powerPreference: "high-performance" });
      if (!adapter) {
        return { supported: false, backend: "canvas2d", adapterName: "Canvas2D fallback (no GPU adapter)" };
      }
      const info = adapter.info || (typeof adapter.requestAdapterInfo === "function" ? await adapter.requestAdapterInfo().catch(() => null) : null);
      const label = (info && (info.description || info.device || info.architecture || info.vendor)) || "WebGPU Adapter";
      return { supported: true, backend: "webgpu", adapterName: String(label), adapter };
    } catch (_) {
      return { supported: false, backend: "canvas2d", adapterName: "Canvas2D fallback (adapter unavailable)" };
    }
  }

  class WebGpuViewport {
    constructor(canvas, opts) {
      this.canvas = canvas;
      this.opts = opts || {};
      this.hudCanvas = this.opts.hudCanvas || null;
      this.backend = "pending";
      this.adapterName = "Probing GPU…";
      this.device = null;
      this.context = null;
      this.format = null;
      this.depthTex = null;
      this.depthSize = [0, 0];
      this.pointPipe = null;
      this.meshPipe = null;
      this.linePipe = null;
      this.uniformBuf = null;
      this.bindGroup = null;
      this.pointBuf = null;
      this.pointPullBuf = null;
      this.meshBuf = null;
      this.lineBuf = null;
      this.scene = null;
      this.focusedPoint = null;
      this.clipZ = 1000.0;
      this.pointPx = 5.5;
      this.lastFrameMs = 0;
      this.rafId = null;
      this.cam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: 64, target: [0, 0, 0] };
      this.dragging = false;
      this.zooming = false;
      this._zoomTimer = null;
      this.panning = false;
      this.lastX = 0;
      this.lastY = 0;
      this._ctrlAbort = null;
      this._ro = null;
      this._webgpuBound = false;
      this._hoverRaf = null;
      this._hoverPending = null;
      this._bindControls();
      if (typeof window !== "undefined" && window.MMWorkbench && typeof window.MMWorkbench.registerCanvasInstance === "function") {
        window.MMWorkbench.registerCanvasInstance(this);
      }
    }

    _bindControls() {
      if (this._ctrlAbort) this._ctrlAbort.abort();
      if (this._ro) {
        this._ro.disconnect();
        this._ro = null;
      }
      const ac = typeof AbortController !== "undefined" ? new AbortController() : null;
      this._ctrlAbort = ac;
      const sig = ac ? { signal: ac.signal } : undefined;
      const wheelOpts = ac ? { passive: false, signal: ac.signal } : { passive: false };
      const c = this.canvas;
      c.setAttribute("tabindex", "0");
      c.addEventListener("pointerdown", (ev) => {
        if (this._hoverRaf != null && typeof cancelAnimationFrame === "function") {
          cancelAnimationFrame(this._hoverRaf);
          this._hoverRaf = null;
        }
        this._hoverPending = null;
        this.dragging = true;
        this.panning = ev.shiftKey || ev.button === 2;
        this.lastX = ev.clientX;
        this.lastY = ev.clientY;
        if (c.setPointerCapture) c.setPointerCapture(ev.pointerId);
      }, sig);
      c.addEventListener("contextmenu", (ev) => ev.preventDefault(), sig);
      c.addEventListener("pointermove", (ev) => {
        if (!this.dragging) {
          this._scheduleHover(ev);
          return;
        }
        const dx = ev.clientX - this.lastX;
        const dy = ev.clientY - this.lastY;
        this.lastX = ev.clientX;
        this.lastY = ev.clientY;
        if (this.panning) {
          const step = (this.cam.radius / Math.max(0.25, this.cam.zoom)) * 0.0022;
          const cy = Math.cos(this.cam.yaw), sy = Math.sin(this.cam.yaw);
          this.cam.target[0] -= dx * cy * step;
          this.cam.target[1] -= dx * sy * step;
          this.cam.target[2] += dy * step;
        } else {
          this.cam.yaw += dx * 0.0085;
          this.cam.pitch = Math.max(-1.48, Math.min(1.48, this.cam.pitch + dy * 0.0085));
        }
        this.requestRender();
      }, sig);
      c.addEventListener("pointerleave", () => {
        if (this._hoverRaf != null && typeof cancelAnimationFrame === "function") {
          cancelAnimationFrame(this._hoverRaf);
          this._hoverRaf = null;
        }
        this._hoverPending = null;
        if (this.opts.onHover) this.opts.onHover(null);
      }, sig);
      c.addEventListener("dblclick", () => {
        this.setPreset("iso");
      }, sig);
      const stop = () => {
        const wasDrag = this.dragging;
        this.dragging = false;
        this.panning = false;
        if (wasDrag && this.backend !== "webgpu") this.requestRender();
      };
      c.addEventListener("pointerup", stop, sig);
      c.addEventListener("pointercancel", stop, sig);
      c.addEventListener("wheel", (ev) => {
        ev.preventDefault();
        this.cam.zoom = Math.max(0.35, Math.min(5.0, this.cam.zoom * (ev.deltaY < 0 ? 1.12 : 0.89)));
        if (this.backend !== "webgpu") {
          this.zooming = true;
          if (this._zoomTimer != null) clearTimeout(this._zoomTimer);
          this._zoomTimer = setTimeout(() => {
            this._zoomTimer = null;
            this.zooming = false;
            this.requestRender();
          }, 140);
        }
        this.requestRender();
      }, wheelOpts);
      c.addEventListener("keydown", (ev) => {
        if (ev.key === "ArrowLeft") { this.cam.yaw -= 0.12; ev.preventDefault(); }
        else if (ev.key === "ArrowRight") { this.cam.yaw += 0.12; ev.preventDefault(); }
        else if (ev.key === "ArrowUp") { this.cam.pitch = Math.min(1.48, this.cam.pitch + 0.10); ev.preventDefault(); }
        else if (ev.key === "ArrowDown") { this.cam.pitch = Math.max(-1.48, this.cam.pitch - 0.10); ev.preventDefault(); }
        else if (ev.key === "+" || ev.key === "=") { this.cam.zoom = Math.min(5.0, this.cam.zoom * 1.15); ev.preventDefault(); }
        else if (ev.key === "-") { this.cam.zoom = Math.max(0.35, this.cam.zoom * 0.87); ev.preventDefault(); }
        else if (ev.key === "r" || ev.key === "R") { this.setPreset("iso"); ev.preventDefault(); }
        else if (ev.key === "1") { this.setPreset("iso"); ev.preventDefault(); }
        else if (ev.key === "2") { this.setPreset("top"); ev.preventDefault(); }
        else if (ev.key === "3") { this.setPreset("front"); ev.preventDefault(); }
        else if (ev.key === "4") { this.setPreset("side"); ev.preventDefault(); }
        else return;
        this.requestRender();
      }, sig);
      if (typeof ResizeObserver !== "undefined") {
        this._ro = new ResizeObserver(() => this.requestRender());
        this._ro.observe(c);
      } else if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
        window.addEventListener("resize", () => this.requestRender(), sig);
      }
    }

    _replaceCanvasFor2dFallback() {
      if (!this._webgpuBound) return;
      this._webgpuBound = false;
      if (typeof document === "undefined" || !this.canvas || !this.canvas.parentNode) return;
      const fresh = document.createElement("canvas");
      fresh.className = this.canvas.className;
      const aria = this.canvas.getAttribute("aria-label");
      if (aria) fresh.setAttribute("aria-label", aria);
      this.canvas.parentNode.replaceChild(fresh, this.canvas);
      this.canvas = fresh;
      this._bindControls();
    }

    async init() {
      const info = await probeWebGpu();
      if (!info.supported || !info.adapter) {
        this.backend = "canvas2d";
        this.adapterName = info.adapterName;
        if (this.opts.onStatus) this.opts.onStatus(this.backend, this.adapterName);
        this.requestRender();
        return this.backend;
      }
      try {
        const device = await info.adapter.requestDevice();
        const context = this.canvas.getContext("webgpu");
        if (!context) throw new Error("webgpu context unavailable");
        this._webgpuBound = true;
        const format = navigator.gpu.getPreferredCanvasFormat();
        const usage = (typeof GPUTextureUsage !== "undefined")
          ? (GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC)
          : undefined;
        context.configure(usage ? { device, format, alphaMode: "opaque", usage } : { device, format, alphaMode: "opaque" });
        this.device = device;
        this.context = context;
        this.format = format;
        this.backend = "webgpu";
        this.adapterName = info.adapterName;

        const bgl = device.createBindGroupLayout({
          entries: [{ binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: { type: "uniform" } }],
        });
        const layout = device.createPipelineLayout({ bindGroupLayouts: [bgl] });
        this.uniformBuf = device.createBuffer({
          size: 128,
          usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
        });
        this.bindGroup = device.createBindGroup({
          layout: bgl,
          entries: [{ binding: 0, resource: { buffer: this.uniformBuf } }],
        });

        const depthStencil = { format: "depth32float", depthWriteEnabled: true, depthCompare: "greater" };
        const ptMod = device.createShaderModule({ code: POINT_WGSL });
        this.pointPipe = device.createRenderPipeline({
          layout,
          vertex: {
            module: ptMod,
            entryPoint: "vs",
            buffers: [
              {
                arrayStride: 24,
                stepMode: "instance",
                attributes: [
                  { shaderLocation: 0, offset: 0, format: "float32x3" },
                  { shaderLocation: 1, offset: 12, format: "float32x3" },
                ],
              },
              {
                arrayStride: 16,
                stepMode: "instance",
                attributes: [
                  { shaderLocation: 2, offset: 0, format: "float32x4" },
                ],
              },
            ],
          },
          fragment: { module: ptMod, entryPoint: "fs", targets: [{ format }] },
          primitive: { topology: "triangle-list" },
          depthStencil,
        });

        const meshMod = device.createShaderModule({ code: MESH_WGSL });
        this.meshPipe = device.createRenderPipeline({
          layout,
          vertex: {
            module: meshMod,
            entryPoint: "vs",
            buffers: [{
              arrayStride: 36,
              stepMode: "vertex",
              attributes: [
                { shaderLocation: 0, offset: 0, format: "float32x3" },
                { shaderLocation: 1, offset: 12, format: "float32x3" },
                { shaderLocation: 2, offset: 24, format: "float32x3" },
              ],
            }],
          },
          fragment: { module: meshMod, entryPoint: "fs", targets: [{ format }] },
          primitive: { topology: "triangle-list", cullMode: "none" },
          depthStencil,
        });

        const lineMod = device.createShaderModule({ code: LINE_WGSL });
        this.linePipe = device.createRenderPipeline({
          layout,
          vertex: {
            module: lineMod,
            entryPoint: "vs",
            buffers: [{
              arrayStride: 24,
              stepMode: "vertex",
              attributes: [
                { shaderLocation: 0, offset: 0, format: "float32x3" },
                { shaderLocation: 1, offset: 12, format: "float32x3" },
              ],
            }],
          },
          fragment: { module: lineMod, entryPoint: "fs", targets: [{ format }] },
          primitive: { topology: "line-list" },
          depthStencil,
        });

        // Graceful device-loss recovery -> switch cleanly to Canvas2D without losing state.
        device.lost.then(() => {
          this.device = null;
          this.context = null;
          this.backend = "canvas2d";
          this.adapterName = "Canvas2D fallback (GPU device lost)";
          this._replaceCanvasFor2dFallback();
          if (this.opts.onStatus) this.opts.onStatus(this.backend, this.adapterName);
          this.requestRender();
        });

        if (this.scene) this._uploadSceneGpu();
      } catch (_) {
        this.device = null;
        this.context = null;
        this.backend = "canvas2d";
        this.adapterName = "Canvas2D fallback (WebGPU init declined)";
        this._replaceCanvasFor2dFallback();
      }
      if (this.opts.onStatus) this.opts.onStatus(this.backend, this.adapterName);
      this.requestRender();
      return this.backend;
    }

    _scheduleHover(ev) {
      if (!this.opts.onHover || !this.scene || !this.scene.hoverPoints || !this.scene.hoverPoints.length) return;
      this._hoverPending = { clientX: ev.clientX, clientY: ev.clientY };
      if (typeof requestAnimationFrame !== "function") {
        this._handleHover(this._hoverPending);
        this._hoverPending = null;
        return;
      }
      if (this._hoverRaf != null) return;
      this._hoverRaf = requestAnimationFrame(() => {
        this._hoverRaf = null;
        const pending = this._hoverPending;
        this._hoverPending = null;
        if (pending && !this.dragging) this._handleHover(pending);
      });
    }

    _handleHover(ev) {
      if (!this.opts.onHover || !this.scene || !this.scene.hoverPoints || !this.scene.hoverPoints.length) return;
      const rect = this.canvas.getBoundingClientRect ? this.canvas.getBoundingClientRect() : null;
      if (!rect || rect.width < 10 || rect.height < 10) return;
      const mx = ev.clientX - rect.left;
      const my = ev.clientY - rect.top;
      const mode = this.backend === "webgpu" ? "webgpu" : "canvas2d";
      const best = pickHoverPoint(this.scene, this.cam, rect.width, rect.height, this.clipZ, this.pointPx, mx, my, { mode });
      this.opts.onHover(best);
    }

    zoomBy(factor) {
      this.cam.zoom = Math.max(0.35, Math.min(6.0, this.cam.zoom * factor));
      this.requestRender();
    }

    panBy(dxPx, dyPx) {
      const step = (this.cam.radius / Math.max(0.25, this.cam.zoom)) * 0.004;
      const cy = Math.cos(this.cam.yaw), sy = Math.sin(this.cam.yaw);
      this.cam.target[0] -= dxPx * cy * step;
      this.cam.target[1] -= dxPx * sy * step;
      this.cam.target[2] += dyPx * step;
      this.requestRender();
    }

    setScene(scene, opts) {
      this.focusedPoint = null;
      if (!scene) {
        this.scene = null;
        if (this.hudCanvas) {
          const hctx = this.hudCanvas.getContext("2d");
          if (hctx) hctx.clearRect(0, 0, this.hudCanvas.width, this.hudCanvas.height);
        }
        if (this.backend === "canvas2d") {
          const cctx = this.canvas.getContext("2d");
          if (cctx) cctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
        }
        return;
      }
      const preserve = Boolean(opts && opts.preserveView && this.scene);
      this.scene = scene;
      if (!preserve) {
        this.cam.target = scene.target.slice();
        this.cam.radius = scene.radius;
        this.clipZ = scene.zRange[1] + 2.0;
      }
      if (this.backend === "webgpu" && this.device) this._uploadSceneGpu();
      this.requestRender();
    }

    setClipZ(z) {
      this.clipZ = z;
      this.requestRender();
    }

    setPointSize(px) {
      this.pointPx = Math.max(1.5, Math.min(10.0, px));
      this.requestRender();
    }

    setPreset(name) {
      this.focusedPoint = null;
      if (this.scene) this.cam.target = this.scene.target.slice();
      if (name === "iso") { this.cam.yaw = -0.68; this.cam.pitch = 0.48; this.cam.zoom = 1.0; }
      else if (name === "top") { this.cam.yaw = 0.0; this.cam.pitch = 1.47; this.cam.zoom = 1.05; }
      else if (name === "front") { this.cam.yaw = 0.0; this.cam.pitch = 0.03; this.cam.zoom = 1.05; }
      else if (name === "side") { this.cam.yaw = -1.57; this.cam.pitch = 0.03; this.cam.zoom = 1.05; }
      if (this.opts.onPreset) this.opts.onPreset(name);
      this.requestRender();
    }

    _uploadSceneGpu() {
      const d = this.device;
      if (!d || !this.scene) return;
      const makeBuf = (arr) => {
        if (!arr || arr.byteLength === 0) return null;
        const size = Math.max(16, (arr.byteLength + 3) & ~3);
        const b = d.createBuffer({ size, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
        d.queue.writeBuffer(b, 0, arr);
        return b;
      };
      if (this.pointBuf) this.pointBuf.destroy();
      if (this.pointPullBuf) this.pointPullBuf.destroy();
      if (this.meshBuf) this.meshBuf.destroy();
      if (this.lineBuf) this.lineBuf.destroy();
      if (this.scene.pointCount > 0) {
        const nPts = this.scene.pointCount;
        const hp = Array.isArray(this.scene.hoverPoints) ? this.scene.hoverPoints : null;
        // Sort GPU instances severe-first so under WebGPU depthCompare "greater" equal-depth defects always win!
        const order = new Array(nPts);
        for (let i = 0; i < nPts; i++) order[i] = i;
        if (hp && hp.length === nPts) {
          order.sort((ia, ib) => {
            const sa = pointSeverityKey(hp[ia]);
            const sb = pointSeverityKey(hp[ib]);
            if (sa !== sb) return sb - sa;
            return (hp[ia].idx || ia + 1) - (hp[ib].idx || ib + 1);
          });
        }
        const sortedPts = new Float32Array(nPts * 6);
        const surfArr = new Float32Array(nPts * 4);
        const srcPts = this.scene.points;
        const srcNormals = this.scene.pointNormals;
        for (let k = 0; k < nPts; k++) {
          const i = order[k];
          const si = i * 6, dk = k * 6;
          sortedPts[dk] = srcPts[si]; sortedPts[dk + 1] = srcPts[si + 1]; sortedPts[dk + 2] = srcPts[si + 2];
          sortedPts[dk + 3] = srcPts[si + 3]; sortedPts[dk + 4] = srcPts[si + 4]; sortedPts[dk + 5] = srcPts[si + 5];
          const sk = k * 4;
          if (srcNormals && i * 3 + 2 < srcNormals.length) {
            surfArr[sk] = srcNormals[i * 3]; surfArr[sk + 1] = srcNormals[i * 3 + 1]; surfArr[sk + 2] = srcNormals[i * 3 + 2];
          }
          surfArr[sk + 3] = pointPullFor(this.scene, hp ? hp[i] : null, i);
        }
        this.pointBuf = makeBuf(sortedPts);
        this.pointPullBuf = makeBuf(surfArr);
      } else {
        this.pointBuf = null;
        this.pointPullBuf = null;
      }
      this.meshBuf = makeBuf(this.scene.mesh);
      this.lineBuf = makeBuf(this.scene.lines);
    }

    requestRender() {
      if (this.rafId != null) return;
      const sched = typeof requestAnimationFrame === "function" ? requestAnimationFrame : (fn) => setTimeout(fn, 16);
      this.rafId = sched(() => {
        this.rafId = null;
        this.render();
      });
    }

    render() {
      if (!this.scene || this.backend === "pending") return;
      const t0 = typeof performance !== "undefined" ? performance.now() : Date.now();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const rect = this.canvas.getBoundingClientRect ? this.canvas.getBoundingClientRect() : { width: 640, height: 420 };
      const cssW = Math.max(280, Math.round(rect.width || 640));
      const cssH = Math.max(260, Math.round(rect.height || 420));
      const w = Math.round(cssW * dpr);
      const h = Math.round(cssH * dpr);
      if (this.canvas.width !== w || this.canvas.height !== h) {
        this.canvas.width = w;
        this.canvas.height = h;
      }
      const theme = (window.MMWorkbench && window.MMWorkbench.getThemeColors)
        ? window.MMWorkbench.getThemeColors()
        : { paper: "#f6f5f0", ink: "#12151a", rule: "#d0d4dc" };

      if (this.backend === "webgpu" && this.device && this.context) {
        this._renderWebGpu(w, h, dpr, theme);
        this._renderCalloutOverlay(cssW, cssH, dpr);
      } else {
        this._renderCanvas2d(cssW, cssH, dpr, theme);
        this._renderCalloutOverlay(cssW, cssH, dpr);
      }
      this.lastFrameMs = (typeof performance !== "undefined" ? performance.now() : Date.now()) - t0;
      if (this.opts.onFrame) this.opts.onFrame(this.lastFrameMs);
    }

    _drawCalloutsOnCtx(ctx, cssW, cssH) {
      if (!this.scene) return;
      const pull = scenePointPull(this.scene);
      const { mvp, eye, near } = buildCameraUniforms(this.cam, cssW, cssH, this.clipZ, this.pointPx, pull);
      const minDepth = Math.max(0.05, near);
      const clipZf32 = Math.fround(this.clipZ);
      const proj = (x, y, z) => {
        const cx = mvp[0] * x + mvp[4] * y + mvp[8] * z + mvp[12];
        const cy = mvp[1] * x + mvp[5] * y + mvp[9] * z + mvp[13];
        const cw = mvp[3] * x + mvp[7] * y + mvp[11] * z + mvp[15];
        if (cw <= minDepth) return null;
        return [(cx / cw * 0.5 + 0.5) * cssW, (0.5 - cy / cw * 0.5) * cssH, cw];
      };
      const drawTag = (baseP, tipP, tag, accent) => {
        ctx.strokeStyle = accent;
        ctx.lineWidth = 2.0;
        ctx.beginPath();
        ctx.moveTo(baseP[0], baseP[1]);
        ctx.lineTo(tipP[0], tipP[1]);
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(baseP[0], baseP[1], 6.5, 0, Math.PI * 2);
        ctx.stroke();
        ctx.font = "700 11.5px ui-monospace, Consolas, monospace";
        const tw = ctx.measureText(tag).width;
        const bx = Math.max(12, Math.min(cssW - tw - 26, tipP[0] + 8));
        const by = Math.max(12, Math.min(cssH - 32, tipP[1] - 12));
        ctx.fillStyle = "rgba(15,20,28,0.92)";
        ctx.fillRect(bx, by, tw + 14, 22);
        ctx.strokeStyle = accent;
        ctx.lineWidth = 1.4;
        ctx.strokeRect(bx, by, tw + 14, 22);
        ctx.fillStyle = "#f8fafc";
        ctx.fillText(tag, bx + 7, by + 15);
      };
      if (this.scene.axisCallout && this.scene.axisCallout.z <= this.clipZ) {
        const ac = this.scene.axisCallout;
        const baseP = proj(ac.x, ac.y, ac.z);
        const tipP = proj(ac.x, ac.y, ac.z + (ac.pinH || 6));
        if (baseP && tipP) {
          drawTag(baseP, tipP, ac.label, ac.bad ? "#f43f5e" : "#10b981");
        }
        return;
      }
      const fp = this.focusedPoint && this.focusedPoint.valid && Math.fround(this.focusedPoint.z) <= clipZf32
        ? this.focusedPoint
        : null;
      if (!fp && this.scene.worstPoint && this.scene.worstPoint.valid && Math.fround(this.scene.worstPoint.z) <= clipZf32) {
        const wp = this.scene.worstPoint;
        if (isWorstCalloutVisible(this.scene, this.cam, cssW, cssH, this.clipZ, this.pointPx)) {
          const pinH = this.scene.worstPinHeight || Math.max(3.0, (this.scene.radius || 40) * 0.06);
          const baseP = proj(wp.x, wp.y, wp.z);
          const tipP = proj(wp.x, wp.y, wp.z + pinH);
          if (baseP && tipP) {
            const sgn = wp.devMm >= 0 ? "+" : "";
            drawTag(baseP, tipP, `Worst ${sgn}${wp.devMm.toFixed(3)} mm`, !wp.inTol ? "#f43f5e" : "#10b981");
          }
        }
      }
      if (fp) {
        const pinH = this.scene.worstPinHeight || Math.max(3.0, (this.scene.radius || 40) * 0.06);
        const n = Array.isArray(fp.surfNormal) && fp.surfNormal.length === 3 ? fp.surfNormal : [0, 0, 1];
        const baseP = proj(fp.x, fp.y, fp.z);
        const tipP = proj(fp.x + n[0] * pinH, fp.y + n[1] * pinH, fp.z + n[2] * pinH);
        if (baseP && tipP) {
          const themeAcc = (typeof window !== "undefined" && window.MMWorkbench && window.MMWorkbench.getThemeColors)
            ? (window.MMWorkbench.getThemeColors().accent || "#befa65")
            : "#befa65";
          const statusCol = !fp.inTol ? "#f43f5e" : "#10b981";
          // High-visibility focus reticle around selected defect/point
          ctx.strokeStyle = themeAcc;
          ctx.lineWidth = 2.4;
          ctx.beginPath();
          ctx.arc(baseP[0], baseP[1], 11.0, 0, Math.PI * 2);
          ctx.stroke();
          ctx.beginPath();
          ctx.moveTo(baseP[0] - 15, baseP[1]); ctx.lineTo(baseP[0] - 9, baseP[1]);
          ctx.moveTo(baseP[0] + 9, baseP[1]); ctx.lineTo(baseP[0] + 15, baseP[1]);
          ctx.moveTo(baseP[0], baseP[1] - 15); ctx.lineTo(baseP[0], baseP[1] - 9);
          ctx.moveTo(baseP[0], baseP[1] + 9); ctx.lineTo(baseP[0], baseP[1] + 15);
          ctx.stroke();
          const sgn = fp.devMm >= 0 ? "+" : "";
          const prefix = fp === this.scene.worstPoint ? `Worst #${fp.idx}` : `Defect #${fp.idx}`;
          drawTag(baseP, tipP, `${prefix} ${sgn}${fp.devMm.toFixed(4)} mm`, statusCol);
        }
      }
    }

    _renderCalloutOverlay(cssW, cssH, dpr) {
      if (!this.hudCanvas) return;
      const w = Math.round(cssW * dpr);
      const h = Math.round(cssH * dpr);
      if (this.hudCanvas.width !== w || this.hudCanvas.height !== h) {
        this.hudCanvas.width = w;
        this.hudCanvas.height = h;
      }
      const ctx = this.hudCanvas.getContext("2d");
      if (!ctx) return;
      ctx.save();
      ctx.clearRect(0, 0, w, h);
      ctx.scale(dpr, dpr);
      this._drawCalloutsOnCtx(ctx, cssW, cssH);
      ctx.restore();
    }

    _renderWebGpu(w, h, dpr, theme) {
      const d = this.device;
      if (!this.depthTex || this.depthSize[0] !== w || this.depthSize[1] !== h) {
        if (this.depthTex) this.depthTex.destroy();
        this.depthTex = d.createTexture({
          size: [w, h],
          format: "depth32float",
          usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        this.depthSize = [w, h];
      }
      const { buf } = buildCameraUniforms(this.cam, w, h, this.clipZ, this.pointPx * dpr, 0.0);
      d.queue.writeBuffer(this.uniformBuf, 0, buf);
      const bg = cssColorToRgba(theme.viewport || theme.paper);
      const enc = d.createCommandEncoder();
      const pass = enc.beginRenderPass({
        colorAttachments: [{
          view: this.context.getCurrentTexture().createView(),
          loadOp: "clear",
          storeOp: "store",
          clearValue: { r: bg[0], g: bg[1], b: bg[2], a: 1.0 },
        }],
        depthStencilAttachment: {
          view: this.depthTex.createView(),
          depthLoadOp: "clear",
          depthStoreOp: "store",
          depthClearValue: 0.0, // Reversed-Z far = 0.0
        },
      });
      pass.setBindGroup(0, this.bindGroup);
      if (this.lineBuf && this.scene.lines.length >= 12) {
        pass.setPipeline(this.linePipe);
        pass.setVertexBuffer(0, this.lineBuf);
        pass.draw(this.scene.lines.length / 6);
      }
      if (this.meshBuf && this.scene.triCount > 0) {
        pass.setPipeline(this.meshPipe);
        pass.setVertexBuffer(0, this.meshBuf);
        pass.draw(this.scene.triCount * 3);
      }
      if (this.pointBuf && this.pointPullBuf && this.scene.pointCount > 0) {
        pass.setPipeline(this.pointPipe);
        pass.setVertexBuffer(0, this.pointBuf);
        pass.setVertexBuffer(1, this.pointPullBuf);
        pass.draw(6, this.scene.pointCount);
      }
      pass.end();
      d.queue.submit([enc.finish()]);
    }

    _renderCanvas2d(cssW, cssH, dpr, theme) {
      const ctx = this.canvas.getContext("2d");
      if (!ctx) return;
      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.fillStyle = theme.viewport || theme.paper;
      ctx.fillRect(0, 0, cssW, cssH);

      const pull = scenePointPull(this.scene);
      const { mvp, eye, near } = buildCameraUniforms(this.cam, cssW, cssH, this.clipZ, this.pointPx, pull);
      const minDepth = Math.max(0.05, near);
      const clipZf32 = Math.fround(this.clipZ);
      const proj = (x, y, z) => {
        const cx = mvp[0] * x + mvp[4] * y + mvp[8] * z + mvp[12];
        const cy = mvp[1] * x + mvp[5] * y + mvp[9] * z + mvp[13];
        const cw = mvp[3] * x + mvp[7] * y + mvp[11] * z + mvp[15];
        if (cw <= minDepth) return null;
        return [(cx / cw * 0.5 + 0.5) * cssW, (0.5 - cy / cw * 0.5) * cssH, cw];
      };

      // Reference grid & datum triad
      const lines = this.scene.lines;
      ctx.lineWidth = 1.1;
      for (let i = 0; i + 11 < lines.length; i += 12) {
        const a = proj(lines[i], lines[i + 1], lines[i + 2]);
        const b = proj(lines[i + 6], lines[i + 7], lines[i + 8]);
        if (!a || !b) continue;
        const r = Math.round(lines[i + 3] * 255);
        const g = Math.round(lines[i + 4] * 255);
        const bl = Math.round(lines[i + 5] * 255);
        ctx.strokeStyle = `rgb(${r},${g},${bl})`;
        ctx.beginPath();
        ctx.moveTo(a[0], a[1]);
        ctx.lineTo(b[0], b[1]);
        ctx.stroke();
      }

      // Shaded mesh triangles (painter-sorted back-to-front in Canvas2D fallback; throttled while dragging)
      if (this.scene.triCount > 0) {
        const m = this.scene.mesh;
        const tris = [];
        const triBudget = this.dragging ? 5000 : 18000;
        const step = Math.max(1, Math.ceil(this.scene.triCount / triBudget));
        for (let t = 0; t < this.scene.triCount; t += step) {
          const o = t * 27;
          if (m[o + 2] > clipZf32 && m[o + 11] > clipZf32 && m[o + 20] > clipZf32) continue;
          const p0 = proj(m[o], m[o + 1], m[o + 2]);
          const p1 = proj(m[o + 9], m[o + 10], m[o + 11]);
          const p2 = proj(m[o + 18], m[o + 19], m[o + 20]);
          if (!p0 || !p1 || !p2) continue;
          const nx = (m[o + 3] + m[o + 12] + m[o + 21]) / 3;
          const ny = (m[o + 4] + m[o + 13] + m[o + 22]) / 3;
          const nz = (m[o + 5] + m[o + 14] + m[o + 23]) / 3;
          const ndotl = Math.max(0.25, Math.abs(nx * 0.45 + ny * 0.55 + nz * 0.70));
          const r = Math.min(255, Math.round(m[o + 6] * ndotl * 255));
          const g = Math.min(255, Math.round(m[o + 7] * ndotl * 255));
          const b = Math.min(255, Math.round(m[o + 8] * ndotl * 255));
          tris.push([(p0[2] + p1[2] + p2[2]) / 3, p0, p1, p2, `rgb(${r},${g},${b})`]);
        }
        tris.sort((a, b) => b[0] - a[0]);
        for (const tr of tris) {
          ctx.fillStyle = tr[4];
          ctx.beginPath();
          ctx.moveTo(tr[1][0], tr[1][1]);
          ctx.lineTo(tr[2][0], tr[2][1]);
          ctx.lineTo(tr[3][0], tr[3][1]);
          ctx.closePath();
          ctx.fill();
        }
      }

      // Point cloud splats: match WebGPU per-point occlusion, near-plane, clipZ, and back-to-front depth order.
      if (this.scene.pointCount > 0) {
        const pts = this.scene.points;
        const stride = Math.max(1, Math.ceil(this.scene.pointCount / 20000));
        const crispCircles = this.scene.isEvaluated && this.scene.pointCount <= MAX_COMPARE_POINTS;
        const rad = crispCircles ? Math.max(1.5, this.pointPx * 0.5) : Math.max(1.8, this.pointPx * 0.78);
        const triCount = this.scene.triCount || 0;
        const interactiveFast = (this.dragging || this.zooming) && triCount > 1000;
        const testOcc = triCount > 0 && triCount <= MAX_OCCLUSION_TRIS && this.scene.mesh && this.scene.mesh.length >= triCount * 27
          && this.scene.pointCount <= MAX_COMPARE_POINTS && !interactiveFast;
        const hp = Array.isArray(this.scene.hoverPoints) ? this.scene.hoverPoints : null;
        const vis = [];
        for (let i = 0; i < this.scene.pointCount; i += stride) {
          const o = i * 6;
          const px0 = pts[o], py0 = pts[o + 1], pz0 = pts[o + 2];
          if (Math.fround(pz0) > clipZf32) continue;
          const p = proj(px0, py0, pz0);
          if (!p) continue;
          const hItem = (hp && i < hp.length) ? hp[i] : null;
          const ptPull = pointPullFor(this.scene, hItem, i);
          if (testOcc && isPointOccludedByMesh(eye, { x: px0, y: py0, z: pz0 }, p[2], near, this.clipZ, this.scene.mesh, triCount, ptPull)) {
            continue;
          }
          const zKey = Math.fround(near / Math.max(near, p[2] - ptPull));
          const sev = pointSeverityKey(hItem);
          const idx = (hItem && hItem.idx != null) ? hItem.idx : (i + 1);
          vis.push([zKey, p[0], p[1], Math.round(pts[o + 3] * 255), Math.round(pts[o + 4] * 255), Math.round(pts[o + 5] * 255), sev, idx]);
        }
        // Strict total order (far-to-near reversed-Z float32, least-severe first, higher idx first) so winners paint LAST (ON TOP), exact dual of pickHoverPoint!
        if (crispCircles && vis.length > 1) {
          vis.sort((a, b) => {
            if (a[0] !== b[0]) return a[0] - b[0];
            if (a[6] !== b[6]) return a[6] - b[6];
            return b[7] - a[7];
          });
        }
        for (let i = 0; i < vis.length; i++) {
          const q = vis[i];
          ctx.fillStyle = `rgb(${q[3]},${q[4]},${q[5]})`;
          if (crispCircles) {
            ctx.beginPath();
            ctx.arc(q[1], q[2], rad, 0, Math.PI * 2);
            ctx.fill();
            ctx.strokeStyle = "rgba(12,16,22,0.72)";
            ctx.lineWidth = 1.0;
            ctx.stroke();
          } else {
            ctx.fillRect(q[1] - rad * 0.5, q[2] - rad * 0.5, rad, rad);
          }
        }
      }

      // Callouts draw on hudCanvas when mounted (so WebGPU and Canvas2D share identical tags); fallback inline here if no hudCanvas.
      if (!this.hudCanvas) {
        this._drawCalloutsOnCtx(ctx, cssW, cssH);
      }
      ctx.restore();
    }

    renderSync() {
      if (this.rafId != null) {
        if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
      this.render();
    }

    capturePngBlob(hudMeta) {
      this.renderSync();
      const outCanvas = compositeFrameWithHud(this.canvas, hudMeta, null, this.hudCanvas);
      return new Promise((resolve, reject) => {
        if (outCanvas && typeof outCanvas.toBlob === "function") {
          outCanvas.toBlob((blob) => {
            if (blob) resolve(blob);
            else reject(new Error("PNG encoding returned empty blob"));
          }, "image/png");
        } else {
          reject(new Error("Canvas PNG export unavailable in this environment"));
        }
      });
    }

    startVideoRecording(opts) {
      if (this._recorder && this._recorder.active) {
        return Promise.reject(new Error("Recording already in progress"));
      }
      if (typeof document === "undefined" || typeof MediaRecorder === "undefined") {
        return Promise.reject(new Error("Browser MediaRecorder API is unavailable in this environment"));
      }
      const cfg = opts || {};
      const mode = cfg.mode === "turntable" ? "turntable" : "live";
      const durationMs = Math.max(2000, Math.min(20000, cfg.durationMs || 6000));
      const fps = 30;
      const getHud = typeof cfg.getHudMeta === "function" ? cfg.getHudMeta : () => ({});
      const onTick = typeof cfg.onTick === "function" ? cfg.onTick : null;

      this.renderSync();
      const recCanvas = document.createElement("canvas");
      recCanvas.width = Math.max(320, this.canvas.width || 960);
      recCanvas.height = Math.max(240, (this.canvas.height || 540) + 56);
      if (typeof recCanvas.captureStream !== "function") {
        return Promise.reject(new Error("Canvas captureStream is unavailable in this browser"));
      }

      const candidates = [
        { mime: "video/webm;codecs=vp9", ext: "webm" },
        { mime: "video/webm;codecs=vp8", ext: "webm" },
        { mime: "video/webm", ext: "webm" },
        { mime: "video/mp4", ext: "mp4" },
      ];
      let chosen = { mime: "", ext: "webm" };
      for (const cand of candidates) {
        if (typeof MediaRecorder.isTypeSupported !== "function" || MediaRecorder.isTypeSupported(cand.mime)) {
          chosen = cand;
          break;
        }
      }

      const stream = recCanvas.captureStream(fps);
      const mr = chosen.mime
        ? new MediaRecorder(stream, { mimeType: chosen.mime, videoBitsPerSecond: 4500000 })
        : new MediaRecorder(stream);
      const chunks = [];
      mr.ondataavailable = (ev) => {
        if (ev.data && ev.data.size > 0) chunks.push(ev.data);
      };

      const startYaw = this.cam.yaw;
      const startTime = typeof performance !== "undefined" ? performance.now() : Date.now();
      let frames = 0;

      return new Promise((resolve, reject) => {
        const state = {
          active: true,
          discarded: false,
          mode,
          timerId: null,
          mr,
          stop: (discard) => {
            if (!state.active) return;
            state.active = false;
            if (discard) state.discarded = true;
            if (state.timerId != null) {
              clearInterval(state.timerId);
              state.timerId = null;
            }
            try {
              if (mr.state !== "inactive") mr.stop();
            } catch (_) { /* already stopped */ }
          },
        };
        this._recorder = state;

        mr.onerror = (ev) => {
          state.active = false;
          if (state.timerId != null) clearInterval(state.timerId);
          this._recorder = null;
          reject(new Error("Video encoder error: " + String((ev && ev.error && ev.error.message) || "unknown")));
        };
        mr.onstop = () => {
          if (state.timerId != null) clearInterval(state.timerId);
          this._recorder = null;
          if (state.discarded) {
            reject(new Error("recording_aborted"));
            return;
          }
          const elapsed = (typeof performance !== "undefined" ? performance.now() : Date.now()) - startTime;
          if (mode === "turntable") {
            this.cam.yaw = startYaw;
            this.requestRender();
          }
          const mimeType = mr.mimeType || chosen.mime || "video/webm";
          const ext = mimeType.includes("mp4") ? "mp4" : "webm";
          const blob = new Blob(chunks, { type: mimeType });
          resolve({ blob, mimeType, ext, frames, durationMs: elapsed });
        };

        const stepFrame = () => {
          if (!state.active) return;
          if (!this.scene) {
            state.stop(true);
            return;
          }
          const now = typeof performance !== "undefined" ? performance.now() : Date.now();
          const elapsed = now - startTime;
          if (mode === "turntable") {
            const frac = Math.min(1, elapsed / durationMs);
            this.cam.yaw = startYaw + frac * Math.PI * 2;
          }
          this.renderSync();
          compositeFrameWithHud(this.canvas, getHud(), recCanvas, this.hudCanvas);
          frames += 1;
          if (onTick) onTick(elapsed, mode === "turntable" ? durationMs : null);
          if (mode === "turntable" && elapsed >= durationMs) {
            state.stop(false);
          }
        };

        mr.start(250);
        stepFrame();
        state.timerId = setInterval(stepFrame, Math.round(1000 / fps));
      });
    }

    stopVideoRecording(discard) {
      if (this._recorder && this._recorder.active) {
        this._recorder.stop(Boolean(discard));
        return true;
      }
      return false;
    }
  }

  // ---------------------------------------------------------------- W1-M2 Proof HUD Compositor
  function compositeFrameWithHud(sourceCanvas, hudMeta, targetCanvas, overlayCanvas) {
    if (typeof document === "undefined") return null;
    const meta = hudMeta || {};
    const sw = Math.max(320, sourceCanvas.width || 960);
    const sh = Math.max(240, sourceCanvas.height || 540);
    const barH = 68;
    const out = targetCanvas || document.createElement("canvas");
    if (out.width !== sw || out.height !== sh + barH) {
      out.width = sw;
      out.height = sh + barH;
    }
    const ctx = out.getContext("2d");
    if (!ctx) return out;
    ctx.fillStyle = "#12151a";
    ctx.fillRect(0, 0, out.width, out.height);
    try {
      ctx.drawImage(sourceCanvas, 0, 0, sw, sh);
      if (overlayCanvas) ctx.drawImage(overlayCanvas, 0, 0, sw, sh);
    } catch (_) { /* ignore unavailable drawImage source */ }

    // High-contrast bottom HUD strip (always legible in light or dark studio theme)
    ctx.fillStyle = "#11161f";
    ctx.fillRect(0, sh, sw, barH);
    const toneColor = meta.verdictTone === "ok"
      ? "#2fb36d"
      : (meta.verdictTone === "bad" ? "#e03e52" : (meta.verdictTone === "warn" ? "#e2a233" : "#569cd6"));
    ctx.fillStyle = toneColor;
    ctx.fillRect(0, sh, sw, 3);

    const title = String(meta.title || "Metrology Maven 3D Studio").slice(0, 48);
    const verdict = String(meta.verdict || "VIEW ONLY — NO TOLERANCE").slice(0, 34);
    const stats = String(meta.stats || "").slice(0, 76);
    const sampleTag = meta.isSample ? " [SAMPLE DATA]" : "";
    const digest = meta.digest ? String(meta.digest).slice(0, 28) : "";
    const stamp = String(meta.timestampUtc || new Date().toISOString().slice(0, 19) + "Z");

    const padX = Math.max(12, Math.round(sw * 0.015));
    const fontBig = Math.max(12, Math.min(16, Math.round(sw / 64)));
    const fontSmall = Math.max(10, Math.min(12.5, Math.round(sw / 84)));

    ctx.textBaseline = "middle";
    ctx.textAlign = "left";
    ctx.fillStyle = "#f6f5f0";
    ctx.font = `700 ${fontBig}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    const headTxt = `${verdict}  |  ${title}${sampleTag}`;
    ctx.fillText(headTxt, padX, sh + 21);

    ctx.fillStyle = "#b8c4d4";
    ctx.font = `500 ${fontSmall}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    ctx.fillText(stats || "Files stayed local · Pre-release", padX, sh + 46);

    // Numbered signed deviation color legend (unified with signedDevColor hard step at ±tol)
    const tolMm = Number(meta.tolMm);
    const hasScale = Number.isFinite(tolMm) && tolMm > 0;
    const legendW = hasScale ? Math.min(150, Math.max(88, Math.round(sw * 0.16))) : 0;
    if (legendW > 0) {
      const lx = sw - padX - legendW;
      const ly = sh + 11;
      const lh = 10;
      const tolUmScale = tolMm * 1000;
      for (let i = 0; i < legendW; i++) {
        const frac = (i / (legendW - 1)) * 2 - 1;
        const c = signedDevColor(frac * 2 * tolUmScale, tolUmScale);
        ctx.fillStyle = `rgb(${Math.round(c[0] * 255)},${Math.round(c[1] * 255)},${Math.round(c[2] * 255)})`;
        ctx.fillRect(lx + i, ly, 1, lh);
      }
      ctx.strokeStyle = "#4c566a";
      ctx.strokeRect(lx, ly, legendW, lh);
      ctx.fillStyle = "#d8e0ec";
      ctx.font = `600 ${Math.max(9, fontSmall - 1)}px ui-monospace, SFMono-Regular, Menlo, monospace`;
      ctx.textAlign = "left";
      ctx.fillText(`-${(tolMm * 2).toFixed(3)}`, lx, sh + 30);
      ctx.textAlign = "center";
      ctx.fillText("0 mm", lx + legendW * 0.5, sh + 30);
      ctx.textAlign = "right";
      ctx.fillText(`+${(tolMm * 2).toFixed(3)}`, lx + legendW, sh + 30);
    }

    ctx.textAlign = "right";
    ctx.fillStyle = "#8fd9a8";
    ctx.font = `600 ${fontSmall}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    const rightFoot = digest
      ? `${digest} · metrologymaven.io/guide/workbench/ · ${stamp}`
      : `metrologymaven.io/guide/workbench/ · ${stamp}`;
    ctx.fillText(rightFoot, sw - padX, sh + 52);
    return out;
  }

  // ---------------------------------------------------------------- W1-M2 Multi-Format Local Geometry Parsers (f64 exact bounds & origin rebasing)
  const SUPPORTED_BROWSER_EXTS = ["stl", "obj", "ply", "xyz", "asc", "pts", "csv", "txt"];
  const MAX_BROWSER_BYTES = 64 * 1024 * 1024; // 64 MiB fail-closed preflight cap
  const MAX_COMPARE_POINTS = 5000; // Matches fid-guide-wasm scan::MAX_SCAN_POINTS

  function sanitizeFilename(rawName) {
    const base = String(rawName || "unnamed").replace(/^.*[\\/]/, "");
    const clean = base.replace(/[\x00-\x1f\x7f<>:"|?*]/g, "_").trim();
    return clean.slice(0, 120) || "unnamed";
  }

  function fileExtension(name) {
    // Extract extension from untruncated basename so long filenames never slice mid-token into a fake extension.
    const base = String(name == null ? "" : name).replace(/^.*[\\/]/, "").trim();
    const idx = base.lastIndexOf(".");
    if (idx < 0 || idx === base.length - 1) return "";
    return base.slice(idx + 1).toLowerCase().replace(/[^a-z0-9]/g, "");
  }

  function sizeBucketLabel(byteLength) {
    const n = Number(byteLength);
    if (!Number.isFinite(n) || n <= 0) return "0B";
    if (n < 1024) return "<1KB";
    if (n < 10 * 1024) return "1KB-10KB";
    if (n < 100 * 1024) return "10KB-100KB";
    if (n < 1024 * 1024) return "100KB-1MB";
    if (n < 10 * 1024 * 1024) return "1MB-10MB";
    if (n < 64 * 1024 * 1024) return "10MB-64MB";
    return ">64MB";
  }

  function toUint8Array(data) {
    if (data instanceof Uint8Array) return data;
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    if (typeof data === "string") return new TextEncoder().encode(data);
    return new Uint8Array(0);
  }

  function computeTriNormal(ax, ay, az, bx, by, bz, cx, cy, cz) {
    const ux = bx - ax, uy = by - ay, uz = bz - az;
    const vx = cx - ax, vy = cy - ay, vz = cz - az;
    const nx = uy * vz - uz * vy;
    const ny = uz * vx - ux * vz;
    const nz = ux * vy - uy * vx;
    const len = Math.hypot(nx, ny, nz);
    return len > 1e-12 ? [nx / len, ny / len, nz / len] : [0, 0, 1];
  }

  function newF64Box() {
    return { minX: Infinity, minY: Infinity, minZ: Infinity, maxX: -Infinity, maxY: -Infinity, maxZ: -Infinity };
  }

  function expandF64Box(box, x, y, z) {
    if (x < box.minX) box.minX = x; if (x > box.maxX) box.maxX = x;
    if (y < box.minY) box.minY = y; if (y > box.maxY) box.maxY = y;
    if (z < box.minZ) box.minZ = z; if (z > box.maxZ) box.maxZ = z;
  }

  function finalizeBox(box) {
    if (!Number.isFinite(box.minX)) throw new Error("Geometry contained no finite coordinates");
    const cx = (box.minX + box.maxX) * 0.5;
    const cy = (box.minY + box.maxY) * 0.5;
    const cz = (box.minZ + box.maxZ) * 0.5;
    const ex = box.maxX - box.minX;
    const ey = box.maxY - box.minY;
    const ez = box.maxZ - box.minZ;
    return {
      bboxMin: [box.minX, box.minY, box.minZ],
      bboxMax: [box.maxX, box.maxY, box.maxZ],
      center: [cx, cy, cz],
      extent: [ex, ey, ez],
      diag: Math.hypot(ex, ey, ez) || 1.0,
    };
  }

  function parseStlBytes(u8, maxTriangles) {
    const cap = maxTriangles || 160000;
    const dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength);
    let isBinary = false;
    let binCount = 0;
    if (u8.byteLength >= 84) {
      binCount = dv.getUint32(80, true);
      const expected = 84 + binCount * 50;
      if (binCount > 0 && expected === u8.byteLength) {
        isBinary = true;
      } else if (binCount > 0 && expected <= u8.byteLength && expected > 84) {
        const headTxt = new TextDecoder("latin1").decode(u8.subarray(0, Math.min(512, u8.byteLength)));
        if (!/^\s*solid\b/i.test(headTxt) || !/\bfacet\s+normal\b/i.test(headTxt)) {
          isBinary = true;
        }
      }
    }

    const box = newF64Box();
    if (isBinary) {
      // Pass 1: exact f64 bounds across ALL source triangles; fail closed on non-finite coordinates.
      for (let t = 0; t < binCount; t++) {
        const off = 84 + t * 50;
        const ax = dv.getFloat32(off + 12, true), ay = dv.getFloat32(off + 16, true), az = dv.getFloat32(off + 20, true);
        const bx = dv.getFloat32(off + 24, true), by = dv.getFloat32(off + 28, true), bz = dv.getFloat32(off + 32, true);
        const cx = dv.getFloat32(off + 36, true), cy = dv.getFloat32(off + 40, true), cz = dv.getFloat32(off + 44, true);
        if (!Number.isFinite(ax) || !Number.isFinite(ay) || !Number.isFinite(az)
            || !Number.isFinite(bx) || !Number.isFinite(by) || !Number.isFinite(bz)
            || !Number.isFinite(cx) || !Number.isFinite(cy) || !Number.isFinite(cz)) {
          throw new Error("Binary STL contains non-finite vertex coordinate");
        }
        expandF64Box(box, ax, ay, az);
        expandF64Box(box, bx, by, bz);
        expandF64Box(box, cx, cy, cz);
      }
      const bInfo = finalizeBox(box);
      const [ox, oy, oz] = bInfo.center;
      const stride = Math.max(1, Math.ceil(binCount / cap));
      const kept = Math.ceil(binCount / stride);
      const tris = new Float32Array(kept * 18);
      let outIdx = 0;
      for (let t = 0; t < binCount; t += stride) {
        const off = 84 + t * 50;
        let nx = dv.getFloat32(off, true);
        let ny = dv.getFloat32(off + 4, true);
        let nz = dv.getFloat32(off + 8, true);
        const ax = dv.getFloat32(off + 12, true), ay = dv.getFloat32(off + 16, true), az = dv.getFloat32(off + 20, true);
        const bx = dv.getFloat32(off + 24, true), by = dv.getFloat32(off + 28, true), bz = dv.getFloat32(off + 32, true);
        const cx = dv.getFloat32(off + 36, true), cy = dv.getFloat32(off + 40, true), cz = dv.getFloat32(off + 44, true);
        const nLen = Math.hypot(nx, ny, nz);
        if (!Number.isFinite(nLen) || nLen < 1e-6) {
          const cn = computeTriNormal(ax, ay, az, bx, by, bz, cx, cy, cz);
          nx = cn[0]; ny = cn[1]; nz = cn[2];
        } else {
          nx /= nLen; ny /= nLen; nz /= nLen;
        }
        tris[outIdx++] = ax - ox; tris[outIdx++] = ay - oy; tris[outIdx++] = az - oz; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
        tris[outIdx++] = bx - ox; tris[outIdx++] = by - oy; tris[outIdx++] = bz - oz; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
        tris[outIdx++] = cx - ox; tris[outIdx++] = cy - oy; tris[outIdx++] = cz - oz; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
      }
      return Object.assign({
        format: "STL (binary)",
        tris: tris.subarray(0, outIdx),
        totalTriangles: binCount,
        displayedTriangles: Math.floor(outIdx / 18),
        points: new Float32Array(0),
        pointColors: null,
        totalPoints: 0,
        displayedPoints: 0,
        sampleWorldPointsF64: null,
      }, bInfo);
    }

    // ASCII STL: exact f64 bounds across ALL vertices, subtract origin in f64 before f32.
    const text = new TextDecoder("utf-8", { fatal: false }).decode(u8);
    const vertsF64 = [];
    const lines = text.split(/\r?\n/);
    let curTri = [];
    let totalTris = 0;
    for (let i = 0; i < lines.length; i++) {
      const ln = lines[i].trim();
      if (!ln.startsWith("vertex") && !ln.startsWith("VERTEX")) continue;
      const parts = ln.split(/\s+/);
      if (parts.length < 4) continue;
      const x = Number(parts[1]), y = Number(parts[2]), z = Number(parts[3]);
      if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) continue;
      expandF64Box(box, x, y, z);
      curTri.push(x, y, z);
      if (curTri.length === 9) {
        totalTris += 1;
        if (vertsF64.length / 18 < cap) {
          const n = computeTriNormal(curTri[0], curTri[1], curTri[2], curTri[3], curTri[4], curTri[5], curTri[6], curTri[7], curTri[8]);
          vertsF64.push(
            curTri[0], curTri[1], curTri[2], n[0], n[1], n[2],
            curTri[3], curTri[4], curTri[5], n[0], n[1], n[2],
            curTri[6], curTri[7], curTri[8], n[0], n[1], n[2]
          );
        }
        curTri = [];
      }
    }
    if (totalTris === 0) throw new Error("No triangles found in STL payload");
    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;
    const tris = new Float32Array(vertsF64.length);
    for (let i = 0; i < vertsF64.length; i += 6) {
      tris[i] = vertsF64[i] - ox;
      tris[i + 1] = vertsF64[i + 1] - oy;
      tris[i + 2] = vertsF64[i + 2] - oz;
      tris[i + 3] = vertsF64[i + 3];
      tris[i + 4] = vertsF64[i + 4];
      tris[i + 5] = vertsF64[i + 5];
    }
    return Object.assign({
      format: "STL (ASCII)",
      tris,
      totalTriangles: totalTris,
      displayedTriangles: Math.floor(tris.length / 18),
      points: new Float32Array(0),
      pointColors: null,
      totalPoints: 0,
      displayedPoints: 0,
      sampleWorldPointsF64: null,
    }, bInfo);
  }

  function parseObjText(text, maxTriangles, maxPoints) {
    const triCap = maxTriangles || 160000;
    const ptCap = maxPoints || 250000;
    const pos = [];
    const trisF64 = [];
    let totalTris = 0;
    const box = newF64Box();
    const lines = text.split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const ln = lines[i].replace(/#.*$/, "").trim();
      if (!ln) continue;
      if (ln.startsWith("v ") || ln.startsWith("v\t")) {
        const parts = ln.split(/\s+/);
        if (parts.length < 4) throw new Error("OBJ vertex row missing coordinates");
        const x = Number(parts[1]), y = Number(parts[2]), z = Number(parts[3]);
        if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) {
          throw new Error("OBJ vertex contains non-finite coordinate");
        }
        pos.push(x, y, z);
        expandF64Box(box, x, y, z);
      } else if (ln.startsWith("f ") || ln.startsWith("f\t")) {
        const parts = ln.split(/\s+/).slice(1);
        if (parts.length < 3) {
          throw new Error("OBJ face must reference at least 3 vertices");
        }
        const vCount = pos.length / 3;
        const idxs = [];
        for (let k = 0; k < parts.length; k++) {
          const headTok = parts[k].split("/")[0];
          if (!/^-?\d+$/.test(headTok)) {
            throw new Error("OBJ face contains non-integer vertex index");
          }
          const raw = Number(headTok);
          if (!Number.isSafeInteger(raw) || raw === 0) {
            throw new Error("OBJ face contains invalid vertex index");
          }
          const idx = raw > 0 ? raw - 1 : vCount + raw;
          if (idx < 0 || idx >= vCount) {
            throw new Error("OBJ face references out-of-range vertex index");
          }
          idxs.push(idx);
        }
        for (let k = 1; k + 1 < idxs.length; k++) {
          totalTris += 1;
          if (trisF64.length / 18 < triCap) {
            const i0 = idxs[0] * 3, i1 = idxs[k] * 3, i2 = idxs[k + 1] * 3;
            const n = computeTriNormal(
              pos[i0], pos[i0 + 1], pos[i0 + 2],
              pos[i1], pos[i1 + 1], pos[i1 + 2],
              pos[i2], pos[i2 + 1], pos[i2 + 2]
            );
            trisF64.push(
              pos[i0], pos[i0 + 1], pos[i0 + 2], n[0], n[1], n[2],
              pos[i1], pos[i1 + 1], pos[i1 + 2], n[0], n[1], n[2],
              pos[i2], pos[i2 + 1], pos[i2 + 2], n[0], n[1], n[2]
            );
          }
        }
      }
    }
    const vTotal = pos.length / 3;
    if (totalTris === 0 && vTotal === 0) {
      throw new Error("No vertices or faces found in OBJ file");
    }
    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;
    if (totalTris === 0) {
      const stride = Math.max(1, Math.ceil(vTotal / ptCap));
      const kept = Math.ceil(vTotal / stride);
      const pts = new Float32Array(kept * 3);
      let oi = 0;
      for (let v = 0; v < vTotal; v += stride) {
        pts[oi++] = pos[v * 3] - ox; pts[oi++] = pos[v * 3 + 1] - oy; pts[oi++] = pos[v * 3 + 2] - oz;
      }
      const sampleWorld = [];
      const sCount = Math.min(MAX_COMPARE_POINTS, vTotal);
      for (let i = 0; i < sCount; i++) {
        const idx = Math.floor((i * vTotal) / sCount) * 3;
        sampleWorld.push([pos[idx], pos[idx + 1], pos[idx + 2]]);
      }
      return Object.assign({
        format: "OBJ (point cloud)",
        tris: new Float32Array(0),
        totalTriangles: 0,
        displayedTriangles: 0,
        points: pts.subarray(0, oi),
        pointColors: null,
        totalPoints: vTotal,
        displayedPoints: oi / 3,
        sampleWorldPointsF64: sampleWorld,
      }, bInfo);
    }
    const tris = new Float32Array(trisF64.length);
    for (let i = 0; i < trisF64.length; i += 6) {
      tris[i] = trisF64[i] - ox;
      tris[i + 1] = trisF64[i + 1] - oy;
      tris[i + 2] = trisF64[i + 2] - oz;
      tris[i + 3] = trisF64[i + 3];
      tris[i + 4] = trisF64[i + 4];
      tris[i + 5] = trisF64[i + 5];
    }
    return Object.assign({
      format: "OBJ (mesh)",
      tris,
      totalTriangles: totalTris,
      displayedTriangles: Math.floor(tris.length / 18),
      points: new Float32Array(0),
      pointColors: null,
      totalPoints: 0,
      displayedPoints: 0,
      sampleWorldPointsF64: null,
    }, bInfo);
  }

  function plyScalarSize(t) {
    switch (t) {
      case "char": case "int8": case "uchar": case "uint8": return 1;
      case "short": case "int16": case "ushort": case "uint16": return 2;
      case "int": case "int32": case "uint": case "uint32": case "float": case "float32": return 4;
      case "double": case "float64": return 8;
      default: return 0;
    }
  }

  function readPlyScalar(dv, off, t, le) {
    const sz = plyScalarSize(t);
    if (sz <= 0) throw new Error("Unsupported PLY scalar type: " + t);
    if (off + sz > dv.byteLength) throw new Error("Truncated PLY file: unexpected end of binary payload");
    switch (t) {
      case "char": case "int8": return [dv.getInt8(off), 1];
      case "uchar": case "uint8": return [dv.getUint8(off), 1];
      case "short": case "int16": return [dv.getInt16(off, le), 2];
      case "ushort": case "uint16": return [dv.getUint16(off, le), 2];
      case "int": case "int32": return [dv.getInt32(off, le), 4];
      case "uint": case "uint32": return [dv.getUint32(off, le), 4];
      case "float": case "float32": return [dv.getFloat32(off, le), 4];
      case "double": case "float64": return [dv.getFloat64(off, le), 8];
      default: throw new Error("Unsupported PLY scalar type: " + t);
    }
  }

  function parsePlyBytes(u8, maxTriangles, maxPoints) {
    const triCap = maxTriangles || 160000;
    const ptCap = maxPoints || 250000;
    const MAX_PLY_VERTS = 4_000_000;
    const probeLen = Math.min(u8.byteLength, 32768);
    const headerProbe = new TextDecoder("latin1").decode(u8.subarray(0, probeLen));
    // Require end_header on its own line (never inside a comment line).
    const endMatch = /(?:^|\r?\n)end_header(?:\r?\n|$)/.exec(headerProbe);
    if (!endMatch) throw new Error("PLY header missing end_header marker");
    const headerEndByte = endMatch.index + endMatch[0].length;
    const headerLines = headerProbe.slice(0, endMatch.index).split(/\r?\n/);
    if (!headerLines.length || headerLines[0].trim() !== "ply") {
      throw new Error("PLY file does not start with 'ply' signature");
    }

    let format = "ascii";
    const elements = [];
    let curEl = null;
    for (let i = 1; i < headerLines.length; i++) {
      const ln = headerLines[i].trim();
      if (!ln || ln.startsWith("comment") || ln.startsWith("obj_info")) continue;
      const parts = ln.split(/\s+/);
      if (parts[0] === "format") {
        format = parts[1];
      } else if (parts[0] === "element") {
        const cnt = parseInt(parts[2], 10);
        if (!Number.isFinite(cnt) || cnt < 0) throw new Error("Invalid PLY element count");
        curEl = { name: parts[1], count: cnt, props: [] };
        elements.push(curEl);
      } else if (parts[0] === "property" && curEl) {
        if (parts[1] === "list") {
          curEl.props.push({ isList: true, countType: parts[2], itemType: parts[3], name: parts[4] });
        } else {
          curEl.props.push({ isList: false, type: parts[1], name: parts[2] });
        }
      }
    }

    const vEl = elements.find((elDef) => elDef.name === "vertex");
    if (!vEl || vEl.count <= 0) throw new Error("PLY has zero vertices");
    if (vEl.count > MAX_PLY_VERTS) throw new Error("PLY vertex count exceeds browser limit");
    // Fail closed if vertex schema lacks explicit scalar x, y, and z coordinates.
    const hasScalarAxis = (axis) => vEl.props.some((p) => !p.isList && p.name === axis);
    if (!hasScalarAxis("x") || !hasScalarAxis("y") || !hasScalarAxis("z")) {
      throw new Error("PLY vertex element must declare scalar x, y, and z properties");
    }
    // Preflight minimum binary size before allocating large buffers
    if (format === "binary_little_endian" || format === "binary_big_endian") {
      let minVertBytes = 0;
      for (const p of vEl.props) {
        minVertBytes += p.isList ? plyScalarSize(p.countType) : plyScalarSize(p.type);
      }
      if (headerEndByte + vEl.count * minVertBytes > u8.byteLength) {
        throw new Error("Truncated PLY file: byte length smaller than declared vertices");
      }
    }
    const vPos = new Float64Array(vEl.count * 3);
    const hasRgb = vEl.props.some((p) => p.name === "red" || p.name === "r") &&
      vEl.props.some((p) => p.name === "green" || p.name === "g") &&
      vEl.props.some((p) => p.name === "blue" || p.name === "b");
    const vCol = hasRgb ? new Float32Array(vEl.count * 3) : null;
    const trisF64 = [];
    let totalTris = 0;
    const box = newF64Box();

    if (format === "ascii") {
      const body = new TextDecoder("utf-8", { fatal: false }).decode(u8.subarray(headerEndByte));
      const lines = body.split(/\r?\n/);
      let li = 0;
      const nextLine = () => {
        while (li < lines.length) {
          const s = lines[li++].trim();
          if (s) return s;
        }
        return null;
      };
      for (const elDef of elements) {
        if (elDef.name === "vertex") {
          const rProp = elDef.props.find((p) => !p.isList && (p.name === "red" || p.name === "r"));
          const rScale = (rProp && (rProp.type === "float" || rProp.type === "float32" || rProp.type === "double" || rProp.type === "float64")) ? 1 : 1 / 255;
          for (let i = 0; i < elDef.count; i++) {
            const s = nextLine();
            if (!s) throw new Error("Truncated PLY file: missing vertex rows");
            const tok = s.split(/\s+/);
            let ti = 0;
            let vx = NaN, vy = NaN, vz = NaN, vr = 0.6, vg = 0.65, vb = 0.72;
            let gotR = false, gotG = false, gotB = false;
            for (const p of elDef.props) {
              if (p.isList) {
                if (ti >= tok.length || !/^\d+$/.test(tok[ti])) {
                  throw new Error("Malformed PLY vertex list count");
                }
                const cnt = Number(tok[ti++]);
                if (!Number.isSafeInteger(cnt) || cnt < 0 || ti + cnt > tok.length) {
                  throw new Error("Truncated PLY vertex list property");
                }
                ti += cnt;
              } else {
                if (ti >= tok.length) throw new Error("Truncated PLY vertex row");
                const val = Number(tok[ti++]);
                if (!Number.isFinite(val)) throw new Error("PLY vertex contains non-finite value");
                if (p.name === "x") vx = val;
                else if (p.name === "y") vy = val;
                else if (p.name === "z") vz = val;
                else if (p.name === "red" || p.name === "r") { vr = val * rScale; gotR = true; }
                else if (p.name === "green" || p.name === "g") { vg = val * rScale; gotG = true; }
                else if (p.name === "blue" || p.name === "b") { vb = val * rScale; gotB = true; }
              }
            }
            if (ti !== tok.length) {
              throw new Error("PLY vertex row has unexpected trailing tokens");
            }
            if (!Number.isFinite(vx) || !Number.isFinite(vy) || !Number.isFinite(vz)) {
              throw new Error("PLY vertex missing finite x, y, or z coordinate");
            }
            vPos[i * 3] = vx; vPos[i * 3 + 1] = vy; vPos[i * 3 + 2] = vz;
            expandF64Box(box, vx, vy, vz);
            if (vCol) {
              if (!gotR || !gotG || !gotB || !Number.isFinite(vr) || !Number.isFinite(vg) || !Number.isFinite(vb)) {
                throw new Error("PLY vertex contains non-finite color channel");
              }
              vCol[i * 3] = Math.max(0, Math.min(1, vr));
              vCol[i * 3 + 1] = Math.max(0, Math.min(1, vg));
              vCol[i * 3 + 2] = Math.max(0, Math.min(1, vb));
            }
          }
        } else if (elDef.name === "face") {
          for (let i = 0; i < elDef.count; i++) {
            const s = nextLine();
            if (!s) throw new Error("Truncated PLY file: missing face rows");
            const tok = s.split(/\s+/);
            if (!/^\d+$/.test(tok[0])) throw new Error("Malformed PLY face count");
            const n = Number(tok[0]);
            if (!Number.isSafeInteger(n) || n < 3 || tok.length < 1 + n) {
              throw new Error("Malformed PLY face row");
            }
            if (!/^\d+$/.test(tok[1])) throw new Error("Malformed PLY face index");
            const idx0 = Number(tok[1]);
            if (idx0 < 0 || idx0 >= vEl.count) throw new Error("PLY face index out of range");
            const i0 = idx0 * 3;
            for (let k = 1; k + 1 < n; k++) {
              if (!/^\d+$/.test(tok[1 + k]) || !/^\d+$/.test(tok[2 + k])) {
                throw new Error("Malformed PLY face index");
              }
              const idx1 = Number(tok[1 + k]);
              const idx2 = Number(tok[2 + k]);
              if (idx1 < 0 || idx1 >= vEl.count || idx2 < 0 || idx2 >= vEl.count) {
                throw new Error("PLY face index out of range");
              }
              totalTris += 1;
              if (trisF64.length / 18 < triCap) {
                const i1 = idx1 * 3, i2 = idx2 * 3;
                const nm = computeTriNormal(
                  vPos[i0], vPos[i0 + 1], vPos[i0 + 2],
                  vPos[i1], vPos[i1 + 1], vPos[i1 + 2],
                  vPos[i2], vPos[i2 + 1], vPos[i2 + 2]
                );
                trisF64.push(
                  vPos[i0], vPos[i0 + 1], vPos[i0 + 2], nm[0], nm[1], nm[2],
                  vPos[i1], vPos[i1 + 1], vPos[i1 + 2], nm[0], nm[1], nm[2],
                  vPos[i2], vPos[i2 + 1], vPos[i2 + 2], nm[0], nm[1], nm[2]
                );
              }
            }
          }
        } else {
          for (let i = 0; i < elDef.count; i++) {
            if (!nextLine()) throw new Error("Truncated PLY file");
          }
        }
      }
    } else if (format === "binary_little_endian" || format === "binary_big_endian") {
      const le = format === "binary_little_endian";
      const dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength);
      let off = headerEndByte;
      for (const elDef of elements) {
        if (elDef.name === "vertex") {
          const rProp = elDef.props.find((p) => p.name === "red" || p.name === "r");
          const rScale = (rProp && (rProp.type === "float" || rProp.type === "float32" || rProp.type === "double" || rProp.type === "float64")) ? 1 : 1 / 255;
          for (let i = 0; i < elDef.count; i++) {
            let vx = 0, vy = 0, vz = 0, vr = 0.6, vg = 0.65, vb = 0.72;
            for (const p of elDef.props) {
              if (p.isList) {
                const [cnt, cs] = readPlyScalar(dv, off, p.countType, le);
                if (!Number.isSafeInteger(cnt) || cnt < 0) throw new Error("PLY list property has negative or invalid count");
                off += cs + cnt * plyScalarSize(p.itemType);
                if (off > dv.byteLength) throw new Error("Truncated PLY file");
              } else {
                const [val, sz] = readPlyScalar(dv, off, p.type, le);
                off += sz;
                if (p.name === "x") vx = val;
                else if (p.name === "y") vy = val;
                else if (p.name === "z") vz = val;
                else if (p.name === "red" || p.name === "r") vr = val * rScale;
                else if (p.name === "green" || p.name === "g") vg = val * rScale;
                else if (p.name === "blue" || p.name === "b") vb = val * rScale;
              }
            }
            if (!Number.isFinite(vx) || !Number.isFinite(vy) || !Number.isFinite(vz)) {
              throw new Error("PLY vertex contains non-finite coordinate");
            }
            vPos[i * 3] = vx; vPos[i * 3 + 1] = vy; vPos[i * 3 + 2] = vz;
            expandF64Box(box, vx, vy, vz);
            if (vCol) {
              vCol[i * 3] = Math.max(0, Math.min(1, vr));
              vCol[i * 3 + 1] = Math.max(0, Math.min(1, vg));
              vCol[i * 3 + 2] = Math.max(0, Math.min(1, vb));
            }
          }
        } else if (elDef.name === "face") {
          for (let i = 0; i < elDef.count; i++) {
            let faceIdx = null;
            for (const p of elDef.props) {
              if (p.isList) {
                const [cnt, cs] = readPlyScalar(dv, off, p.countType, le);
                if (!Number.isSafeInteger(cnt) || cnt < 0) throw new Error("PLY face list has negative or invalid count");
                off += cs;
                const isIdx = p.name === "vertex_indices" || p.name === "vertex_index" || !faceIdx;
                if (isIdx) {
                  faceIdx = [];
                  for (let k = 0; k < cnt; k++) {
                    const [val, sz] = readPlyScalar(dv, off, p.itemType, le);
                    off += sz;
                    if (val < 0 || val >= vEl.count) throw new Error("PLY face index out of range");
                    faceIdx.push(val);
                  }
                } else {
                  off += cnt * plyScalarSize(p.itemType);
                  if (off > dv.byteLength) throw new Error("Truncated PLY file");
                }
              } else {
                off += plyScalarSize(p.type);
                if (off > dv.byteLength) throw new Error("Truncated PLY file");
              }
            }
            if (faceIdx && faceIdx.length >= 3) {
              const i0 = faceIdx[0] * 3;
              for (let k = 1; k + 1 < faceIdx.length; k++) {
                totalTris += 1;
                if (trisF64.length / 18 < triCap) {
                  const i1 = faceIdx[k] * 3, i2 = faceIdx[k + 1] * 3;
                  const nm = computeTriNormal(
                    vPos[i0], vPos[i0 + 1], vPos[i0 + 2],
                    vPos[i1], vPos[i1 + 1], vPos[i1 + 2],
                    vPos[i2], vPos[i2 + 1], vPos[i2 + 2]
                  );
                  trisF64.push(
                    vPos[i0], vPos[i0 + 1], vPos[i0 + 2], nm[0], nm[1], nm[2],
                    vPos[i1], vPos[i1 + 1], vPos[i1 + 2], nm[0], nm[1], nm[2],
                    vPos[i2], vPos[i2 + 1], vPos[i2 + 2], nm[0], nm[1], nm[2]
                  );
                }
              }
            }
          }
        } else {
          for (let i = 0; i < elDef.count; i++) {
            for (const p of elDef.props) {
              if (p.isList) {
                const [cnt, cs] = readPlyScalar(dv, off, p.countType, le);
                if (!Number.isSafeInteger(cnt) || cnt < 0) throw new Error("PLY list property has negative or invalid count");
                off += cs + cnt * plyScalarSize(p.itemType);
              } else {
                off += plyScalarSize(p.type);
              }
              if (off > dv.byteLength) throw new Error("Truncated PLY file");
            }
          }
        }
      }
    } else {
      throw new Error("Unsupported PLY encoding: " + format);
    }

    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;
    if (totalTris > 0) {
      const tris = new Float32Array(trisF64.length);
      for (let i = 0; i < trisF64.length; i += 6) {
        tris[i] = trisF64[i] - ox;
        tris[i + 1] = trisF64[i + 1] - oy;
        tris[i + 2] = trisF64[i + 2] - oz;
        tris[i + 3] = trisF64[i + 3];
        tris[i + 4] = trisF64[i + 4];
        tris[i + 5] = trisF64[i + 5];
      }
      return Object.assign({
        format: `PLY (${format}, mesh)`,
        tris,
        totalTriangles: totalTris,
        displayedTriangles: Math.floor(tris.length / 18),
        points: new Float32Array(0),
        pointColors: null,
        totalPoints: 0,
        displayedPoints: 0,
        sampleWorldPointsF64: null,
      }, bInfo);
    }

    const stride = Math.max(1, Math.ceil(vEl.count / ptCap));
    const kept = Math.ceil(vEl.count / stride);
    const pts = new Float32Array(kept * 3);
    const pCol = vCol ? new Float32Array(kept * 3) : null;
    let oi = 0;
    for (let i = 0; i < vEl.count; i += stride) {
      pts[oi] = vPos[i * 3] - ox; pts[oi + 1] = vPos[i * 3 + 1] - oy; pts[oi + 2] = vPos[i * 3 + 2] - oz;
      if (pCol && vCol) {
        pCol[oi] = vCol[i * 3]; pCol[oi + 1] = vCol[i * 3 + 1]; pCol[oi + 2] = vCol[i * 3 + 2];
      }
      oi += 3;
    }
    const sampleWorld = [];
    const sCount = Math.min(MAX_COMPARE_POINTS, vEl.count);
    for (let i = 0; i < sCount; i++) {
      const idx = Math.floor((i * vEl.count) / sCount) * 3;
      sampleWorld.push([vPos[idx], vPos[idx + 1], vPos[idx + 2]]);
    }
    return Object.assign({
      format: `PLY (${format}, cloud)`,
      tris: new Float32Array(0),
      totalTriangles: 0,
      displayedTriangles: 0,
      points: pts.subarray(0, oi),
      pointColors: pCol ? pCol.subarray(0, oi) : null,
      totalPoints: vEl.count,
      displayedPoints: oi / 3,
      sampleWorldPointsF64: sampleWorld,
    }, bInfo);
  }

  function parsePointCloudText(text, ext, maxPoints) {
    const ptCap = maxPoints || 250000;
    const rawLines = text.split(/\r?\n/);
    const xs = [];
    const cols = [];
    let hasRgb = false;
    let totalPts = 0;
    const box = newF64Box();
    const axisHeaderRe = /^([xyz])(?:[\s_-]*(?:\(|\[)?(mm|in|inch|inches|m|um|\u00b5m)(?:\)|\])?)?$/i;
    const auxHeaderRe = /^(?:nx|ny|nz|i|j|k|r|g|b|red|green|blue|intensity)$/i;
    const normUnit = (raw) => {
      if (!raw) return null;
      const u = raw.toLowerCase();
      if (u === "in" || u === "inch" || u === "inches") return "in";
      if (u === "mm" || u === "m") return u;
      return "unsupported:" + u;
    };
    let sawHeader = false;
    let headerUnit = null;
    let fileDelim = null;
    let expectedCols = null;
    for (let i = 0; i < rawLines.length; i++) {
      const ln = rawLines[i].trim();
      if (!ln || ln.startsWith("#") || ln.startsWith("//")) continue;
      if (fileDelim === null) {
        fileDelim = ln.includes(";") ? ";" : ln.includes(",") ? "," : "ws";
      }
      if (fileDelim === ";" && ln.includes(",")) {
        throw new Error(`Malformed point cloud row at line ${i + 1}: mixed comma and semicolon delimiters (use '.' decimals)`);
      }
      if (fileDelim === "," && ln.includes(";")) {
        throw new Error(`Malformed point cloud row at line ${i + 1}: mixed comma and semicolon delimiters`);
      }
      if (fileDelim === "ws" && (ln.includes(",") || ln.includes(";"))) {
        throw new Error(`Malformed point cloud row at line ${i + 1}: inconsistent delimiter in whitespace point cloud`);
      }
      const parts = fileDelim === "ws"
        ? ln.split(/\s+/).filter(Boolean)
        : ln.split(fileDelim).map((s) => s.trim());
      const has3Nums = parts.length >= 3 && parts.every((s) => s !== "" && Number.isFinite(Number(s)));
      // Only skip row 1 as a header when columns 0..2 are strictly ordered X, Y, Z with consistent units.
      if (!has3Nums && totalPts === 0 && !sawHeader && parts.length >= 3) {
        const want = ["x", "y", "z"];
        const units = [];
        let okHdr = true;
        for (let c = 0; c < 3; c++) {
          const m = axisHeaderRe.exec(parts[c]);
          if (!m || m[1].toLowerCase() !== want[c]) { okHdr = false; break; }
          units.push(normUnit(m[2]));
        }
        if (okHdr) {
          for (let c = 3; c < parts.length; c++) {
            if (!auxHeaderRe.test(parts[c])) { okHdr = false; break; }
          }
        }
        if (okHdr) {
          const anyU = units.some((u) => u !== null);
          if (anyU && units.some((u) => u === null || u !== units[0] || u.startsWith("unsupported:"))) {
            throw new Error(`Unsupported or inconsistent coordinate header units at line ${i + 1}`);
          }
          headerUnit = units[0] || null;
          expectedCols = parts.length;
          sawHeader = true;
          continue;
        }
      }
      if (!has3Nums) {
        throw new Error(`Malformed point cloud row at line ${i + 1}: expected numeric X, Y, Z coordinates`);
      }
      if (expectedCols === null) {
        expectedCols = parts.length;
      } else if (parts.length !== expectedCols) {
        throw new Error(`Inconsistent column count at line ${i + 1}: expected ${expectedCols} columns, got ${parts.length}`);
      }
      const x = Number(parts[0]), y = Number(parts[1]), z = Number(parts[2]);
      totalPts += 1;
      expandF64Box(box, x, y, z);
      xs.push(x, y, z);
      if (parts.length >= 6) {
        const r = Number(parts[3]), g = Number(parts[4]), b = Number(parts[5]);
        if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
          hasRgb = true;
          cols.push(r, g, b);
        } else {
          cols.push(0.5, 0.5, 0.5);
        }
      } else {
        cols.push(-1, -1, -1);
      }
    }
    if (totalPts === 0) throw new Error("No numeric X Y Z coordinates found in " + (ext || "text") + " file");

    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;
    const stride = Math.max(1, Math.ceil(totalPts / ptCap));
    const kept = Math.ceil(totalPts / stride);
    const pts = new Float32Array(kept * 3);
    let maxRgbVal = 1.0;
    if (hasRgb) {
      for (let i = 0; i < cols.length; i++) {
        if (cols[i] > maxRgbVal) maxRgbVal = cols[i];
      }
    }
    const rgbDiv = maxRgbVal > 1.01 ? 255.0 : 1.0;
    const pCol = hasRgb ? new Float32Array(kept * 3) : null;
    let oi = 0;
    for (let i = 0; i < totalPts; i += stride) {
      // Subtract f64 origin BEFORE Float32Array conversion to preserve sub-micrometre precision at 50 m+
      pts[oi] = xs[i * 3] - ox; pts[oi + 1] = xs[i * 3 + 1] - oy; pts[oi + 2] = xs[i * 3 + 2] - oz;
      if (pCol) {
        const r = cols[i * 3], g = cols[i * 3 + 1], b = cols[i * 3 + 2];
        pCol[oi] = r >= 0 ? Math.max(0, Math.min(1, r / rgbDiv)) : 0.6;
        pCol[oi + 1] = g >= 0 ? Math.max(0, Math.min(1, g / rgbDiv)) : 0.65;
        pCol[oi + 2] = b >= 0 ? Math.max(0, Math.min(1, b / rgbDiv)) : 0.72;
      }
      oi += 3;
    }
    const sampleWorld = [];
    const sCount = Math.min(MAX_COMPARE_POINTS, totalPts);
    for (let i = 0; i < sCount; i++) {
      const idx = Math.floor((i * totalPts) / sCount) * 3;
      sampleWorld.push([xs[idx], xs[idx + 1], xs[idx + 2]]);
    }
    return Object.assign({
      format: `Point Cloud (.${ext || "xyz"})`,
      tris: new Float32Array(0),
      totalTriangles: 0,
      displayedTriangles: 0,
      points: pts.subarray(0, oi),
      pointColors: pCol ? pCol.subarray(0, oi) : null,
      totalPoints: totalPts,
      displayedPoints: oi / 3,
      sampleWorldPointsF64: sampleWorld,
      headerUnit,
    }, bInfo);
  }

  function parseGeometryFile(filename, data, opts) {
    const cleanName = sanitizeFilename(filename);
    const ext = fileExtension(cleanName);
    const u8 = toUint8Array(data);
    const maxTris = (opts && opts.maxTriangles) || 160000;
    const maxPts = (opts && opts.maxPoints) || 250000;

    if (u8.byteLength === 0) {
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: 0,
        errorCode: "EMPTY_FILE",
        errorMessage: "File is empty (0 bytes).",
      };
    }

    if (u8.byteLength > MAX_BROWSER_BYTES) {
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        errorCode: "FILE_TOO_LARGE",
        errorMessage: "File exceeds the current 64 MiB file-size limit (shared by Browser Studio and fid-desktop today). Decimate or split the file to <= 64 MiB.",
      };
    }

    if (!SUPPORTED_BROWSER_EXTS.includes(ext)) {
      // Only advertise formats fid-desktop actually ingests today (STL, OBJ, PLY, STEP untrimmed preview, E57, LAS, glTF/GLB, OFF; <= 64 MiB).
      const stepNote = (ext === "stp" || ext === "step") ? " (untrimmed surface preview)" : "";
      const desktopHint = ["stp", "step", "e57", "las", "gltf", "glb", "off"].includes(ext)
        ? `Browser Studio opens STL, OBJ, PLY and XYZ/CSV directly; open .${ext} files${stepNote} locally (<= 64 MiB) with: cargo run --release -p fid-desktop -- open <file> (see /quickstart/#qs-desktop-h).`
        : `Format .${ext || "(none)"} is not supported yet (browser supports .stl, .obj, .ply, .xyz, .asc, .pts, .csv). Use Report Issue to request support.`;
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        errorCode: "UNSUPPORTED_FORMAT",
        errorMessage: desktopHint,
      };
    }

    try {
      let raw;
      if (ext === "stl") {
        raw = parseStlBytes(u8, maxTris);
      } else if (ext === "obj") {
        raw = parseObjText(new TextDecoder("utf-8", { fatal: false }).decode(u8), maxTris, maxPts);
      } else if (ext === "ply") {
        raw = parsePlyBytes(u8, maxTris, maxPts);
      } else {
        raw = parsePointCloudText(new TextDecoder("utf-8", { fatal: false }).decode(u8), ext, maxPts);
      }

      return {
        ok: true,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        format: raw.format,
        tris: raw.tris,
        totalTriangles: raw.totalTriangles,
        displayedTriangles: raw.displayedTriangles,
        points: raw.points,
        pointColors: raw.pointColors,
        totalPoints: raw.totalPoints,
        displayedPoints: raw.displayedPoints,
        sampleWorldPointsF64: raw.sampleWorldPointsF64,
        headerUnit: raw.headerUnit || null,
        bboxMin: raw.bboxMin,
        bboxMax: raw.bboxMax,
        extent: raw.extent,
        center: raw.center,
        origin: raw.center.slice(),
        diag: raw.diag,
      };
    } catch (err) {
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        errorCode: "PARSE_ERROR",
        errorMessage: String(err && err.message ? err.message : err),
      };
    }
  }

  function buildUserScene(parsed, colorMode) {
    // Default to neutral studio metal on single uncompared uploads so height never masquerades as deviation.
    const mode = colorMode || "metal";
    const [cx, cy, cz] = parsed.center;
    const [minX, minY, minZ] = parsed.bboxMin;
    const [maxX, maxY, maxZ] = parsed.bboxMax;
    const zMinRel = minZ - cz;
    const zMaxRel = maxZ - cz;
    const zSpan = Math.max(1e-6, zMaxRel - zMinRel);
    const halfR = Math.max(1e-6, parsed.diag * 0.5);

    // Coordinates in parsed.tris and parsed.points are already origin-rebased in f64 before Float32Array storage.
    const pickColor = (rx, ry, rz, srcRgb) => {
      if (mode === "source_rgb" && srcRgb) return srcRgb;
      if (mode === "metal") return [0.68, 0.72, 0.78];
      if (mode === "radial_lut") {
        const r = Math.hypot(rx, ry, rz);
        return deviationColor((r / halfR) * 2.0 - 1.0);
      }
      return deviationColor(((rz - zMinRel) / zSpan) * 2.0 - 1.0);
    };

    const triCount = parsed.displayedTriangles;
    const mesh = new Float32Array(triCount * 27);
    for (let t = 0; t < triCount; t++) {
      for (let v = 0; v < 3; v++) {
        const si = (t * 3 + v) * 6;
        const rx = parsed.tris[si], ry = parsed.tris[si + 1], rz = parsed.tris[si + 2];
        const nx = parsed.tris[si + 3], ny = parsed.tris[si + 4], nz = parsed.tris[si + 5];
        const col = pickColor(rx, ry, rz, null);
        const di = (t * 3 + v) * 9;
        mesh[di] = rx; mesh[di + 1] = ry; mesh[di + 2] = rz;
        mesh[di + 3] = nx; mesh[di + 4] = ny; mesh[di + 5] = nz;
        mesh[di + 6] = col[0]; mesh[di + 7] = col[1]; mesh[di + 8] = col[2];
      }
    }

    const ptCount = parsed.displayedPoints;
    const pts = new Float32Array(ptCount * 6);
    for (let i = 0; i < ptCount; i++) {
      const si = i * 3;
      const rx = parsed.points[si], ry = parsed.points[si + 1], rz = parsed.points[si + 2];
      const srcRgb = parsed.pointColors ? [parsed.pointColors[si], parsed.pointColors[si + 1], parsed.pointColors[si + 2]] : null;
      const col = pickColor(rx, ry, rz, srcRgb);
      const di = i * 6;
      pts[di] = rx; pts[di + 1] = ry; pts[di + 2] = rz;
      pts[di + 3] = col[0]; pts[di + 4] = col[1]; pts[di + 5] = col[2];
    }

    const halfSpan = Math.max(parsed.extent[0], parsed.extent[1], parsed.extent[2], 1.0) * 0.72;
    const zFloor = zMinRel - Math.max(0.05 * parsed.diag, 0.2);

    return {
      points: pts,
      pointCount: ptCount,
      mesh,
      triCount,
      totalSourceTriangles: parsed.totalTriangles,
      totalSourcePoints: parsed.totalPoints,
      lines: buildAxesAndGridLines(halfSpan, zFloor),
      target: [0, 0, 0],
      radius: Math.max(parsed.diag * 1.45, 2.0),
      pointPull: Math.min(0.005, Math.max(0.0008, parsed.diag * 0.00008)),
      zRange: [zMinRel, zMaxRel],
      bboxExtent: parsed.extent.slice(),
      sourceLabel: parsed.filename,
      hoverPoints: [],
      isEvaluated: false,
    };
  }

  // ---------------------------------------------------------------- Real Rust Kernel Scene Builders (zero fabricated geometry)
  function signedDevColor(devUm, tolUm) {
    if (devUm == null || !Number.isFinite(devUm)) return [0.52, 0.56, 0.62]; // unmatched / null -> neutral grey
    const tol = Math.max(1e-6, tolUm || 25);
    const ratio = devUm / tol;
    // Step sharply outside tolerance limits so out-of-spec zones stand out clearly even in CVD viewing.
    if (ratio > 1.0) return [0.88, 0.14, 0.20];
    if (ratio < -1.0) return [0.08, 0.22, 0.84];
    return deviationColor(Math.max(-0.85, Math.min(0.85, ratio * 0.75)));
  }

  function buildScanCompareScene(res, opts) {
    const cfg = opts || {};
    const stage = cfg.stage === "before" ? "before" : "after";
    const cad = (res && res.cad) || {};
    const verts = Array.isArray(cad.vertices_mm) ? cad.vertices_mm : [];
    const triIdx = Array.isArray(cad.triangles) ? cad.triangles : [];
    const edges = Array.isArray(cad.edges) ? cad.edges : [];
    const ptsRaw = stage === "before" ? (res.before_points_mm || []) : (res.after_points_mm || []);
    const devsUm = stage === "before" ? (res.before_dev_um || []) : (res.after_dev_um || []);
    const tolUm = Number(res && res.tol_um) || 25.0;

    const box = newF64Box();
    for (let i = 0; i < verts.length; i++) expandF64Box(box, verts[i][0], verts[i][1], verts[i][2]);
    for (let i = 0; i < ptsRaw.length; i++) expandF64Box(box, ptsRaw[i][0], ptsRaw[i][1], ptsRaw[i][2]);
    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;

    const cadCol = [0.62, 0.67, 0.74];
    const mesh = new Float32Array(triIdx.length * 27);
    let mi = 0;
    for (let t = 0; t < triIdx.length; t++) {
      const tr = triIdx[t];
      const a = verts[tr[0]], b = verts[tr[1]], c = verts[tr[2]];
      if (!a || !b || !c) continue;
      const n = computeTriNormal(a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]);
      mesh[mi++] = a[0] - ox; mesh[mi++] = a[1] - oy; mesh[mi++] = a[2] - oz;
      mesh[mi++] = n[0]; mesh[mi++] = n[1]; mesh[mi++] = n[2];
      mesh[mi++] = cadCol[0]; mesh[mi++] = cadCol[1]; mesh[mi++] = cadCol[2];
      mesh[mi++] = b[0] - ox; mesh[mi++] = b[1] - oy; mesh[mi++] = b[2] - oz;
      mesh[mi++] = n[0]; mesh[mi++] = n[1]; mesh[mi++] = n[2];
      mesh[mi++] = cadCol[0]; mesh[mi++] = cadCol[1]; mesh[mi++] = cadCol[2];
      mesh[mi++] = c[0] - ox; mesh[mi++] = c[1] - oy; mesh[mi++] = c[2] - oz;
      mesh[mi++] = n[0]; mesh[mi++] = n[1]; mesh[mi++] = n[2];
      mesh[mi++] = cadCol[0]; mesh[mi++] = cadCol[1]; mesh[mi++] = cadCol[2];
    }

    const pts = new Float32Array(ptsRaw.length * 6);
    const pointPulls = new Float32Array(ptsRaw.length);
    const pointNormals = new Float32Array(ptsRaw.length * 3);
    const hoverPoints = [];
    let worstPoint = null;
    let projectedInwardCount = 0;
    // Exact SE(3) rotation-invariant part radius: max Euclidean distance from true arithmetic mean centroid
    // (NOT axis-aligned bounding-box midpoint, so asymmetric parts stay invariant under arbitrary 3D rotations).
    let meanX = 0, meanY = 0, meanZ = 0, meanN = 0;
    const refArr = verts.length > 0 ? verts : ptsRaw;
    for (let i = 0; i < refArr.length; i++) {
      meanX += refArr[i][0]; meanY += refArr[i][1]; meanZ += refArr[i][2];
      meanN += 1;
    }
    if (meanN > 0) { meanX /= meanN; meanY /= meanN; meanZ /= meanN; }
    let rMaxSq = 0;
    for (let i = 0; i < verts.length; i++) {
      const vx = verts[i][0] - meanX, vy = verts[i][1] - meanY, vz = verts[i][2] - meanZ;
      const d2 = vx * vx + vy * vy + vz * vz;
      if (d2 > rMaxSq) rMaxSq = d2;
    }
    for (let i = 0; i < ptsRaw.length; i++) {
      const vx = ptsRaw[i][0] - meanX, vy = ptsRaw[i][1] - meanY, vz = ptsRaw[i][2] - meanZ;
      const d2 = vx * vx + vy * vy + vz * vz;
      if (d2 > rMaxSq) rMaxSq = d2;
    }
    const rMax = Math.max(1e-3, Math.sqrt(rMaxSq));
    // Rotation-invariant coplanar epsilon (<= 5 um) and surface offset (<= 2 um) prevent z-fighting without leaking across thin walls.
    // Aligned minus-material defects (stage==="after", dUm<0) project onto their owning CAD face along the outward normal,
    // while unaligned "before" points stay at their raw poses with a bounded stage-wide pull so unaligned clouds remain visible.
    const basePull = Math.min(0.005, Math.max(0.0005, rMax * 0.0001));
    const epsSurface = Math.min(0.002, Math.max(0.0005, rMax * 0.00005));
    let beforeStagePull = basePull;
    if (stage === "before") {
      let maxBeforeNegMm = 0;
      for (let i = 0; i < devsUm.length; i++) {
        const d = devsUm[i];
        if (d != null && Number.isFinite(d) && d < 0) {
          const neg = -d * 0.001;
          if (neg > maxBeforeNegMm) maxBeforeNegMm = neg;
        }
      }
      beforeStagePull = Math.min(rMax * 0.14, Math.max(basePull, maxBeforeNegMm * 2.5));
    }
    const findClosest = (stage === "after" && triIdx.length > 0) ? buildTriGrid(verts, triIdx, bInfo.bboxMin, bInfo.bboxMax) : null;
    for (let i = 0; i < ptsRaw.length; i++) {
      const p = ptsRaw[i];
      const dUm = i < devsUm.length ? devsUm[i] : null;
      const valid = dUm != null && Number.isFinite(dUm);
      let dx = p[0], dy = p[1], dz = p[2];
      let snx = 0, sny = 0, snz = 0;
      let ptPull = stage === "before" ? beforeStagePull : basePull;
      if (findClosest && valid) {
        const searchR = Math.abs(dUm) * 0.001 * 1.2 + 0.02;
        const hit = findClosest(p[0], p[1], p[2], searchR);
        if (hit) {
          if (dUm < 0 && hit.dist > 1e-9) {
            const invD = 1.0 / hit.dist;
            snx = (hit.q[0] - p[0]) * invD;
            sny = (hit.q[1] - p[1]) * invD;
            snz = (hit.q[2] - p[2]) * invD;
            dx = hit.q[0] + snx * epsSurface;
            dy = hit.q[1] + sny * epsSurface;
            dz = hit.q[2] + snz * epsSurface;
            projectedInwardCount += 1;
          } else if (dUm > 0 && hit.dist > 1e-9) {
            const invD = 1.0 / hit.dist;
            snx = (p[0] - hit.q[0]) * invD;
            sny = (p[1] - hit.q[1]) * invD;
            snz = (p[2] - hit.q[2]) * invD;
          } else if (hit.triNormal) {
            snx = hit.triNormal[0]; sny = hit.triNormal[1]; snz = hit.triNormal[2];
          }
        }
      }
      pointPulls[i] = ptPull;
      pointNormals[i * 3] = snx; pointNormals[i * 3 + 1] = sny; pointNormals[i * 3 + 2] = snz;
      const inTol = valid && Math.abs(dUm) <= tolUm;
      const col = signedDevColor(valid ? dUm : null, tolUm);
      const rx = dx - ox, ry = dy - oy, rz = dz - oz;
      const o = i * 6;
      pts[o] = rx; pts[o + 1] = ry; pts[o + 2] = rz;
      pts[o + 3] = col[0]; pts[o + 4] = col[1]; pts[o + 5] = col[2];
      const hp = {
        idx: i + 1,
        x: rx,
        y: ry,
        z: rz,
        worldX: p[0],
        worldY: p[1],
        worldZ: p[2],
        devUm: valid ? dUm : null,
        devMm: valid ? dUm * 0.001 : null,
        pull: ptPull,
        surfNormal: (snx !== 0 || sny !== 0 || snz !== 0) ? [snx, sny, snz] : null,
        valid,
        inTol,
      };
      hoverPoints.push(hp);
      if (valid && (!worstPoint || Math.abs(dUm) > Math.abs(worstPoint.devUm))) {
        worstPoint = hp;
      }
    }

    const halfSpan = Math.max(bInfo.extent[0], bInfo.extent[1], bInfo.extent[2], 1.0) * 0.72;
    const zMinRel = bInfo.bboxMin[2] - oz;
    const zMaxRel = bInfo.bboxMax[2] - oz;
    const zFloor = zMinRel - Math.max(0.06 * bInfo.diag, 0.5);
    const baseLines = Array.from(buildAxesAndGridLines(halfSpan, zFloor));
    // Crisp CAD wireframe edges
    const edgeCol = [0.22, 0.28, 0.36];
    for (let e = 0; e < edges.length; e++) {
      const a = verts[edges[e][0]], b = verts[edges[e][1]];
      if (!a || !b) continue;
      baseLines.push(
        a[0] - ox, a[1] - oy, a[2] - oz, edgeCol[0], edgeCol[1], edgeCol[2],
        b[0] - ox, b[1] - oy, b[2] - oz, edgeCol[0], edgeCol[1], edgeCol[2]
      );
    }
    // Highlight worst point with a vertical ruby callout pin
    const worstPinHeight = Math.max(3.5, bInfo.diag * 0.11);
    if (worstPoint) {
      const pinCol = worstPoint.inTol ? [0.16, 0.74, 0.42] : [0.92, 0.16, 0.24];
      baseLines.push(
        worstPoint.x, worstPoint.y, worstPoint.z, pinCol[0], pinCol[1], pinCol[2],
        worstPoint.x, worstPoint.y, worstPoint.z + worstPinHeight, pinCol[0], pinCol[1], pinCol[2]
      );
    }

    return {
      points: pts,
      pointPulls,
      pointNormals,
      projectedInwardCount,
      pointCount: ptsRaw.length,
      mesh: mesh.subarray(0, mi),
      triCount: Math.floor(mi / 27),
      totalSourceTriangles: triIdx.length,
      totalSourcePoints: ptsRaw.length,
      lines: new Float32Array(baseLines),
      target: [0, 0, 0],
      radius: Math.max(bInfo.diag * 1.4, 10.0),
      pointPull: basePull,
      zRange: [zMinRel, zMaxRel],
      bboxExtent: bInfo.extent.slice(),
      sourceLabel: res.title || res.preset || "Scan-to-CAD",
      hoverPoints,
      worstPoint,
      worstPinHeight,
      tolUm,
      tolMm: tolUm * 0.001,
      stage,
      mode: "scan_compare",
      hasDevScale: true,
      isEvaluated: true,
    };
  }

  function buildInspectPartScene(res) {
    const geom = (res && res.geometry) || {};
    const datumA = Array.isArray(geom.datum_a_mm) ? geom.datum_a_mm : [];
    const datumB = Array.isArray(geom.datum_b_mm) ? geom.datum_b_mm : [];
    const datumC = Array.isArray(geom.datum_c_mm) ? geom.datum_c_mm : [];
    const borePts = Array.isArray(geom.bore_points_mm) ? geom.bore_points_mm : [];
    const boreRes = Array.isArray(geom.bore_residuals_um) ? geom.bore_residuals_um : [];
    const box = newF64Box();
    for (const grp of [datumA, datumB, datumC, borePts]) {
      for (let i = 0; i < grp.length; i++) expandF64Box(box, grp[i][0], grp[i][1], grp[i][2]);
    }
    const bInfo = finalizeBox(box);
    const [ox, oy, oz] = bInfo.center;

    const totalPts = datumA.length + datumB.length + datumC.length + borePts.length;
    const pts = new Float32Array(totalPts * 6);
    const hoverPoints = [];
    let pi = 0;
    const pushDatum = (arr, col, lbl) => {
      for (let i = 0; i < arr.length; i++) {
        const p = arr[i];
        const rx = p[0] - ox, ry = p[1] - oy, rz = p[2] - oz;
        pts[pi++] = rx; pts[pi++] = ry; pts[pi++] = rz;
        pts[pi++] = col[0]; pts[pi++] = col[1]; pts[pi++] = col[2];
        hoverPoints.push({ idx: i + 1, label: lbl, x: rx, y: ry, z: rz, worldX: p[0], worldY: p[1], worldZ: p[2], devUm: null, devMm: null, valid: false, inTol: null });
      }
    };
    pushDatum(datumA, [0.24, 0.56, 0.86], "Datum A");
    pushDatum(datumB, [0.22, 0.72, 0.60], "Datum B");
    pushDatum(datumC, [0.56, 0.58, 0.84], "Datum C");
    const boreFail = !Boolean(res && res.all_conforms);
    const boreCol = boreFail ? [0.92, 0.34, 0.24] : [0.22, 0.78, 0.48];
    for (let i = 0; i < borePts.length; i++) {
      const p = borePts[i];
      const dUm = i < boreRes.length ? boreRes[i] : 0;
      const rx = p[0] - ox, ry = p[1] - oy, rz = p[2] - oz;
      pts[pi++] = rx; pts[pi++] = ry; pts[pi++] = rz;
      pts[pi++] = boreCol[0]; pts[pi++] = boreCol[1]; pts[pi++] = boreCol[2];
      hoverPoints.push({
        idx: i + 1,
        label: "Bore",
        x: rx,
        y: ry,
        z: rz,
        worldX: p[0],
        worldY: p[1],
        worldZ: p[2],
        devUm: dUm,
        devMm: dUm * 0.001,
        valid: true,
        inTol: null,
        isFitResidual: true,
      });
    }

    const halfSpan = Math.max(bInfo.extent[0], bInfo.extent[1], bInfo.extent[2], 1.0) * 0.72;
    const zMinRel = bInfo.bboxMin[2] - oz;
    const zMaxRel = bInfo.bboxMax[2] - oz;
    const zFloor = zMinRel - Math.max(0.08 * bInfo.diag, 1.0);
    const baseLines = Array.from(buildAxesAndGridLines(halfSpan, zFloor));
    // Nominal bracket wireframe envelope + Datum A cross-grid (no opaque top plate occluding bore points)
    const x0 = bInfo.bboxMin[0] - ox, x1 = bInfo.bboxMax[0] - ox;
    const y0 = bInfo.bboxMin[1] - oy, y1 = bInfo.bboxMax[1] - oy;
    const z0 = zMinRel, z1 = zMaxRel;
    const bCol = [0.38, 0.46, 0.56];
    const boxEdges = [
      [[x0, y0, z0], [x1, y0, z0]], [[x1, y0, z0], [x1, y1, z0]], [[x1, y1, z0], [x0, y1, z0]], [[x0, y1, z0], [x0, y0, z0]],
      [[x0, y0, z1], [x1, y0, z1]], [[x1, y0, z1], [x1, y1, z1]], [[x1, y1, z1], [x0, y1, z1]], [[x0, y1, z1], [x0, y0, z1]],
      [[x0, y0, z0], [x0, y0, z1]], [[x1, y0, z0], [x1, y0, z1]], [[x1, y1, z0], [x1, y1, z1]], [[x0, y1, z0], [x0, y1, z1]],
    ];
    for (const [a, b] of boxEdges) {
      baseLines.push(a[0], a[1], a[2], bCol[0], bCol[1], bCol[2], b[0], b[1], b[2], bCol[0], bCol[1], bCol[2]);
    }
    let axisCallout = null;
    if (Array.isArray(geom.bore_axis_lo_mm) && Array.isArray(geom.bore_axis_hi_mm)) {
      const lo = geom.bore_axis_lo_mm, hi = geom.bore_axis_hi_mm;
      const axCol = boreFail ? [0.92, 0.20, 0.26] : [0.18, 0.74, 0.44];
      baseLines.push(
        lo[0] - ox, lo[1] - oy, lo[2] - oz, axCol[0], axCol[1], axCol[2],
        hi[0] - ox, hi[1] - oy, hi[2] - oz, axCol[0], axCol[1], axCol[2]
      );
      const chars = Array.isArray(res && res.characteristics) ? res.characteristics : [];
      const failChar = chars.find((c) => String(c.outcome || "").toLowerCase() !== "conforms") || chars[0];
      if (failChar) {
        const topEnd = hi[2] >= lo[2] ? hi : lo;
        const shortReq = String(failChar.requirement || "").replace(/^Pos Dia /i, "limit ");
        axisCallout = {
          x: topEnd[0] - ox,
          y: topEnd[1] - oy,
          z: topEnd[2] - oz,
          pinH: Math.max(4.5, bInfo.diag * 0.09),
          label: `${failChar.label.replace(/\s*\[.*\]/, "")}: ${failChar.formatted_mm} (${shortReq})`,
          bad: String(failChar.outcome || "").toLowerCase() !== "conforms",
        };
      }
    }
    return {
      points: pts,
      pointCount: totalPts,
      mesh: new Float32Array(0),
      triCount: 0,
      totalSourceTriangles: 0,
      totalSourcePoints: totalPts,
      lines: new Float32Array(baseLines),
      target: [0, 0, 0],
      radius: Math.max(bInfo.diag * 1.45, 20.0),
      zRange: [zMinRel, zMaxRel],
      bboxExtent: bInfo.extent.slice(),
      sourceLabel: `${res.part_number || "Part"} Rev ${res.revision || ""}`.trim(),
      hoverPoints,
      worstPoint: null,
      axisCallout,
      tolUm: null,
      tolMm: null,
      mode: "inspect",
      hasDevScale: false,
      isEvaluated: true,
    };
  }

  // ---------------------------------------------------------------- W1-M2 Self-Contained Offline 3D HTML Share Generator
  function escHtml(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function safeJsonForScript(obj) {
    return JSON.stringify(obj)
      .replace(/</g, "\\u003c")
      .replace(/>/g, "\\u003e")
      .replace(/&/g, "\\u0026")
      .replace(/\u2028/g, "\\u2028")
      .replace(/\u2029/g, "\\u2029");
  }

  function round3(v) {
    return Math.round(v * 1000) / 1000;
  }

  function round4(v) {
    return Math.round(v * 10000) / 10000;
  }

  function finiteOr(v, fallback) {
    return Number.isFinite(v) ? v : fallback;
  }

  // Exact IEEE-754 float32 decimal round-trip (9 significant digits): Math.fround(roundF32(v)) === Math.fround(v).
  // Eliminates quantization-induced occlusion loss on small rotated parts and depth-tie inversions offline.
  function roundF32(v) {
    if (!Number.isFinite(v) || v === 0) return 0;
    return Number(Math.fround(v).toPrecision(9));
  }

  function buildShareable3dHtml(scene, meta) {
    const info = meta || {};
    const title = sanitizeFilename(info.title || "Metrology Maven 3D Share");
    const verdict = String(info.verdict || "VIEW ONLY — NO TOLERANCE EVALUATED");
    const verdictTone = String(info.verdictTone || "neutral");
    const tolLabel = String(info.toleranceLabel || "");
    const worstLabel = String(info.worstLabel || "");
    const ruleLabel = String(info.ruleLabel || "");
    const digest = info.digest ? String(info.digest) : "View only (no inspection digest)";
    const stats = String(info.stats || "");
    const timestamp = String(info.timestampUtc || new Date().toISOString().slice(0, 19) + "Z");
    const isSample = Boolean(info.isSample);
    const hasScale = info.tolMm != null && Number.isFinite(Number(info.tolMm)) && Number(info.tolMm) > 0;
    const tolMm = hasScale ? Number(info.tolMm) : (scene.hasDevScale && Number.isFinite(Number(scene.tolMm)) ? Number(scene.tolMm) : null);

    const maxShareTris = 12000;
    const maxSharePts = 18000;
    const srcTris = scene.totalSourceTriangles || scene.triCount || 0;
    const srcPts = scene.totalSourcePoints || scene.pointCount || 0;
    const tStride = Math.max(1, Math.ceil((scene.triCount || 0) / maxShareTris));
    const shareTris = [];
    for (let t = 0; t < (scene.triCount || 0); t += tStride) {
      const o = t * 27;
      const m = scene.mesh;
      const nx = (m[o + 3] + m[o + 12] + m[o + 21]) / 3;
      const ny = (m[o + 4] + m[o + 13] + m[o + 22]) / 3;
      const nz = (m[o + 5] + m[o + 14] + m[o + 23]) / 3;
      const r = Math.round(((m[o + 6] + m[o + 15] + m[o + 24]) / 3) * 255);
      const g = Math.round(((m[o + 7] + m[o + 16] + m[o + 25]) / 3) * 255);
      const b = Math.round(((m[o + 8] + m[o + 17] + m[o + 26]) / 3) * 255);
      shareTris.push([
        roundF32(m[o]), roundF32(m[o + 1]), roundF32(m[o + 2]),
        roundF32(m[o + 9]), roundF32(m[o + 10]), roundF32(m[o + 11]),
        roundF32(m[o + 18]), roundF32(m[o + 19]), roundF32(m[o + 20]),
        round3(nx), round3(ny), round3(nz), r, g, b,
      ]);
    }
    const pStride = Math.max(1, Math.ceil((scene.pointCount || 0) / maxSharePts));
    const sharePts = [];
    const hp = Array.isArray(scene.hoverPoints) ? scene.hoverPoints : [];
    for (let i = 0; i < (scene.pointCount || 0); i += pStride) {
      const o = i * 6;
      const p = scene.points;
      const hItem = i < hp.length ? hp[i] : null;
      // Preserve lossless Float32 coordinates (exact parity with live WebGPU/Canvas2D), exact pull, severity, and point identity
      const devMm = (hItem && hItem.valid && Number.isFinite(hItem.devMm)) ? round4(hItem.devMm) : null;
      const ptId = hItem ? `${hItem.label ? hItem.label + " #" : "Pt #"}${hItem.idx}` : `Pt #${i + 1}`;
      const ptPull = pointPullFor(scene, hItem, i);
      const ptSev = pointSeverityKey(hItem);
      sharePts.push([
        roundF32(p[o]), roundF32(p[o + 1]), roundF32(p[o + 2]),
        Math.round(p[o + 3] * 255), Math.round(p[o + 4] * 255), Math.round(p[o + 5] * 255),
        devMm,
        ptId,
        ptPull,
        ptSev,
      ]);
    }
    const simplifiedParts = [];
    if (info.sampledNote) simplifiedParts.push(String(info.sampledNote));
    if (srcTris > shareTris.length) {
      simplifiedParts.push(`Display proxy: ${shareTris.length.toLocaleString()} of ${srcTris.toLocaleString()} tris`);
    }
    if (srcPts > sharePts.length) {
      simplifiedParts.push(`Display proxy: ${sharePts.length.toLocaleString()} of ${srcPts.toLocaleString()} pts`);
    }
    const simplificationNote = simplifiedParts.join(" · ");
    const camIn = info.camera || {};
    const targetOut = Array.isArray(camIn.target) && camIn.target.length === 3
      ? camIn.target.map((v) => finiteOr(v, 0))
      : (scene.target || [0, 0, 0]).map((v) => finiteOr(v, 0));
    const zRangeArr = (scene.zRange || [-10, 10]).map((v) => finiteOr(v, 0));
    const clipZOut = Number.isFinite(camIn.clipZ) ? camIn.clipZ : null;
    const payload = {
      schema: "mm-share-3d/v1",
      title,
      verdict,
      verdictTone,
      toleranceLabel: tolLabel,
      worstLabel,
      ruleLabel,
      isSample,
      simplificationNote,
      tolMm,
      digest,
      stats,
      timestamp,
      radius: finiteOr(camIn.radius, finiteOr(scene.radius, 64)),
      pointPull: scenePointPull(scene),
      target: targetOut,
      zRange: zRangeArr,
      camera: {
        yaw: finiteOr(camIn.yaw, -0.68),
        pitch: finiteOr(camIn.pitch, 0.48),
        zoom: finiteOr(camIn.zoom, 1),
        target: targetOut,
        clipPct: Math.max(0, Math.min(100, Math.round(Number.isFinite(camIn.clipPct) ? camIn.clipPct : 100))),
        clipZ: clipZOut,
      },
      tris: shareTris,
      pts: sharePts,
    };

    const viewerLines = [
      "(function(){'use strict';",
      "var D=JSON.parse(document.getElementById('mm-scene-data').textContent);",
      "for(var fi=0;fi<D.tris.length;fi++){var ft=D.tris[fi];for(var fj=0;fj<9;fj++)ft[fj]=Math.fround(ft[fj]);}",
      "for(var fp=0;fp<D.pts.length;fp++){var fq=D.pts[fp];fq[0]=Math.fround(fq[0]);fq[1]=Math.fround(fq[1]);fq[2]=Math.fround(fq[2]);}",
      "var cv=document.getElementById('cv'),ctx=cv.getContext('2d');",
      "var clipR=document.getElementById('clip'),clipL=document.getElementById('clipl'),probeL=document.getElementById('probe');",
      "var initTarget=(D.camera&&Array.isArray(D.camera.target)?D.camera.target:(D.target||[0,0,0])).slice();",
      "var cam={yaw:D.camera?D.camera.yaw:-0.68,pitch:D.camera?D.camera.pitch:0.48,zoom:D.camera?D.camera.zoom:1,radius:D.radius||64,target:initTarget.slice()};",
      "var initPct=D.camera&&typeof D.camera.clipPct==='number'?D.camera.clipPct:100;clipR.value=String(initPct);",
      "var z0=D.zRange?D.zRange[0]:-10,z1=D.zRange?D.zRange[1]:10;",
      "var hasInitClipZ=D.camera&&typeof D.camera.clipZ==='number'&&isFinite(D.camera.clipZ);",
      "var clipZ=hasInitClipZ?D.camera.clipZ:(initPct>=99.5?z1+2:z0+(z1-z0)*(initPct/100));",
      "clipL.textContent=(clipZ>=z1+0.5)?'Z-Clip: off':'Z <= '+clipZ.toFixed(2);",
      "var drag=false,pan=false,zooming=false,zt=null,lx=0,ly=0,projPts=[];",
      "function cross(a,b){return[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]];}",
      "function norm(v){var l=Math.hypot(v[0],v[1],v[2])||1;return[v[0]/l,v[1]/l,v[2]/l];}",
      "function draw(){",
      "var dpr=Math.min(window.devicePixelRatio||1,2);",
      "var w=Math.max(320,cv.clientWidth||900),h=Math.max(280,cv.clientHeight||540);",
      "if(cv.width!==Math.round(w*dpr)||cv.height!==Math.round(h*dpr)){cv.width=Math.round(w*dpr);cv.height=Math.round(h*dpr);}",
      "ctx.save();ctx.scale(dpr,dpr);ctx.fillStyle='#0f141c';ctx.fillRect(0,0,w,h);",
      "var cp=Math.cos(cam.pitch),sp=Math.sin(cam.pitch),dist=cam.radius/Math.max(0.25,cam.zoom);",
      "var eye=[cam.target[0]+dist*cp*Math.sin(cam.yaw),cam.target[1]-dist*cp*Math.cos(cam.yaw),cam.target[2]+dist*sp];",
      "var fwd=norm([cam.target[0]-eye[0],cam.target[1]-eye[1],cam.target[2]-eye[2]]);",
      "var rt=cross(fwd,[0,0,1]);if(Math.hypot(rt[0],rt[1],rt[2])<1e-5)rt=[Math.cos(cam.yaw),Math.sin(cam.yaw),0];rt=norm(rt);",
      "var up=cross(rt,fwd),f=1/Math.tan((42*Math.PI/180)*0.5),asp=Math.max(0.1,w/Math.max(1,h)),near=Math.max(0.05,dist*0.01),minD=Math.max(0.05,near),clipF=Math.fround(clipZ);",
      "var ex=-(rt[0]*eye[0]+rt[1]*eye[1]+rt[2]*eye[2]),ey=-(up[0]*eye[0]+up[1]*eye[1]+up[2]*eye[2]),ez=-(fwd[0]*eye[0]+fwd[1]*eye[1]+fwd[2]*eye[2]);",
      "var m0=Math.fround((f/asp)*rt[0]),m1=Math.fround(f*up[0]),m3=Math.fround(fwd[0]),m4=Math.fround((f/asp)*rt[1]),m5=Math.fround(f*up[1]),m7=Math.fround(fwd[1]);",
      "var m8=Math.fround((f/asp)*rt[2]),m9=Math.fround(f*up[2]),m11=Math.fround(fwd[2]),m12=Math.fround((f/asp)*ex),m13=Math.fround(f*ey),m15=Math.fround(ez);",
      "var basePull=(typeof D.pointPull==='number'&&isFinite(D.pointPull)&&D.pointPull>=0)?D.pointPull:0.005;",
      "function pr(x,y,z){var cw=m3*x+m7*y+m11*z+m15;if(cw<=minD)return null;",
      "var cx=m0*x+m4*y+m8*z+m12,cy=m1*x+m5*y+m9*z+m13;return[(cx/cw*0.5+0.5)*w,(0.5-cy/cw*0.5)*h,cw];}",
      "function occ(px0,py0,pz0,dep,pull){if(!D.tris.length)return false;var tMin=near/dep,tMax=Math.max(tMin,(dep-pull)/dep);",
      "var dx=px0-eye[0],dy=py0-eye[1],dz=pz0-eye[2];",
      "var x0=eye[0]<px0?eye[0]:px0,x1=eye[0]>px0?eye[0]:px0,y0=eye[1]<py0?eye[1]:py0,y1=eye[1]>py0?eye[1]:py0,za=eye[2]<pz0?eye[2]:pz0,zb=eye[2]>pz0?eye[2]:pz0;",
      "for(var i=0;i<D.tris.length;i++){var t=D.tris[i],ax=t[0],ay=t[1],az=t[2],bx=t[3],by=t[4],bz=t[5],cx=t[6],cy=t[7],cz=t[8];",
      "if(Math.fround(az)>clipF&&Math.fround(bz)>clipF&&Math.fround(cz)>clipF)continue;",
      "if((ax<x0&&bx<x0&&cx<x0)||(ax>x1&&bx>x1&&cx>x1)||(ay<y0&&by<y0&&cy<y0)||(ay>y1&&by>y1&&cy>y1)||(az<za&&bz<za&&cz<za)||(az>zb&&bz>zb&&cz>zb))continue;",
      "var e1x=bx-ax,e1y=by-ay,e1z=bz-az,e2x=cx-ax,e2y=cy-ay,e2z=cz-az;",
      "var pv0=dy*e2z-dz*e2y,pv1=dz*e2x-dx*e2z,pv2=dx*e2y-dy*e2x,det=e1x*pv0+e1y*pv1+e1z*pv2;",
      "var ds=Math.sqrt((e1x*e1x+e1y*e1y+e1z*e1z)*(pv0*pv0+pv1*pv1+pv2*pv2));if(det===0||Math.abs(det)<=1e-12*ds)continue;",
      "var inv=1/det,tx=eye[0]-ax,ty=eye[1]-ay,tz=eye[2]-az,u=(tx*pv0+ty*pv1+tz*pv2)*inv;if(u<-1e-6||u>1+1e-6)continue;",
      "var q0=ty*e1z-tz*e1y,q1=tz*e1x-tx*e1z,q2=tx*e1y-ty*e1x,v=(dx*q0+dy*q1+dz*q2)*inv;if(v<-1e-6||u+v>1+1e-6)continue;",
      "var tt=(e2x*q0+e2y*q1+e2z*q2)*inv;if(tt>=tMin&&tt<=tMax){var hz=(az===bz&&bz===cz)?Math.fround(az):Math.fround((1-u-v)*az+u*bz+v*cz);if(hz<=clipF)return true;}}return false;}",
      "if(D.tris.length){var out=[];for(var i=0;i<D.tris.length;i++){var t=D.tris[i];",
      "if(Math.fround(t[2])>clipF&&Math.fround(t[5])>clipF&&Math.fround(t[8])>clipF)continue;",
      "var p0=pr(t[0],t[1],t[2]),p1=pr(t[3],t[4],t[5]),p2=pr(t[6],t[7],t[8]);if(!p0||!p1||!p2)continue;",
      "var nd=Math.max(0.25,Math.abs(t[9]*0.45+t[10]*0.55+t[11]*0.70));",
      "out.push([(p0[2]+p1[2]+p2[2])/3,p0,p1,p2,'rgb('+Math.min(255,Math.round(t[12]*nd))+','+Math.min(255,Math.round(t[13]*nd))+','+Math.min(255,Math.round(t[14]*nd))+')']);}",
      "out.sort(function(a,b){return b[0]-a[0];});",
      "for(var j=0;j<out.length;j++){var q=out[j];ctx.fillStyle=q[4];ctx.beginPath();ctx.moveTo(q[1][0],q[1][1]);ctx.lineTo(q[2][0],q[2][1]);ctx.lineTo(q[3][0],q[3][1]);ctx.closePath();ctx.fill();}}",
      "projPts=[];if(D.pts.length){var vis=[],chkOcc=D.tris.length>0&&(!(drag||zooming)||D.tris.length<=1000),canProbe=!D.tris.length||chkOcc;",
      "for(var k=0;k<D.pts.length;k++){var pt=D.pts[k];if(Math.fround(pt[2])>clipF)continue;var pp=pr(pt[0],pt[1],pt[2]);if(!pp)continue;",
      "var pPull=(pt.length>=9&&typeof pt[8]==='number'&&isFinite(pt[8])&&pt[8]>=0)?pt[8]:basePull;",
      "if(chkOcc&&occ(pt[0],pt[1],pt[2],pp[2],pPull))continue;",
      "var zKey=Math.fround(near/Math.max(near,pp[2]-pPull));",
      "var sev=(pt.length>=10&&typeof pt[9]==='number'&&isFinite(pt[9]))?pt[9]:((pt.length>=7&&pt[6]!==null&&isFinite(pt[6]))?Math.abs(pt[6]):-1);",
      "vis.push([zKey,pp[0],pp[1],pt[3],pt[4],pt[5],pt.length>=7?pt[6]:null,pt[7]||('Pt #'+(k+1)),sev,k+1]);}",
      "vis.sort(function(a,b){if(a[0]!==b[0])return a[0]-b[0];if(a[8]!==b[8])return a[8]-b[8];return b[9]-a[9];});",
      "for(var k=0;k<vis.length;k++){var vp=vis[k];ctx.fillStyle='rgb('+vp[3]+','+vp[4]+','+vp[5]+')';ctx.fillRect(vp[1]-2.0,vp[2]-2.0,4.0,4.0);",
      "if(canProbe&&vp[6]!==null)projPts.push([vp[1],vp[2],vp[7],vp[6],vp[0],vp[8],vp[9]]);}}",
      "if(D.tris.length&&!chkOcc)probeL.textContent='Hover a colored point to inspect deviation';",
      "ctx.restore();}",
      "function clrP(){probeL.textContent='Hover a colored point to inspect deviation';}",
      "function setView(v){cam.target=(D.target||[0,0,0]).slice();if(v==='iso'){cam.yaw=-0.68;cam.pitch=0.48;cam.zoom=1;}",
      "else if(v==='top'){cam.yaw=0;cam.pitch=1.47;cam.zoom=1.05;}else if(v==='front'){cam.yaw=0;cam.pitch=0.03;cam.zoom=1.05;}",
      "else if(v==='side'){cam.yaw=-1.57;cam.pitch=0.03;cam.zoom=1.05;}clrP();draw();}",
      "cv.addEventListener('pointerdown',function(e){drag=true;pan=e.shiftKey||e.button===2;lx=e.clientX;ly=e.clientY;clrP();if(cv.setPointerCapture)cv.setPointerCapture(e.pointerId);});",
      "cv.addEventListener('contextmenu',function(e){e.preventDefault();});",
      "cv.addEventListener('pointermove',function(e){if(!drag){if(!projPts.length)return;var r=cv.getBoundingClientRect(),mx=e.clientX-r.left,my=e.clientY-r.top,best=null,bd=64,bIn=false;",
      "function cmp(a,b){if(a[4]!==b[4])return b[4]-a[4];if(a[5]!==b[5])return b[5]-a[5];return a[6]-b[6];}",
      "for(var i=0;i<projPts.length;i++){var q=projPts[i],dx=q[0]-mx,dy=q[1]-my,d=dx*dx+dy*dy;if(d>=64)continue;var qIn=Math.abs(dx)<=2.0&&Math.abs(dy)<=2.0;",
      "if(!best||(qIn&&!bIn)||(qIn&&bIn&&cmp(q,best)<0)||(!qIn&&!bIn&&(d<bd||(d===bd&&cmp(q,best)<0)))){best=q;bd=d;bIn=qIn;}}",
      "probeL.textContent=best?(best[2]+': '+(best[3]>=0?'+':'')+best[3].toFixed(4)+' mm'):'Hover a colored point to inspect deviation';return;}",
      "var dx=e.clientX-lx,dy=e.clientY-ly;lx=e.clientX;ly=e.clientY;",
      "if(pan){var st=(cam.radius/Math.max(0.25,cam.zoom))*0.0022;cam.target[0]-=dx*Math.cos(cam.yaw)*st;cam.target[1]-=dx*Math.sin(cam.yaw)*st;cam.target[2]+=dy*st;}",
      "else{cam.yaw+=dx*0.0085;cam.pitch=Math.max(-1.48,Math.min(1.48,cam.pitch+dy*0.0085));}draw();});",
      "cv.addEventListener('pointerup',function(){var w=drag;drag=false;pan=false;if(w)draw();});",
      "cv.addEventListener('wheel',function(e){e.preventDefault();cam.zoom=Math.max(0.35,Math.min(5,cam.zoom*(e.deltaY<0?1.12:0.89)));zooming=true;clrP();if(zt)clearTimeout(zt);zt=setTimeout(function(){zt=null;zooming=false;draw();},140);draw();},{passive:false});",
      "clipR.addEventListener('input',function(){var pct=Number(clipR.value)/100;",
      "clipZ=pct>=0.995?z1+2:z0+(z1-z0)*pct;clipL.textContent=pct>=0.995?'Z-Clip: off':'Z <= '+clipZ.toFixed(2);clrP();zooming=true;if(zt)clearTimeout(zt);zt=setTimeout(function(){zt=null;zooming=false;draw();},140);draw();});",
      "document.getElementById('b-iso').onclick=function(){setView('iso');};",
      "document.getElementById('b-top').onclick=function(){setView('top');};",
      "document.getElementById('b-front').onclick=function(){setView('front');};",
      "document.getElementById('b-side').onclick=function(){setView('side');};",
      "document.getElementById('b-copy').onclick=function(){if(navigator.clipboard)navigator.clipboard.writeText(D.digest);};",
      "document.getElementById('b-png').onclick=function(){draw();var a=document.createElement('a');a.href=cv.toDataURL('image/png');a.download='metrologymaven-3d.png';a.click();};",
      "window.addEventListener('resize',draw);draw();})();",
    ].join("\n");

    const badgeCls = verdictTone === "ok" ? "ok" : (verdictTone === "bad" ? "bad" : (verdictTone === "warn" ? "warn" : "neu"));
    const scaleBarHtml = tolMm != null && tolMm > 0
      ? `<div class="scale"><span class="lo">-${(tolMm * 2).toFixed(3)} mm (- Matl · limit -${tolMm.toFixed(3)})</span><span class="grad"></span><span class="hi">+${(tolMm * 2).toFixed(3)} mm (+ Matl · limit +${tolMm.toFixed(3)})</span></div>`
      : "";
    const metaLine = [worstLabel, tolLabel, ruleLabel, stats, simplificationNote].filter(Boolean).join(" · ");

    return [
      "<!doctype html>",
      "<html lang=\"en\">",
      "<head>",
      "<meta charset=\"utf-8\">",
      "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
      `<title>${escHtml(title)} · Metrology Maven 3D Share</title>`,
      "<style>",
      "*{box-sizing:border-box}body{margin:0;font:14px/1.45 ui-monospace,SFMono-Regular,Menlo,monospace;background:#0b0f16;color:#f4f4ef;display:flex;flex-direction:column;min-height:100vh}",
      "header{padding:10px 14px;border-bottom:2px solid #e03e52;background:#11161f;display:flex;flex-wrap:wrap;gap:8px 16px;align-items:center;justify-content:space-between}",
      "h1{margin:0;font-size:15px;display:flex;flex-wrap:wrap;gap:8px;align-items:center}.sub{color:#b6c3d6;font-size:12px}",
      ".bdg{padding:2px 8px;border:1px solid #6b7d99;font-size:12px}.bdg.ok{border-color:#2fb36d;color:#8fd9a8}.bdg.bad{border-color:#e03e52;color:#ff8a98}.bdg.warn{border-color:#e2a233;color:#ffd27d}.bdg.neu{border-color:#569cd6;color:#9cd1ff}",
      ".bar{padding:8px 14px;background:#161d29;border-bottom:1px solid #2a3446;display:flex;flex-wrap:wrap;gap:8px;align-items:center}",
      ".scale{padding:6px 14px;background:#11161f;border-bottom:1px solid #2a3446;display:flex;flex-wrap:wrap;gap:8px;align-items:center;font-size:12px}",
      ".scale .grad{flex:1 1 160px;height:10px;border:1px solid #4c566a;background:linear-gradient(90deg,#1438d6 0 25%,#206bd6 25%,#29a3c2 37.5%,#33c266 50%,#bdba30 62.5%,#e67026 75%,#e02433 75% 100%)}",
      ".scale .lo{color:#9cd1ff}.scale .hi{color:#ff8a98}",
      "button{font:600 12px inherit;padding:5px 10px;border:1px solid #6b7d99;background:#1e2736;color:#f4f4ef;cursor:pointer}",
      "button:hover{border-color:#e03e52;color:#fff}",
      "canvas{flex:1 1 auto;width:100%;height:70vh;min-height:360px;display:block;cursor:grab;touch-action:none}",
      "footer{padding:8px 14px;background:#11161f;border-top:1px solid #2a3446;color:#8fd9a8;font-size:12px;display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px}",
      "</style>",
      "</head>",
      "<body>",
      `<header><h1><span class="bdg ${badgeCls}">${escHtml(verdict)}</span><span>${escHtml(title)}</span>${isSample ? '<span class="bdg warn">SAMPLE DATA</span>' : ""}</h1><div class="sub">${escHtml(metaLine || "Offline self-contained 3D report · 0 external requests")}</div></header>`,
      scaleBarHtml,
      "<div class=\"bar\">",
      "<button id=\"b-iso\" type=\"button\">Iso</button><button id=\"b-top\" type=\"button\">Top</button><button id=\"b-front\" type=\"button\">Front</button><button id=\"b-side\" type=\"button\">Side</button>",
      "<label>Section: <input id=\"clip\" type=\"range\" min=\"0\" max=\"100\" value=\"100\"></label><span id=\"clipl\">Z-Clip: off</span>",
      "<button id=\"b-png\" type=\"button\">Save PNG</button><button id=\"b-copy\" type=\"button\">Copy Digest</button>",
      "<span id=\"probe\" class=\"sub\">Hover a colored point to inspect deviation</span>",
      "</div>",
      "<canvas id=\"cv\" aria-label=\"Interactive offline 3D metrology viewer (drag to orbit, Shift+drag to pan, scroll to zoom)\"></canvas>",
      `<footer><span>Digest: ${escHtml(digest)} · Generated: ${escHtml(timestamp)}</span><span>Checked with Metrology Maven (free &amp; open source) · Open your own part at metrologymaven.io/guide/workbench/</span></footer>`,
      `<script id="mm-scene-data" type="application/json">${safeJsonForScript(payload)}</script>`,
      `<script>${viewerLines}</script>`,
      "</body>",
      "</html>\n",
    ].join("\n");
  }

  // ---------------------------------------------------------------- Privacy-Safe Feedback Packager (ZERO filenames, ZERO file bytes)
  const ALLOWED_ERROR_CODES = new Set([
    "USER_FEEDBACK", "EMPTY_FILE", "FILE_TOO_LARGE", "UNSUPPORTED_FORMAT", "PARSE_ERROR", "WASM_ERROR",
  ]);
  const ALLOWED_FEEDBACK_EXTS = new Set([
    "stl", "obj", "ply", "xyz", "asc", "pts", "csv", "txt",
    "step", "stp", "iges", "igs", "e57", "las", "laz", "qif",
    "3mf", "glb", "gltf", "off", "zip",
  ]);
  const ALLOWED_SIZE_BUCKETS = new Set([
    "0B", "<1KB", "1KB-10KB", "10KB-100KB", "100KB-1MB", "1MB-10MB", "10MB-64MB", ">64MB",
  ]);

  function normalizeFeedbackExt(raw) {
    const cleaned = String(raw == null ? "" : raw).replace(/^\.+/, "").toLowerCase().replace(/[^a-z0-9]/g, "");
    if (!cleaned) return "(none)";
    return ALLOWED_FEEDBACK_EXTS.has(cleaned) ? "." + cleaned : "other";
  }

  function buildFeedbackDiagnostic(info) {
    const src = info || {};
    if (src.schema === "mm-feedback-diag/v2") {
      const extVal = src.file_extension === "(none)" || src.file_extension === "other"
        ? src.file_extension
        : normalizeFeedbackExt(src.file_extension);
      const bucketVal = ALLOWED_SIZE_BUCKETS.has(src.size_bucket) ? src.size_bucket : "0B";
      const codeVal = ALLOWED_ERROR_CODES.has(src.error_code) ? src.error_code : "USER_FEEDBACK";
      const beVal = src.renderer_backend === "webgpu" ? "webgpu" : (src.renderer_backend === "canvas2d" ? "canvas2d" : "unknown");
      return {
        schema: "mm-feedback-diag/v2",
        privacy: "metadata_only_no_filename_no_file_bytes",
        category: String(src.category || "format_request").replace(/[^a-z0-9_]/gi, "").slice(0, 32) || "format_request",
        file_extension: extVal,
        size_bucket: bucketVal,
        error_code: codeVal,
        renderer_backend: beVal,
        timestamp_utc: String(src.timestamp_utc || new Date().toISOString().slice(0, 19) + "Z"),
      };
    }
    const rawExt = src.ext != null ? String(src.ext) : (src.filename ? fileExtension(src.filename) : "");
    const rawCode = String(src.errorCode || "USER_FEEDBACK");
    const safeCode = ALLOWED_ERROR_CODES.has(rawCode) ? rawCode : "USER_FEEDBACK";
    const safeBackend = src.backend === "webgpu" ? "webgpu" : (src.backend === "canvas2d" ? "canvas2d" : "unknown");
    return {
      schema: "mm-feedback-diag/v2",
      privacy: "metadata_only_no_filename_no_file_bytes",
      category: String(src.category || "format_request").replace(/[^a-z0-9_]/gi, "").slice(0, 32) || "format_request",
      file_extension: normalizeFeedbackExt(rawExt),
      size_bucket: sizeBucketLabel(src.byteLength),
      error_code: safeCode,
      renderer_backend: safeBackend,
      timestamp_utc: String(src.timestampUtc || new Date().toISOString().slice(0, 19) + "Z"),
    };
  }

  function buildIssueUrl(baseHref, diag, userNote) {
    const rawBase = String(baseHref || "").trim();
    if (!rawBase) return null;
    let urlObj;
    try {
      urlObj = new URL(rawBase);
    } catch (_) {
      return null;
    }
    if (urlObj.protocol !== "https:" && urlObj.protocol !== "http:") return null;
    const d = buildFeedbackDiagnostic(diag || {});
    const extLabel = d.file_extension && d.file_extension !== "(none)" ? d.file_extension : "file/driver";
    const catTitles = {
      broken_file: `[Studio] File parse issue (${extLabel})`,
      format_request: `[Studio] Format support request (${extLabel})`,
      device_driver: `[Studio] Hardware / scanner driver request`,
      ux_feedback: `[Studio] 3D Studio feedback`,
    };
    const title = catTitles[d.category] || `[Studio] Feedback (${extLabel})`;
    const noteClean = String(userNote || "").trim().slice(0, 600) || "(describe what happened or which format/hardware you need)";
    const body = [
      "### Summary",
      noteClean,
      "",
      "### Sanitized Metadata (no filenames, no file bytes, no coordinates)",
      "```json",
      JSON.stringify(d, null, 2),
      "```",
    ].join("\n");
    urlObj.searchParams.set("title", title);
    urlObj.searchParams.set("body", body);
    return urlObj.toString();
  }

  // Register Studio (Tab 44) onto window.MMWorkbench if running in browser workbench.
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (WB) {
    WB.WebGpuViewport = WebGpuViewport;
    WB.probeWebGpu = probeWebGpu;
    WB.parseGeometryFile = parseGeometryFile;
    WB.buildUserScene = buildUserScene;
    WB.buildScanCompareScene = buildScanCompareScene;
    WB.buildInspectPartScene = buildInspectPartScene;
    WB.buildShareable3dHtml = buildShareable3dHtml;
    WB.buildFeedbackDiagnostic = buildFeedbackDiagnostic;
    WB.buildIssueUrl = buildIssueUrl;

    probeWebGpu().then((info) => {
      if (typeof WB.setGpuStatus === "function") WB.setGpuStatus(info);
    });

    WB.registerTab({
      id: "webgpu3d",
      label: "44. WebGPU 3D Studio",
      category: "scan3d",
      cli: 'echo \'{"op":"workbench.scan_compare","params":{"preset":"stepped_block","metric":"point_to_plane"}}\' | cargo run -q -p fid-guide-wasm',
      mount(panel, hostApi) {
        const { el, callKernelAsync, callKernel, triggerDownload, bytesToBase64, base64ToBytes } = WB;
        // Studio state — always driven by real Rust WASM output or real dropped user files
        let modeKind = "sample_scan"; // "sample_scan" | "sample_inspect" | "user_single" | "user_compare" | "user_needs_units" | "user_error"
        let activeSample = "stepped_block";
        let alignStage = "after"; // "after" | "before"
        let tolUm = 25.0;
        let colorMode = "metal"; // used for single uncompared user files
        let loadedNominal = null; // { parsed, bytes }
        let loadedScan = null; // { parsed, bytes }
        let userCadUnit = null; // null until explicitly confirmed ("mm" | "in" | "m")
        let userScanUnit = null; // null until explicitly confirmed ("mm" | "in" | "m")
        let userScanTotalPts = 0;
        let userScanEvaluatedPts = 0;
        let compareError = null;
        let isBusy = false;
        let lastScanRes = null;
        let lastInspectRes = null;
        let lastVerifiedDigest = null;
        let lastKernelMs = 0;
        let lastViaWorker = false;
        let lastDiag = null;
        let isRecording = false;
        let runSeq = 0;
        let lastScene = null;
        let currentClipPct = 100;

        const SAMPLES = [
          { id: "stepped_block", kind: "sample_scan", label: "Machined Housing (Scan-to-CAD)", defaultTolUm: 25 },
          { id: "tapered_rib", kind: "sample_scan", label: "Tapered Rib (Scan-to-CAD)", defaultTolUm: 30 },
          { id: "housing_fail_pos", kind: "sample_inspect", label: "Bored Bracket (GD&T + PDF Report)", defaultTolUm: 25 },
        ];

        const fileInput = el("input", {
          type: "file",
          multiple: "multiple",
          className: "wb-file-input",
          accept: ".stl,.obj,.ply,.xyz,.asc,.pts,.csv,.txt",
          tabindex: "-1",
          "aria-label": "Open 1 or 2 local 3D files (STL, OBJ, PLY, XYZ, CSV)",
        });

        // --- 7-Control Clean Top Studio Bar ---
        const openBtn = el("button", {
          type: "button",
          className: "studio-ctrl-btn primary",
          id: "wb-gpu-open",
          textContent: "Open File\u2026",
          onclick: () => fileInput.click(),
        });

        const sampleSel = el("select", {
          className: "studio-ctrl-select",
          id: "wb-sample-select",
          "aria-label": "Select built-in real sample part",
        }, SAMPLES.map((s) => el("option", { value: s.id, textContent: s.label })));

        const tolSel = el("select", {
          className: "studio-ctrl-select",
          id: "wb-tol-select",
          "aria-label": "Bilateral tolerance limit",
        }, [
          el("option", { value: "15", textContent: "\u00b10.015 mm" }),
          el("option", { value: "25", textContent: "\u00b10.025 mm", selected: "selected" }),
          el("option", { value: "30", textContent: "\u00b10.030 mm" }),
          el("option", { value: "50", textContent: "\u00b10.050 mm" }),
          el("option", { value: "100", textContent: "\u00b10.100 mm" }),
        ]);

        const btnBefore = el("button", { type: "button", id: "wb-align-before", textContent: "Before Align" });
        const btnAfter = el("button", { type: "button", id: "wb-align-after", className: "active", textContent: "After Align" });
        const alignSeg = el("div", { className: "studio-seg", role: "group", "aria-label": "Alignment stage" }, [btnBefore, btnAfter]);

        // View Popover (Views 1-4, Fit, Z-Clip, Color, Point Size, Theme)
        const viewPopBtn = el("button", {
          type: "button",
          className: "studio-ctrl-btn",
          id: "wb-view-menu-btn",
          "aria-expanded": "false",
          textContent: "View \u25be",
        });
        const clipLabel = el("span", { className: "mono", textContent: "Section: off" });
        const clipRange = el("input", {
          type: "range",
          className: "wb-gpu-range",
          min: "0",
          max: "100",
          value: "100",
          "aria-label": "Z-axis section clip plane",
        });
        const ptSizeSel = el("select", { className: "wb-select-inline", "aria-label": "Point size" }, [
          el("option", { value: "3.0", textContent: "Small (3.0 px)" }),
          el("option", { value: "5.5", textContent: "Medium (5.5 px)", selected: "selected" }),
          el("option", { value: "7.5", textContent: "Large (7.5 px)" }),
          el("option", { value: "9.5", textContent: "Shop-Floor (9.5 px)" }),
        ]);
        const colorSel = el("select", { className: "wb-select-inline", "aria-label": "Uncompared file shading" }, [
          el("option", { value: "metal", textContent: "Neutral Metal", selected: "selected" }),
          el("option", { value: "z_lut", textContent: "Height Color (visual)" }),
          el("option", { value: "radial_lut", textContent: "Radial Distance (visual)" }),
          el("option", { value: "source_rgb", textContent: "Source RGB" }),
        ]);
        const themeRow = el("div", { className: "studio-pop-row" });
        for (const [tid, tlbl] of [["auto", "Auto"], ["light", "Light"], ["dark", "Dark"], ["hc", "HC"], ["floor", "Floor (Glove)"]]) {
          themeRow.appendChild(el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: tlbl,
            onclick: () => {
              if (typeof WB.setTheme === "function") WB.setTheme(tid);
              viewport.requestRender();
              renderOverlayCard();
              closePopovers();
            },
          }));
        }
        const viewPresetRow = el("div", { className: "studio-pop-row" });
        for (const [id, lbl] of [["iso", "Iso (1)"], ["top", "Top (2)"], ["front", "Front (3)"], ["side", "Side (4)"]]) {
          viewPresetRow.appendChild(el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: lbl,
            onclick: () => {
              viewport.setPreset(id);
              closePopovers();
            },
          }));
        }
        const viewPop = el("div", { className: "studio-popover", id: "wb-view-popover" }, [
          el("div", {}, [el("span", { className: "studio-pop-label", textContent: "Camera Preset" }), viewPresetRow]),
          el("div", {}, [el("span", { className: "studio-pop-label", textContent: "Cross-Section Clip" }), el("div", { className: "studio-pop-row" }, [clipRange, clipLabel])]),
          el("div", {}, [el("span", { className: "studio-pop-label", textContent: "Point Size & File Shading" }), el("div", { className: "studio-pop-row" }, [ptSizeSel, colorSel])]),
          el("div", {}, [el("span", { className: "studio-pop-label", textContent: "Display Theme" }), themeRow]),
        ]);
        viewPop.hidden = true;
        const viewPopHost = el("div", { className: "studio-popover-host" }, [viewPopBtn, viewPop]);

        // Share Popover (Copy PNG, Save PNG, 360° Video, Live Video, Offline 3D HTML, Report Issue)
        const sharePopBtn = el("button", {
          type: "button",
          className: "studio-ctrl-btn ok",
          id: "wb-share-menu-btn",
          "aria-expanded": "false",
          textContent: "Share \u25be",
        });
        const copyPngBtn = el("button", { type: "button", className: "studio-ctrl-btn primary", id: "wb-btn-copy-png", textContent: "Copy Screenshot PNG" });
        const pngBtn = el("button", { type: "button", className: "studio-ctrl-btn", id: "wb-btn-png", textContent: "Download PNG" });
        const spinVideoBtn = el("button", { type: "button", className: "studio-ctrl-btn", id: "wb-btn-video-360", textContent: "Record 360\u00b0 Video (6s)" });
        const liveVideoBtn = el("button", { type: "button", className: "studio-ctrl-btn", id: "wb-btn-video-live", textContent: "Record Live Video" });
        const shareHtmlBtn = el("button", { type: "button", className: "studio-ctrl-btn ok", id: "wb-btn-share-html", textContent: "Download 3D HTML Report" });
        const feedbackBtn = el("button", { type: "button", className: "studio-ctrl-btn", id: "wb-btn-feedback", textContent: "Report Issue / Request Format" });
        const sharePop = el("div", { className: "studio-popover right", id: "wb-share-popover" }, [
          el("span", { className: "studio-pop-label", textContent: "1-Click Share (Generated Locally)" }),
          copyPngBtn, pngBtn, shareHtmlBtn, spinVideoBtn, liveVideoBtn, feedbackBtn,
        ]);
        sharePop.hidden = true;
        const sharePopHost = el("div", { className: "studio-popover-host" }, [sharePopBtn, sharePop]);

        const allToolsBtn = el("button", {
          type: "button",
          className: "studio-ctrl-btn",
          id: "wb-open-all-labs",
          textContent: "All 44 Tools",
          onclick: () => {
            if (hostApi && typeof hostApi.activate === "function") hostApi.activate("inspect");
            else if (typeof WB.openLab === "function") WB.openLab("inspect");
          },
        });
        const recPill = el("span", { className: "wb-rec-pill", textContent: "\u25cf REC 0.0s" });
        recPill.hidden = true;
        const toastEl = el("span", { className: "wb-studio-toast", id: "wb-studio-toast", "aria-live": "polite", textContent: "" });

        const topBar = el("div", { className: "studio-topbar", role: "toolbar", "aria-label": "3D Studio controls" }, [
          el("div", { className: "studio-bar-group" }, [openBtn, sampleSel, tolSel, alignSeg, viewPopHost, fileInput]),
          el("div", { className: "studio-bar-group" }, [recPill, toastEl, sharePopHost, allToolsBtn]),
        ]);

        function closePopovers() {
          viewPop.hidden = true;
          viewPopBtn.setAttribute("aria-expanded", "false");
          sharePop.hidden = true;
          sharePopBtn.setAttribute("aria-expanded", "false");
        }
        viewPopBtn.onclick = (ev) => {
          ev.stopPropagation();
          const open = viewPop.hidden;
          closePopovers();
          viewPop.hidden = !open;
          viewPopBtn.setAttribute("aria-expanded", open ? "true" : "false");
        };
        sharePopBtn.onclick = (ev) => {
          ev.stopPropagation();
          const open = sharePop.hidden;
          closePopovers();
          sharePop.hidden = !open;
          sharePopBtn.setAttribute("aria-expanded", open ? "true" : "false");
        };
        if (typeof document !== "undefined") {
          document.addEventListener("click", (ev) => {
            if (!viewPopHost.contains(ev.target) && !sharePopHost.contains(ev.target)) closePopovers();
          });
        }

        // --- Full-Bleed 3D Canvas + Unified WebGPU/Canvas2D Callout Overlay ---
        const canvas = el("canvas", {
          className: "studio-canvas",
          id: "wb-gpu-canvas",
          "aria-label": "Interactive 3D metrology viewport (drag to orbit, Shift+drag to pan, scroll to zoom, hover colored points for deviation)",
        });
        const hudCanvas = el("canvas", {
          className: "studio-hud-canvas",
          id: "wb-gpu-hud",
          "aria-hidden": "true",
        });

        // Floating Result Card (top-left on desktop; stacked cleanly ABOVE .studio-canvas-box on <= 900px mobile!)
        const verdictBadge = el("span", { className: "studio-verdict-badge neutral", id: "wb-studio-verdict", textContent: "LOADING\u2026" });
        const sampleTagEl = el("span", { className: "pill spec", textContent: "Sample Data" });
        const partTitleEl = el("div", { className: "studio-part-title", id: "wb-studio-part", textContent: "Machined Housing" });
        const metricBigEl = el("div", { className: "studio-metric-big", id: "wb-studio-metric", textContent: "\u2014" });
        const marginLineEl = el("div", { className: "studio-margin-line", id: "wb-studio-margin", textContent: "" });
        marginLineEl.hidden = true;
        const gaugeCanvas = el("canvas", {
          className: "studio-gauge-canvas",
          id: "wb-studio-gauge",
          width: "288",
          height: "36",
          "aria-label": "Go/No-Go tolerance gauge",
        });
        gaugeCanvas.hidden = true;
        const stateCountsEl = el("div", { className: "studio-state-counts", id: "wb-studio-counts" });
        stateCountsEl.hidden = true;
        const metricSubEl = el("div", { className: "studio-metric-sub", id: "wb-studio-sub", textContent: "" });
        const cardActions = el("div", { className: "studio-card-actions" });
        const detailsBody = el("div", { className: "studio-details-body", id: "wb-studio-details" });
        const detailsEl = el("details", { className: "studio-details" }, [
          el("summary", { textContent: "Inspection & Technical Details" }),
          detailsBody,
        ]);
        const overlayCard = el("aside", { className: "studio-overlay-card", "aria-label": "Inspection summary" }, [
          el("div", { className: "studio-verdict-row" }, [verdictBadge, sampleTagEl]),
          partTitleEl,
          metricBigEl,
          marginLineEl,
          gaugeCanvas,
          metricSubEl,
          stateCountsEl,
          cardActions,
          detailsEl,
        ]);

        // Numbered Signed Color Scale Overlay (top-right, canvas-drawn, no inline styles)
        const scaleCanvas = el("canvas", {
          className: "studio-scale-canvas",
          width: "96",
          height: "184",
          "aria-label": "Signed deviation color scale in millimetres",
        });
        const scaleCard = el("div", { className: "studio-scale-card", id: "wb-studio-scale" }, [scaleCanvas]);

        // Live Hover Readout Pill (bottom-center)
        const hoverPill = el("div", { className: "studio-hover-pill", id: "wb-hover-pill", textContent: "Drag to orbit \u00b7 Scroll to zoom \u00b7 Hover colored points to read deviation" });

        // Gloved-Touch / Floor-Mode Pan, Zoom & Fit Controls (bottom-right)
        const touchPad = el("div", { className: "studio-touch-pad", role: "group", "aria-label": "Touch viewport controls" }, [
          el("button", { type: "button", className: "studio-touch-btn", "aria-label": "Zoom in", textContent: "+", onclick: () => viewport.zoomBy(1.22) }),
          el("button", { type: "button", className: "studio-touch-btn", "aria-label": "Zoom out", textContent: "\u2212", onclick: () => viewport.zoomBy(0.82) }),
          el("button", { type: "button", className: "studio-touch-btn", "aria-label": "Pan left", textContent: "\u2190", onclick: () => viewport.panBy(24, 0) }),
          el("button", { type: "button", className: "studio-touch-btn", "aria-label": "Pan right", textContent: "\u2192", onclick: () => viewport.panBy(-24, 0) }),
          el("button", { type: "button", className: "studio-touch-btn", "aria-label": "Fit view", textContent: "Fit", onclick: () => viewport.setPreset("iso") }),
        ]);

        const canvasBox = el("div", { className: "studio-canvas-box" }, [
          canvas,
          hudCanvas,
          scaleCard,
          hoverPill,
          touchPad,
        ]);

        const stageWrap = el("div", { className: "studio-stage-shell", id: "wb-gpu-drop" }, [
          overlayCard,
          canvasBox,
        ]);

        // Privacy-Safe Feedback Drawer (only opened when explicitly clicked by user)
        const fbCatSel = el("select", { className: "wb-feedback-input", id: "wb-fb-cat", "aria-label": "Feedback category" }, [
          el("option", { value: "broken_file", textContent: "Broken / garbled file parse" }),
          el("option", { value: "format_request", textContent: "Request file format (STEP, E57, LAS, 3MF...)" }),
          el("option", { value: "device_driver", textContent: "Request scanner / CMM hardware driver" }),
          el("option", { value: "ux_feedback", textContent: "3D Studio UX / feature feedback" }),
        ]);
        const fbNoteInput = el("input", {
          type: "text",
          className: "wb-feedback-input",
          id: "wb-fb-note",
          placeholder: "Optional: format, scanner model, or issue summary (do not paste private part info)...",
          "aria-label": "Optional public note for issue report",
        });
        const fbPre = el("pre", { className: "wb-pre", id: "wb-fb-diag" });
        const fbIssueLink = el("a", {
          className: "wb-btn primary",
          id: "wb-fb-open-issue",
          target: "_blank",
          rel: "noopener noreferrer",
          textContent: "Open Public GitHub Issue",
        });
        const fbDlBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-fb-dl-json",
          textContent: "Download Metadata JSON",
          onclick: () => {
            const d = currentFeedbackDiag();
            triggerDownload("metrologymaven-metadata.json", JSON.stringify(d, null, 2) + "\n", "application/json");
            showToast("Saved metadata JSON (no filename or file bytes)");
          },
        });
        const feedbackBox = el("div", { className: "wb-feedback-box", id: "wb-feedback-drawer" }, [
          el("div", { className: "wb-drawer-head" }, [
            el("strong", { textContent: "Report Issue or Request Format (Metadata Only)" }),
            el("button", { type: "button", className: "wb-mini-btn", textContent: "Close", onclick: () => { feedbackBox.hidden = true; } }),
          ]),
          el("p", { className: "muted", textContent: "This opens a public GitHub issue. Review the exact JSON below first — zero filenames, zero file bytes, and zero coordinates are included." }),
          el("div", { className: "wb-feedback-grid" }, [
            el("label", {}, [el("span", { className: "wb-cat-lbl", textContent: "Category" }), fbCatSel]),
            el("label", {}, [el("span", { className: "wb-cat-lbl", textContent: "Public Note" }), fbNoteInput]),
          ]),
          fbPre,
          el("div", { className: "wb-actions" }, [fbIssueLink, fbDlBtn]),
        ]);
        feedbackBox.hidden = true;

        let toastTimer = null;
        function showToast(msg, isErr) {
          toastEl.textContent = msg;
          toastEl.className = isErr ? "wb-studio-toast err" : "wb-studio-toast";
          if (toastTimer != null) window.clearTimeout(toastTimer);
          toastTimer = window.setTimeout(() => { toastEl.textContent = ""; }, 4800);
        }

        function getIssueBaseHref() {
          const anchor = typeof document !== "undefined" ? document.getElementById("wb-issue-base") : null;
          return anchor ? anchor.getAttribute("href") : "";
        }

        function currentFeedbackDiag() {
          const base = lastDiag || {
            ext: loadedNominal ? loadedNominal.parsed.ext : (loadedScan ? loadedScan.parsed.ext : ""),
            byteLength: loadedNominal ? loadedNominal.parsed.byteLength : (loadedScan ? loadedScan.parsed.byteLength : 0),
            errorCode: "USER_FEEDBACK",
          };
          return buildFeedbackDiagnostic({
            ext: base.ext,
            byteLength: base.byteLength,
            errorCode: base.errorCode,
            category: fbCatSel.value,
            backend: viewport.backend,
          });
        }

        function refreshFeedbackPreview() {
          const d = currentFeedbackDiag();
          fbPre.textContent = JSON.stringify(d, null, 2);
          const url = buildIssueUrl(getIssueBaseHref(), d, fbNoteInput.value);
          if (url) {
            fbIssueLink.setAttribute("href", url);
            fbIssueLink.hidden = false;
          } else {
            fbIssueLink.hidden = true;
          }
        }
        fbCatSel.addEventListener("change", refreshFeedbackPreview);
        fbNoteInput.addEventListener("input", refreshFeedbackPreview);

        function drawColorScale() {
          const hasEval = Boolean(lastScene && lastScene.hasDevScale && Number.isFinite(lastScene.tolMm) && lastScene.tolMm > 0);
          scaleCard.hidden = !hasEval;
          if (!hasEval) return;
          const ctx = scaleCanvas.getContext("2d");
          if (!ctx) return;
          const w = scaleCanvas.width, h = scaleCanvas.height;
          const theme = (WB.getThemeColors && WB.getThemeColors()) || { sheet: "#ffffff", ink: "#12151a", rule: "#cccccc" };
          ctx.fillStyle = theme.sheet;
          ctx.fillRect(0, 0, w, h);
          const bx = 8, by = 22, bw = 16, bh = 136;
          const tMm = lastScene.tolMm;
          const tUm = tMm * 1000;
          for (let y = 0; y < bh; y++) {
            const frac = 1.0 - (y / (bh - 1)) * 2.0; // +1 top (+2*tol) -> -1 bottom (-2*tol)
            const c = signedDevColor(frac * 2 * tUm, tUm);
            ctx.fillStyle = `rgb(${Math.round(c[0] * 255)},${Math.round(c[1] * 255)},${Math.round(c[2] * 255)})`;
            ctx.fillRect(bx, by + y, bw, 1);
          }
          ctx.strokeStyle = theme.ink;
          ctx.strokeRect(bx, by, bw, bh);
          ctx.fillStyle = theme.ink;
          ctx.font = "700 10px ui-monospace, Menlo, monospace";
          ctx.textBaseline = "middle";
          ctx.fillText("+ Matl", bx, 10);
          ctx.fillText("- Matl", bx, h - 10);
          ctx.font = "600 10px ui-monospace, Menlo, monospace";
          const ticks = [
            [0.0, `+${(tMm * 2).toFixed(3)}`],
            [0.25, `+${tMm.toFixed(3)}*`],
            [0.5, "0.000"],
            [0.75, `-${tMm.toFixed(3)}*`],
            [1.0, `-${(tMm * 2).toFixed(3)}`],
          ];
          for (const [pos, txt] of ticks) {
            const ty = by + pos * bh;
            ctx.beginPath();
            ctx.moveTo(bx + bw, ty);
            ctx.lineTo(bx + bw + 4, ty);
            ctx.stroke();
            ctx.fillText(txt, bx + bw + 6, ty);
          }
        }

        function setShareEnabled(enabled) {
          const off = !enabled;
          copyPngBtn.disabled = off;
          pngBtn.disabled = off;
          shareHtmlBtn.disabled = off;
          spinVideoBtn.disabled = off || isRecording;
          liveVideoBtn.disabled = off && !isRecording;
        }

        function currentSlug() {
          const base = loadedNominal
            ? loadedNominal.parsed.filename.replace(/\.[^.]+$/, "")
            : (loadedScan ? loadedScan.parsed.filename.replace(/\.[^.]+$/, "") : activeSample);
          return base.toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "metrology-scene";
        }

        function formatPlainCompareError(rawErr) {
          const s = String(rawErr || "comparison failed");
          if (/UnobservableStep|rank|singular/i.test(s)) {
            return "Alignment could not lock all 6 degrees of freedom (part geometry is unconstrained along at least one axis).";
          }
          if (/manifold|watertight|degenerate|empty/i.test(s)) {
            return "CAD mesh could not be evaluated (must be a valid closed triangle mesh).";
          }
          if (/512|too_large|limit/i.test(s)) {
            return "CAD mesh exceeds the 512 KiB browser WASM compare limit.";
          }
          return s.slice(0, 160);
        }

        function buildCombinedUserPreviewScene(nomEntry, scanEntry) {
          const primary = nomEntry || scanEntry;
          if (!primary) return null;
          const base = buildUserScene(primary.parsed, colorMode);
          if (nomEntry && scanEntry) {
            const sp = scanEntry.parsed;
            const np = nomEntry.parsed;
            const dx = sp.origin[0] - np.origin[0];
            const dy = sp.origin[1] - np.origin[1];
            const dz = sp.origin[2] - np.origin[2];
            const nPts = sp.displayedPoints || 0;
            if (nPts > 0) {
              const pts = new Float32Array(nPts * 6);
              for (let i = 0; i < nPts; i++) {
                pts[i * 6] = sp.points[i * 3] + dx;
                pts[i * 6 + 1] = sp.points[i * 3 + 1] + dy;
                pts[i * 6 + 2] = sp.points[i * 3 + 2] + dz;
                pts[i * 6 + 3] = 0.90; pts[i * 6 + 4] = 0.64; pts[i * 6 + 5] = 0.20;
              }
              base.points = pts;
              base.pointCount = nPts;
              base.totalSourcePoints = sp.totalPoints;
            }
            base.sourceLabel = `${np.filename} + ${sp.filename}`;
          }
          return base;
        }

        function computeCurrentSummary() {
          if (isBusy) {
            return {
              verdict: "COMPUTING\u2026",
              tone: "neutral",
              title: loadedNominal && loadedScan
                ? `${loadedNominal.parsed.filename} vs ${loadedScan.parsed.filename}`
                : (loadedNominal ? loadedNominal.parsed.filename : (loadedScan ? loadedScan.parsed.filename : activeSample)),
              bigText: "Running local Rust engine\u2026",
              subText: "0 bytes uploaded \u2014 exports unlock when finished",
              statsLine: "Computing locally",
              tolLabel: "",
              worstLabel: "",
              ruleLabel: "",
              sampledNote: "",
              tolMm: null,
              isSample: modeKind === "sample_scan" || modeKind === "sample_inspect",
              digest: null,
            };
          }
          if (modeKind === "user_needs_units" && loadedNominal && loadedScan) {
            return {
              verdict: "CONFIRM UNITS",
              tone: "warn",
              title: `${loadedNominal.parsed.filename} vs ${loadedScan.parsed.filename}`,
              bigText: "Select source units to compare",
              subText: "STL/OBJ/XYZ files do not carry units — pick mm, in, or m below before running tolerance checks.",
              statsLine: "Waiting for unit confirmation (mm / in / m)",
              tolLabel: "Units not confirmed",
              worstLabel: "",
              ruleLabel: "Unit confirmation required",
              sampledNote: "",
              tolMm: null,
              isSample: false,
              digest: null,
            };
          }
          if (modeKind === "user_error") {
            return {
              verdict: "COULD NOT COMPARE",
              tone: "warn",
              title: loadedNominal && loadedScan
                ? `${loadedNominal.parsed.filename} vs ${loadedScan.parsed.filename}`
                : (loadedNominal ? loadedNominal.parsed.filename : (loadedScan ? loadedScan.parsed.filename : "Uploaded File")),
              bigText: "Comparison did not complete",
              subText: compareError || "Showing uploaded geometry in visual preview only.",
              statsLine: "Comparison failed — visual preview only (no tolerance evaluated)",
              tolLabel: "Not evaluated",
              worstLabel: "",
              ruleLabel: "Comparison failed",
              sampledNote: "",
              tolMm: null,
              isSample: false,
              digest: null,
            };
          }
          if ((modeKind === "sample_scan" || modeKind === "user_compare") && lastScanRes) {
            const st = alignStage === "before" ? lastScanRes.before_stats : lastScanRes.after_stats;
            const icp = lastScanRes.icp || {};
            const tMm = (lastScanRes.tol_um || tolUm) * 0.001;
            const outCount = Math.max(0, (st.valid || 0) - (st.in_tol_count || 0));
            const worstUm = Math.abs(st.max_um || 0) >= Math.abs(st.min_um || 0) ? (st.max_um || 0) : (st.min_um || 0);
            const worstMm = worstUm * 0.001;
            const isSampled = modeKind === "user_compare" && userScanTotalPts > userScanEvaluatedPts && userScanEvaluatedPts > 0;
            const sampledNote = isSampled
              ? `Sampled ${userScanEvaluatedPts.toLocaleString()} of ${userScanTotalPts.toLocaleString()} scan pts (full scan not checked)`
              : "";
            const allGood = Boolean(!isSampled && alignStage === "after" && icp.converged && st.no_match === 0 && st.valid > 0 && outCount === 0);
            let verdict = "OUT OF TOLERANCE";
            let tone = "bad";
            if (alignStage === "before") {
              verdict = "NOT LINED UP YET";
              tone = "warn";
            } else if (!icp.converged) {
              verdict = "ALIGNMENT NOT CONVERGED";
              tone = "warn";
            } else if (st.no_match > 0) {
              verdict = outCount > 0 ? "OUT OF TOLERANCE (PARTIAL)" : "PARTIAL COVERAGE";
              tone = outCount > 0 ? "bad" : "warn";
            } else if (isSampled && outCount === 0) {
              verdict = "SAMPLED \u2014 0 OUT IN SUBSET";
              tone = "warn";
            } else if (allGood) {
              verdict = "IN TOLERANCE";
              tone = "ok";
            }
            const title = modeKind === "user_compare"
              ? `${loadedNominal ? loadedNominal.parsed.filename : "CAD"} vs ${loadedScan ? loadedScan.parsed.filename : "Scan"}`
              : (lastScanRes.title || activeSample);
            const worstStr = `${worstMm >= 0 ? "+" : ""}${worstMm.toFixed(4)} mm`;
            const absWorst = Math.abs(worstMm);
            let marginText = "";
            let marginTone = tone;
            if (alignStage === "before") {
              marginText = "Raw scan pose \u2014 line up scan before reading deviations";
              marginTone = "warn";
            } else if (absWorst > tMm) {
              marginText = `${(absWorst - tMm).toFixed(4)} mm over the \u00b1${tMm.toFixed(3)} mm limit`;
              marginTone = "bad";
            } else {
              marginText = `${(tMm - absWorst).toFixed(4)} mm to spare inside \u00b1${tMm.toFixed(3)} mm`;
              marginTone = isSampled ? "warn" : "ok";
            }
            const unitTag = modeKind === "user_compare" && userCadUnit && userScanUnit
              ? (userCadUnit === userScanUnit ? ` \u00b7 Source: ${userCadUnit}` : ` \u00b7 CAD: ${userCadUnit}, Scan: ${userScanUnit}`)
              : "";
            const subText = isSampled
              ? (outCount === 0
                ? `No issues in ${userScanEvaluatedPts.toLocaleString()} of ${userScanTotalPts.toLocaleString()} pts checked (\u00b1${tMm.toFixed(3)} mm \u2014 full scan not verified)`
                : `${outCount} of ${st.valid} checked pts outside \u00b1${tMm.toFixed(3)} mm (sampled from ${userScanTotalPts.toLocaleString()} pts)`)
              : `${outCount} of ${st.valid} pts outside \u00b1${tMm.toFixed(3)} mm${st.no_match > 0 ? ` (${st.no_match} unmatched)` : ""}`;
            return {
              verdict,
              tone,
              title,
              bigText: `Worst: ${worstStr}`,
              subText,
              marginText,
              marginTone,
              worstMm,
              outCount,
              statsLine: `Worst ${worstStr} \u00b7 Limit \u00b1${tMm.toFixed(3)} mm \u00b7 ${st.in_tol_count}/${st.valid} checked in tol${unitTag}`,
              tolLabel: `Limit: \u00b1${tMm.toFixed(3)} mm${unitTag}`,
              worstLabel: `Worst: ${worstStr}`,
              ruleLabel: alignStage === "after" ? `ICP aligned (${icp.iterations || 0} iters)` : "Unaligned raw pose",
              sampledNote,
              tolMm: tMm,
              isSample: modeKind === "sample_scan",
              digest: lastVerifiedDigest,
            };
          }
          if (modeKind === "sample_inspect" && lastInspectRes) {
            const chars = lastInspectRes.characteristics || [];
            const fails = chars.filter((c) => String(c.outcome || "").toLowerCase() !== "conforms");
            const ok = Boolean(lastInspectRes.all_conforms);
            const worst = fails[0] || chars[0];
            return {
              verdict: ok ? "IN TOLERANCE" : "OUT OF TOLERANCE",
              tone: ok ? "ok" : "bad",
              title: `${lastInspectRes.part_number || "Bored Bracket"} (Rev ${lastInspectRes.revision || "C"})`,
              bigText: ok ? `All ${chars.length} checks pass` : `${fails.length} of ${chars.length} checks failed`,
              subText: worst ? `${worst.label}: ${worst.formatted_mm} (limit ${worst.requirement})` : "",
              statsLine: `${chars.length - fails.length}/${chars.length} GD&T checks pass · Simple acceptance (provisional rules)`,
              tolLabel: "ASME Y14.5-2018 (provisional)",
              worstLabel: worst ? `${worst.label}: ${worst.formatted_mm}` : "",
              ruleLabel: "Simple acceptance (provisional GD&T rules)",
              sampledNote: "",
              tolMm: null,
              isSample: true,
              digest: lastVerifiedDigest,
            };
          }
          const active = loadedNominal || loadedScan;
          const p = active ? active.parsed : null;
          const ex = p && p.extent ? p.extent : [0, 0, 0];
          return {
            verdict: "VIEW ONLY \u2014 NO TOLERANCE",
            tone: "neutral",
            title: p ? p.filename : "3D Viewer",
            bigText: p ? `${ex[0].toFixed(2)} \u00d7 ${ex[1].toFixed(2)} \u00d7 ${ex[2].toFixed(2)}` : "\u2014",
            subText: p
              ? `${p.totalTriangles > 0 ? p.totalTriangles.toLocaleString() + " tris" : p.totalPoints.toLocaleString() + " pts"} \u00b7 ${p.format} (unitless raw coordinates)`
              : "Drop a local STL, OBJ, PLY, or XYZ file",
            statsLine: p ? `BBox ${ex[0].toFixed(2)}x${ex[1].toFixed(2)}x${ex[2].toFixed(2)} \u00b7 View only (no tolerance evaluated)` : "View only",
            tolLabel: "No tolerance evaluated",
            worstLabel: "",
            ruleLabel: "Visual preview only",
            sampledNote: "",
            tolMm: null,
            isSample: false,
            digest: null,
          };
        }

        function buildHudMeta() {
          const sum = computeCurrentSummary();
          return {
            title: sum.title,
            verdict: sum.verdict,
            verdictTone: sum.tone,
            stats: sum.statsLine,
            toleranceLabel: sum.tolLabel,
            worstLabel: sum.worstLabel,
            ruleLabel: sum.ruleLabel,
            sampledNote: sum.sampledNote || "",
            tolMm: sum.tolMm,
            isSample: sum.isSample,
            digest: sum.digest || "",
            backend: viewport.backend === "webgpu" ? "WebGPU" : "Canvas2D",
            timestampUtc: new Date().toISOString().slice(0, 19) + "Z",
            camera: {
              yaw: viewport.cam.yaw,
              pitch: viewport.cam.pitch,
              zoom: viewport.cam.zoom,
              radius: viewport.cam.radius,
              target: viewport.cam.target.slice(),
              clipPct: currentClipPct,
              clipZ: viewport.clipZ,
            },
          };
        }

        let defectCursor = 0;

        function defaultHoverHintText() {
          if (lastScene && lastScene.isEvaluated) {
            if (lastScene.mode === "inspect") {
              return "Drag to orbit \u00b7 Scroll to zoom \u00b7 Hover bore points for cylinder fit residuals";
            }
            if (alignStage === "before") {
              return "Raw scan pose \u00b7 Click Line it up to align scan to CAD before reading deviations";
            }
            return "Drag to orbit \u00b7 Scroll to zoom \u00b7 Hover colored points to read deviation";
          }
          return "Drag to orbit \u00b7 Shift+drag to pan \u00b7 Scroll to zoom \u00b7 Double-click to fit";
        }

        function resetHoverPill(clearFocus) {
          if (clearFocus !== false) {
            defectCursor = 0;
            if (typeof viewport !== "undefined" && viewport) viewport.focusedPoint = null;
          }
          hoverPill.className = "studio-hover-pill";
          hoverPill.textContent = defaultHoverHintText();
        }

        function formatPointReadout(pt) {
          if (!pt || !pt.valid || pt.devMm == null) return "";
          const s = pt.devMm >= 0 ? "+" : "";
          const tMm = lastScene && Number.isFinite(lastScene.tolMm) && lastScene.tolMm > 0 ? lastScene.tolMm : null;
          if (!tMm) return `Pt #${pt.idx} \u00b7 ${s}${pt.devMm.toFixed(4)} mm (${pt.inTol ? "IN TOLERANCE" : "OUT OF TOLERANCE"})`;
          const absD = Math.abs(pt.devMm);
          if (!pt.inTol) {
            return `Pt #${pt.idx} \u00b7 ${s}${pt.devMm.toFixed(4)} mm \u00b7 ${(absD - tMm).toFixed(4)} mm over \u00b1${tMm.toFixed(3)} (OUT OF TOLERANCE)`;
          }
          const spare = (tMm - absD).toFixed(4);
          if (absD >= tMm * 0.8) {
            return `Pt #${pt.idx} \u00b7 ${s}${pt.devMm.toFixed(4)} mm \u00b7 ${spare} mm to spare (CLOSE TO LIMIT \u00b7 IN TOL)`;
          }
          return `Pt #${pt.idx} \u00b7 ${s}${pt.devMm.toFixed(4)} mm \u00b7 ${spare} mm to spare (IN TOLERANCE)`;
        }

        function focusPointInView(pt) {
          if (!pt || !viewport || !viewport.scene) return;
          viewport.cam.target = [pt.x, pt.y, pt.z];
          viewport.focusedPoint = pt;
          const scTarget = Array.isArray(viewport.scene.target) ? viewport.scene.target : [0, 0, 0];
          const n = Array.isArray(pt.surfNormal) && pt.surfNormal.length === 3 ? pt.surfNormal : null;
          const dx = n ? n[0] : (pt.x - scTarget[0]);
          const dy = n ? n[1] : (pt.y - scTarget[1]);
          const dz = n ? n[2] : (pt.z - scTarget[2]);
          const len = Math.hypot(dx, dy, dz) || 1;
          const nx = dx / len, ny = dy / len, nz = dz / len;
          if (Math.abs(nz) > 0.82) {
            const rx = pt.x - scTarget[0];
            const ry = pt.y - scTarget[1];
            viewport.cam.yaw = (Math.hypot(rx, ry) > 1e-3) ? Math.atan2(rx, -ry) : -0.68;
            viewport.cam.pitch = nz >= 0 ? 0.62 : -0.62;
          } else {
            viewport.cam.yaw = Math.atan2(nx, -ny);
            viewport.cam.pitch = Math.max(-1.2, Math.min(1.2, Math.asin(Math.max(-0.9, Math.min(0.9, nz))) + 0.24));
          }
          viewport.cam.zoom = Math.max(viewport.cam.zoom || 1.0, 1.35);
          viewport.requestRender();
          hoverPill.className = "studio-hover-pill " + (pt.inTol ? (lastScene && lastScene.tolMm && Math.abs(pt.devMm) >= lastScene.tolMm * 0.8 ? "warn" : "ok") : "bad");
          hoverPill.textContent = formatPointReadout(pt);
        }

        function drawToleranceGauge(worstMm, tolMm, tone) {
          const show = alignStage === "after" && Number.isFinite(worstMm) && Number.isFinite(tolMm) && tolMm > 0;
          gaugeCanvas.hidden = !show;
          if (!show) return;
          const ctx = gaugeCanvas.getContext("2d");
          if (!ctx) return;
          const w = gaugeCanvas.width, h = gaugeCanvas.height;
          const theme = (WB.getThemeColors && WB.getThemeColors()) || { sheet: "#12171e", elevated: "#1b222b", rule: "#2b343e", ink: "#f5f7fa", ink2: "#b0bbc8", ok: "#64e6b0", ruby: "#ff8997", warn: "#ffce76" };
          ctx.clearRect(0, 0, w, h);
          const pad = 12, barY = 9, barH = 8, barW = w - pad * 2;
          const xLo = pad + barW * 0.24;
          const xMid = pad + barW * 0.5;
          const xHi = pad + barW * 0.76;
          // Full track (out-of-tolerance shoulders + nominal band)
          ctx.fillStyle = theme.elevated || theme.rule;
          ctx.fillRect(pad, barY, barW, barH);
          ctx.fillStyle = theme.ok;
          ctx.globalAlpha = 0.26;
          ctx.fillRect(xLo, barY, xHi - xLo, barH);
          ctx.globalAlpha = 1.0;
          ctx.strokeStyle = theme.rule;
          ctx.lineWidth = 1;
          ctx.strokeRect(pad + 0.5, barY + 0.5, barW - 1, barH - 1);
          // Tolerance limit ticks & zero mark
          ctx.fillStyle = theme.ok;
          ctx.fillRect(xLo - 1, barY - 2, 2, barH + 4);
          ctx.fillRect(xHi - 1, barY - 2, 2, barH + 4);
          ctx.fillStyle = theme.ink2 || theme.ink;
          ctx.fillRect(xMid - 0.5, barY - 2, 1, barH + 4);
          // Diamond needle at proportional deviation (±tol maps to ±26% of barW; ±2*tol clamps near ends)
          const ratio = Math.max(-1.85, Math.min(1.85, worstMm / tolMm));
          const nx = xMid + ratio * (barW * 0.26);
          const ny = barY + barH * 0.5;
          const r = 5.5;
          ctx.fillStyle = tone === "bad" ? theme.ruby : (tone === "warn" ? theme.warn : theme.ok);
          ctx.beginPath();
          ctx.moveTo(nx, ny - r);
          ctx.lineTo(nx + r, ny);
          ctx.lineTo(nx, ny + r);
          ctx.lineTo(nx - r, ny);
          ctx.closePath();
          ctx.fill();
          ctx.strokeStyle = theme.sheet;
          ctx.lineWidth = 1.5;
          ctx.stroke();
          // Tick labels aligned directly under ticks
          ctx.fillStyle = theme.ink2 || theme.ink;
          ctx.font = "600 10px ui-monospace, Menlo, monospace";
          ctx.textBaseline = "top";
          ctx.textAlign = "center";
          ctx.fillText(`-${tolMm.toFixed(3)}`, xLo, barY + barH + 5);
          ctx.fillText("0", xMid, barY + barH + 5);
          ctx.fillText(`+${tolMm.toFixed(3)} mm`, xHi, barY + barH + 5);
        }

        function renderOverlayCard() {
          const sum = computeCurrentSummary();
          setShareEnabled(!isBusy && modeKind !== "user_needs_units" && Boolean(lastScene));
          verdictBadge.className = "studio-verdict-badge " + sum.tone;
          verdictBadge.textContent = sum.verdict;
          sampleTagEl.hidden = !sum.isSample;
          partTitleEl.textContent = sum.title;
          metricBigEl.textContent = sum.bigText;
          metricSubEl.textContent = sum.subText;
          if (sum.marginText) {
            marginLineEl.hidden = false;
            marginLineEl.className = "studio-margin-line " + (sum.marginTone || "");
            marginLineEl.textContent = sum.marginText;
          } else {
            marginLineEl.hidden = true;
            marginLineEl.textContent = "";
          }
          drawToleranceGauge(sum.worstMm, sum.tolMm, sum.tone);

          // Plain-English 4-state point counts (Over, Close >80%, In tol, Under) when aligned
          stateCountsEl.textContent = "";
          if (alignStage === "after" && lastScene && lastScene.hasDevScale && Number.isFinite(lastScene.tolMm) && lastScene.tolMm > 0 && Array.isArray(lastScene.hoverPoints) && lastScene.hoverPoints.length) {
            let nOver = 0, nNear = 0, nIn = 0, nUnder = 0;
            const tMm = lastScene.tolMm;
            for (const hp of lastScene.hoverPoints) {
              if (!hp.valid || hp.devMm == null) continue;
              if (hp.devMm > tMm) nOver++;
              else if (hp.devMm < -tMm) nUnder++;
              else if (Math.abs(hp.devMm) >= tMm * 0.8) nNear++;
              else nIn++;
            }
            stateCountsEl.hidden = false;
            stateCountsEl.append(
              el("span", { className: "studio-st-over", textContent: `\u25b2 Over: ${nOver}` }),
              el("span", { className: "studio-st-near", textContent: `\u25c6 Near: ${nNear}` }),
              el("span", { className: "studio-st-in", textContent: `\u25cf In tol: ${nIn}` }),
              el("span", { className: "studio-st-under", textContent: `\u25bc Under: ${nUnder}` })
            );
          } else {
            stateCountsEl.hidden = true;
          }

          // Contextual actions inside the card
          cardActions.textContent = "";
          if ((modeKind === "sample_scan" || modeKind === "user_compare") && lastScanRes) {
            if (alignStage === "before") {
              cardActions.appendChild(el("button", {
                type: "button",
                className: "wb-mini-btn active",
                id: "wb-line-up-now",
                textContent: "Line it up \u2192",
                onclick: () => btnAfter.click(),
              }));
            } else if (lastScene && lastScene.worstPoint) {
              const failingPts = (lastScene.hoverPoints || [])
                .filter((p) => p.valid && !p.inTol)
                .sort((a, b) => Math.abs(b.devUm) - Math.abs(a.devUm));
              let nextDefectBtn = null;
              cardActions.appendChild(el("button", {
                type: "button",
                className: failingPts.length ? "wb-mini-btn danger" : "wb-mini-btn",
                id: "wb-focus-worst",
                textContent: "Focus Worst (W)",
                onclick: () => {
                  defectCursor = 0;
                  focusPointInView(lastScene.worstPoint);
                  if (nextDefectBtn) nextDefectBtn.textContent = `Next Defect \u00b7 1/${failingPts.length}`;
                },
              }));
              if (failingPts.length > 1) {
                nextDefectBtn = el("button", {
                  type: "button",
                  className: "wb-mini-btn",
                  id: "wb-next-defect",
                  textContent: `Next Defect \u00b7 ${failingPts.length} total`,
                  onclick: () => {
                    defectCursor = (defectCursor + 1) % failingPts.length;
                    focusPointInView(failingPts[defectCursor]);
                    nextDefectBtn.textContent = `Next Defect \u00b7 ${defectCursor + 1}/${failingPts.length}`;
                  },
                });
                cardActions.appendChild(nextDefectBtn);
              }
            }
          }
          if (modeKind === "user_needs_units" && loadedNominal && loadedScan) {
            const uBtns = el("div", { className: "studio-unit-btns" }, [
              ["mm", "Both mm"],
              ["in", "Both in"],
              ["m", "Both m"],
            ].map(([uVal, uLbl]) => el("button", {
              type: "button",
              className: "wb-mini-btn",
              id: "wb-confirm-unit-" + uVal,
              textContent: uLbl,
              onclick: () => {
                userCadUnit = uVal;
                userScanUnit = uVal;
                runUserCompare(false);
              },
            })));
            const cadUSel = el("select", { className: "wb-select-inline", id: "wb-cad-unit-pick", "aria-label": "CAD file unit" },
              [["mm", "CAD: mm"], ["in", "CAD: in"], ["m", "CAD: m"]].map(([v, t]) =>
                el("option", Object.assign({ value: v, textContent: t }, v === (userCadUnit || "mm") ? { selected: "selected" } : {}))
              ));
            const scanUSel = el("select", { className: "wb-select-inline", id: "wb-scan-unit-pick", "aria-label": "Scan file unit" },
              [["mm", "Scan: mm"], ["in", "Scan: in"], ["m", "Scan: m"]].map(([v, t]) =>
                el("option", Object.assign({ value: v, textContent: t }, v === (userScanUnit || "mm") ? { selected: "selected" } : {}))
              ));
            const mixBtn = el("button", {
              type: "button",
              className: "wb-mini-btn",
              id: "wb-confirm-unit-custom",
              textContent: "Compare Mixed Units",
              onclick: () => {
                userCadUnit = cadUSel.value || "mm";
                userScanUnit = scanUSel.value || "mm";
                runUserCompare(false);
              },
            });
            cardActions.appendChild(el("div", { className: "studio-unit-prompt" }, [
              el("span", { textContent: "Confirm source file units to compare:" }),
              uBtns,
              el("div", { className: "studio-unit-btns" }, [cadUSel, scanUSel, mixBtn]),
            ]));
          } else if (modeKind === "sample_inspect" && lastInspectRes) {
            if (lastInspectRes.pdf_base64 && typeof base64ToBytes === "function") {
              cardActions.appendChild(el("button", {
                type: "button",
                className: "wb-mini-btn",
                textContent: "Download PDF Report",
                onclick: () => {
                  triggerDownload(`${currentSlug()}-report.pdf`, base64ToBytes(lastInspectRes.pdf_base64), "application/pdf");
                  showToast("Downloaded deterministic PDF inspection report");
                },
              }));
            }
            if (lastInspectRes.form3_csv) {
              cardActions.appendChild(el("button", {
                type: "button",
                className: "wb-mini-btn",
                textContent: "AS9102 Form 3 CSV",
                onclick: () => {
                  triggerDownload(`${currentSlug()}-form3.csv`, lastInspectRes.form3_csv, "text/csv");
                  showToast("Downloaded AS9102 Form 3 CSV");
                },
              }));
            }
          } else if (modeKind === "user_single") {
            const needLabel = loadedNominal ? "Add a scan (.xyz/.csv/.ply) to compare" : "Add a CAD mesh (.stl/.obj) to compare";
            cardActions.appendChild(el("div", { className: "studio-drop-hint", textContent: needLabel }));
            cardActions.appendChild(el("button", {
              type: "button",
              className: "wb-mini-btn",
              textContent: "Add 2nd File\u2026",
              onclick: () => fileInput.click(),
            }));
          } else if (modeKind === "user_compare") {
            const cadSelInline = el("select", {
              className: "wb-select-inline",
              id: "wb-user-cad-unit-select",
              "aria-label": "CAD file units",
              onchange: (ev) => {
                userCadUnit = ev.target.value;
                runUserCompare(true);
              },
            }, [["mm", "CAD: mm"], ["in", "CAD: in"], ["m", "CAD: m"]].map(([v, t]) =>
              el("option", Object.assign({ value: v, textContent: t }, v === userCadUnit ? { selected: "selected" } : {}))
            ));
            const scanSelInline = el("select", {
              className: "wb-select-inline",
              id: "wb-user-scan-unit-select",
              "aria-label": "Scan file units",
              onchange: (ev) => {
                userScanUnit = ev.target.value;
                runUserCompare(true);
              },
            }, [["mm", "Scan: mm"], ["in", "Scan: in"], ["m", "Scan: m"]].map(([v, t]) =>
              el("option", Object.assign({ value: v, textContent: t }, v === userScanUnit ? { selected: "selected" } : {}))
            ));
            cardActions.append(cadSelInline, scanSelInline);
          }

          // Technical details (hidden cleanly behind Details disclosure)
          detailsBody.textContent = "";
          const addRow = (k, v) => {
            detailsBody.appendChild(el("div", {}, [
              el("strong", { textContent: k + ": " }),
              el("span", { className: "mono", textContent: v }),
            ]));
          };
          addRow("3D Renderer", viewport.backend === "webgpu" ? `WebGPU (${viewport.adapterName})` : viewport.adapterName);
          if (lastScanRes && (modeKind === "sample_scan" || modeKind === "user_compare")) {
            const icp = lastScanRes.icp || {};
            const a = lastScanRes.after_stats || {};
            const b = lastScanRes.before_stats || {};
            addRow("RMS Before \u2192 After", `${(b.rms_um * 0.001).toFixed(4)} \u2192 ${(a.rms_um * 0.001).toFixed(4)} mm`);
            addRow("ICP Status", `${icp.status || "\u2014"} (${icp.iterations || 0} iters, ${lastKernelMs.toFixed(1)} ms)`);
            const ptSummary = modeKind === "user_compare" && userScanTotalPts > lastScanRes.point_count
              ? `${lastScanRes.point_count} of ${userScanTotalPts.toLocaleString()} source pts (${a.no_match || 0} unmatched)`
              : `${lastScanRes.point_count} pts (${a.no_match || 0} unmatched)`;
            addRow("Points Evaluated", ptSummary);
            if (modeKind === "user_compare" && userCadUnit && userScanUnit) {
              addRow("Confirmed Units", userCadUnit === userScanUnit ? userCadUnit : `CAD ${userCadUnit}, Scan ${userScanUnit}`);
            }
            if (lastScene && lastScene.projectedInwardCount > 0) {
              addRow("Surface Display", `${lastScene.projectedInwardCount} inward-deviation dots drawn on nominal CAD surface (hover & stats show true measured values)`);
            }
            addRow("Engine Thread", lastViaWorker ? "Off-thread Web Worker" : "Main thread");
            if (lastVerifiedDigest) addRow("Result SHA-256", lastVerifiedDigest);
          } else if (lastInspectRes && modeKind === "sample_inspect") {
            for (const c of (lastInspectRes.characteristics || [])) {
              addRow(`#${c.balloon} ${c.label}`, `${c.formatted_mm} (${c.outcome})`);
            }
            addRow("Rules", "Provisional GD&T interpretation (not independently reviewed)");
            if (lastVerifiedDigest) addRow("Result SHA-256", lastVerifiedDigest);
          } else if (loadedNominal || loadedScan) {
            const p = (loadedNominal || loadedScan).parsed;
            addRow("Format", p.format);
            addRow("Source Counts", `${p.totalTriangles.toLocaleString()} tris \u00b7 ${p.totalPoints.toLocaleString()} pts`);
            if (p.totalTriangles > p.displayedTriangles || p.totalPoints > p.displayedPoints) {
              addRow("Preview Display", `${p.displayedTriangles.toLocaleString()} tris \u00b7 ${p.displayedPoints.toLocaleString()} pts (bounds exact over 100%)`);
            }
            addRow("Origin Offset (f64)", `(${p.origin[0].toFixed(3)}, ${p.origin[1].toFixed(3)}, ${p.origin[2].toFixed(3)})`);
          }
          if (WB.TAB_CLI_SNIPPETS && WB.TAB_CLI_SNIPPETS.webgpu3d) {
            detailsBody.appendChild(el("button", {
              type: "button",
              className: "wb-mini-btn",
              id: "wb-studio-copy-cli",
              textContent: "Copy Reproducible CLI Command",
              onclick: () => {
                if (typeof WB.copyText === "function") WB.copyText(WB.TAB_CLI_SNIPPETS.webgpu3d, "Copied CLI command");
                showToast("Copied CLI command");
              },
            }));
          }
          drawColorScale();
        }

        const viewport = new WebGpuViewport(canvas, {
          hudCanvas,
          onStatus(backend, adapterName) {
            if (typeof WB.setGpuStatus === "function") WB.setGpuStatus({ backend, adapterName });
            renderOverlayCard();
          },
          onPreset() {
            resetHoverPill(true);
          },
          onHover(pt) {
            if (!pt) {
              resetHoverPill(false);
              return;
            }
            if (pt.isFitResidual && pt.devMm != null) {
              const s = pt.devMm >= 0 ? "+" : "";
              hoverPill.className = "studio-hover-pill";
              hoverPill.textContent = `Bore #${pt.idx} \u00b7 fit residual ${s}${pt.devMm.toFixed(4)} mm (cylinder form only)`;
            } else if (pt.valid && pt.devMm != null) {
              const tMm = lastScene && Number.isFinite(lastScene.tolMm) && lastScene.tolMm > 0 ? lastScene.tolMm : null;
              const isNear = Boolean(pt.inTol && tMm && Math.abs(pt.devMm) >= tMm * 0.8);
              hoverPill.className = "studio-hover-pill " + (!pt.inTol ? "bad" : (isNear ? "warn" : "ok"));
              hoverPill.textContent = formatPointReadout(pt);
            } else {
              hoverPill.className = "studio-hover-pill";
              hoverPill.textContent = `${pt.label || "Pt #" + pt.idx} \u00b7 (${pt.worldX.toFixed(2)}, ${pt.worldY.toFixed(2)}, ${pt.worldZ.toFixed(2)}) mm`;
            }
          },
        });
        viewport.setPointSize(5.5);
        viewport.init();

        // Sync Align Before/After toggle buttons
        function syncAlignButtons() {
          const showAlign = modeKind === "sample_scan" || modeKind === "user_compare";
          alignSeg.hidden = !showAlign;
          tolSel.hidden = !showAlign;
          btnBefore.classList.toggle("active", alignStage === "before");
          btnAfter.classList.toggle("active", alignStage === "after");
        }
        btnBefore.onclick = () => {
          alignStage = "before";
          syncAlignButtons();
          if (lastScanRes) {
            lastScene = buildScanCompareScene(lastScanRes, { stage: "before" });
            viewport.setScene(lastScene, { preserveView: true });
            resetHoverPill(true);
            renderOverlayCard();
          }
        };
        btnAfter.onclick = () => {
          alignStage = "after";
          syncAlignButtons();
          if (lastScanRes) {
            lastScene = buildScanCompareScene(lastScanRes, { stage: "after" });
            viewport.setScene(lastScene, { preserveView: true });
            resetHoverPill(true);
            renderOverlayCard();
          }
        };

        sampleSel.addEventListener("change", () => {
          viewport.stopVideoRecording(true);
          const pick = SAMPLES.find((s) => s.id === sampleSel.value) || SAMPLES[0];
          activeSample = pick.id;
          modeKind = pick.kind;
          loadedNominal = null;
          loadedScan = null;
          userCadUnit = null;
          userScanUnit = null;
          userScanTotalPts = 0;
          userScanEvaluatedPts = 0;
          compareError = null;
          lastDiag = null;
          lastScene = null;
          lastScanRes = null;
          lastInspectRes = null;
          lastVerifiedDigest = null;
          viewport.setScene(null);
          resetHoverPill(true);
          setShareEnabled(false);
          fileInput.value = "";
          if (pick.defaultTolUm) {
            tolUm = pick.defaultTolUm;
            tolSel.value = String(tolUm);
          }
          alignStage = "after";
          syncAlignButtons();
          runActive();
        });

        tolSel.addEventListener("change", () => {
          tolUm = Number(tolSel.value) || 25;
          resetHoverPill(true);
          if (modeKind === "user_compare") runUserCompare(true);
          else if (modeKind === "sample_scan") runSampleScan(true);
        });

        clipRange.addEventListener("input", () => {
          if (!viewport.scene) return;
          const [z0, z1] = viewport.scene.zRange;
          currentClipPct = Number(clipRange.value);
          const pct = currentClipPct / 100;
          const z = pct >= 0.995 ? z1 + 2.0 : z0 + (z1 - z0) * pct;
          clipLabel.textContent = pct >= 0.995 ? "Section: off" : `Z \u2264 ${z.toFixed(2)}`;
          viewport.setClipZ(z);
        });
        ptSizeSel.addEventListener("change", () => {
          viewport.setPointSize(Number(ptSizeSel.value) || 4.5);
        });
        colorSel.addEventListener("change", () => {
          colorMode = colorSel.value;
          if (modeKind === "user_single") {
            const active = loadedNominal || loadedScan;
            if (active) {
              const sc = buildUserScene(active.parsed, colorMode);
              lastScene = sc;
              viewport.setScene(sc, { preserveView: true });
              renderOverlayCard();
            }
          }
        });

        // Share Actions
        copyPngBtn.onclick = async () => {
          closePopovers();
          try {
            const blob = await viewport.capturePngBlob(buildHudMeta());
            if (navigator.clipboard && typeof ClipboardItem !== "undefined") {
              await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
              showToast("Copied PNG screenshot to clipboard");
            } else {
              triggerDownload(`${currentSlug()}-metrologymaven.png`, blob, "image/png");
              showToast("Downloaded PNG screenshot");
            }
          } catch (err) {
            showToast("Screenshot failed: " + String(err && err.message ? err.message : err), true);
          }
        };
        pngBtn.onclick = async () => {
          closePopovers();
          try {
            const blob = await viewport.capturePngBlob(buildHudMeta());
            triggerDownload(`${currentSlug()}-metrologymaven.png`, blob, "image/png");
            showToast("Downloaded PNG screenshot");
          } catch (err) {
            showToast("PNG export failed: " + String(err && err.message ? err.message : err), true);
          }
        };
        async function runVideoMode(mode) {
          closePopovers();
          if (isRecording) {
            viewport.stopVideoRecording(false);
            return;
          }
          if (!lastScene || isBusy || modeKind === "user_needs_units") return;
          const recSeq = runSeq;
          const recSlug = currentSlug();
          isRecording = true;
          recPill.hidden = false;
          recPill.textContent = mode === "turntable" ? "\u25cf REC 360\u00b0 0.0 / 6.0s" : "\u25cf REC LIVE 0.0s";
          spinVideoBtn.disabled = mode !== "turntable";
          liveVideoBtn.textContent = mode === "live" ? "Stop & Save Video" : "Record Live Video";
          liveVideoBtn.className = mode === "live" ? "studio-ctrl-btn danger" : "studio-ctrl-btn";
          if (mode === "turntable") spinVideoBtn.textContent = "Stop 360\u00b0 Early";
          try {
            const res = await viewport.startVideoRecording({
              mode,
              durationMs: 6000,
              getHudMeta: buildHudMeta,
              onTick(ms, total) {
                recPill.textContent = total
                  ? `\u25cf REC 360\u00b0 ${(ms / 1000).toFixed(1)} / ${(total / 1000).toFixed(1)}s`
                  : `\u25cf REC LIVE ${(ms / 1000).toFixed(1)}s`;
              },
            });
            if (runSeq !== recSeq || !lastScene) return;
            triggerDownload(`${recSlug}-${mode === "turntable" ? "360" : "live"}.${res.ext}`, res.blob, res.mimeType);
            showToast(`Saved ${res.ext.toUpperCase()} video (${(res.durationMs / 1000).toFixed(1)}s)`);
          } catch (err) {
            if (err && err.message === "recording_aborted") {
              showToast("Video recording cancelled (scene changed)");
            } else {
              showToast("Video unavailable: " + String(err && err.message ? err.message : err), true);
            }
          } finally {
            isRecording = false;
            recPill.hidden = true;
            spinVideoBtn.textContent = "Record 360\u00b0 Video (6s)";
            liveVideoBtn.textContent = "Record Live Video";
            liveVideoBtn.className = "studio-ctrl-btn";
            setShareEnabled(!isBusy && modeKind !== "user_needs_units" && Boolean(lastScene));
          }
        }
        spinVideoBtn.onclick = () => runVideoMode("turntable");
        liveVideoBtn.onclick = () => runVideoMode("live");
        shareHtmlBtn.onclick = () => {
          closePopovers();
          if (!lastScene) return;
          const htmlDoc = buildShareable3dHtml(lastScene, buildHudMeta());
          triggerDownload(`${currentSlug()}-3d-report.html`, htmlDoc, "text/html");
          showToast(`Saved offline 3D HTML (${(htmlDoc.length / 1024).toFixed(0)} KB)`);
        };
        feedbackBtn.onclick = () => {
          closePopovers();
          feedbackBox.hidden = !feedbackBox.hidden;
          if (!feedbackBox.hidden) refreshFeedbackPreview();
        };

        // --- Real Rust Sample & 2-File Compare Runners ---
        async function runSampleScan(preserveView) {
          const seq = ++runSeq;
          isBusy = true;
          compareError = null;
          lastVerifiedDigest = null;
          lastInspectRes = null;
          if (!preserveView) {
            lastScene = null;
            lastScanRes = null;
          }
          renderOverlayCard();
          const req = {
            op: "workbench.scan_compare",
            params: { preset: activeSample, metric: "point_to_plane", tol_um: tolUm },
          };
          const exec = typeof callKernelAsync === "function"
            ? await callKernelAsync(req, { tabId: "webgpu3d", source: "webgpu3d" })
            : callKernel(req, { tabId: "webgpu3d", source: "webgpu3d" });
          if (seq !== runSeq) return;
          isBusy = false;
          if (!exec || !exec.ok || !exec.result) {
            lastScene = null;
            lastScanRes = null;
            lastVerifiedDigest = null;
            compareError = "Sample engine call failed: " + ((exec && exec.error) || "timeout");
            modeKind = "user_error";
            showToast(compareError, true);
            renderOverlayCard();
            return;
          }
          lastViaWorker = Boolean(exec.viaWorker);
          lastKernelMs = typeof exec.ms === "number" ? exec.ms : 0;
          lastScanRes = exec.result;
          lastVerifiedDigest = exec.digest || null;
          lastScene = buildScanCompareScene(exec.result, { stage: alignStage });
          if (!preserveView) {
            currentClipPct = 100;
            clipRange.value = "100";
            clipLabel.textContent = "Section: off";
          }
          viewport.setScene(lastScene, { preserveView: Boolean(preserveView) });
          resetHoverPill(true);
          renderOverlayCard();
        }

        async function runSampleInspect(preserveView) {
          const seq = ++runSeq;
          isBusy = true;
          compareError = null;
          lastVerifiedDigest = null;
          lastScanRes = null;
          if (!preserveView) {
            lastScene = null;
            lastInspectRes = null;
          }
          renderOverlayCard();
          const req = { op: "workbench.inspect_part", params: { preset: activeSample, include_artifacts: true } };
          const exec = typeof callKernelAsync === "function"
            ? await callKernelAsync(req, { tabId: "webgpu3d", source: "webgpu3d" })
            : callKernel(req, { tabId: "webgpu3d", source: "webgpu3d" });
          if (seq !== runSeq) return;
          isBusy = false;
          if (!exec || !exec.ok || !exec.result) {
            lastScene = null;
            lastInspectRes = null;
            lastVerifiedDigest = null;
            compareError = "Sample inspection failed: " + ((exec && exec.error) || "timeout");
            modeKind = "user_error";
            showToast(compareError, true);
            renderOverlayCard();
            return;
          }
          lastViaWorker = Boolean(exec.viaWorker);
          lastKernelMs = typeof exec.ms === "number" ? exec.ms : 0;
          lastInspectRes = exec.result;
          lastVerifiedDigest = exec.digest || null;
          lastScene = buildInspectPartScene(exec.result);
          if (!preserveView) {
            currentClipPct = 100;
            clipRange.value = "100";
            clipLabel.textContent = "Section: off";
          }
          viewport.setScene(lastScene, { preserveView: Boolean(preserveView) });
          resetHoverPill(true);
          renderOverlayCard();
        }

        function showUserCompareFailure(nomSnap, scanSnap, reason) {
          modeKind = "user_error";
          compareError = reason;
          lastScanRes = null;
          lastInspectRes = null;
          lastVerifiedDigest = null;
          syncAlignButtons();
          lastScene = buildCombinedUserPreviewScene(nomSnap, scanSnap);
          if (lastScene) {
            currentClipPct = 100;
            clipRange.value = "100";
            clipLabel.textContent = "Section: off";
            viewport.setScene(lastScene, { preserveView: false });
          }
          renderOverlayCard();
          showToast(reason, true);
        }

        async function runUserCompare(preserveView) {
          const nomSnap = loadedNominal;
          const scanSnap = loadedScan;
          if (!nomSnap || !scanSnap) return;
          const seq = ++runSeq;
          compareError = null;
          lastVerifiedDigest = null;
          lastInspectRes = null;
          lastScanRes = null;
          if (!userCadUnit || !userScanUnit) {
            modeKind = "user_needs_units";
            syncAlignButtons();
            lastScene = buildCombinedUserPreviewScene(nomSnap, scanSnap);
            if (lastScene) viewport.setScene(lastScene, { preserveView: false });
            renderOverlayCard();
            showToast("Confirm source units (mm, in, or m) before comparing");
            return;
          }
          const cadUnitSnap = userCadUnit;
          const scanUnitSnap = userScanUnit;
          if (scanSnap.parsed.headerUnit && scanSnap.parsed.headerUnit !== scanUnitSnap) {
            showUserCompareFailure(
              nomSnap,
              scanSnap,
              `Scan file header declares ${scanSnap.parsed.headerUnit}, which disagrees with selected ${scanUnitSnap} unit — choose matching units.`
            );
            return;
          }
          if (nomSnap.bytes.byteLength > 512 * 1024) {
            showUserCompareFailure(nomSnap, scanSnap, "CAD mesh exceeds 512 KiB browser WASM compare limit — showing uploaded geometry in visual preview only.");
            return;
          }
          const scanPts = scanSnap.parsed.sampleWorldPointsF64;
          if (!Array.isArray(scanPts) || scanPts.length < 12) {
            showUserCompareFailure(nomSnap, scanSnap, "Need a point cloud with at least 12 points for scan-to-CAD comparison.");
            return;
          }
          isBusy = true;
          renderOverlayCard();
          const req = {
            op: "workbench.scan_compare",
            params: {
              cad_mesh_base64: bytesToBase64(nomSnap.bytes),
              cad_unit: cadUnitSnap,
              cad_file_name: nomSnap.parsed.filename.slice(0, 120),
              scan_points: scanPts,
              unit: scanUnitSnap,
              metric: "point_to_plane",
              tol_um: tolUm,
            },
          };
          showToast("Running local Rust scan-to-CAD alignment\u2026");
          const exec = typeof callKernelAsync === "function"
            ? await callKernelAsync(req, { tabId: "webgpu3d", source: "webgpu3d-compare" })
            : callKernel(req, { tabId: "webgpu3d", source: "webgpu3d-compare" });
          if (seq !== runSeq || loadedNominal !== nomSnap || loadedScan !== scanSnap) return;
          isBusy = false;
          if (!exec || !exec.ok || !exec.result) {
            showUserCompareFailure(nomSnap, scanSnap, formatPlainCompareError(exec && exec.error));
            return;
          }
          modeKind = "user_compare";
          userScanTotalPts = scanSnap.parsed.totalPoints || scanPts.length;
          userScanEvaluatedPts = exec.result.point_count || scanPts.length;
          syncAlignButtons();
          lastViaWorker = Boolean(exec.viaWorker);
          lastKernelMs = typeof exec.ms === "number" ? exec.ms : 0;
          lastScanRes = exec.result;
          lastVerifiedDigest = exec.digest || null;
          lastScene = buildScanCompareScene(exec.result, { stage: alignStage });
          if (!preserveView) {
            currentClipPct = 100;
            clipRange.value = "100";
            clipLabel.textContent = "Section: off";
          }
          viewport.setScene(lastScene, { preserveView: Boolean(preserveView) });
          resetHoverPill(true);
          renderOverlayCard();
          const sampledTag = userScanTotalPts > userScanEvaluatedPts ? ` (sampled from ${userScanTotalPts.toLocaleString()})` : "";
          const unitDisp = cadUnitSnap === scanUnitSnap ? cadUnitSnap : `CAD:${cadUnitSnap}/Scan:${scanUnitSnap}`;
          showToast(`Compared ${exec.result.point_count} scan pts${sampledTag} against ${nomSnap.parsed.filename} (${unitDisp})`);
        }

        async function handleDroppedFiles(fileList) {
          const files = Array.from(fileList || []).filter(Boolean).slice(0, 2);
          if (!files.length) return;
          const startSeq = runSeq;
          // Preflight size and parse BEFORE wiping active view so dropping an unsupported file (e.g. .step) leaves the current view intact.
          const entries = [];
          for (const f of files) {
            if (typeof f.size === "number" && f.size > MAX_BROWSER_BYTES) {
              if (runSeq !== startSeq) return;
              lastDiag = {
                ok: false,
                filename: sanitizeFilename(f.name),
                ext: fileExtension(f.name),
                byteLength: f.size,
                errorCode: "FILE_TOO_LARGE",
                errorMessage: "File exceeds the current 64 MiB file-size limit (shared by Browser Studio and fid-desktop today). Decimate or split the file to <= 64 MiB.",
              };
              fbCatSel.value = "format_request";
              showToast(lastDiag.errorMessage, true);
              return;
            }
            const buf = await f.arrayBuffer();
            if (runSeq !== startSeq) return;
            const u8 = new Uint8Array(buf);
            const parsed = parseGeometryFile(f.name, u8);
            if (!parsed.ok) {
              lastDiag = parsed;
              fbCatSel.value = parsed.errorCode === "UNSUPPORTED_FORMAT" ? "format_request" : "broken_file";
              showToast(parsed.errorMessage, true);
              return;
            }
            entries.push({ parsed, bytes: u8 });
          }
          if (runSeq !== startSeq) return;

          // All dropped files parsed cleanly: NOW atomically abort any active recording, invalidate in-flight compares, and clear prior state.
          viewport.stopVideoRecording(true);
          ++runSeq;
          isBusy = false;
          compareError = null;
          lastVerifiedDigest = null;
          lastScanRes = null;
          lastInspectRes = null;
          setShareEnabled(false);

          if (entries.length === 2) {
            const meshEntry = entries.find((x) => x.parsed.totalTriangles > 0 && (x.parsed.ext === "stl" || x.parsed.ext === "obj"));
            const scanEntry = entries.find((x) => x !== meshEntry && x.parsed.sampleWorldPointsF64 && x.parsed.sampleWorldPointsF64.length >= 12);
            if (meshEntry && scanEntry) {
              loadedNominal = meshEntry;
              loadedScan = scanEntry;
              userCadUnit = null;
              userScanUnit = null;
              alignStage = "after";
              await runUserCompare(false);
              return;
            }
            const bothMeshes = entries.every((x) => x.parsed.totalTriangles > 0);
            if (bothMeshes) {
              modeKind = "user_single";
              loadedNominal = entries[0];
              loadedScan = null;
              userCadUnit = null;
              userScanUnit = null;
              lastDiag = entries[0].parsed;
              colorMode = "metal";
              colorSel.value = colorMode;
              syncAlignButtons();
              lastScene = buildUserScene(entries[0].parsed, colorMode);
              viewport.setScene(lastScene, { preserveView: false });
              renderOverlayCard();
              showToast("Dropped 2 meshes: Studio compares a CAD mesh (.stl/.obj) against a point cloud scan (.ply/.xyz/.csv). Showing 1st mesh.", true);
              return;
            }
          }

          const one = entries[0];
          const isMesh = one.parsed.totalTriangles > 0 && (one.parsed.ext === "stl" || one.parsed.ext === "obj");
          const isCloud = one.parsed.sampleWorldPointsF64 && one.parsed.sampleWorldPointsF64.length >= 12;
          // Pair CAD + scan cleanly; replacing a scan ALWAYS resets userScanUnit so units must be reconfirmed.
          if ((modeKind === "user_single" || modeKind === "user_compare" || modeKind === "user_needs_units" || modeKind === "user_error")
              && loadedNominal && isCloud && !isMesh) {
            loadedScan = one;
            userScanUnit = null;
            alignStage = "after";
            await runUserCompare(false);
            return;
          }
          if (modeKind === "user_single" && loadedScan && !loadedNominal && isMesh) {
            loadedNominal = one;
            userCadUnit = null;
            alignStage = "after";
            await runUserCompare(false);
            return;
          }

          // Single-file local preview (neutral Studio Metal shading, View Only — never fake deviation!)
          modeKind = "user_single";
          loadedNominal = isMesh ? one : null;
          loadedScan = isMesh ? null : one;
          userCadUnit = null;
          userScanUnit = null;
          userScanTotalPts = 0;
          userScanEvaluatedPts = 0;
          lastDiag = one.parsed;
          colorMode = one.parsed.pointColors ? "source_rgb" : "metal";
          colorSel.value = colorMode;
          syncAlignButtons();
          lastScene = buildUserScene(one.parsed, colorMode);
          currentClipPct = 100;
          clipRange.value = "100";
          clipLabel.textContent = "Section: off";
          viewport.setScene(lastScene, { preserveView: false });
          resetHoverPill(true);
          renderOverlayCard();
          showToast(`Opened ${one.parsed.filename} locally (0 B uploaded)`);
        }

        stageWrap.addEventListener("dragover", (ev) => { ev.preventDefault(); stageWrap.classList.add("dragover"); });
        stageWrap.addEventListener("dragleave", () => stageWrap.classList.remove("dragover"));
        stageWrap.addEventListener("drop", (ev) => {
          ev.preventDefault();
          stageWrap.classList.remove("dragover");
          if (ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files.length) {
            handleDroppedFiles(ev.dataTransfer.files);
          }
        });
        fileInput.addEventListener("change", () => {
          if (fileInput.files && fileInput.files.length) handleDroppedFiles(fileInput.files);
          fileInput.value = "";
        });

        async function runActive() {
          if (modeKind === "sample_scan") await runSampleScan(false);
          else if (modeKind === "sample_inspect") await runSampleInspect(false);
          else if (modeKind === "user_compare") await runUserCompare(false);
          else viewport.requestRender();
        }

        if (typeof document !== "undefined") {
          document.addEventListener("keydown", (ev) => {
            if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
            const tag = ev.target && ev.target.tagName ? String(ev.target.tagName).toUpperCase() : "";
            if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
            if ((ev.key === "w" || ev.key === "W") && lastScene && lastScene.worstPoint && alignStage === "after") {
              defectCursor = 0;
              focusPointInView(lastScene.worstPoint);
            }
          });
        }

        syncAlignButtons();
        panel.append(topBar, feedbackBox, stageWrap);
        return {
          run: () => { runActive(); },
          renderCanvas: () => { viewport.requestRender(); renderOverlayCard(); },
        };
      },
    });
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {
      POINT_WGSL,
      MESH_WGSL,
      LINE_WGSL,
      SUPPORTED_BROWSER_EXTS,
      MAX_COMPARE_POINTS,
      sizeBucketLabel,
      deviationColor,
      signedDevColor,
      cssColorToRgba,
      buildCameraUniforms,
      scenePointPull,
      pointPullFor,
      isWorstCalloutVisible,
      pickHoverPoint,
      buildSceneGeometry,
      buildScanCompareScene,
      buildInspectPartScene,
      probeWebGpu,
      WebGpuViewport,
      compositeFrameWithHud,
      parseGeometryFile,
      buildUserScene,
      buildShareable3dHtml,
      buildFeedbackDiagnostic,
      buildIssueUrl,
    };
  }
})();
