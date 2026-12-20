// Linear half-float input. Subtracting the same amount from L', M', S'
// is exactly an OKLab L-only change (the inverse transform's first column).
@group(0) @binding(0) var src:texture_2d<f32>;
@group(0) @binding(1) var depth:texture_depth_2d;
@vertex fn vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn copy(@builtin(position)p:vec4f)->@location(0)vec4f{
    return textureLoad(src,vec2i(p.xy),0);
}
@fragment fn edl(@builtin(position)p:vec4f)->@location(0)vec4f{
    let xy=vec2i(p.xy);
    let c=textureLoad(src,xy,0);
    let z=textureLoad(depth,xy,0);
    if z==0.{return c;}
    let samples=array<vec2i,4>(vec2i(1,0),vec2i(-1,0),vec2i(0,1),vec2i(0,-1));
    var shadow=0.;
    for(var j=0u;j<4u;j++){
        let q=clamp(xy+samples[j],vec2i(0),vec2i(textureDimensions(depth))-1);
        shadow+=max(0.,textureLoad(depth,q,0)-z);
    }
    if shadow==0.{return c;}
    let lms=vec3f(dot(c.rgb,vec3f(0.41222147,0.53633254,0.05144599)),
        dot(c.rgb,vec3f(0.2119035,0.68069955,0.10739696)),
        dot(c.rgb,vec3f(0.08830246,0.28171884,0.6299787)));
    let t=pow(lms,vec3f(1./3.))-min(0.01,0.2*shadow);
    let q=t*t*t;
    let rgb=vec3f(dot(q,vec3f(4.07674166,-3.30771159,0.23096993)),
        dot(q,vec3f(-1.268438,2.6097574,-0.3413194)),
        dot(q,vec3f(-0.004196,-0.7034186,1.7076147)));
    if any(rgb<vec3f(0.)){return c;}
    return vec4f(rgb,c.a);
}
