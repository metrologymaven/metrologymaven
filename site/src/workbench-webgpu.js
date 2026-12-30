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

    renderSync() {
      if (this.rafId != null) {
        if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
      this.render();
    }

    capturePngBlob(hudMeta) {
      this.renderSync();
      const outCanvas = compositeFrameWithHud(this.canvas, hudMeta);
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
          mode,
          timerId: null,
          mr,
          stop: () => {
            if (!state.active) return;
            state.active = false;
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
          const now = typeof performance !== "undefined" ? performance.now() : Date.now();
          const elapsed = now - startTime;
          if (mode === "turntable") {
            const frac = Math.min(1, elapsed / durationMs);
            this.cam.yaw = startYaw + frac * Math.PI * 2;
          }
          this.renderSync();
          compositeFrameWithHud(this.canvas, getHud(), recCanvas);
          frames += 1;
          if (onTick) onTick(elapsed, mode === "turntable" ? durationMs : null);
          if (mode === "turntable" && elapsed >= durationMs) {
            state.stop();
          }
        };

        mr.start(250);
        stepFrame();
        state.timerId = setInterval(stepFrame, Math.round(1000 / fps));
      });
    }

    stopVideoRecording() {
      if (this._recorder && this._recorder.active) {
        this._recorder.stop();
        return true;
      }
      return false;
    }
  }

  // ---------------------------------------------------------------- W1-M2 Proof HUD Compositor
  function compositeFrameWithHud(sourceCanvas, hudMeta, targetCanvas) {
    if (typeof document === "undefined") return null;
    const meta = hudMeta || {};
    const sw = Math.max(320, sourceCanvas.width || 960);
    const sh = Math.max(240, sourceCanvas.height || 540);
    const barH = 56;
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
    } catch (_) { /* ignore unavailable drawImage source */ }

    // High-contrast bottom Proof HUD strip (always legible in light or dark studio theme)
    ctx.fillStyle = "#11161f";
    ctx.fillRect(0, sh, sw, barH);
    ctx.fillStyle = "#e03e52";
    ctx.fillRect(0, sh, sw, 2);

    const title = String(meta.title || "Metrology Maven 3D Studio").slice(0, 56);
    const stats = String(meta.stats || "").slice(0, 72);
    const digest = String(meta.digest || "D0 local").slice(0, 32);
    const backend = String(meta.backend || "WebGPU").slice(0, 28);
    const stamp = String(meta.timestampUtc || new Date().toISOString().slice(0, 19) + "Z");

    const padX = Math.max(12, Math.round(sw * 0.015));
    const fontBig = Math.max(12, Math.min(16, Math.round(sw / 64)));
    const fontSmall = Math.max(10, Math.min(13, Math.round(sw / 82)));

    ctx.textBaseline = "middle";
    ctx.textAlign = "left";
    ctx.fillStyle = "#f6f5f0";
    ctx.font = `700 ${fontBig}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    ctx.fillText(`METROLOGY MAVEN  |  ${title}`, padX, sh + 18);

    ctx.fillStyle = "#b8c4d4";
    ctx.font = `500 ${fontSmall}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    ctx.fillText(stats || "0 B uploaded · local browser RAM", padX, sh + 39);

    // Compact perceptual deviation LUT legend on the right side when space permits
    const legendW = sw >= 680 ? 110 : 0;
    if (legendW > 0) {
      const lx = sw - padX - legendW;
      const ly = sh + 10;
      const lh = 10;
      for (let i = 0; i < legendW; i++) {
        const c = deviationColor((i / (legendW - 1)) * 2 - 1);
        ctx.fillStyle = `rgb(${Math.round(c[0] * 255)},${Math.round(c[1] * 255)},${Math.round(c[2] * 255)})`;
        ctx.fillRect(lx + i, ly, 1, lh);
      }
      ctx.strokeStyle = "#4c566a";
      ctx.strokeRect(lx, ly, legendW, lh);
    }

    ctx.textAlign = "right";
    ctx.fillStyle = "#8fd9a8";
    ctx.font = `600 ${fontSmall}px ui-monospace, SFMono-Regular, Menlo, monospace`;
    ctx.fillText(`${digest} · ${backend} · ${stamp}`, sw - padX, sh + 39);
    return out;
  }

  // ---------------------------------------------------------------- W1-M2 Multi-Format Local Geometry Parsers
  const SUPPORTED_BROWSER_EXTS = ["stl", "obj", "ply", "xyz", "asc", "pts", "csv", "txt"];

  function sanitizeFilename(rawName) {
    const base = String(rawName || "unnamed").replace(/^.*[\\/]/, "");
    const clean = base.replace(/[\x00-\x1f\x7f<>:"|?*]/g, "_").trim();
    return clean.slice(0, 120) || "unnamed";
  }

  function fileExtension(name) {
    const clean = sanitizeFilename(name);
    const idx = clean.lastIndexOf(".");
    return idx >= 0 ? clean.slice(idx + 1).toLowerCase() : "";
  }

  function magicHeaderSummary(u8) {
    const slice = u8.subarray(0, Math.min(64, u8.length));
    let hex = "";
    let ascii = "";
    for (let i = 0; i < slice.length; i++) {
      const b = slice[i];
      hex += (b < 16 ? "0" : "") + b.toString(16);
      ascii += (b >= 32 && b <= 126) ? String.fromCharCode(b) : ".";
    }
    return { hex, ascii };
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
        // Check if header starts with "solid" AND body actually contains "facet normal"
        const headTxt = new TextDecoder("latin1").decode(u8.subarray(0, Math.min(512, u8.byteLength)));
        if (!/^\s*solid\b/i.test(headTxt) || !/\bfacet\s+normal\b/i.test(headTxt)) {
          isBinary = true;
        }
      }
    }

    if (isBinary) {
      const stride = Math.max(1, Math.ceil(binCount / cap));
      const kept = Math.ceil(binCount / stride);
      const tris = new Float32Array(kept * 18); // 3 * (x,y,z,nx,ny,nz)
      let outIdx = 0;
      for (let t = 0; t < binCount; t += stride) {
        const off = 84 + t * 50;
        let nx = dv.getFloat32(off, true);
        let ny = dv.getFloat32(off + 4, true);
        let nz = dv.getFloat32(off + 8, true);
        const ax = dv.getFloat32(off + 12, true), ay = dv.getFloat32(off + 16, true), az = dv.getFloat32(off + 20, true);
        const bx = dv.getFloat32(off + 24, true), by = dv.getFloat32(off + 28, true), bz = dv.getFloat32(off + 32, true);
        const cx = dv.getFloat32(off + 36, true), cy = dv.getFloat32(off + 40, true), cz = dv.getFloat32(off + 44, true);
        if (!Number.isFinite(ax) || !Number.isFinite(bx) || !Number.isFinite(cx)) continue;
        const nLen = Math.hypot(nx, ny, nz);
        if (!Number.isFinite(nLen) || nLen < 1e-6) {
          const cn = computeTriNormal(ax, ay, az, bx, by, bz, cx, cy, cz);
          nx = cn[0]; ny = cn[1]; nz = cn[2];
        } else {
          nx /= nLen; ny /= nLen; nz /= nLen;
        }
        tris[outIdx++] = ax; tris[outIdx++] = ay; tris[outIdx++] = az; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
        tris[outIdx++] = bx; tris[outIdx++] = by; tris[outIdx++] = bz; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
        tris[outIdx++] = cx; tris[outIdx++] = cy; tris[outIdx++] = cz; tris[outIdx++] = nx; tris[outIdx++] = ny; tris[outIdx++] = nz;
      }
      return {
        format: "STL (binary)",
        tris: tris.subarray(0, outIdx),
        totalTriangles: binCount,
        displayedTriangles: Math.floor(outIdx / 18),
        points: new Float32Array(0),
        pointColors: null,
        totalPoints: 0,
        displayedPoints: 0,
      };
    }

    // ASCII STL fallback
    const text = new TextDecoder("utf-8", { fatal: false }).decode(u8);
    const verts = [];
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
      curTri.push(x, y, z);
      if (curTri.length === 9) {
        totalTris += 1;
        if (verts.length / 18 < cap) {
          const n = computeTriNormal(curTri[0], curTri[1], curTri[2], curTri[3], curTri[4], curTri[5], curTri[6], curTri[7], curTri[8]);
          verts.push(
            curTri[0], curTri[1], curTri[2], n[0], n[1], n[2],
            curTri[3], curTri[4], curTri[5], n[0], n[1], n[2],
            curTri[6], curTri[7], curTri[8], n[0], n[1], n[2]
          );
        }
        curTri = [];
      }
    }
    if (totalTris === 0) throw new Error("No triangles found in STL payload");
    return {
      format: "STL (ASCII)",
      tris: new Float32Array(verts),
      totalTriangles: totalTris,
      displayedTriangles: Math.floor(verts.length / 18),
      points: new Float32Array(0),
      pointColors: null,
      totalPoints: 0,
      displayedPoints: 0,
    };
  }

  function parseObjText(text, maxTriangles, maxPoints) {
    const triCap = maxTriangles || 160000;
    const ptCap = maxPoints || 250000;
    const pos = [];
    const tris = [];
    let totalTris = 0;
    const lines = text.split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const ln = lines[i].trim();
      if (!ln || ln.startsWith("#")) continue;
      if (ln.startsWith("v ") || ln.startsWith("v\t")) {
        const parts = ln.split(/\s+/);
        if (parts.length >= 4) {
          const x = Number(parts[1]), y = Number(parts[2]), z = Number(parts[3]);
          if (Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(z)) {
            pos.push(x, y, z);
          }
        }
      } else if (ln.startsWith("f ") || ln.startsWith("f\t")) {
        const parts = ln.split(/\s+/).slice(1);
        if (parts.length < 3) continue;
        const vCount = pos.length / 3;
        const idxs = [];
        for (let k = 0; k < parts.length; k++) {
          const raw = parseInt(parts[k].split("/")[0], 10);
          if (!Number.isFinite(raw) || raw === 0) continue;
          const idx = raw > 0 ? raw - 1 : vCount + raw;
          if (idx >= 0 && idx < vCount) idxs.push(idx);
        }
        for (let k = 1; k + 1 < idxs.length; k++) {
          totalTris += 1;
          if (tris.length / 18 < triCap) {
            const i0 = idxs[0] * 3, i1 = idxs[k] * 3, i2 = idxs[k + 1] * 3;
            const n = computeTriNormal(
              pos[i0], pos[i0 + 1], pos[i0 + 2],
              pos[i1], pos[i1 + 1], pos[i1 + 2],
              pos[i2], pos[i2 + 1], pos[i2 + 2]
            );
            tris.push(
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
    if (totalTris === 0) {
      // Vertex-only OBJ -> render as point cloud
      const stride = Math.max(1, Math.ceil(vTotal / ptCap));
      const kept = Math.ceil(vTotal / stride);
      const pts = new Float32Array(kept * 3);
      let oi = 0;
      for (let v = 0; v < vTotal; v += stride) {
        pts[oi++] = pos[v * 3]; pts[oi++] = pos[v * 3 + 1]; pts[oi++] = pos[v * 3 + 2];
      }
      return {
        format: "OBJ (point cloud)",
        tris: new Float32Array(0),
        totalTriangles: 0,
        displayedTriangles: 0,
        points: pts.subarray(0, oi),
        pointColors: null,
        totalPoints: vTotal,
        displayedPoints: oi / 3,
      };
    }
    return {
      format: "OBJ (mesh)",
      tris: new Float32Array(tris),
      totalTriangles: totalTris,
      displayedTriangles: Math.floor(tris.length / 18),
      points: new Float32Array(0),
      pointColors: null,
      totalPoints: 0,
      displayedPoints: 0,
    };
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
    const probeLen = Math.min(u8.byteLength, 32768);
    const headerProbe = new TextDecoder("latin1").decode(u8.subarray(0, probeLen));
    const endMatch = /end_header\r?\n/.exec(headerProbe);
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
        curEl = { name: parts[1], count: parseInt(parts[2], 10) || 0, props: [] };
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
    const vPos = new Float32Array(vEl.count * 3);
    const hasRgb = vEl.props.some((p) => p.name === "red" || p.name === "r") &&
      vEl.props.some((p) => p.name === "green" || p.name === "g") &&
      vEl.props.some((p) => p.name === "blue" || p.name === "b");
    const vCol = hasRgb ? new Float32Array(vEl.count * 3) : null;
    const tris = [];
    let totalTris = 0;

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
          const ix = elDef.props.findIndex((p) => p.name === "x");
          const iy = elDef.props.findIndex((p) => p.name === "y");
          const iz = elDef.props.findIndex((p) => p.name === "z");
          const ir = elDef.props.findIndex((p) => p.name === "red" || p.name === "r");
          const ig = elDef.props.findIndex((p) => p.name === "green" || p.name === "g");
          const ib = elDef.props.findIndex((p) => p.name === "blue" || p.name === "b");
          const rScale = (ir >= 0 && (elDef.props[ir].type === "float" || elDef.props[ir].type === "double")) ? 1 : 1 / 255;
          for (let i = 0; i < elDef.count; i++) {
            const s = nextLine();
            if (!s) break;
            const tok = s.split(/\s+/);
            vPos[i * 3] = ix >= 0 ? Number(tok[ix]) : 0;
            vPos[i * 3 + 1] = iy >= 0 ? Number(tok[iy]) : 0;
            vPos[i * 3 + 2] = iz >= 0 ? Number(tok[iz]) : 0;
            if (vCol && ir >= 0 && ig >= 0 && ib >= 0) {
              vCol[i * 3] = Math.max(0, Math.min(1, Number(tok[ir]) * rScale));
              vCol[i * 3 + 1] = Math.max(0, Math.min(1, Number(tok[ig]) * rScale));
              vCol[i * 3 + 2] = Math.max(0, Math.min(1, Number(tok[ib]) * rScale));
            }
          }
        } else if (elDef.name === "face") {
          for (let i = 0; i < elDef.count; i++) {
            const s = nextLine();
            if (!s) break;
            const tok = s.split(/\s+/);
            const n = parseInt(tok[0], 10) || 0;
            if (n < 3) continue;
            const i0 = (parseInt(tok[1], 10) || 0) * 3;
            for (let k = 1; k + 1 < n; k++) {
              totalTris += 1;
              if (tris.length / 18 < triCap) {
                const i1 = (parseInt(tok[1 + k], 10) || 0) * 3;
                const i2 = (parseInt(tok[2 + k], 10) || 0) * 3;
                const nm = computeTriNormal(
                  vPos[i0], vPos[i0 + 1], vPos[i0 + 2],
                  vPos[i1], vPos[i1 + 1], vPos[i1 + 2],
                  vPos[i2], vPos[i2 + 1], vPos[i2 + 2]
                );
                tris.push(
                  vPos[i0], vPos[i0 + 1], vPos[i0 + 2], nm[0], nm[1], nm[2],
                  vPos[i1], vPos[i1 + 1], vPos[i1 + 2], nm[0], nm[1], nm[2],
                  vPos[i2], vPos[i2 + 1], vPos[i2 + 2], nm[0], nm[1], nm[2]
                );
              }
            }
          }
        } else {
          for (let i = 0; i < elDef.count; i++) nextLine();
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
                off += cs + cnt * plyScalarSize(p.itemType);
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
            vPos[i * 3] = vx; vPos[i * 3 + 1] = vy; vPos[i * 3 + 2] = vz;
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
                off += cs;
                const isIdx = p.name === "vertex_indices" || p.name === "vertex_index" || !faceIdx;
                if (isIdx) {
                  faceIdx = [];
                  for (let k = 0; k < cnt; k++) {
                    const [val, sz] = readPlyScalar(dv, off, p.itemType, le);
                    off += sz;
                    faceIdx.push(val);
                  }
                } else {
                  off += cnt * plyScalarSize(p.itemType);
                }
              } else {
                off += plyScalarSize(p.type);
              }
            }
            if (faceIdx && faceIdx.length >= 3) {
              const i0 = faceIdx[0] * 3;
              for (let k = 1; k + 1 < faceIdx.length; k++) {
                totalTris += 1;
                if (tris.length / 18 < triCap) {
                  const i1 = faceIdx[k] * 3, i2 = faceIdx[k + 1] * 3;
                  const nm = computeTriNormal(
                    vPos[i0], vPos[i0 + 1], vPos[i0 + 2],
                    vPos[i1], vPos[i1 + 1], vPos[i1 + 2],
                    vPos[i2], vPos[i2 + 1], vPos[i2 + 2]
                  );
                  tris.push(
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
                off += cs + cnt * plyScalarSize(p.itemType);
              } else {
                off += plyScalarSize(p.type);
              }
            }
          }
        }
      }
    } else {
      throw new Error("Unsupported PLY encoding: " + format);
    }

    if (totalTris > 0) {
      return {
        format: `PLY (${format}, mesh)`,
        tris: new Float32Array(tris),
        totalTriangles: totalTris,
        displayedTriangles: Math.floor(tris.length / 18),
        points: new Float32Array(0),
        pointColors: null,
        totalPoints: 0,
        displayedPoints: 0,
      };
    }

    const stride = Math.max(1, Math.ceil(vEl.count / ptCap));
    const kept = Math.ceil(vEl.count / stride);
    const pts = new Float32Array(kept * 3);
    const pCol = vCol ? new Float32Array(kept * 3) : null;
    let oi = 0;
    for (let i = 0; i < vEl.count; i += stride) {
      pts[oi] = vPos[i * 3]; pts[oi + 1] = vPos[i * 3 + 1]; pts[oi + 2] = vPos[i * 3 + 2];
      if (pCol && vCol) {
        pCol[oi] = vCol[i * 3]; pCol[oi + 1] = vCol[i * 3 + 1]; pCol[oi + 2] = vCol[i * 3 + 2];
      }
      oi += 3;
    }
    return {
      format: `PLY (${format}, cloud)`,
      tris: new Float32Array(0),
      totalTriangles: 0,
      displayedTriangles: 0,
      points: pts.subarray(0, oi),
      pointColors: pCol ? pCol.subarray(0, oi) : null,
      totalPoints: vEl.count,
      displayedPoints: oi / 3,
    };
  }

  function parsePointCloudText(text, ext, maxPoints) {
    const ptCap = maxPoints || 250000;
    const rawLines = text.split(/\r?\n/);
    const xs = [];
    const cols = [];
    let hasRgb = false;
    let totalPts = 0;
    for (let i = 0; i < rawLines.length; i++) {
      const ln = rawLines[i].trim();
      if (!ln || ln.startsWith("#") || ln.startsWith("//") || ln.startsWith(";")) continue;
      const parts = ln.split(/[\s,;]+/).filter(Boolean);
      if (parts.length < 3) continue;
      const x = Number(parts[0]), y = Number(parts[1]), z = Number(parts[2]);
      if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) continue;
      totalPts += 1;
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
      pts[oi] = xs[i * 3]; pts[oi + 1] = xs[i * 3 + 1]; pts[oi + 2] = xs[i * 3 + 2];
      if (pCol) {
        const r = cols[i * 3], g = cols[i * 3 + 1], b = cols[i * 3 + 2];
        pCol[oi] = r >= 0 ? Math.max(0, Math.min(1, r / rgbDiv)) : 0.6;
        pCol[oi + 1] = g >= 0 ? Math.max(0, Math.min(1, g / rgbDiv)) : 0.65;
        pCol[oi + 2] = b >= 0 ? Math.max(0, Math.min(1, b / rgbDiv)) : 0.72;
      }
      oi += 3;
    }
    return {
      format: `Point Cloud (.${ext || "xyz"})`,
      tris: new Float32Array(0),
      totalTriangles: 0,
      displayedTriangles: 0,
      points: pts.subarray(0, oi),
      pointColors: pCol ? pCol.subarray(0, oi) : null,
      totalPoints: totalPts,
      displayedPoints: oi / 3,
    };
  }

  function parseGeometryFile(filename, data, opts) {
    const cleanName = sanitizeFilename(filename);
    const ext = fileExtension(cleanName);
    const u8 = toUint8Array(data);
    const maxTris = (opts && opts.maxTriangles) || 160000;
    const maxPts = (opts && opts.maxPoints) || 250000;
    const magic = magicHeaderSummary(u8);

    if (u8.byteLength === 0) {
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: 0,
        errorCode: "EMPTY_FILE",
        errorMessage: "File is empty (0 bytes).",
        magic,
      };
    }

    if (!SUPPORTED_BROWSER_EXTS.includes(ext)) {
      const desktopHint = ["stp", "step", "igs", "iges", "e57", "las", "laz", "qif", "gltf", "glb", "off"].includes(ext)
        ? `Browser WebGPU studio ingests STL/OBJ/PLY/XYZ directly; .${ext} is supported natively via the fid-desktop CLI today and can be requested for browser preview below.`
        : `Format .${ext || "(none)"} is not yet supported in the browser studio (currently supports .stl, .obj, .ply, .xyz, .asc, .pts, .csv). Click Report File / Request Format below to prioritize it.`;
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        errorCode: "UNSUPPORTED_FORMAT",
        errorMessage: desktopHint,
        magic,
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

      // Compute exact bounding box over parsed coordinates
      let minX = Infinity, minY = Infinity, minZ = Infinity;
      let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
      const updateBox = (x, y, z) => {
        if (x < minX) minX = x; if (x > maxX) maxX = x;
        if (y < minY) minY = y; if (y > maxY) maxY = y;
        if (z < minZ) minZ = z; if (z > maxZ) maxZ = z;
      };
      for (let i = 0; i < raw.tris.length; i += 6) updateBox(raw.tris[i], raw.tris[i + 1], raw.tris[i + 2]);
      for (let i = 0; i < raw.points.length; i += 3) updateBox(raw.points[i], raw.points[i + 1], raw.points[i + 2]);
      if (!Number.isFinite(minX)) throw new Error("Geometry contained no finite coordinates");

      const cx = (minX + maxX) * 0.5, cy = (minY + maxY) * 0.5, cz = (minZ + maxZ) * 0.5;
      const ex = maxX - minX, ey = maxY - minY, ez = maxZ - minZ;
      const diag = Math.hypot(ex, ey, ez) || 1.0;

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
        bboxMin: [minX, minY, minZ],
        bboxMax: [maxX, maxY, maxZ],
        extent: [ex, ey, ez],
        center: [cx, cy, cz],
        diag,
        magic,
      };
    } catch (err) {
      return {
        ok: false,
        filename: cleanName,
        ext,
        byteLength: u8.byteLength,
        errorCode: "PARSE_ERROR",
        errorMessage: String(err && err.message ? err.message : err),
        magic,
      };
    }
  }

  function buildUserScene(parsed, colorMode) {
    const mode = colorMode || "z_lut";
    const [cx, cy, cz] = parsed.center;
    const [minX, minY, minZ] = parsed.bboxMin;
    const [maxX, maxY, maxZ] = parsed.bboxMax;
    const zSpan = Math.max(1e-6, maxZ - minZ);
    const halfR = Math.max(1e-6, parsed.diag * 0.5);

    const pickColor = (x, y, z, srcRgb) => {
      if (mode === "source_rgb" && srcRgb) return srcRgb;
      if (mode === "metal") return [0.68, 0.72, 0.78];
      if (mode === "radial_lut") {
        const r = Math.hypot(x - cx, y - cy, z - cz);
        return deviationColor((r / halfR) * 2.0 - 1.0);
      }
      // Default: z_lut perceptual height/deviation ramp
      return deviationColor(((z - minZ) / zSpan) * 2.0 - 1.0);
    };

    const triCount = parsed.displayedTriangles;
    const mesh = new Float32Array(triCount * 27);
    for (let t = 0; t < triCount; t++) {
      for (let v = 0; v < 3; v++) {
        const si = (t * 3 + v) * 6;
        const x = parsed.tris[si], y = parsed.tris[si + 1], z = parsed.tris[si + 2];
        const nx = parsed.tris[si + 3], ny = parsed.tris[si + 4], nz = parsed.tris[si + 5];
        const col = pickColor(x, y, z, null);
        const di = (t * 3 + v) * 9;
        mesh[di] = x - cx; mesh[di + 1] = y - cy; mesh[di + 2] = z - cz;
        mesh[di + 3] = nx; mesh[di + 4] = ny; mesh[di + 5] = nz;
        mesh[di + 6] = col[0]; mesh[di + 7] = col[1]; mesh[di + 8] = col[2];
      }
    }

    const ptCount = parsed.displayedPoints;
    const pts = new Float32Array(ptCount * 6);
    for (let i = 0; i < ptCount; i++) {
      const si = i * 3;
      const x = parsed.points[si], y = parsed.points[si + 1], z = parsed.points[si + 2];
      const srcRgb = parsed.pointColors ? [parsed.pointColors[si], parsed.pointColors[si + 1], parsed.pointColors[si + 2]] : null;
      const col = pickColor(x, y, z, srcRgb);
      const di = i * 6;
      pts[di] = x - cx; pts[di + 1] = y - cy; pts[di + 2] = z - cz;
      pts[di + 3] = col[0]; pts[di + 4] = col[1]; pts[di + 5] = col[2];
    }

    const halfSpan = Math.max(parsed.extent[0], parsed.extent[1], parsed.extent[2], 1.0) * 0.72;
    const zMinRel = minZ - cz;
    const zMaxRel = maxZ - cz;
    const zFloor = zMinRel - Math.max(0.05 * parsed.diag, 0.2);

    return {
      points: pts,
      pointCount: ptCount,
      mesh,
      triCount,
      lines: buildAxesAndGridLines(halfSpan, zFloor),
      target: [0, 0, 0],
      radius: Math.max(parsed.diag * 1.45, 2.0),
      zRange: [zMinRel, zMaxRel],
      bboxExtent: parsed.extent.slice(),
      sourceLabel: parsed.filename,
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

  function buildShareable3dHtml(scene, meta) {
    const info = meta || {};
    const title = sanitizeFilename(info.title || "Metrology Maven 3D Share");
    const digest = String(info.digest || "D0 local");
    const stats = String(info.stats || "");
    const timestamp = String(info.timestampUtc || new Date().toISOString().slice(0, 19) + "Z");

    // Decimate cleanly for snappy email/Slack-friendly standalone HTML payloads
    const maxShareTris = 7500;
    const maxSharePts = 18000;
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
        round3(m[o]), round3(m[o + 1]), round3(m[o + 2]),
        round3(m[o + 9]), round3(m[o + 10]), round3(m[o + 11]),
        round3(m[o + 18]), round3(m[o + 19]), round3(m[o + 20]),
        round3(nx), round3(ny), round3(nz), r, g, b,
      ]);
    }
    const pStride = Math.max(1, Math.ceil((scene.pointCount || 0) / maxSharePts));
    const sharePts = [];
    for (let i = 0; i < (scene.pointCount || 0); i += pStride) {
      const o = i * 6;
      const p = scene.points;
      sharePts.push([
        round3(p[o]), round3(p[o + 1]), round3(p[o + 2]),
        Math.round(p[o + 3] * 255), Math.round(p[o + 4] * 255), Math.round(p[o + 5] * 255),
      ]);
    }
    const payload = {
      schema: "mm-share-3d/v1",
      title,
      digest,
      stats,
      timestamp,
      radius: round3(scene.radius || 64),
      target: (scene.target || [0, 0, 0]).map(round3),
      zRange: (scene.zRange || [-10, 10]).map(round3),
      tris: shareTris,
      pts: sharePts,
    };

    const viewerLines = [
      "(function(){'use strict';",
      "var D=JSON.parse(document.getElementById('mm-scene-data').textContent);",
      "var cv=document.getElementById('cv'),ctx=cv.getContext('2d');",
      "var clipR=document.getElementById('clip'),clipL=document.getElementById('clipl');",
      "var cam={yaw:-0.68,pitch:0.48,zoom:1,radius:D.radius||64,target:(D.target||[0,0,0]).slice()};",
      "var clipZ=(D.zRange?D.zRange[1]:10)+2,drag=false,pan=false,lx=0,ly=0;",
      "function cross(a,b){return[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]];}",
      "function dot(a,b){return a[0]*b[0]+a[1]*b[1]+a[2]*b[2];}",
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
      "var up=cross(rt,fwd),f=1/Math.tan(0.3665),asp=w/h;",
      "function pr(x,y,z){var rx=x-eye[0],ry=y-eye[1],rz=z-eye[2];var cw=rx*fwd[0]+ry*fwd[1]+rz*fwd[2];if(cw<=0.05)return null;",
      "var cx=(f/asp)*(rx*rt[0]+ry*rt[1]+rz*rt[2]),cy=f*(rx*up[0]+ry*up[1]+rz*up[2]);return[(cx/cw*0.5+0.5)*w,(0.5-cy/cw*0.5)*h,cw];}",
      "if(D.tris.length){var out=[];for(var i=0;i<D.tris.length;i++){var t=D.tris[i];",
      "if(t[2]>clipZ&&t[5]>clipZ&&t[8]>clipZ)continue;",
      "var p0=pr(t[0],t[1],t[2]),p1=pr(t[3],t[4],t[5]),p2=pr(t[6],t[7],t[8]);if(!p0||!p1||!p2)continue;",
      "var nd=Math.max(0.25,Math.abs(t[9]*0.45+t[10]*0.55+t[11]*0.70));",
      "out.push([(p0[2]+p1[2]+p2[2])/3,p0,p1,p2,'rgb('+Math.min(255,Math.round(t[12]*nd))+','+Math.min(255,Math.round(t[13]*nd))+','+Math.min(255,Math.round(t[14]*nd))+')']);}",
      "out.sort(function(a,b){return b[0]-a[0];});",
      "for(var j=0;j<out.length;j++){var q=out[j];ctx.fillStyle=q[4];ctx.beginPath();ctx.moveTo(q[1][0],q[1][1]);ctx.lineTo(q[2][0],q[2][1]);ctx.lineTo(q[3][0],q[3][1]);ctx.closePath();ctx.fill();}}",
      "if(D.pts.length){for(var k=0;k<D.pts.length;k++){var pt=D.pts[k];if(pt[2]>clipZ)continue;var pp=pr(pt[0],pt[1],pt[2]);if(!pp)continue;",
      "ctx.fillStyle='rgb('+pt[3]+','+pt[4]+','+pt[5]+')';ctx.fillRect(pp[0]-1.3,pp[1]-1.3,2.6,2.6);}}",
      "ctx.restore();}",
      "function setView(v){cam.target=(D.target||[0,0,0]).slice();if(v==='iso'){cam.yaw=-0.68;cam.pitch=0.48;cam.zoom=1;}",
      "else if(v==='top'){cam.yaw=0;cam.pitch=1.47;cam.zoom=1.05;}else if(v==='front'){cam.yaw=0;cam.pitch=0.03;cam.zoom=1.05;}",
      "else if(v==='side'){cam.yaw=-1.57;cam.pitch=0.03;cam.zoom=1.05;}draw();}",
      "cv.addEventListener('pointerdown',function(e){drag=true;pan=e.shiftKey||e.button===2;lx=e.clientX;ly=e.clientY;if(cv.setPointerCapture)cv.setPointerCapture(e.pointerId);});",
      "cv.addEventListener('contextmenu',function(e){e.preventDefault();});",
      "cv.addEventListener('pointermove',function(e){if(!drag)return;var dx=e.clientX-lx,dy=e.clientY-ly;lx=e.clientX;ly=e.clientY;",
      "if(pan){var st=(cam.radius/Math.max(0.25,cam.zoom))*0.0022;cam.target[0]-=dx*Math.cos(cam.yaw)*st;cam.target[1]-=dx*Math.sin(cam.yaw)*st;cam.target[2]+=dy*st;}",
      "else{cam.yaw+=dx*0.0085;cam.pitch=Math.max(-1.48,Math.min(1.48,cam.pitch+dy*0.0085));}draw();});",
      "cv.addEventListener('pointerup',function(){drag=false;pan=false;});",
      "cv.addEventListener('wheel',function(e){e.preventDefault();cam.zoom=Math.max(0.35,Math.min(5,cam.zoom*(e.deltaY<0?1.12:0.89)));draw();},{passive:false});",
      "clipR.addEventListener('input',function(){var pct=Number(clipR.value)/100,z0=D.zRange[0],z1=D.zRange[1];",
      "clipZ=pct>=0.995?z1+2:z0+(z1-z0)*pct;clipL.textContent=pct>=0.995?'Z-Clip: off':'Z <= '+clipZ.toFixed(2);draw();});",
      "document.getElementById('b-iso').onclick=function(){setView('iso');};",
      "document.getElementById('b-top').onclick=function(){setView('top');};",
      "document.getElementById('b-front').onclick=function(){setView('front');};",
      "document.getElementById('b-side').onclick=function(){setView('side');};",
      "document.getElementById('b-png').onclick=function(){draw();var a=document.createElement('a');a.href=cv.toDataURL('image/png');a.download='metrologymaven-3d.png';a.click();};",
      "window.addEventListener('resize',draw);draw();})();",
    ].join("\n");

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
      "h1{margin:0;font-size:15px}header small{color:#9fb0c7}",
      ".bar{padding:8px 14px;background:#161d29;border-bottom:1px solid #2a3446;display:flex;flex-wrap:wrap;gap:8px;align-items:center}",
      "button{font:600 12px inherit;padding:5px 10px;border:1px solid #6b7d99;background:#1e2736;color:#f4f4ef;cursor:pointer}",
      "button:hover{border-color:#e03e52;color:#fff}",
      "canvas{flex:1 1 auto;width:100%;height:74vh;min-height:360px;display:block;cursor:grab;touch-action:none}",
      "footer{padding:8px 14px;background:#11161f;border-top:1px solid #2a3446;color:#8fd9a8;font-size:12px;display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px}",
      "</style>",
      "</head>",
      "<body>",
      `<header><h1>METROLOGY MAVEN 3D SHARE · ${escHtml(title)}</h1><small>${escHtml(stats || "Offline self-contained 3D report · 0 external requests")}</small></header>`,
      "<div class=\"bar\">",
      "<button id=\"b-iso\" type=\"button\">Iso</button><button id=\"b-top\" type=\"button\">Top</button><button id=\"b-front\" type=\"button\">Front</button><button id=\"b-side\" type=\"button\">Side</button>",
      "<label>Section: <input id=\"clip\" type=\"range\" min=\"0\" max=\"100\" value=\"100\"></label><span id=\"clipl\">Z-Clip: off</span>",
      "<button id=\"b-png\" type=\"button\">Save PNG</button>",
      "</div>",
      "<canvas id=\"cv\" aria-label=\"Interactive offline 3D metrology viewer (drag to orbit, Shift+drag to pan, scroll to zoom)\"></canvas>",
      `<footer><span>Digest: ${escHtml(digest)} · Generated: ${escHtml(timestamp)}</span><span>Drag: Orbit · Shift+Drag: Pan · Scroll: Zoom · Offline HTML (zero network calls)</span></footer>`,
      `<script id="mm-scene-data" type="application/json">${safeJsonForScript(payload)}</script>`,
      `<script>${viewerLines}</script>`,
      "</body>",
      "</html>\n",
    ].join("\n");
  }

  // ---------------------------------------------------------------- W1-M2 Privacy-Safe Feedback & Format-Request Packager
  function buildFeedbackDiagnostic(info) {
    const src = info || {};
    const cleanName = sanitizeFilename(src.filename || "none");
    const ext = src.ext != null ? String(src.ext).toLowerCase() : fileExtension(cleanName);
    const magic = src.magic || { hex: "", ascii: "" };
    const hexTrim = String(magic.hex || "").slice(0, 128);
    const asciiTrim = String(magic.ascii || "").slice(0, 64);
    return {
      schema: "mm-feedback-diag/v1",
      privacy: "zero_geometry_uploaded_header_64B_only",
      category: String(src.category || "format_request"),
      file_extension: ext ? "." + ext : "(none)",
      file_name_sanitized: cleanName,
      byte_length: Number.isFinite(src.byteLength) ? src.byteLength : 0,
      magic_header_hex_64b: hexTrim,
      magic_header_ascii_64b: asciiTrim,
      error_code: String(src.errorCode || "USER_FEEDBACK"),
      error_message: String(src.errorMessage || "").slice(0, 320),
      renderer_backend: String(src.backend || "unknown"),
      adapter_name: String(src.adapterName || "unknown").slice(0, 120),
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
    const d = diag || buildFeedbackDiagnostic({});
    const extLabel = d.file_extension && d.file_extension !== "(none)" ? d.file_extension : "file/driver";
    const catTitles = {
      broken_file: `[W1-M2] Broken / parse issue for ${extLabel}`,
      format_request: `[W1-M2] Format support request: ${extLabel}`,
      device_driver: `[W1-M2] Hardware / device driver request`,
      ux_feedback: `[W1-M2] WebGPU 3D Studio feedback`,
    };
    const title = catTitles[d.category] || `[W1-M2] Studio feedback (${extLabel})`;
    const noteClean = String(userNote || "").trim().slice(0, 600) || "(describe what happened or which format/hardware you need)";
    const body = [
      "### Summary",
      noteClean,
      "",
      "### Privacy-Safe Sanitized Diagnostic (0 geometry bytes included)",
      "```json",
      JSON.stringify(d, null, 2),
      "```",
    ].join("\n");
    urlObj.searchParams.set("title", title);
    urlObj.searchParams.set("body", body);
    return urlObj.toString();
  }

  // Register Tab 44 onto window.MMWorkbench if running in browser workbench.
  const WB = typeof window !== "undefined" ? window.MMWorkbench : null;
  if (WB) {
    WB.WebGpuViewport = WebGpuViewport;
    WB.probeWebGpu = probeWebGpu;
    WB.parseGeometryFile = parseGeometryFile;
    WB.buildUserScene = buildUserScene;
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
      cli: 'echo \'{"op":"workbench.inspect_part","params":{"preset":"manifold_pass"}}\' | cargo run -q -p fid-guide-wasm',
      mount(panel) {
        const { el, callKernelAsync, callKernel, renderKV, triggerDownload, bytesToBase64 } = WB;
        let curPreset = "bore_cloud";
        let curPoints = 25000;
        let colorMode = "z_lut";
        let loadedParsed = null;
        let loadedFileSha = null;
        let loadedMeshAudit = null;
        let lastKernelDigest = "—";
        let lastKernelMs = 0;
        let lastThreadLabel = "Main thread";
        let lastDiag = null;
        let isRecording = false;
        let runSeq = 0;
        let lastScene = null;
        let lastViaWorker = false;

        const fileInput = el("input", {
          type: "file",
          className: "wb-file-input",
          accept: ".stl,.obj,.ply,.xyz,.asc,.pts,.csv,.txt",
          tabindex: "-1",
          "aria-label": "Open local 3D mesh or point cloud file (STL, OBJ, PLY, XYZ, ASC, CSV)",
        });
        const dropZone = el("div", {
          className: "wb-drop-compact",
          id: "wb-gpu-drop",
          tabindex: "0",
          role: "button",
          "aria-label": "Drop or pick a local 3D file (.stl, .obj, .ply, .xyz, .asc, .csv) — 0 bytes uploaded",
        }, [
          el("div", {}, [
            el("strong", { textContent: "Drop any .STL, .OBJ, .PLY, .XYZ, .ASC or .CSV file here (or click to open)" }),
            el("p", { className: "muted", textContent: "Runs 100% locally in browser RAM (0 bytes uploaded). Drop unsupported formats to file a 1-click format request." }),
          ]),
          el("span", { className: "wb-btn primary", textContent: "Open 3D File…" }),
          fileInput,
        ]);

        const presetBar = el("div", { className: "lab-bar" });
        const densityBar = el("div", { className: "lab-bar" });
        const shareBar = el("div", { className: "wb-share-bar", id: "wb-share-bar" });
        const viewBar = el("div", { className: "wb-gpu-bar" });
        const hudBar = el("div", { className: "wb-gpu-hud" });
        const canvas = el("canvas", {
          className: "wb-gpu-canvas",
          id: "wb-gpu-canvas",
          "aria-label": "Native WebGPU 3D metrology viewport (orbit with drag, pan with Shift+drag, zoom with scroll, rotate with Arrow keys)",
        });
        const stageWrap = el("div", { className: "wb-gpu-stage-wrap" }, [canvas]);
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
        const ptSizeSel = el("select", { className: "wb-select-inline", "aria-label": "Point size" }, [
          el("option", { value: "2.0", textContent: "Pt 2px" }),
          el("option", { value: "3.2", textContent: "Pt 3.2px", selected: "selected" }),
          el("option", { value: "5.0", textContent: "Pt 5px" }),
          el("option", { value: "7.5", textContent: "Pt 7.5px" }),
        ]);
        const colorSel = el("select", { className: "wb-select-inline", "aria-label": "Shading color mode" }, [
          el("option", { value: "z_lut", textContent: "Color: Z-Height LUT" }),
          el("option", { value: "metal", textContent: "Color: Studio Metal" }),
          el("option", { value: "radial_lut", textContent: "Color: Radial Dev LUT" }),
          el("option", { value: "source_rgb", textContent: "Color: Source RGB" }),
        ]);

        const backendPill = el("span", { className: "pill p", textContent: "3D: Probing WebGPU…" });
        const workerPill = el("span", { className: "pill spec", textContent: "WASM: Initializing…" });
        const fpsPill = el("span", { className: "pill spec", textContent: "Frame: — ms" });
        const recPill = el("span", { className: "wb-rec-pill", textContent: "● REC 0.0s" });
        recPill.hidden = true;
        hudBar.append(
          el("div", { className: "wb-gpu-hud-group" }, [backendPill, workerPill, fpsPill]),
          recPill
        );

        const toastEl = el("span", { className: "wb-studio-toast", id: "wb-studio-toast", "aria-live": "polite", textContent: "" });
        let toastTimer = null;
        function showToast(msg, isErr) {
          toastEl.textContent = msg;
          toastEl.className = isErr ? "wb-studio-toast err" : "wb-studio-toast";
          if (toastTimer != null) window.clearTimeout(toastTimer);
          toastTimer = window.setTimeout(() => { toastEl.textContent = ""; }, 4200);
        }

        function currentSlug() {
          const base = loadedParsed ? loadedParsed.filename.replace(/\.[^.]+$/, "") : curPreset;
          return base.toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "metrology-scene";
        }

        function buildHudMeta() {
          const title = loadedParsed ? loadedParsed.filename : (presets.find((p) => p.id === curPreset) || { label: curPreset }).label;
          let stats = "";
          if (lastScene) {
            const parts = [];
            if (lastScene.triCount > 0) parts.push(`${lastScene.triCount.toLocaleString()} tris`);
            if (lastScene.pointCount > 0) parts.push(`${lastScene.pointCount.toLocaleString()} pts`);
            if (loadedParsed && loadedParsed.extent) {
              const ex = loadedParsed.extent;
              parts.push(`BBox ${ex[0].toFixed(2)} x ${ex[1].toFixed(2)} x ${ex[2].toFixed(2)}`);
            }
            stats = parts.join(" · ");
          }
          const digest = loadedFileSha
            ? `SHA ${loadedFileSha.slice(0, 16)}`
            : (lastKernelDigest && lastKernelDigest !== "—" ? `D0 ${lastKernelDigest.slice(0, 16)}` : "D0 local");
          return {
            title,
            stats,
            digest,
            backend: viewport.backend === "webgpu" ? "WebGPU" : "Canvas2D",
            timestampUtc: new Date().toISOString().slice(0, 19) + "Z",
          };
        }

        function updateKpi() {
          if (!lastScene) return;
          const rows = [
            ["3D Backend", viewport.backend === "webgpu" ? "WebGPU (Reversed-Z + Studio GGX)" : "Canvas2D Software Fallback", viewport.backend === "webgpu" ? "ok" : ""],
            ["Source", loadedParsed ? `${loadedParsed.filename} (${loadedParsed.format} · 0 B uploaded)` : `Built-in preset (${curPreset})`, loadedParsed ? "ok" : ""],
            ["Scene Primitives", `${lastScene.pointCount.toLocaleString()} pts · ${lastScene.triCount.toLocaleString()} tris`],
          ];
          if (loadedParsed) {
            const ex = loadedParsed.extent;
            rows.push(["Bounding Box", `${ex[0].toFixed(3)} x ${ex[1].toFixed(3)} x ${ex[2].toFixed(3)} (diag ${loadedParsed.diag.toFixed(3)})`]);
            if (loadedParsed.totalTriangles > loadedParsed.displayedTriangles || loadedParsed.totalPoints > loadedParsed.displayedPoints) {
              rows.push(["GPU Stride Cap", `Showing ${lastScene.triCount.toLocaleString()} / ${loadedParsed.totalTriangles.toLocaleString()} tris · ${lastScene.pointCount.toLocaleString()} / ${loadedParsed.totalPoints.toLocaleString()} pts`, "warn"]);
            }
            if (loadedMeshAudit && loadedMeshAudit.quality) {
              const q = loadedMeshAudit.quality;
              rows.push([
                "Rust WASM Mesh Audit (D0)",
                `${q.watertight ? "Watertight" : "Open / defects"} · Euler ${q.euler_characteristic != null ? q.euler_characteristic : "—"} · ${q.boundary_loops || 0} open loops`,
                q.watertight ? "ok" : "warn",
              ]);
            }
            rows.push(["Local File SHA-256", loadedFileSha ? loadedFileSha.slice(0, 26) + "…" : "computing…"]);
          } else {
            rows.push(["WASM Execution", lastThreadLabel, lastViaWorker ? "ok" : ""]);
            rows.push(["Kernel Latency", `${lastKernelMs.toFixed(1)} ms (D0)`]);
            rows.push(["D0 Result Digest", lastKernelDigest.length > 26 ? lastKernelDigest.slice(0, 26) + "…" : lastKernelDigest]);
          }
          rows.push(["Determinism Class", "C1/C2: Visual N · Kernel D0"]);
          renderKV(kpiWrap, rows);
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

        // 1-Click Broken-File / Format-Request Feedback Drawer
        const fbCatSel = el("select", { className: "wb-feedback-input", id: "wb-fb-cat", "aria-label": "Feedback category" }, [
          el("option", { value: "broken_file", textContent: "Broken / garbled file parse" }),
          el("option", { value: "format_request", textContent: "Request file format (STEP, IGES, E57, LAS, 3MF...)" }),
          el("option", { value: "device_driver", textContent: "Request hardware / device driver" }),
          el("option", { value: "ux_feedback", textContent: "WebGPU Studio UX / feature feedback" }),
        ]);
        const fbNoteInput = el("input", {
          type: "text",
          className: "wb-feedback-input",
          id: "wb-fb-note",
          placeholder: "Optional: format, scanner/CMM model, or what looked wrong...",
          "aria-label": "Optional note for issue report",
        });
        const fbPre = el("pre", { className: "wb-pre", id: "wb-fb-diag" });
        const fbIssueLink = el("a", {
          className: "wb-btn primary",
          id: "wb-fb-open-issue",
          target: "_blank",
          rel: "noopener noreferrer",
          textContent: "Open Pre-Filled GitHub Issue",
        });
        const fbDlBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-fb-dl-json",
          textContent: "Download Diagnostic JSON",
          onclick: () => {
            const d = currentFeedbackDiag();
            triggerDownload("metrologymaven-diagnostic.json", JSON.stringify(d, null, 2) + "\n", "application/json");
            showToast("Saved sanitized diagnostic JSON (0 geometry bytes)");
          },
        });
        const fbCloseBtn = el("button", {
          type: "button",
          className: "wb-mini-btn",
          textContent: "Close",
          onclick: () => { feedbackBox.hidden = true; },
        });
        const feedbackBox = el("div", { className: "wb-feedback-box", id: "wb-feedback-drawer" }, [
          el("div", { className: "wb-drawer-head" }, [
            el("strong", { textContent: "1-Click Broken-File & Format-Request Packager (Zero Geometry Uploaded)" }),
            fbCloseBtn,
          ]),
          el("p", { className: "muted", textContent: "Only sanitized metadata (extension, byte size, first 64-byte magic header, parser error, GPU backend) is included — never your CAD or scan coordinates." }),
          el("div", { className: "wb-feedback-grid" }, [
            el("label", {}, [el("span", { className: "wb-cat-lbl", textContent: "Category" }), fbCatSel]),
            el("label", {}, [el("span", { className: "wb-cat-lbl", textContent: "Note / Format or Hardware Name" }), fbNoteInput]),
          ]),
          fbPre,
          el("div", { className: "wb-actions" }, [fbIssueLink, fbDlBtn]),
        ]);
        feedbackBox.hidden = true;

        function getIssueBaseHref() {
          const anchor = typeof document !== "undefined" ? document.getElementById("wb-issue-base") : null;
          return anchor ? anchor.getAttribute("href") : "";
        }

        function currentFeedbackDiag() {
          const base = lastDiag || {
            filename: loadedParsed ? loadedParsed.filename : curPreset,
            ext: loadedParsed ? loadedParsed.ext : "",
            byteLength: loadedParsed ? loadedParsed.byteLength : 0,
            magic: loadedParsed ? loadedParsed.magic : { hex: "", ascii: "" },
            errorCode: "USER_FEEDBACK",
            errorMessage: "",
          };
          return buildFeedbackDiagnostic({
            filename: base.filename,
            ext: base.ext,
            byteLength: base.byteLength,
            magic: base.magic,
            errorCode: base.errorCode,
            errorMessage: base.errorMessage,
            category: fbCatSel.value,
            backend: viewport.backend,
            adapterName: viewport.adapterName,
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

        // 1-Click Share & Capture Action Bar buttons
        const pngBtn = el("button", {
          type: "button",
          className: "wb-btn primary",
          id: "wb-btn-png",
          textContent: "Screenshot PNG",
          onclick: async () => {
            try {
              const blob = await viewport.capturePngBlob(buildHudMeta());
              triggerDownload(`${currentSlug()}-metrologymaven.png`, blob, "image/png");
              showToast("Saved PNG screenshot with D0 proof HUD");
            } catch (err) {
              showToast("PNG capture failed: " + String(err && err.message ? err.message : err), true);
            }
          },
        });
        const copyPngBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-btn-copy-png",
          textContent: "Copy PNG",
          onclick: async () => {
            try {
              if (!navigator.clipboard || typeof ClipboardItem === "undefined") {
                throw new Error("Clipboard image API unavailable");
              }
              const blob = await viewport.capturePngBlob(buildHudMeta());
              await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
              showToast("Copied PNG screenshot to clipboard");
            } catch (err) {
              showToast("Clipboard PNG unavailable — use Screenshot PNG instead", true);
            }
          },
        });
        const spinVideoBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-btn-video-360",
          textContent: "Record 360° Video (6s)",
        });
        const liveVideoBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-btn-video-live",
          textContent: "Record Live Video",
        });

        async function runVideoMode(mode) {
          if (isRecording) {
            viewport.stopVideoRecording();
            return;
          }
          isRecording = true;
          recPill.hidden = false;
          recPill.textContent = mode === "turntable" ? "● REC 360° 0.0 / 6.0s" : "● REC LIVE 0.0s";
          spinVideoBtn.disabled = mode !== "turntable";
          liveVideoBtn.textContent = mode === "live" ? "Stop & Save Video" : "Record Live Video";
          liveVideoBtn.className = mode === "live" ? "wb-btn danger" : "wb-btn";
          if (mode === "turntable") spinVideoBtn.textContent = "Stop 360° Early";
          try {
            const res = await viewport.startVideoRecording({
              mode,
              durationMs: 6000,
              getHudMeta: buildHudMeta,
              onTick(ms, total) {
                recPill.textContent = total
                  ? `● REC 360° ${(ms / 1000).toFixed(1)} / ${(total / 1000).toFixed(1)}s`
                  : `● REC LIVE ${(ms / 1000).toFixed(1)}s`;
              },
            });
            triggerDownload(`${currentSlug()}-${mode === "turntable" ? "360" : "live"}.${res.ext}`, res.blob, res.mimeType);
            showToast(`Saved ${res.ext.toUpperCase()} video (${res.frames} frames, ${(res.durationMs / 1000).toFixed(1)}s)`);
          } catch (err) {
            showToast("Video recording unavailable: " + String(err && err.message ? err.message : err), true);
          } finally {
            isRecording = false;
            recPill.hidden = true;
            spinVideoBtn.disabled = false;
            spinVideoBtn.textContent = "Record 360° Video (6s)";
            liveVideoBtn.textContent = "Record Live Video";
            liveVideoBtn.className = "wb-btn";
          }
        }
        spinVideoBtn.onclick = () => runVideoMode("turntable");
        liveVideoBtn.onclick = () => runVideoMode("live");

        const shareHtmlBtn = el("button", {
          type: "button",
          className: "wb-btn ok",
          id: "wb-btn-share-html",
          textContent: "Share Interactive 3D HTML",
          onclick: () => {
            if (!lastScene) return;
            const htmlDoc = buildShareable3dHtml(lastScene, buildHudMeta());
            triggerDownload(`${currentSlug()}-3d-share.html`, htmlDoc, "text/html");
            showToast(`Saved offline interactive 3D HTML (${(htmlDoc.length / 1024).toFixed(0)} KB)`);
          },
        });
        const feedbackBtn = el("button", {
          type: "button",
          className: "wb-btn",
          id: "wb-btn-feedback",
          textContent: "Report File / Request Format",
          onclick: () => {
            feedbackBox.hidden = !feedbackBox.hidden;
            if (!feedbackBox.hidden) refreshFeedbackPreview();
          },
        });
        shareBar.append(
          el("span", { className: "wb-cat-lbl", textContent: "Share & Capture:" }),
          pngBtn,
          copyPngBtn,
          spinVideoBtn,
          liveVideoBtn,
          shareHtmlBtn,
          feedbackBtn,
          toastEl
        );

        const presets = [
          { id: "bore_cloud", label: "Aerospace Bore Cloud (Deviation LUT)" },
          { id: "freeform_saddle", label: "Freeform Saddle & Pocket (Studio GGX)" },
          { id: "multi_datum", label: "Multi-Datum CMM Assembly (Mesh + Cloud)" },
        ];
        const densities = [2000, 25000, 100000, 250000];

        function rebuildBars() {
          presetBar.textContent = "";
          presetBar.appendChild(el("span", { className: "wb-cat-lbl", textContent: "Sample Scene:" }));
          for (const p of presets) {
            presetBar.appendChild(el("button", {
              type: "button",
              className: "lab-btn" + (!loadedParsed && p.id === curPreset ? " active" : ""),
              textContent: p.label,
              onclick: () => {
                loadedParsed = null;
                loadedFileSha = null;
                loadedMeshAudit = null;
                lastDiag = null;
                fileInput.value = "";
                curPreset = p.id;
                rebuildBars();
                runScene();
              },
            }));
          }
          if (loadedParsed) {
            presetBar.appendChild(el("span", { className: "pill ok", textContent: `Loaded: ${loadedParsed.filename}` }));
          }
          densityBar.textContent = "";
          densityBar.appendChild(el("span", { className: "wb-cat-lbl", textContent: "Sample Points:" }));
          for (const n of densities) {
            densityBar.appendChild(el("button", {
              type: "button",
              className: "lab-btn" + (!loadedParsed && n === curPoints ? " active" : ""),
              textContent: n.toLocaleString() + " pts",
              onclick: () => {
                loadedParsed = null;
                loadedFileSha = null;
                loadedMeshAudit = null;
                curPoints = n;
                rebuildBars();
                runScene();
              },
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
        viewBar.append(
          el("span", { className: "wb-cat-lbl", textContent: "Section:" }),
          clipRange,
          clipLabel,
          colorSel,
          ptSizeSel
        );
        clipRange.addEventListener("input", () => {
          if (!viewport.scene) return;
          const [z0, z1] = viewport.scene.zRange;
          const pct = Number(clipRange.value) / 100;
          const z = pct >= 0.995 ? z1 + 2.0 : z0 + (z1 - z0) * pct;
          clipLabel.textContent = pct >= 0.995 ? "Z-Clip: off" : `Z <= ${z.toFixed(2)}`;
          viewport.setClipZ(z);
        });
        ptSizeSel.addEventListener("change", () => {
          viewport.setPointSize(Number(ptSizeSel.value) || 3.2);
        });
        colorSel.addEventListener("change", () => {
          colorMode = colorSel.value;
          if (loadedParsed) {
            const sc = buildUserScene(loadedParsed, colorMode);
            lastScene = sc;
            viewport.setScene(sc);
            updateKpi();
          }
        });

        async function handleDroppedFile(file) {
          if (!file) return;
          const seq = ++runSeq;
          showToast(`Loading ${sanitizeFilename(file.name)} locally…`);
          const buf = await file.arrayBuffer();
          if (seq !== runSeq) return;
          const u8 = new Uint8Array(buf);
          const parsed = parseGeometryFile(file.name, u8);
          if (!parsed.ok) {
            lastDiag = parsed;
            fbCatSel.value = parsed.errorCode === "UNSUPPORTED_FORMAT" ? "format_request" : "broken_file";
            feedbackBox.hidden = false;
            refreshFeedbackPreview();
            showToast(parsed.errorMessage, true);
            return;
          }

          loadedParsed = parsed;
          loadedFileSha = null;
          loadedMeshAudit = null;
          lastDiag = parsed;
          if (parsed.pointColors && colorMode === "z_lut") {
            colorMode = "source_rgb";
            colorSel.value = "source_rgb";
          }
          const scene = buildUserScene(parsed, colorMode);
          lastScene = scene;
          clipRange.value = "100";
          clipLabel.textContent = "Z-Clip: off";
          viewport.setScene(scene);
          rebuildBars();
          updateKpi();
          showToast(`Loaded ${parsed.filename} (${parsed.format}) · 0 B uploaded`);

          // Compute exact local SHA-256 digest in WebCrypto
          if (typeof crypto !== "undefined" && crypto.subtle && typeof crypto.subtle.digest === "function") {
            crypto.subtle.digest("SHA-256", u8).then((dig) => {
              if (seq !== runSeq) return;
              loadedFileSha = "sha256:" + Array.from(new Uint8Array(dig)).map((b) => b.toString(16).padStart(2, "0")).join("");
              updateKpi();
            }).catch(() => {});
          }

          // When local .stl or .obj <= 512 KiB, also run real Rust WASM fid-scan-mesh D0 audit off-thread
          if ((parsed.ext === "stl" || parsed.ext === "obj") && u8.byteLength <= 512 * 1024 && typeof bytesToBase64 === "function") {
            const req = {
              op: "workbench.mesh_inspect",
              params: { mesh_base64: bytesToBase64(u8), unit: "mm", file_name: parsed.filename, include_stl: false },
            };
            const exec = typeof callKernelAsync === "function"
              ? await callKernelAsync(req, { tabId: "webgpu3d", source: "webgpu3d-file" })
              : callKernel(req, { tabId: "webgpu3d", source: "webgpu3d-file" });
            if (seq !== runSeq) return;
            if (exec && exec.ok && exec.result) {
              loadedMeshAudit = exec.result;
              lastKernelDigest = exec.digest || lastKernelDigest;
              updateKpi();
            }
          }
        }

        function bindDropTarget(node) {
          node.addEventListener("dragover", (ev) => { ev.preventDefault(); node.classList.add("dragover"); });
          node.addEventListener("dragleave", () => node.classList.remove("dragover"));
          node.addEventListener("drop", (ev) => {
            ev.preventDefault();
            node.classList.remove("dragover");
            const f = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
            if (f) handleDroppedFile(f);
          });
        }
        bindDropTarget(dropZone);
        bindDropTarget(stageWrap);
        dropZone.addEventListener("click", (ev) => { if (ev.target !== fileInput) fileInput.click(); });
        dropZone.addEventListener("keydown", (ev) => {
          if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); fileInput.click(); }
        });
        fileInput.addEventListener("change", () => {
          const f = fileInput.files && fileInput.files[0];
          if (f) handleDroppedFile(f);
        });

        async function runScene() {
          if (loadedParsed) {
            viewport.requestRender();
            return;
          }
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
            textContent: "Zero-install native WebGPU 3D metrology studio (reversed-Z depth, circular instanced point splats, 3-point linear Studio GGX mesh shading, Canvas2D fallback) with local STL/OBJ/PLY/XYZ drag-and-drop, 1-click PNG/video/offline-3D-HTML sharing, and zero-upload format feedback (D-069, D-073). Values of record remain 100% deterministic CPU/WASM.",
          }),
          dropZone,
          shareBar,
          feedbackBox,
          presetBar,
          densityBar,
          hudBar,
          viewBar,
          stageWrap,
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
      SUPPORTED_BROWSER_EXTS,
      deviationColor,
      cssColorToRgba,
      buildCameraUniforms,
      buildSceneGeometry,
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
