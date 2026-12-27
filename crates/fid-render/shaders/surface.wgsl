// Surface, analytical edges and square point sprites. Linear colour until output.
struct Camera {
    eye_offset: vec4f, right: vec4f, up: vec4f, forward: vec4f,
    projection: vec4f, screen: vec4f, planes: array<vec4f, 8>,
}
@group(0) @binding(0) var<uniform> camera: Camera;

struct Vertex {
    @location(0) pos: vec4f,
    @location(1) normal: vec4f,
    @location(2) rgb: vec4f,
    @location(3) info: vec4u,
    @location(4) coord: vec4f,
}
struct Varying {
    @builtin(position) pos: vec4f,
    @location(0) local: vec3f,
    @location(1) normal: vec3f,
    @location(2) rgb: vec4f,
    @location(3) @interpolate(flat) info: vec4u,
    @location(4) coord: vec3f,
}
@vertex fn vs(v: Vertex, @builtin(vertex_index) index: u32) -> Varying {
    var o: Varying;
    o.local = v.pos.xyz + v.normal.xyz * (v.pos.w * (v.normal.w-1.0));
    let d = o.local + camera.eye_offset.xyz;
    let p = camera.projection;
    let z = dot(camera.forward.xyz,d);
    let xy = p.xy * vec2f(dot(camera.right.xyz,d),dot(camera.up.xyz,d));
    o.pos = select(vec4f(xy,(p.w-z)/(p.w-p.z),1.),vec4f(xy,p.z,z),camera.screen.z>0.);
    if (v.info.z==7u) {
        let corner = array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(1.,1.),vec2f(-1.,-1.),vec2f(1.,1.),vec2f(-1.,1.));
        o.pos += vec4f(corner[index % 6u]*v.coord.w*o.pos.w/camera.screen.xy,0.,0.);
    }
    o.normal = vec3f(dot(v.normal.xyz,camera.right.xyz),dot(v.normal.xyz,camera.up.xyz),-dot(v.normal.xyz,camera.forward.xyz));
    o.rgb = v.rgb;
    o.info = v.info;
    o.coord = v.coord.xyz;
    return o;
}
fn visible(v: Varying) -> bool {
    for(var i=0u;i<u32(camera.screen.w);i++) {
        if(dot(camera.planes[i],vec4f(v.local,1.)) < 0.) {return false;}
    }
    return true;
}
fn ggx_light(albedo: vec3f, n: vec3f, l: vec3f, radiance: vec3f) -> vec3f {
    let v = vec3f(0., 0., 1.);
    let ndotl = max(dot(n, l), 0.);
    if ndotl <= 0. { return vec3f(0.); }
    let ndotv = max(n.z, 0.001);
    let h = normalize(v + l);
    let ndoth = max(dot(n, h), 0.);
    let vdoth = max(dot(v, h), 0.);
    let metallic = 0.35;
    let a = 0.0784; // roughness 0.28^2
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.) + 1.;
    let d = a2 / (3.14159265 * denom * denom + 0.00001);
    let gv = ndotl * sqrt(ndotv * ndotv * (1. - a2) + a2);
    let gl = ndotv * sqrt(ndotl * ndotl * (1. - a2) + a2);
    let vis = 0.5 / max(gv + gl, 0.0001);
    let f0 = mix(vec3f(0.04), albedo, metallic);
    let one_m = 1. - vdoth;
    let one_m5 = one_m * one_m * one_m * one_m * one_m;
    let f = f0 + (vec3f(1.) - f0) * one_m5;
    let spec = d * vis * f;
    let diff = (vec3f(1.) - f) * (1. - metallic) * albedo * 0.31830989;
    let ca2 = 0.00038416; // clearcoat roughness 0.14^4
    let cden = ndoth * ndoth * (ca2 - 1.) + 1.;
    let cd = ca2 / (3.14159265 * cden * cden + 0.00001);
    let cf = 0.04 + 0.96 * one_m5;
    let coat = vec3f(0.045 * cd * cf);
    return (diff + spec + coat) * radiance * ndotl;
}
fn studio_ggx(albedo: vec3f, n_in: vec3f) -> vec3f {
    let n = select(n_in, -n_in, n_in.z < 0.);
    let key = ggx_light(albedo, n, normalize(vec3f(0.45, 0.55, 0.70)), vec3f(2.40, 2.38, 2.34));
    let rim = ggx_light(albedo, n, normalize(vec3f(-0.65, 0.35, 0.45)), vec3f(0.95, 1.05, 1.25));
    let fill = ggx_light(albedo, n, normalize(vec3f(0.0, -0.60, 0.80)), vec3f(0.55, 0.58, 0.65));
    let hemi = mix(vec3f(0.14, 0.15, 0.17), vec3f(0.28, 0.30, 0.33), 0.5 * n.y + 0.5) * albedo;
    let hdr = hemi + key + rim + fill;
    return hdr / (vec3f(1.) + hdr * 0.25);
}
fn shade(v: Varying) -> vec4f {
    let mode=v.info.z;
    let n=normalize(v.normal);
    let width=max(fwidthFine(v.coord),vec3f(0.0000001));
    let dist=select(vec3f(100.),v.coord/width,(vec3u(1u,2u,4u)&vec3u(v.info.w))!=vec3u(0u));
    let edge=smoothstep(0.1,1.25,min(dist.x,min(dist.y,dist.z)));
    let curve=clamp(30.*(length(dpdxFine(n))+length(dpdyFine(n))),0.,1.);
    var rgb=v.rgb.xyz;
    // Ambient fill and a camera-aligned inspection light, in linear RGB.
    let lit=rgb*(0.35+0.65*max(0.,n.z));
    switch mode {
        case 0u: {rgb=lit;}
        case 1u: {rgb=mix(vec3f(0.02),lit,edge);}
        case 2u: {rgb=mix(rgb,vec3f(0.),edge);}
        case 3u: {rgb=mix(vec3f(0.02),vec3f(0.89),edge);}
        case 4u: {rgb=vec3f(0.18,0.3,0.55)*(n.y+1.)+vec3f(pow(max(0.,n.z),8.));}
        case 5u: {rgb=vec3f(mix(0.025,0.95,smoothstep(-0.15,0.15,sin(30.*n.x+10.*n.y))));}
        case 6u: {rgb=vec3f(curve,0.3,1.-curve);}
        case 8u: {rgb=select(vec3f(0.7,0.4,0.1),vec3f(0.25,0.12,0.04),(u32(v.pos.x)+u32(v.pos.y))%8u<2u);}
        case 9u: {rgb=studio_ggx(rgb,n);}
        case 10u: {rgb=mix(vec3f(0.02),studio_ggx(rgb,n),edge);}
        default: {}
    }
    return vec4f(rgb,v.rgb.a);
}
struct Result { @location(0) colour: vec4f, @location(1) id: vec2u }
@fragment fn fs(v: Varying) -> Result {
    let c=shade(v);
    if(!visible(v) || c.a<0.1){discard;}
    return Result(c,v.info.xy);
}

@fragment fn pick(v: Varying) -> @location(0) vec2u {
    if(!visible(v) || v.rgb.a<0.1){discard;}
    return v.info.xy;
}
@group(1) @binding(4) var opaque_depth: texture_depth_2d;
fn occluded(v: Varying) -> bool {
    return v.pos.z <= textureLoad(opaque_depth,vec2i(v.pos.xy),0);
}
@group(1) @binding(0) var previous_depth: texture_depth_2d;
@group(1) @binding(5) var previous_id: texture_2d<u32>;
@fragment fn peel(v: Varying) -> Result {
    let c=shade(v);
    let depth=textureLoad(previous_depth,vec2i(v.pos.xy),0);
    let key=textureLoad(previous_id,vec2i(v.pos.xy),0).xy;
    // The initial zero key precedes every valid render ID, including
    // fragments exactly on the near plane (reversed depth one).
    let consumed=v.info.x<key.x || (v.info.x==key.x && v.info.y<=key.y);
    if(!visible(v) || occluded(v) || v.pos.z>depth || (v.pos.z==depth && consumed)){discard;}
    return Result(vec4f(c.rgb*c.a,c.a),v.info.xy);
}

struct Weighted { @location(0) accum: vec4f, @location(1) reveal: vec4f }
@fragment fn weighted(v: Varying) -> Weighted {
    let c=shade(v);
    if(!visible(v)){discard;}
    return weighted_colour(v.pos.z,c);
}
fn weighted_colour(z:f32,c:vec4f) -> Weighted {
    let weight=clamp(0.1+100.*z*z,0.1,100.);
    return Weighted(vec4f(c.rgb*c.a,c.a)*weight,vec4f(c.a));
}

@group(1) @binding(1) var<storage, read_write> layers: array<atomic<u32>>;
@group(1) @binding(2) var<uniform> params: vec4u;
@fragment fn gather(v: Varying) -> Weighted {
    let c=shade(v);
    if(!visible(v) || occluded(v)){discard;}
    let base=(u32(v.pos.y)*params.x+u32(v.pos.x))*(1u+5u*params.y);
    let slot=atomicAdd(&layers[base],1u);
    if(slot<params.y){
        let at=base+1u+slot*5u;
        atomicStore(&layers[at],bitcast<u32>(v.pos.z));
        atomicStore(&layers[at+1u],pack2x16float(c.xy));
        atomicStore(&layers[at+2u],pack2x16float(c.zw));
        atomicStore(&layers[at+3u],v.info.x);
        atomicStore(&layers[at+4u],v.info.y);
    }
    // Accumulate every fragment as well. When K overflows, the first K
    // atomic arrivals cannot provide an order-independent approximation.
    return weighted_colour(v.pos.z,c);
}

@fragment fn stochastic(v: Varying) -> @location(0) vec4f {
    let c=shade(v);
    let x=(u32(v.pos.x)+v.info.x*3u)%8u;
    let y=(u32(v.pos.y)+v.info.x*5u)%8u;
    // Progressive, toroidally spaced 8x8 ranks for lightweight ghosts.
    let ranks=array<u32,64>(43u,2u,33u,8u,42u,1u,32u,13u,19u,51u,24u,49u,23u,50u,16u,62u,47u,15u,37u,6u,44u,9u,36u,4u,31u,63u,25u,45u,18u,60u,22u,41u,58u,0u,34u,10u,57u,3u,53u,14u,27u,56u,26u,52u,30u,38u,20u,61u,39u,11u,59u,7u,35u,12u,48u,5u,21u,54u,29u,46u,17u,55u,28u,40u);
    if(!visible(v)||occluded(v)||c.a*64.<=f32(ranks[y*8u+x])){discard;}
    return vec4f(c.rgb,1.);
}

@group(1) @binding(3) var cap_mask: texture_2d<f32>;
@fragment fn parity(v: Varying) -> @location(0) vec4f { return vec4f(0.); }
@fragment fn coverage(v: Varying) -> @location(0) vec4f { return vec4f(1.); }
@fragment fn cap(v: Varying) -> Result {
    let c=shade(v);
    if(!visible(v) || textureLoad(cap_mask,vec2i(v.pos.xy),0).x<0.5){discard;}
    return Result(c,v.info.xy);
}
