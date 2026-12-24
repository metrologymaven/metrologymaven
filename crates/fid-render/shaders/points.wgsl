struct Uniforms {
    eye:vec4f, right:vec4f, up:vec4f, forward:vec4f, projection:vec4f,
    screen:vec4f, planes:array<vec4f,8>, delta:vec4f, colour:vec4f,
    ids:vec4u, mode:vec4u, range:vec4f,
}
@group(0) @binding(0) var<uniform> u:Uniforms;
@group(0) @binding(1) var<storage,read> packed:array<u32>;
fn project(v:vec3u)->vec4f{
    let offset=vec3f(vec3u(v.x&65535u,v.x>>16u,v.y&65535u))*u.delta.xyz;
    let d=offset+u.eye.xyz;
    let p=u.projection;
    let z=dot(d,u.forward.xyz);
    let xy=p.xy*vec2f(dot(d,u.right.xyz),dot(d,u.up.xyz));
    for(var i=0u;i<u32(u.screen.w);i++){
        if(dot(u.planes[i],vec4f(offset,1.))<0.) {return vec4f(0.,0.,-1.,1.);}
    }
    return select(vec4f(xy,(p.w-z)/(p.w-p.z),1.),vec4f(xy,p.z,z),u.screen.z>0.);
}
fn visible(i:u32)->vec2u{
    if i>=u.ids.y{return vec2u(0u);}
    let p=project(vec3u(packed[i*3u],packed[i*3u+1u],packed[i*3u+2u]));
    if p.w<=0. || p.z<=0. || p.z>p.w{return vec2u(0u);}
    let xy=floor((p.xy/p.w*vec2f(0.5,-0.5)+vec2f(0.5))*u.screen.xy);
    if any(xy<vec2f(0.))||any(xy>=u.screen.xy){return vec2u(0u);}
    return vec2u(u32(xy.y)*u32(u.screen.x)+u32(xy.x),bitcast<u32>(p.z/p.w));
}

@group(0) @binding(2) var<storage,read_write> cells:array<atomic<u32>>;
@compute @workgroup_size(128)
fn depths(@builtin(global_invocation_id) index:vec3u){
    let cell=visible(index.x);
    if cell.y!=0u{atomicMax(&cells[2u*cell.x+1u],cell.y);}
}
@compute @workgroup_size(128)
fn indices(@builtin(global_invocation_id) index:vec3u){
    let cell=visible(index.x);
    if cell.y!=0u && cell.y==atomicLoad(&cells[2u*cell.x+1u]){
        atomicMax(&cells[2u*cell.x],~index.x);
    }
}
// A distinct binding makes the read-only vertex dependency explicit.
@group(0) @binding(3) var<storage,read> winners:array<u32>;
@group(0) @binding(4) var palette:texture_2d<f32>;
struct Out{
    @builtin(position) position:vec4f,
    @location(0) @interpolate(flat) id:vec2u,
    @location(1) @interpolate(flat) rgba:vec4f,
    @location(2) @interpolate(flat) flags:u32,
    @location(3) corner:vec2f,
}
fn normal(code:u32)->vec3f{
    let oct=vec2f(vec2u(code&255u,code>>8u))/127.5-1.;
    let z=1.-abs(oct.x)-abs(oct.y);
    return normalize(vec3f(oct+select(vec2f(1.),vec2f(-1.),oct>=vec2f(0.))*max(-z,0.),z));
}
fn sprite(p:vec3u,i:u32,j:u32,rgba:vec4f)->Out{
    var clip=project(p);
    let v=array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(1.,1.),vec2f(-1.,-1.),vec2f(1.,1.),vec2f(-1.,1.))[j];
    var offset=v;
    if u.mode.x!=0u{
        let n=normal(p.y>>16u);
        let projected=vec2f(dot(n,u.right.xyz),dot(n,u.up.xyz));
        if length(projected)>0.001{
            let axis=normalize(projected);
            offset=v.x*axis*max(0.08,abs(dot(n,u.forward.xyz)))+v.y*vec2f(-axis.y,axis.x);
        }
    }
    clip+=vec4f(offset*u.delta.w*clip.w/u.screen.xy,0.,0.);
    return Out(clip,vec2u(u.ids.x,i+u.ids.z),rgba,p.z,v);
}
// The compute passes compare centres. For larger splats only identical
// footprints can be culled this way. The reversed-Z attachment decides
// each remaining fragment after the ellipse test in shade().
fn cull_covered(v:Out,p:vec3u,i:u32)->Out{
    let clip=project(p);
    if clip.w<=0. {return v;}
    let xy=floor((clip.xy/clip.w*vec2f(0.5,-0.5)+vec2f(0.5))*u.screen.xy);
    // Even a centre outside the viewport can have a visible rim.
    if any(xy<vec2f(0.))||any(xy>=u.screen.xy){return v;}
    let winner=~winners[2u*(u32(xy.y)*u32(u.screen.x)+u32(xy.x))];
    if winner==i || winner>=u.ids.y {return v;}
    if u.mode.x!=0u || u.delta.w>1. {
        let near=vec3u(packed[3u*winner],packed[3u*winner+1u],0u);
        if u.mode.x!=0u && (p.y>>16u)!=(near.y>>16u) {return v;}
        if any(project(near).xyw!=clip.xyw) {return v;}
    }
    var result=v;
    result.position=vec4f(0.,0.,-1.,1.);
    return result;
}
@vertex fn sprites(@location(0) p:vec3u,@location(1) c:vec4f,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return sprite(p,i,j,c);
}
@vertex fn splats(@location(0) p:vec3u,@location(1) c:vec4f,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return cull_covered(sprite(p,i,j,c),p,i);
}
// Stepped mode has only the packed bin index and palette. No scalar stream.
fn lookup(k:u32)->vec4f{
    return textureLoad(palette,vec2i(i32(k),0),0);
}
@vertex fn stepped(@location(0) packed_bins:vec3u,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return sprite(packed_bins,i,j,lookup(packed_bins.z&65535u));
}
@vertex fn stepped_visible(@location(0) packed_bins:vec3u,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return cull_covered(sprite(packed_bins,i,j,lookup(packed_bins.z&65535u)),packed_bins,i);
}
@group(0) @binding(5) var<storage,read> rgb_values:array<vec4f>;
@group(0) @binding(6) var<storage,read> scalar_values:array<f32>;

fn apply_flags(base:vec4f,flags:u32,pos:vec2f)->vec4f{
    var c=base;
    let bin=flags&65535u;
    let excluded=(flags&65536u)!=0u;
    if excluded{c=u.colour;}
    else{
        if u.mode.z!=0xffffffffu && u.mode.z!=bin{c=vec4f(c.rgb*0.18,c.a);}
        if ((flags&262144u)!=0u || (u.mode.y!=0u && (flags&131072u)!=0u))
            && ((u32(pos.x)+u32(pos.y))%6u)<2u {c=vec4f(c.rgb*0.32,c.a);}
    }
    return c;
}
fn ramp_colour(bin:u32,value:f32)->vec4f{
    // The final three entries are below, above and no-data, classified by GEO.
    // A rounded f32 copy can never override that classification.
    if bin>=u.mode.w{return lookup(bin);}
    let x=clamp((value-u.range.x)/(u.range.y-u.range.x),0.,1.)*f32(u.mode.w-1u);
    return mix(lookup(u32(x)),lookup(min(u32(x)+1u,u.mode.w-1u)),fract(x));
}
fn ramp(p:vec3u,i:u32,j:u32,value:f32)->Out{
    return sprite(p,i,j,ramp_colour(p.z&65535u,value));
}
@vertex fn continuous(@location(0)packed_bins:vec3u,@location(1)display_values:f32,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return ramp(packed_bins,i,j,display_values);
}
@vertex fn continuous_visible(@location(0)packed_bins:vec3u,@location(1)display_values:f32,@builtin(instance_index)i:u32,@builtin(vertex_index)j:u32)->Out{
    return cull_covered(ramp(packed_bins,i,j,display_values),packed_bins,i);
}
struct Pixel { @location(0) rgba:vec4f, @location(1) id:vec2u }
@fragment fn shade(v:Out)->Pixel{
    if u.mode.x!=0u && dot(v.corner,v.corner)>1.{discard;}
    return Pixel(apply_flags(v.rgba,v.flags,v.position.xy),v.id);
}

// Single-pass 3-vertex fullscreen compute-resolve for 1 px non-oriented points (D-069).
// Reads the winning (depth_bits, ~index) written by Compute64/Subgroup64/TwoPass32 directly,
// eliminating 6*N instanced vertex invocations. `resolve_stepped` never binds scalar/RGB streams.
@vertex fn resolve_vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
struct ResolvedPixel {
    @location(0) rgba:vec4f,
    @location(1) id:vec2u,
    @builtin(frag_depth) depth:f32,
}
fn pixel_winner(pos:vec2f)->vec2u{
    let xy=vec2u(pos);
    let px=xy.y*u32(u.screen.x)+xy.x;
    return vec2u(~winners[2u*px],winners[2u*px+1u]);
}
@fragment fn resolve_rgb(@builtin(position) pos:vec4f)->ResolvedPixel{
    let w=pixel_winner(pos.xy);
    if w.y==0u || w.x>=u.ids.y {discard;}
    let flags=packed[w.x*3u+2u];
    return ResolvedPixel(
        apply_flags(rgb_values[w.x],flags,pos.xy),
        vec2u(u.ids.x,w.x+u.ids.z),
        bitcast<f32>(w.y),
    );
}
@fragment fn resolve_stepped(@builtin(position) pos:vec4f)->ResolvedPixel{
    let w=pixel_winner(pos.xy);
    if w.y==0u || w.x>=u.ids.y {discard;}
    let flags=packed[w.x*3u+2u];
    return ResolvedPixel(
        apply_flags(lookup(flags&65535u),flags,pos.xy),
        vec2u(u.ids.x,w.x+u.ids.z),
        bitcast<f32>(w.y),
    );
}
@fragment fn resolve_continuous(@builtin(position) pos:vec4f)->ResolvedPixel{
    let w=pixel_winner(pos.xy);
    if w.y==0u || w.x>=u.ids.y {discard;}
    let flags=packed[w.x*3u+2u];
    let base=ramp_colour(flags&65535u,scalar_values[w.x]);
    return ResolvedPixel(
        apply_flags(base,flags,pos.xy),
        vec2u(u.ids.x,w.x+u.ids.z),
        bitcast<f32>(w.y),
    );
}
