// The final instance always draws the HUD above the projected samples.
@group(0) @binding(0) var<storage, read> ramp_alpha: array<vec2f>;
@group(0) @binding(1) var<storage, read> clip: array<vec2f>;
@group(0) @binding(2) var<storage, read> palette: array<vec4f>;
@group(0) @binding(3) var<uniform> viewport: vec2f;
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) colour: vec4f,
    @location(1) @interpolate(flat) badge: u32,
}
fn scale() -> f32 {
    return clamp(floor(min(viewport.x/178.0,viewport.y/11.0)),1.0,3.0);
}
@vertex fn vs(@builtin(vertex_index) i:u32,@builtin(instance_index) j:u32) -> Out {
    let square = array<vec2f,6>(vec2f(0,0),vec2f(0,1),vec2f(1,0),vec2f(1,0),vec2f(0,1),vec2f(1,1));
    let corner = square[i];
    var out: Out;
    if j==arrayLength(&ramp_alpha) {
        let pos = vec2f(-1,1) + corner * vec2f(356,-22) * scale() / viewport;
        out.pos=vec4f(pos,0,1);
        out.badge=1u;
    } else {
        let ra=ramp_alpha[j];
        let ix=u32(round(clamp(0.5+0.5*ra.x,0.0,1.0)*f32(arrayLength(&palette)-1u)));
        out.pos=vec4f(clip[j]+(corner-vec2f(0.5))*6.0/viewport,0,1);
        out.colour=select(vec4f(0.4,0.4,0.4,1),palette[ix],ra.y>0.0);
    }
    return out;
}
// Fixed 5x7 glyphs, 5 bits per row, low row first in each word.
const glyphs=array<vec2u,29>(
    vec2u(1001022,16912), // P
    vec2u(1001022,18004), // R
    vec2u(999967,32272), // E
    vec2u(575025,4433), // V
    vec2u(135327,31876), // I
    vec2u(999967,32272), // E
    vec2u(706097,10933), // W
    vec2u(0,0), // space
    vec2u(1015808,0), // -
    vec2u(0,0), // space
    vec2u(714545,18035), // N
    vec2u(575022,14897), // O
    vec2u(135327,4228), // T
    vec2u(0,0), // space
    vec2u(575025,4433), // V
    vec2u(1033774,17969), // A
    vec2u(541200,32272), // L
    vec2u(575025,14897), // U
    vec2u(999967,32272), // E
    vec2u(0,0), // space
    vec2u(575022,14897), // O
    vec2u(999967,16912), // F
    vec2u(0,0), // space
    vec2u(1001022,18004), // R
    vec2u(999967,32272), // E
    vec2u(541199,15888), // C
    vec2u(575022,14897), // O
    vec2u(1001022,18004), // R
    vec2u(575038,31281), // D
);
@fragment fn fs(input:Out) -> @location(0) vec4f {
    if input.badge==0u { return input.colour; }
    let pixel=vec2u(input.pos.xy/scale());
    let x=pixel.x-2u;
    let y=pixel.y-2u;
    if y<7u && x<174u && (x%6u)<5u {
        let b=glyphs[x/6u][y/4u];
        let shift=5u*(y%4u)+4u-(x%6u);
        if ((b>>shift)&1u)==1u { return vec4f(1,0.8,0.12,1); }
    }
    return vec4f(0.02,0.02,0.025,1);
}
