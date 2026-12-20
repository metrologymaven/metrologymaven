// Resolve linear half-float accumulation into an sRGB presentation target.
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@group(0) @binding(0) var linear_image: texture_2d<f32>;
@group(0) @binding(1) var revealage: texture_2d<f32>;
@fragment fn resolve(@builtin(position) p:vec4f)->@location(0) vec4f{
    return textureLoad(linear_image,vec2i(p.xy),0);
}
@fragment fn weighted_resolve(@builtin(position) p:vec4f)->@location(0) vec4f{
    return weighted_pixel(p);
}
fn weighted_pixel(p:vec4f)->vec4f{
    let a=textureLoad(linear_image,vec2i(p.xy),0);
    let trans=textureLoad(revealage,vec2i(p.xy),0).x;
    return vec4f(a.rgb/max(a.a,0.00001)*(1.-trans),1.-trans);
}
@group(0) @binding(2) var<storage,read> sorted_layers: array<u32>;
@group(0) @binding(3) var<uniform> dimensions: vec4u;
@fragment fn k_resolve(@builtin(position) p:vec4f)->@location(0) vec4f{
    let base=(u32(p.y)*dimensions.x+u32(p.x))*(1u+5u*dimensions.y);
    let count=sorted_layers[base];
    if(count>dimensions.y){return weighted_pixel(p);}
    var indices:array<u32,8>;
    for(var i=0u;i<count;i++){
        let here=base+1u+i*5u;
        var j=i;
        while(j>0u){
            let prev=indices[j-1u];
            if(sorted_layers[prev]<sorted_layers[here] ||
                (sorted_layers[prev]==sorted_layers[here] &&
                    (sorted_layers[prev+3u]>sorted_layers[here+3u] ||
                    (sorted_layers[prev+3u]==sorted_layers[here+3u] && sorted_layers[prev+4u]>sorted_layers[here+4u])))){break;}
            indices[j]=prev;
            j--;
        }
        indices[j]=here;
    }
    var rgb=vec3f(0.);
    var alpha=0.;
    for(var i=0u;i<count;i++){
        let at=indices[i];
        let c=vec4f(unpack2x16float(sorted_layers[at+1u]),unpack2x16float(sorted_layers[at+2u]));
        rgb=mix(rgb,c.rgb,c.a);
        alpha=mix(alpha,1.,c.a);
    }
    return vec4f(rgb,alpha);
}

@fragment fn merge(@builtin(position) p:vec4f)->@location(0) vec4f{
    return textureLoad(linear_image,vec2i(p.xy),0);
}
