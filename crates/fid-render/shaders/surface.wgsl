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
// The outline of an unlit surface, where its normal turns away from the viewer: 0 on the line.
// The marked edges give the outline of coarse facets, this gives it where they are thinner than
// a pixel.
fn rim(v: Varying, n: vec3f) -> f32 {
    let d=-(v.local+camera.eye_offset.xyz);
    let to_eye=vec3f(dot(d,camera.right.xyz),dot(d,camera.up.xyz),-dot(d,camera.forward.xyz));
    let facing=select(n.z,dot(n,normalize(to_eye)),camera.screen.z>0.);
    // Smoothed normals can turn away in the middle of a face that does not: the face itself must be
    // seen nearly edge-on.
    let face=normalize(cross(dpdxFine(v.local),dpdyFine(v.local)));
    let eye=select(-camera.forward.xyz,normalize(d),camera.screen.z>0.);
    let line=smoothstep(0.5,3.,abs(facing)/max(fwidthFine(facing),0.0000001));
    return select(line,1.,abs(dot(face,eye))>0.2);
}
// The back of a surface: shaded like the front, but duller, and no colour of a legend. It is hatched against the
// direction of a colour beyond its range.
fn turned(v: Varying, rgb: vec3f, n: vec3f, unlit: bool) -> vec3f {
    let hatch=(u32(v.pos.x)+8u-u32(v.pos.y)%8u)%8u<2u;
    let grey=dot(rgb,vec3f(0.2126,0.7152,0.0722));
    let own=0.5*mix(rgb,vec3f(grey),0.5);
    return select(own,vec3f(select(0.3,0.12,hatch)),unlit)*(0.35+0.65*abs(n.z));
}
fn shade(v: Varying, front: bool) -> vec4f {
    let mode=v.info.z;
    let n=normalize(v.normal);
    let width=max(fwidthFine(v.coord),vec3f(0.0000001));
    let dist=select(vec3f(100.),v.coord/width,(vec3u(1u,2u,4u)&vec3u(v.info.w))!=vec3u(0u));
    // An unlit surface has only its lines to show its shape, so they are wider; its contour, which
    // contour.wgsl draws, is wider still.
    let unlit=(v.info.w&8u)!=0u;
    let edge=smoothstep(select(0.1,0.3,unlit),select(1.25,1.4,unlit),min(dist.x,min(dist.y,dist.z)));
    let curve=clamp(30.*(length(dpdxFine(n))+length(dpdyFine(n))),0.,1.);
    var rgb=v.rgb.xyz;
    // Ambient fill and a camera-aligned inspection light, in linear RGB.
    // Bit 3: a colour of a legend, unlit. Bit 4: beyond its range, hatched.
    let hatch=(v.info.w&16u)!=0u && (u32(v.pos.x)+u32(v.pos.y))%8u<2u;
    rgb*=select(1.,0.2,hatch);
    // Bit 5: no data, chequered.
    let blank=(v.info.w&32u)!=0u && (u32(v.pos.x)/4u+u32(v.pos.y)/4u)%2u==0u;
    rgb=select(rgb,vec3f(0.11697067),blank); // NO_DATA_SECOND of fid-view-state
    // Bit 10: data below nominal, under level lines, black on a light colour and white on a dark one (level_mark of fid-view-state).
    // They are as far apart as the size of the picture asks for (level_px of headless/upload.rs).
    let step=max(u32(camera.eye_offset.w),1u);
    let level=(v.info.w&1024u)!=0u && (u32(v.pos.y)/step)%7u<2u;
    let tone=dot(rgb,vec3f(0.2126,0.7152,0.0722));
    rgb=select(rgb,vec3f(select(0.,1.,tone<0.16)),level);
    // Bit 6: outside the tolerance limits, under crossed lines (outside_mark of fid-view-state).
    let x=u32(v.pos.x)%12u;
    let y=u32(v.pos.y)%12u;
    let across=vec2u((x+y)%12u,(x+12u-y)%12u);
    let dark=any(across<vec2u(2u));
    let light=any(across==vec2u(2u)) || any(across==vec2u(11u));
    if((v.info.w&64u)!=0u && (dark || light)) {rgb=select(vec3f(1.),vec3f(0.),dark);}
    var lit=select(rgb*(0.35+0.65*max(0.,n.z)),rgb,unlit);
    // Bit 9: data that is shown as a material.
    if(!front) {lit=turned(v,v.rgb.xyz,n,unlit || (v.info.w&512u)!=0u);}
    switch mode {
        case 0u: {rgb=mix(vec3f(0.02),lit,min(edge,select(1.,rim(v,n),unlit)));}
        case 1u: {rgb=mix(vec3f(0.02),lit,min(edge,select(1.,rim(v,n),unlit)));}
        case 2u: {rgb=mix(rgb,vec3f(0.),edge);}
        case 3u: {rgb=mix(vec3f(0.02),vec3f(0.89),edge);}
        case 4u: {rgb=vec3f(0.18,0.3,0.55)*(n.y+1.)+vec3f(pow(max(0.,n.z),8.));}
        case 5u: {rgb=vec3f(mix(0.025,0.95,smoothstep(-0.15,0.15,sin(30.*n.x+10.*n.y))));}
        case 6u: {rgb=vec3f(curve,0.3,1.-curve);}
        case 8u: {rgb=select(vec3f(0.7,0.4,0.1),vec3f(0.25,0.12,0.04),(u32(v.pos.x)+u32(v.pos.y))%8u<2u);}
        default: {}
    }
    return vec4f(rgb,v.rgb.a);
}
struct Result { @location(0) colour: vec4f, @location(1) id: vec2u }
@fragment fn fs(v: Varying, @builtin(front_facing) front: bool) -> Result {
    let c=shade(v,front);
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
@fragment fn peel(v: Varying, @builtin(front_facing) front: bool) -> Result {
    let c=shade(v,front);
    let depth=textureLoad(previous_depth,vec2i(v.pos.xy),0);
    let key=textureLoad(previous_id,vec2i(v.pos.xy),0).xy;
    // The initial zero key precedes every valid render ID, including
    // fragments exactly on the near plane (reversed depth one).
    let consumed=v.info.x<key.x || (v.info.x==key.x && v.info.y<=key.y);
    if(!visible(v) || occluded(v) || v.pos.z>depth || (v.pos.z==depth && consumed)){discard;}
    return Result(vec4f(c.rgb*c.a,c.a),v.info.xy);
}

struct Weighted { @location(0) accum: vec4f, @location(1) reveal: vec4f }
@fragment fn weighted(v: Varying, @builtin(front_facing) front: bool) -> Weighted {
    let c=shade(v,front);
    if(!visible(v)){discard;}
    return weighted_colour(v.pos.z,c);
}
fn weighted_colour(z:f32,c:vec4f) -> Weighted {
    let weight=clamp(0.1+100.*z*z,0.1,100.);
    return Weighted(vec4f(c.rgb*c.a,c.a)*weight,vec4f(c.a));
}

@group(1) @binding(1) var<storage, read_write> layers: array<atomic<u32>>;
@group(1) @binding(2) var<uniform> params: vec4u;
@fragment fn gather(v: Varying, @builtin(front_facing) front: bool) -> Weighted {
    let c=shade(v,front);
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

@fragment fn stochastic(v: Varying, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let c=shade(v,front);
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
@fragment fn cap(v: Varying, @builtin(front_facing) front: bool) -> Result {
    let c=shade(v,front);
    if(!visible(v) || textureLoad(cap_mask,vec2i(v.pos.xy),0).x<0.5){discard;}
    return Result(c,v.info.xy);
}
