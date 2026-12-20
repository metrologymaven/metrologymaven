// The visibility pre-pass populates reversed-Z depth with small occluders.
// Each hierarchy cell stores the farthest depth over its entire 8x8 footprint.
struct Camera {
    eye_offset:vec4f, right:vec4f, up:vec4f, forward:vec4f,
    projection:vec4f, screen:vec4f, planes:array<vec4f,8>,
}
struct Cluster { sphere:vec4f, cone:vec4f, draw:vec4u }
struct Command { count:u32, instances:u32, first:u32, base:i32, start:u32 }
@group(0) @binding(0) var<uniform> eye:Camera;
@group(0) @binding(1) var<storage,read> bounds:array<Cluster>;
@group(0) @binding(2) var<storage,read_write> commands:array<Command>;
@group(0) @binding(3) var<storage,read_write> hits:array<u32>;
@group(0) @binding(4) var<storage,read_write> hiz:array<f32>;
@group(0) @binding(5) var occluders:texture_depth_2d;

@compute @workgroup_size(8,8) fn reduce(@builtin(global_invocation_id) p:vec3u){
    let size=textureDimensions(occluders);
    if(any(p.xy*8u>=size)){return;}
    var far=1.;
    for(var y=0u;y<8u;y++){for(var x=0u;x<8u;x++){
        let at=p.xy*8u+vec2u(x,y);
        if(all(at<size)){far=min(far,textureLoad(occluders,vec2i(at),0));}
    }}
    hiz[p.y*((size.x+7u)/8u)+p.x]=far;
}

fn visible(cluster:Cluster)->bool{
    let d=cluster.sphere.xyz+eye.eye_offset.xyz;
    let r=cluster.sphere.w;
    let z=dot(d,eye.forward.xyz);
    let proj=eye.projection;
    let persp=eye.screen.z>0.;
    if(z+r<proj.z || (!persp && z-r>proj.w)){return false;}
    if(persp && z-r<=proj.z){return true;}
    let direction=select(-eye.forward.xyz,-normalize(d),persp);
    let slack=select(0.,r/max(length(d),r),persp);
    if(dot(cluster.cone.xyz,direction)< -cluster.cone.w-slack){return false;}
    let xy=vec2f(dot(d,eye.right.xyz),dot(d,eye.up.xyz));
    let w=select(1.,z,persp);
    let centre=xy*proj.xy/w;
    let extent=select(vec2f(r)*proj.xy,(proj.xy+abs(centre))*r/(z-r),persp);
    if(any(abs(centre)>vec2f(1.)+extent)){return false;}
    let px=(vec2f(centre.x,-centre.y)+vec2f(1.))*eye.screen.xy*0.5;
    let radius=0.5*extent*eye.screen.xy+vec2f(1.);
    let lo=vec2u(max(px-radius,vec2f(0.)))/8u;
    let hi=vec2u(min(px+radius,eye.screen.xy-vec2f(1.)))/8u;
    let nearest=select((proj.w-z+r)/(proj.w-proj.z),proj.z/(z-r),persp);
    let stride=(u32(eye.screen.x)+7u)/8u;
    // Avoid unbounded scans over very large, likely-visible objects.
    if(any(hi-lo>vec2u(64u))){return true;}
    for(var y=lo.y;y<=hi.y;y++){for(var x=lo.x;x<=hi.x;x++){
        if(hiz[y*stride+x]<=nearest+0.000001){return true;}
    }}
    return false;
}
@compute @workgroup_size(64) fn cull(@builtin(global_invocation_id) p:vec3u){
    if(p.x>=arrayLength(&bounds)){return;}
    let c=bounds[p.x];
    let keep=visible(c);
    commands[p.x]=Command(c.draw.y,select(0u,1u,keep),c.draw.x,0,0u);
    hits[p.x]=select(0u,c.draw.z,keep);
}
