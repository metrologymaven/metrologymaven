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
  if (clip.w <= 0.0001) {
    o.pos = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    return o;
  }
  let px_ndc = (vec2<f32>(u.screen_clip.z) / max(u.screen_clip.xy, vec2<f32>(1.0))) * clip.w;
  clip.x += c.x * px_ndc.x;
  clip.y += c.y * px_ndc.y;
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
  function buildCameraUniforms(cam, width, height, clipZ, pointPx) {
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

    const buf = new Float32Array(32);
    buf.set(mvp, 0);
    buf.set([right[0], right[1], right[2], 0], 16);
    buf.set([up[0], up[1], up[2], 0], 20);
    buf.set([forward[0], forward[1], forward[2], 0], 24);
    buf.set([width, height, pointPx, clipZ], 28);
    return { buf, mvp, eye, right, up, forward };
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
      this.meshBuf = null;
      this.lineBuf = null;
      this.scene = null;
      this.clipZ = 1000.0;
      this.pointPx = 3.2;
      this.lastFrameMs = 0;
      this.rafId = null;
      this.cam = { yaw: -0.68, pitch: 0.48, zoom: 1.0, radius: 64, target: [0, 0, 0] };
      this.dragging = false;
      this.panning = false;
      this.lastX = 0;
      this.lastY = 0;
      this._ctrlAbort = null;
      this._ro = null;
      this._webgpuBound = false;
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
        this.dragging = true;
        this.panning = ev.shiftKey || ev.button === 2;
        this.lastX = ev.clientX;
        this.lastY = ev.clientY;
        if (c.setPointerCapture) c.setPointerCapture(ev.pointerId);
      }, sig);
      c.addEventListener("contextmenu", (ev) => ev.preventDefault(), sig);
      c.addEventListener("pointermove", (ev) => {
        if (!this.dragging) return;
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
      const stop = () => { this.dragging = false; this.panning = false; };
      c.addEventListener("pointerup", stop, sig);
      c.addEventListener("pointercancel", stop, sig);
      c.addEventListener("wheel", (ev) => {
        ev.preventDefault();
        this.cam.zoom = Math.max(0.35, Math.min(5.0, this.cam.zoom * (ev.deltaY < 0 ? 1.12 : 0.89)));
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
        context.configure({ device, format, alphaMode: "opaque" });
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
            buffers: [{
              arrayStride: 24,
              stepMode: "instance",
              attributes: [
                { shaderLocation: 0, offset: 0, format: "float32x3" },
                { shaderLocation: 1, offset: 12, format: "float32x3" },
              ],
            }],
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

    setScene(scene) {
      this.scene = scene;
      this.cam.target = scene.target.slice();
      this.cam.radius = scene.radius;
      this.clipZ = scene.zRange[1] + 2.0;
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
      if (this.scene) this.cam.target = this.scene.target.slice();
      if (name === "iso") { this.cam.yaw = -0.68; this.cam.pitch = 0.48; this.cam.zoom = 1.0; }
      else if (name === "top") { this.cam.yaw = 0.0; this.cam.pitch = 1.47; this.cam.zoom = 1.05; }
      else if (name === "front") { this.cam.yaw = 0.0; this.cam.pitch = 0.03; this.cam.zoom = 1.05; }
      else if (name === "side") { this.cam.yaw = -1.57; this.cam.pitch = 0.03; this.cam.zoom = 1.05; }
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
      if (this.meshBuf) this.meshBuf.destroy();
      if (this.lineBuf) this.lineBuf.destroy();
      this.pointBuf = makeBuf(this.scene.points);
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
      if (!this.scene) return;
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
      } else {
        this._renderCanvas2d(cssW, cssH, dpr, theme);
      }
      this.lastFrameMs = (typeof performance !== "undefined" ? performance.now() : Date.now()) - t0;
      if (this.opts.onFrame) this.opts.onFrame(this.lastFrameMs);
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
      const { buf } = buildCameraUniforms(this.cam, w, h, this.clipZ, this.pointPx * dpr);
      d.queue.writeBuffer(this.uniformBuf, 0, buf);
      const bg = cssColorToRgba(theme.paper);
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
      if (this.pointBuf && this.scene.pointCount > 0) {
        pass.setPipeline(this.pointPipe);
        pass.setVertexBuffer(0, this.pointBuf);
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
      ctx.fillStyle = theme.paper;
      ctx.fillRect(0, 0, cssW, cssH);

      const { mvp } = buildCameraUniforms(this.cam, cssW, cssH, this.clipZ, this.pointPx);
      const proj = (x, y, z) => {
        const cx = mvp[0] * x + mvp[4] * y + mvp[8] * z + mvp[12];
        const cy = mvp[1] * x + mvp[5] * y + mvp[9] * z + mvp[13];
        const cw = mvp[3] * x + mvp[7] * y + mvp[11] * z + mvp[15];
        if (cw <= 0.05) return null;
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

      // Shaded mesh triangles (painter-sorted back-to-front in Canvas2D fallback)
      if (this.scene.triCount > 0) {
        const m = this.scene.mesh;
        const tris = [];
        const step = this.scene.triCount > 4500 ? 2 : 1;
        for (let t = 0; t < this.scene.triCount; t += step) {
          const o = t * 27;
          if (m[o + 2] > this.clipZ && m[o + 11] > this.clipZ && m[o + 20] > this.clipZ) continue;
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

      // Point cloud splats (gracefully strided in software Canvas2D if > 20k points; WebGPU draws 100%)
      if (this.scene.pointCount > 0) {
        const pts = this.scene.points;
        const stride = Math.max(1, Math.ceil(this.scene.pointCount / 20000));
        const sz = Math.max(1.5, this.pointPx * 0.75);
        for (let i = 0; i < this.scene.pointCount; i += stride) {
          const o = i * 6;
          if (pts[o + 2] > this.clipZ) continue;
          const p = proj(pts[o], pts[o + 1], pts[o + 2]);
          if (!p) continue;
          const r = Math.round(pts[o + 3] * 255);
          const g = Math.round(pts[o + 4] * 255);
          const b = Math.round(pts[o + 5] * 255);
          ctx.fillStyle = `rgb(${r},${g},${b})`;
          ctx.fillRect(p[0] - sz * 0.5, p[1] - sz * 0.5, sz, sz);
        }
      }
      ctx.restore();
    }
  }

  // Register Tab 44 onto window.MMWorkbench if running in browser workbench.
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (WB) {
    WB.WebGpuViewport = WebGpuViewport;
    WB.probeWebGpu = probeWebGpu;

    probeWebGpu().then((info) => {
      if (typeof WB.setGpuStatus === "function") WB.setGpuStatus(info);
    });

    WB.registerTab({
      id: "webgpu3d",
      label: "44. WebGPU 3D Studio",
      category: "scan3d",
      cli: 'echo \'{"op":"workbench.inspect_part","params":{"preset":"manifold_pass"}}\' | cargo run -q -p fid-guide-wasm',
      mount(panel) {
        const { el, callKernelAsync, callKernel, renderKV } = WB;
        let curPreset = "bore_cloud";
        let curPoints = 25000;
        let lastKernelDigest = "—";
        let lastKernelMs = 0;
        let lastThreadLabel = "Main thread";

        const presetBar = el("div", { className: "lab-bar" });
        const densityBar = el("div", { className: "lab-bar" });
        const viewBar = el("div", { className: "wb-gpu-bar" });
        const hudBar = el("div", { className: "wb-gpu-hud" });
        const canvas = el("canvas", {
          className: "wb-gpu-canvas",
          "aria-label": "Native WebGPU 3D metrology viewport (orbit with drag, pan with Shift+drag, zoom with scroll, rotate with Arrow keys)",
        });
        const kpiWrap = el("div");
        const clipLabel = el("span", { className: "mono", textContent: "Z-Clip: off" });
        const clipRange = el("input", {
          type: "range",
          className: "wb-gpu-range",
          min: "0",
          max: "100",
          value: "100",
          "aria-label": "Z-axis section clip plane",
        });

        const backendPill = el("span", { className: "pill p", textContent: "3D: Probing WebGPU…" });
        const workerPill = el("span", { className: "pill spec", textContent: "WASM: Initializing…" });
        const fpsPill = el("span", { className: "pill spec", textContent: "Frame: — ms" });
        hudBar.append(backendPill, workerPill, fpsPill);

        let runSeq = 0;
        let lastScene = null;
        let lastViaWorker = false;

        function updateKpi() {
          if (!lastScene) return;
          renderKV(kpiWrap, [
            ["3D Backend", viewport.backend === "webgpu" ? "WebGPU (Reversed-Z + Studio GGX)" : "Canvas2D Software Fallback", viewport.backend === "webgpu" ? "ok" : ""],
            ["WASM Execution", lastThreadLabel, lastViaWorker ? "ok" : ""],
            ["Scene Primitives", `${lastScene.pointCount.toLocaleString()} pts · ${lastScene.triCount.toLocaleString()} tris`],
            ["Kernel Latency", `${lastKernelMs.toFixed(1)} ms (D0)`],
            ["D0 Result Digest", lastKernelDigest.length > 26 ? lastKernelDigest.slice(0, 26) + "…" : lastKernelDigest],
            ["Determinism Class", "C1/C2: Visual N · Kernel D0"],
          ]);
        }

        const viewport = new WebGpuViewport(canvas, {
          onStatus(backend, adapterName) {
            backendPill.className = backend === "webgpu" ? "pill ok" : "pill spec";
            backendPill.textContent = backend === "webgpu" ? `3D: WebGPU (${adapterName})` : `3D: ${adapterName}`;
            if (typeof WB.setGpuStatus === "function") WB.setGpuStatus({ backend, adapterName });
            updateKpi();
          },
          onFrame(ms) {
            fpsPill.textContent = `Frame: ${ms.toFixed(2)} ms`;
          },
        });
        viewport.init();

        const presets = [
          { id: "bore_cloud", label: "Aerospace Bore Cloud (Deviation LUT)" },
          { id: "freeform_saddle", label: "Freeform Saddle & Pocket (Studio GGX)" },
          { id: "multi_datum", label: "Multi-Datum CMM Assembly (Mesh + Cloud)" },
        ];
        const densities = [2000, 25000, 100000, 250000];

        function rebuildBars() {
          presetBar.textContent = "";
          presetBar.appendChild(el("span", { className: "wb-cat-lbl", textContent: "Scene:" }));
          for (const p of presets) {
            presetBar.appendChild(el("button", {
              type: "button",
              className: "lab-btn" + (p.id === curPreset ? " active" : ""),
              textContent: p.label,
              onclick: () => { curPreset = p.id; rebuildBars(); runScene(); },
            }));
          }
          densityBar.textContent = "";
          densityBar.appendChild(el("span", { className: "wb-cat-lbl", textContent: "Points:" }));
          for (const n of densities) {
            densityBar.appendChild(el("button", {
              type: "button",
              className: "lab-btn" + (n === curPoints ? " active" : ""),
              textContent: n.toLocaleString() + " pts",
              onclick: () => { curPoints = n; rebuildBars(); runScene(); },
            }));
          }
        }

        for (const [id, lbl] of [["iso", "Iso (1)"], ["top", "Top (2)"], ["front", "Front (3)"], ["side", "Side (4)"]]) {
          viewBar.appendChild(el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: lbl,
            onclick: () => viewport.setPreset(id),
          }));
        }
        viewBar.append(el("span", { className: "wb-cat-lbl", textContent: "Section:" }), clipRange, clipLabel);
        clipRange.addEventListener("input", () => {
          if (!viewport.scene) return;
          const [z0, z1] = viewport.scene.zRange;
          const pct = Number(clipRange.value) / 100;
          const z = pct >= 0.995 ? z1 + 2.0 : z0 + (z1 - z0) * pct;
          clipLabel.textContent = pct >= 0.995 ? "Z-Clip: off" : `Z <= ${z.toFixed(1)} mm`;
          viewport.setClipZ(z);
        });

        async function runScene() {
          const seq = ++runSeq;
          const req = { op: "workbench.inspect_part", params: { preset: curPreset === "freeform_saddle" ? "valve_tight" : "manifold_pass" } };
          const exec = typeof callKernelAsync === "function"
            ? await callKernelAsync(req, { tabId: "webgpu3d", source: "webgpu3d" })
            : callKernel(req, { tabId: "webgpu3d", source: "webgpu3d" });
          if (seq !== runSeq) return;

          const caps = typeof WB.getRuntimeCaps === "function" ? WB.getRuntimeCaps() : {};
          lastViaWorker = Boolean(exec && exec.viaWorker);
          lastThreadLabel = lastViaWorker ? "Off-thread Web Worker" : (caps.workerMode || "Main thread");
          workerPill.className = lastViaWorker ? "pill ok" : "pill spec";
          workerPill.textContent = "WASM: " + lastThreadLabel;

          lastKernelMs = exec && typeof exec.ms === "number" ? exec.ms : 0;
          lastKernelDigest = (exec && exec.digest) || "—";
          const scene = buildSceneGeometry(curPreset, curPoints, { dx: 6, dy: 3, dr: 2, saddle: 3 });
          lastScene = scene;
          clipRange.value = "100";
          clipLabel.textContent = "Z-Clip: off";
          viewport.setScene(scene);
          updateKpi();
        }

        rebuildBars();
        panel.append(
          el("p", {
            className: "muted",
            textContent: "Presentation-only native WebGPU 3D viewport (reversed-Z depth, circular instanced point splats, 3-point linear Studio GGX mesh shading) with automatic Canvas2D fallback and same-origin Web Worker Rust WASM offload (D-069). Values of record remain 100% deterministic CPU/WASM.",
          }),
          presetBar,
          densityBar,
          hudBar,
          viewBar,
          canvas,
          kpiWrap
        );
        return {
          run: () => { runScene(); },
          renderCanvas: () => viewport.requestRender(),
        };
      },
    });
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {
      POINT_WGSL,
      MESH_WGSL,
      LINE_WGSL,
      deviationColor,
      cssColorToRgba,
      buildCameraUniforms,
      buildSceneGeometry,
      probeWebGpu,
      WebGpuViewport,
    };
  }
})();
