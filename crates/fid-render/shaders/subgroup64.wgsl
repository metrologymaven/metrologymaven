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

@group(0) @binding(2) var<storage,read_write> cells:array<atomic<u64>>;
fn claim(cell:vec2u,inv:u32){
    if cell.y!=0u {atomicMax(&cells[cell.x],(u64(cell.y)<<32u)|u64(inv));}
}
@compute @workgroup_size(128)
fn compute64(@builtin(global_invocation_id) index:vec3u){
    claim(visible(index.x),~index.x);
}

@compute @workgroup_size(128)
fn subgroup64(@builtin(global_invocation_id) index:vec3u){
    let cell=visible(index.x);
    // Each lane participates in every reduction. Group all live claims
    // by pixel, including duplicates which do not share lane zero's key.
    var pending_claim=cell.y!=0u;
    loop {
        let target_pixel=subgroupMin(select(0xffffffffu,cell.x,pending_claim));
        if target_pixel==0xffffffffu {break;}
        let group_member=pending_claim && cell.x==target_pixel;
        let z=subgroupMax(select(0u,cell.y,group_member));
        let inv=subgroupMax(select(0u,~index.x,group_member && cell.y==z));
        if group_member && inv==~index.x {claim(vec2u(target_pixel,z),inv);}
        pending_claim=pending_claim && !group_member;
    }
}
