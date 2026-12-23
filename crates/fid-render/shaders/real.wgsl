// The realistic look (D-135): metal under lamps that a formula gives. Display only.
struct Camera {
    eye_offset: vec4f, right: vec4f, up: vec4f, forward: vec4f,
    projection: vec4f, screen: vec4f, planes: array<vec4f, 8>,
    // Of the chunk, from the middle of the scene.
    origin: vec4f,
}
struct Lamp { centre: vec4f, across: vec4f, along: vec4f }
struct Frame {
    // Towards the light of this frame, in the frame of the camera; w: the frames so far, with it.
    light: vec4f,
    // The same as the axes of the shadow map, in the world, divided by the radius of the scene. ly.w: how wide the
    // cone is that one direction stands for.
    lx: vec4f, ly: vec4f, lz: vec4f,
    // Shift in pixels, offset of the shadow in metres, averaged normals.
    shift: vec4f,
    // Base colour and metalness; roughness, frames in all, light from everywhere, tone curve.
    base: vec4f, more: vec4f,
    // The background, linear, and how much it covers.
    back: vec4f,
    lamps: array<Lamp, 4>,
    diffuse: array<vec4f, 9>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage, read> triangles: array<u32>;
@group(1) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(1) var shadow_map: texture_depth_2d;
@group(1) @binding(2) var shadow_sampler: sampler_comparison;

struct Varying {
    @builtin(position) pos: vec4f,
    @location(0) local: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) face: vec3f,
    @location(3) @interpolate(flat) rgb: vec3f,
    @location(4) @interpolate(flat) info: vec3u,
    @location(6) @interpolate(flat) dark: f32,
    @location(5) coord: vec3f,
}
const WORDS: u32 = 19u;
fn number(at: u32) -> f32 { return bitcast<f32>(triangles[at]); }
fn corner(t: u32, k: u32) -> vec3f {
    let at = t * WORDS + k * 3u;
    return vec3f(number(at), number(at + 1u), number(at + 2u));
}
fn unpacked(p: u32) -> vec3f {
    let e = unpack2x16snorm(p);
    let z = 1. - abs(e.x) - abs(e.y);
    let turned = (vec2f(1.) - abs(e.yx)) * select(vec2f(-1.), vec2f(1.), e >= vec2f(0.));
    return normalize(vec3f(select(turned, e, z >= 0.), z));
}
fn seen(v: vec3f) -> vec3f {
    return vec3f(dot(v, camera.right.xyz), dot(v, camera.up.xyz), -dot(v, camera.forward.xyz));
}
fn projected(local: vec3f, shift: vec2f) -> vec4f {
    let d = local + camera.eye_offset.xyz;
    let p = camera.projection;
    let z = dot(camera.forward.xyz, d);
    let xy = p.xy * vec2f(dot(camera.right.xyz, d), dot(camera.up.xyz, d));
    var o = select(vec4f(xy, (p.w - z) / (p.w - p.z), 1.), vec4f(xy, p.z, z), camera.screen.z > 0.);
    o.x += 2. * shift.x / camera.screen.x * o.w;
    o.y += 2. * shift.y / camera.screen.y * o.w;
    return o;
}
fn vertex(index: u32, shift: vec2f) -> Varying {
    let t = index / 3u;
    let k = index % 3u;
    let at = t * WORDS;
    var o: Varying;
    let a = corner(t, 0u);
    o.face = cross(corner(t, 1u) - a, corner(t, 2u) - a);
    o.local = corner(t, k);
    o.pos = projected(o.local, shift);
    o.normal = unpacked(triangles[at + 9u + k]);
    o.rgb = vec3f(number(at + 12u), number(at + 13u), number(at + 14u));
    o.info = vec3u(triangles[at + 15u], triangles[at + 16u], triangles[at + 17u]);
    o.dark = number(at + 18u);
    o.coord = vec3f(f32(k == 0u), f32(k == 1u), f32(k == 2u));
    return o;
}
@vertex fn vs(@builtin(vertex_index) index: u32) -> Varying { return vertex(index, frame.shift.xy); }
@vertex fn vs_still(@builtin(vertex_index) index: u32) -> Varying { return vertex(index, vec2f(0.)); }

// Points of a cloud: squares of a fixed size in their own colour, as in the measuring look.
const POINT_WORDS: u32 = 9u;
struct Dot {
    @builtin(position) pos: vec4f,
    @location(0) local: vec3f,
    @location(1) @interpolate(flat) rgb: vec3f,
    @location(2) @interpolate(flat) id: vec2u,
}
fn dot_at(index: u32, shift: vec2f) -> Dot {
    let at = index / 6u * POINT_WORDS;
    let side = array<vec2f, 6>(vec2f(-1., -1.), vec2f(1., -1.), vec2f(1., 1.), vec2f(-1., -1.), vec2f(1., 1.),
        vec2f(-1., 1.));
    var o: Dot;
    o.local = vec3f(number(at), number(at + 1u), number(at + 2u));
    o.pos = projected(o.local, shift);
    o.pos += vec4f(side[index % 6u] * number(at + 8u) * o.pos.w / camera.screen.xy, 0., 0.);
    o.rgb = vec3f(number(at + 3u), number(at + 4u), number(at + 5u));
    o.id = vec2u(triangles[at + 6u], triangles[at + 7u]);
    return o;
}
@vertex fn vs_point(@builtin(vertex_index) index: u32) -> Dot { return dot_at(index, frame.shift.xy); }
@vertex fn vs_point_still(@builtin(vertex_index) index: u32) -> Dot { return dot_at(index, vec2f(0.)); }
@fragment fn ids_point(v: Dot) -> @location(0) vec2u {
    if (!visible(v.local)) { discard; }
    return v.id;
}
@fragment fn fs_point(v: Dot) -> Light {
    if (!visible(v.local)) { discard; }
    var o: Light;
    o.plain = vec4f(v.rgb, 0.);
    o.shares.w = 1.;
    return o;
}

fn visible(local: vec3f) -> bool {
    for (var i = 0u; i < u32(camera.screen.w); i++) {
        if (dot(camera.planes[i], vec4f(local, 1.)) < 0.) { return false; }
    }
    return true;
}
@fragment fn ids(v: Varying) -> @location(0) vec2u {
    if (!visible(v.local)) { discard; }
    return v.info.xy;
}

// The shadow map: what the light of this frame meets first.
struct Shade { @builtin(position) pos: vec4f, @location(0) local: vec3f }
fn on_map(q: vec3f) -> vec3f {
    return vec3f(dot(frame.lx.xyz, q), dot(frame.ly.xyz, q), 0.5 - 0.5 * dot(frame.lz.xyz, q));
}
@vertex fn vs_shadow(@builtin(vertex_index) index: u32) -> Shade {
    let p = corner(index / 3u, index % 3u);
    return Shade(vec4f(on_map(p + camera.origin.xyz), 1.), p);
}
@fragment fn fs_shadow(v: Shade) {
    if (!visible(v.local)) { discard; }
}
fn random(p: vec2f, k: f32) -> f32 {
    return fract(52.9829189 * fract(dot(p + 5.588238 * k, vec2f(0.06711056, 0.00583715))));
}
// How much of the cone round the direction of this frame reaches a place. What the map holds is widened by the
// distance to what stands in the way, so that the many directions melt together. Eight looks, turned in every
// pixel and frame.
fn reached(local: vec3f, normal: vec3f, pixel: vec2f) -> f32 {
    var q = on_map(local + camera.origin.xyz + normal * frame.shift.z);
    q.z = min(q.z, 0.9999);
    let at = q.xy * vec2f(0.5, -0.5) + 0.5;
    let size = f32(textureDimensions(shadow_map).x);
    // The surface itself rises and falls round the place.
    let n = vec3f(dot(frame.lx.xyz, normal), dot(frame.ly.xyz, normal), dot(frame.lz.xyz, normal));
    let slope = clamp(n.xy / max(n.z, 0.0001 * length(n)), vec2f(-6.), vec2f(6.)) * vec2f(1., -1.);
    let turn = 6.2831853 * random(pixel, frame.light.w);
    let axis = vec2f(cos(turn), sin(turn));
    let looks = array<vec2f, 4>(vec2f(0.35, 0.1), vec2f(-0.22, 0.6), vec2f(-0.72, -0.35), vec2f(0.45, -0.83));
    let cone = frame.ly.w;
    let wide = max(cone * 0.25, 1.5 / size);
    var above = 0.;
    var found = 0.;
    for (var i = 0u; i < 4u; i++) {
        let l = looks[i];
        let d = vec2f(l.x * axis.x - l.y * axis.y, l.x * axis.y + l.y * axis.x) * wide;
        let z = textureLoad(shadow_map, vec2i(clamp((at + d) * size, vec2f(0.), vec2f(size - 1.))), 0);
        let own = q.z + dot(slope, d) - 1.5 / size;
        if (z < own) {
            above += own - z;
            found += 1.;
        }
    }
    let near = textureSampleCompareLevel(shadow_map, shadow_sampler, at, q.z);
    if (found == 0.) { return near; }
    let blur = clamp(cone * above / found, 1. / size, wide);
    var sum = 0.;
    for (var i = 0u; i < 4u; i++) {
        let l = looks[i];
        let d = vec2f(l.x * axis.x - l.y * axis.y, l.x * axis.y + l.y * axis.x) * blur;
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, at + d, q.z + min(dot(slope, d), 0.) - 0.5 / size);
    }
    return sum * 0.25;
}

fn smooth_step(x: f32) -> f32 { return 0.5 + 0.5 * tanh(1.2 * x); }
// A box of half width `half`, blurred by a bell of width `blur`.
fn box(x: f32, half: f32, blur: f32) -> f32 {
    return smooth_step((x + half) / blur) - smooth_step((x - half) / blur);
}
// The light from a direction, seen through a lobe of width `blur`. In the frame of the camera.
fn studio(d: vec3f, lobe: f32) -> vec3f {
    if (frame.more.z > 0.5) { return vec3f(1.); }
    // The lamps are brightest in the middle, so that a flat face shows how uneven it is.
    let blur = sqrt(lobe * lobe + 0.0144);
    let sky = mix(0.08, 0.62, smoothstep(-0.7 - lobe, 0.9 + lobe, d.y));
    var sum = vec3f(sky) * vec3f(0.97, 1., 1.03);
    for (var i = 0u; i < 4u; i++) {
        let l = frame.lamps[i];
        let w = dot(d, l.centre.xyz);
        if (w <= 0.001) { continue; }
        let p = vec2f(dot(d, l.across.xyz), dot(d, l.along.xyz)) / w;
        sum += l.centre.w * box(p.x, l.across.w, blur) * box(p.y, l.along.w, blur) * smoothstep(0., 0.2, w);
    }
    return sum;
}
fn diffuse_light(n: vec3f) -> vec3f {
    if (frame.more.z > 0.5) { return vec3f(1.); }
    let d = frame.diffuse;
    let s = d[0].xyz + d[1].xyz * n.y + d[2].xyz * n.z + d[3].xyz * n.x + d[4].xyz * (n.x * n.y)
        + d[5].xyz * (n.y * n.z) + d[6].xyz * (3. * n.z * n.z - 1.) + d[7].xyz * (n.x * n.z)
        + d[8].xyz * (n.x * n.x - n.y * n.y);
    return max(s, vec3f(0.));
}

struct Light {
    // Light sent back in all directions, and how much of the pixel is a lit surface.
    @location(0) spread: vec4f,
    // Light sent back like a mirror; the reached part of the light that does it.
    @location(1) mirror: vec4f,
    // Colours of a key and the background, which no light changes; all of the light above.
    @location(2) plain: vec4f,
    // The same two for the spread light, how much darker a colour may be in a hollow, and that there is something.
    @location(3) shares: vec4f,
}
// The lines of a surface without light, as the measuring look draws them.
fn lines(v: Varying, face: vec3f) -> f32 {
    let width = max(fwidthFine(v.coord), vec3f(0.0000001));
    let dist = select(vec3f(100.), v.coord / width, (vec3u(1u, 2u, 4u) & vec3u(v.info.z)) != vec3u(0u));
    let edge = smoothstep(0.3, 1.3, min(dist.x, min(dist.y, dist.z)));
    let d = -(v.local + camera.eye_offset.xyz);
    let n = seen(normalize(v.normal));
    let facing = select(n.z, dot(n, normalize(seen(d))), camera.screen.z > 0.);
    let eye = select(-camera.forward.xyz, normalize(d), camera.screen.z > 0.);
    let line = smoothstep(0.3, 1.8, abs(facing) / max(fwidthFine(facing), 0.0000001));
    return min(edge, select(line, 1., abs(dot(face, eye)) > 0.2));
}
fn marked(v: Varying) -> vec3f {
    var rgb = v.rgb;
    let flags = v.info.z;
    rgb *= select(1., 0.2, (flags & 16u) != 0u && (u32(v.pos.x) + u32(v.pos.y)) % 8u < 2u);
    let blank = (flags & 32u) != 0u && (u32(v.pos.x) / 4u + u32(v.pos.y) / 4u) % 2u == 0u;
    rgb = select(rgb, vec3f(0.11697067), blank);
    // Bit 10: data below nominal, under level lines, black on a light colour and white on a dark one (level_mark of fid-view-state).
    // They are as far apart as the size of the picture asks for (level_px of headless/upload.rs).
    let step=max(u32(camera.eye_offset.w),1u);
    let level=(flags&1024u)!=0u && (u32(v.pos.y)/step)%7u<2u;
    let tone=dot(rgb,vec3f(0.2126,0.7152,0.0722));
    rgb=select(rgb,vec3f(select(0.,1.,tone<0.16)),level);
    let x = u32(v.pos.x) % 12u;
    let y = u32(v.pos.y) % 12u;
    let across = vec2u((x + y) % 12u, (x + 12u - y) % 12u);
    let dark = any(across < vec2u(2u));
    let light = any(across == vec2u(2u)) || any(across == vec2u(11u));
    if ((flags & 64u) != 0u && (dark || light)) { rgb = select(vec3f(1.), vec3f(0.), dark); }
    return rgb;
}
@fragment fn fs(v: Varying) -> Light {
    if (!visible(v.local)) { discard; }
    let face = normalize(v.face);
    var o: Light;
    if ((v.info.z & 128u) != 0u) {
        o.plain = vec4f(marked(v), 0.);
        o.shares.w = 1.;
        return o;
    }
    let to_eye = select(-camera.forward.xyz, normalize(-(v.local + camera.eye_offset.xyz)), camera.screen.z > 0.);
    let front = select(-1., 1., dot(face, to_eye) >= 0.);
    var normal = face * front;
    if (frame.shift.w > 0.5) {
        normal = normalize(v.normal) * select(-1., 1., dot(v.normal, face) >= 0.) * front;
    }
    let n = seen(normal);
    let l = frame.light.xyz;
    let nl = max(dot(n, l), 0.);
    let reach = select(0., reached(v.local, normal, v.pos.xy), nl > 0.);
    o.shares = vec4f(nl * reach, nl, 0., 1.);
    // Bit 9: data that is shown as metal, whose back is that of data.
    if ((v.info.z & 8u) != 0u || (front < 0. && (v.info.z & 512u) != 0u)) {
        // No colour of a key on the back of a surface: shaded grey and hatched, as in the measuring look.
        let hatch = (u32(v.pos.x) + 8u - u32(v.pos.y) % 8u) % 8u < 2u;
        let back = vec3f(select(0.3, 0.12, hatch) * (0.35 + 0.65 * abs(n.z)));
        o.plain = vec4f(mix(vec3f(0.02), select(back, marked(v), front > 0.), lines(v, face)), 0.);
        o.shares.z = v.dark;
        return o;
    }
    if ((v.info.z & 256u) != 0u) {
        // Under the part, on nothing: the background is darker where the part keeps the light off.
        let far = length(v.local * length(frame.lx.xyz));
        o.plain = vec4f(frame.back.xyz, 0.);
        o.shares = vec4f(o.shares.xy, v.dark * (1. - smoothstep(0.9, 2.2, far)), 0.);
        return o;
    }
    let e = seen(to_eye);
    let ne = clamp(dot(n, e), 0.02, 1.);
    let rough = clamp(frame.more.x, 0.05, 1.);
    let metal = frame.base.w;
    let base = frame.base.xyz;
    let r = reflect(-e, n);
    // The share of a mirror-like return over all directions (Karis' fit), and what is lost
    // between the facets, given back.
    let c = rough * vec4f(-1., -0.0275, -0.572, 0.022) + vec4f(1., 0.0425, 1.04, -0.04);
    let a = min(c.x * c.x, exp2(-9.28 * ne)) * c.x + c.y;
    let share = vec2f(-1.04, 1.04) * a + c.zw;
    let f0 = mix(vec3f(0.04), base, metal);
    let once = f0 * share.x + share.y;
    let kept = clamp(share.x + share.y, 0.1, 1.);
    let mirror = once * (1. + f0 * (1. / kept - 1.));
    o.spread = vec4f(base * (1. - metal) * (1. - mirror) * diffuse_light(n), 1.);
    o.mirror = vec4f(mirror * studio(r, max(0.03, 1.4 * rough * rough)), 0.);
    // The back of a surface is duller than its front.
    if (front < 0.) {
        o.spread = vec4f(o.spread.xyz * 0.4, 1.);
        o.mirror = vec4f(o.mirror.xyz * 0.4, 0.);
    }
    // How much of what is mirrored here comes from about there.
    let lobe = nl * exp(-(1. - dot(r, l)) / (0.06 + rough * rough));
    o.mirror.w = lobe * reach;
    o.plain = vec4f(0., 0., 0., lobe);
    return o;
}

// The frames added up, and the picture of their mean.
@group(0) @binding(20) var spread_map: texture_2d<f32>;
@group(0) @binding(21) var mirror_map: texture_2d<f32>;
@group(0) @binding(22) var plain_map: texture_2d<f32>;
@group(0) @binding(23) var shares_map: texture_2d<f32>;
@group(0) @binding(24) var<storage, read_write> spread_sum: array<vec4f>;
@group(0) @binding(25) var<storage, read_write> mirror_sum: array<vec4f>;
@group(0) @binding(26) var<storage, read_write> plain_sum: array<vec4f>;
@group(0) @binding(27) var<storage, read_write> shares_sum: array<vec4f>;
@compute @workgroup_size(8, 8) fn add(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(spread_map);
    if (id.x >= size.x || id.y >= size.y) { return; }
    let at = id.y * size.x + id.x;
    let p = vec2i(id.xy);
    let before = select(0., 1., frame.light.w > 1.5);
    spread_sum[at] = spread_sum[at] * before + textureLoad(spread_map, p, 0);
    mirror_sum[at] = mirror_sum[at] * before + textureLoad(mirror_map, p, 0);
    plain_sum[at] = plain_sum[at] * before + textureLoad(plain_map, p, 0);
    shares_sum[at] = shares_sum[at] * before + textureLoad(shares_map, p, 0);
}
@group(0) @binding(28) var<storage, read> spread_done: array<vec4f>;
@group(0) @binding(29) var<storage, read> mirror_done: array<vec4f>;
@group(0) @binding(30) var<storage, read> plain_done: array<vec4f>;
@group(0) @binding(31) var<storage, read> shares_done: array<vec4f>;
@vertex fn vs_whole(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.))[i], 0., 1.);
}
// The reached share of the light. While few directions are known, a part is assumed.
fn part(reached: f32, all: f32, open: f32) -> f32 {
    let known = frame.light.w;
    // As much as two directions at first, so that one shadow alone is not black, and nothing at last.
    let assumed = 1.3 * (1. - known / frame.more.y);
    if (all + assumed < 0.00001) { return 1.; }
    return (reached + open * assumed) / (all + assumed);
}
// What is kept back once is lit again by what lies around it, of the same material.
fn again(part: f32, back: vec3f) -> vec3f { return vec3f(part) / (1. - back * (1. - part)); }
@fragment fn mean(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let at = u32(p.y) * u32(frame.more.w) + u32(p.x);
    let spread = spread_done[at];
    let mirror = mirror_done[at];
    let plain = plain_done[at];
    let shares = shares_done[at];
    let n = frame.light.w;
    let back = frame.base.xyz * 0.8;
    let lit = spread.w;
    var c = spread.xyz * again(part(shares.x, shares.y, 0.7), back)
        + mirror.xyz * again(part(mirror.w, plain.w, 0.7), back);
    if (lit > 0.) {
        c /= lit;
        // The curve ends far above the brightest lamp, so that no face is only white.
        c *= 1.25;
        c = c * (1. + c / 80.) / (1. + c);
        c *= lit / n;
    }
    // Colours are a little darker where the sky is hidden, and otherwise as they are.
    // Half hidden is as dark as it gets: the limit is small, and a hole has to be seen as one.
    let hidden = clamp((1. - part(shares.x, shares.y, 1.) - 0.04) / 0.46, 0., 1.);
    c += plain.xyz / n * (1. - shares.z / n * hidden);
    let there = min(shares.w / n, 1.);
    let alpha = there + (1. - there) * frame.back.w;
    return vec4f(c / max(alpha, 0.0001), alpha);
}
