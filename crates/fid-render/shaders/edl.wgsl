// Linear half-float input. Subtracting the same amount from L', M', S'
// is exactly an OKLab L-only change (the inverse transform's first column).
@group(0) @binding(0) var src:texture_2d<f32>;
@group(0) @binding(1) var depth:texture_depth_2d;
@group(0) @binding(2) var<uniform> ssao_cfg:vec4f;
@vertex fn vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn copy(@builtin(position)p:vec4f)->@location(0)vec4f{
    return textureLoad(src,vec2i(p.xy),0);
}
fn srgb_to_lms_cbrt(rgb:vec3f)->vec3f{
    let lms=vec3f(dot(rgb,vec3f(0.41222147,0.53633254,0.05144599)),
        dot(rgb,vec3f(0.2119035,0.68069955,0.10739696)),
        dot(rgb,vec3f(0.08830246,0.28171884,0.6299787)));
    return pow(max(lms,vec3f(0.)),vec3f(1./3.));
}
fn lms_cbrt_to_srgb(t:vec3f)->vec3f{
    let q=t*t*t;
    return vec3f(dot(q,vec3f(4.07674166,-3.30771159,0.23096993)),
        dot(q,vec3f(-1.268438,2.6097574,-0.3413194)),
        dot(q,vec3f(-0.004196,-0.7034186,1.7076147)));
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
    let rgb=lms_cbrt_to_srgb(srgb_to_lms_cbrt(c.rgb)-min(0.01,0.2*shadow));
    if any(rgb<vec3f(0.)){return c;}
    return vec4f(rgb,c.a);
}

// Hue-preserving OKLab L-only screen-space ambient occlusion (D-069).
// Uses 8 opposing sample pairs (16 taps) rotated by deterministic Interleaved Gradient Noise:
// flat tilted planes cancel (d_pos + d_neg == 0), convex ridges give 0, and distant silhouettes
// are rejected by range_z. Out-of-gamut pixels bisect ΔL along the constant-hue OKLab ray so
// linear RGB channels are never clipped and deviation colourmap hues stay invariant.
@fragment fn ssao(@builtin(position)p:vec4f)->@location(0)vec4f{
    let xy=vec2i(p.xy);
    let c=textureLoad(src,xy,0);
    let z=textureLoad(depth,xy,0);
    let radius=ssao_cfg.x;
    let strength=ssao_cfg.y;
    let bias=ssao_cfg.z;
    let max_dl=ssao_cfg.w;
    if z==0. || radius<=0. || strength<=0. || max_dl<=0. {return c;}
    let dims=vec2i(textureDimensions(depth));
    let hi=dims-vec2i(1);
    let ign=fract(52.9829189*fract(dot(vec2f(xy),vec2f(0.06711056,0.00583715))));
    let base_angle=ign*6.2831853;
    let range_z=max(z*0.15,0.002);
    var occ=0.;
    for(var k=0u;k<8u;k++){
        let ang=base_angle+f32(k)*0.39269908;
        let ring=select(0.5,1.,(k&1u)==1u)*radius;
        let ofs=vec2i(round(vec2f(cos(ang),sin(ang))*ring));
        if ofs.x==0 && ofs.y==0 {continue;}
        let qp=clamp(xy+ofs,vec2i(0),hi);
        let qn=clamp(xy-ofs,vec2i(0),hi);
        let zp=textureLoad(depth,qp,0);
        let zn=textureLoad(depth,qn,0);
        let dp=zp-z;
        let dn=zn-z;
        let wp=select(0.,clamp(1.-abs(dp)/range_z,0.,1.),zp>0.);
        let wn=select(0.,clamp(1.-abs(dn)/range_z,0.,1.),zn>0.);
        occ+=max(0.,(dp*wp+dn*wn)*0.5-bias);
    }
    let ao=clamp((occ*0.125)*strength,0.,1.);
    let target_dl=ao*max_dl;
    if target_dl<=0. {return c;}
    // Exact OKLab lightness-targeted constant-hue scaling:
    // L(k^3 * c) = k * L(c) = L - target_dl, preserving OKLab hue atan2(b,a) identically,
    // keeping HSV hue drift < 1 deg, and staying strictly in-gamut for all linear RGB in [0,1]^3.
    let t0=srgb_to_lms_cbrt(c.rgb);
    let l_ok=dot(t0,vec3f(0.21045426,0.7936178,-0.004072047));
    if l_ok<=0.0001 {return c;}
    let k=max(l_ok-target_dl,0.15*l_ok)/l_ok;
    let s=k*k*k;
    return vec4f(c.rgb*s,c.a);
}
