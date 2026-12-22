// Puts one image over the target. The 3D view arrives as linear light from an sRGB texture; the
// panels arrive as the display values they were painted with. Both leave as display values,
// except to a target that encodes them itself.
struct Settings { linear_in: u32, linear_out: u32 }
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var<uniform> settings: Settings;

struct Corner { @builtin(position) at: vec4f, @location(0) uv: vec2f }

@vertex fn corner(@builtin(vertex_index) i: u32) -> Corner {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Corner(vec4f(uv.x * 2. - 1., 1. - uv.y * 2., 0., 1.), uv);
}
fn encode(c: vec3f) -> vec3f {
    return select(1.055 * pow(c, vec3f(1. / 2.4)) - 0.055, 12.92 * c, c <= vec3f(0.0031308));
}
fn decode(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}
@fragment fn put(v: Corner) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(image));
    let c = textureLoad(image, vec2u(min(v.uv * size, size - 1.)), 0);
    if (settings.linear_in == settings.linear_out) { return c; }
    if (settings.linear_in == 1u) { return vec4f(encode(c.rgb), c.a); }
    return vec4f(decode(c.rgb), c.a);
}
