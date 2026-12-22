// The lines of a nominal shape on a measured surface, where a rounding begins and ends. They are thin
// and pale, because nothing was measured there. The first pass finds how much of each pixel they cover,
// the second one draws that once, so that joints are not darker.
struct Lines {
    right: vec4f, up: vec4f, forward: vec4f,
    // The eye from the origin of the points; whether there is perspective.
    eye: vec4f,
    // Scale to the picture along x and y, near and far plane.
    projection: vec4f,
    // Width and height of the picture, width of a line, strength.
    size: vec4f,
}
@group(0) @binding(0) var<uniform> lines: Lines;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var ids: texture_2d<u32>;
@group(0) @binding(3) var covered: texture_2d<f32>;

struct Segment {
    // Both ends, and how far the surface may lie from the line: x in metres, y in pixels.
    @location(0) a: vec4f,
    @location(1) b: vec4f,
    @location(2) body: u32,
}
struct Varying {
    @builtin(position) pos: vec4f,
    // The ends in pixels with their depth.
    @location(0) @interpolate(flat) a: vec3f,
    @location(1) @interpolate(flat) b: vec3f,
    @location(2) @interpolate(flat) near: vec2f,
    @location(3) @interpolate(flat) body: u32,
}
fn view(p:vec3f)->vec3f{
    let d=p-lines.eye.xyz;
    return vec3f(dot(lines.right.xyz,d),dot(lines.up.xyz,d),dot(lines.forward.xyz,d));
}
fn screen(v:vec3f)->vec3f{
    let s=lines.projection;
    let flat_depth=(s.w-v.z)/(s.w-s.z);
    let at=select(v.xy*s.xy,v.xy*s.xy/v.z,lines.eye.w>0.);
    return vec3f((vec2f(at.x,-at.y)*0.5+0.5)*lines.size.xy,select(flat_depth,s.z/v.z,lines.eye.w>0.));
}
@vertex fn vs(s:Segment,@builtin(vertex_index) index:u32)->Varying{
    var o:Varying;
    let a=view(s.a.xyz);
    let b=view(s.b.xyz);
    if(min(a.z,b.z)<=lines.projection.z){
        o.pos=vec4f(2.,2.,2.,1.);
        return o;
    }
    o.a=screen(a);
    o.b=screen(b);
    let reach=lines.size.z*0.5+1.;
    let way=o.b.xy-o.a.xy;
    let along=select(vec2f(1.,0.),way/max(length(way),0.000001),length(way)>0.000001)*reach;
    let across=vec2f(-along.y,along.x);
    let corner=array<vec2f,6>(vec2f(0.,-1.),vec2f(1.,-1.),vec2f(1.,1.),vec2f(0.,-1.),vec2f(1.,1.),vec2f(0.,1.))[index];
    let at=select(o.a.xy-along,o.b.xy+along,corner.x>0.)+across*corner.y;
    o.pos=vec4f((at/lines.size.xy-0.5)*vec2f(2.,-2.),0.5,1.);
    o.near=vec2f(s.a.w,s.b.w);
    o.body=s.body;
    return o;
}
@fragment fn cover(v:Varying)->@location(0) f32{
    let p=vec2i(v.pos.xy);
    if(textureLoad(ids,p,0).x!=v.body){discard;}
    let way=v.b.xy-v.a.xy;
    let t=clamp(dot(v.pos.xy-v.a.xy,way)/max(dot(way,way),0.000001),0.,1.);
    let c=clamp(lines.size.z*0.5+0.5-length(v.pos.xy-v.a.xy-way*t),0.,1.);
    let d=mix(v.a.z,v.b.z,t);
    // A metre and a pixel in device depth at this place.
    let s=lines.projection;
    let metre=select(1./(s.w-s.z),d*d/s.z,lines.eye.w>0.);
    let pixel=select(2./(s.y*lines.size.y),2.*s.z/(d*s.y*lines.size.y),lines.eye.w>0.);
    if(c<=0. || abs(textureLoad(depth,p,0)-d)>metre*(v.near.x+v.near.y*pixel)){discard;}
    return c;
}
@vertex fn whole(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn paint(@builtin(position) pos:vec4f)->@location(0) vec4f{
    let c=textureLoad(covered,vec2i(pos.xy),0).x*lines.size.w;
    if(c<=0.){discard;}
    return vec4f(vec3f(0.02)*c,c);
}
