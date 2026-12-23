// The contour of a body: a line where its surface ends before something farther away, the background
// or another part of itself. It reads what is visible, so it finds the end of a body that is hidden
// behind its own front too, which no edge of a triangle marks. The first pass marks the ends, the
// second one sums them up in tiles, the third one draws the lines.
struct Contour {
    // Width and height of the picture, width of the line.
    size: vec4f,
    // How deep a step must be, in device depth: x + y * depth.
    step: vec4f,
}
@group(0) @binding(0) var<uniform> contour: Contour;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var ids: texture_2d<u32>;
// The render IDs of the bodies with a contour, sorted.
@group(0) @binding(3) var<storage, read> bodies: array<u32>;
@group(0) @binding(4) var marks: texture_2d<u32>;
// One pixel for each tile of marks: whether any of them is an end. Most of a picture is far from any
// end, and its pixels look no further.
@group(0) @binding(5) var tiles: texture_2d<u32>;
@group(0) @binding(6) var colours: texture_2d<f32>;
// More than twice the widest line, so that a line reaches two tiles along an axis at most.
const TILE:i32=16;

// Bits of a mark: the surface ends towards +x, -x, +y, -y; the pixel belongs to a body with a contour.
// Above them stands how many pixels the colour of the end goes on inwards.
const OWN:u32=16u;
const BAND:u32=5u;
// Colours whose hues differ by more in a channel belong to different values. A pixel that is darker
// than this, as on the outline of a round body or in a hatching, tells no hue.
const OTHER:f32=0.15;
const DARK:f32=0.12;
// A line takes at most one part in so many of a strip.
const SHARE:f32=6.;

@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
fn within(p:vec2i)->bool{
    return all(p>=vec2i(0)) && all(p<vec2i(contour.size.xy));
}
fn at(p:vec2i)->f32{return textureLoad(depth,p,0);}
// Whether the surface at p ends towards q, its neighbour: q lies deeper by more than the surface
// falls on either side of the two, and by more than the least step. Nothing drawn is endlessly deep.
fn ends(p:vec2i,here:f32,way:vec2i)->bool{
    let q=p+way;
    if(!within(q) || here<=0.){return false;}
    let there=at(q);
    if(there<=0.){return true;}
    var fall=0.;
    if(within(p-way)){fall=max(fall,at(p-way)-here);}
    if(within(q+way)){
        let on=at(q+way);
        // q is the last pixel of a surface. A round one falls there up to 2.42 times as far as one
        // pixel before.
        fall=select(2.5*fall,max(fall,there-on),on>0.);
    }
    return here-there>fall+contour.step.x+contour.step.y*here;
}
fn is_body(id:u32)->bool{
    var lo=0u;
    var hi=arrayLength(&bodies);
    while(lo<hi){
        let mid=(lo+hi)/2u;
        if(bodies[mid]<id){lo=mid+1u;}else{hi=mid;}
    }
    return lo<arrayLength(&bodies) && bodies[lo]==id;
}
// The hue in xyz, and whether there is one.
fn hue(p:vec2i)->vec4f{
    let c=textureLoad(colours,p,0).rgb;
    let most=max(c.r,max(c.g,c.b));
    if(most<DARK){return vec4f(0.);}
    return vec4f(c/most,1.);
}
// How many pixels from p on along a way have one hue, up to `most`.
fn band(p:vec2i,way:vec2i,most:i32)->i32{
    var own=vec4f(0.);
    for(var i=0;i<most;i++){
        let q=p+way*i;
        if(!within(q)){return most;}
        let here=hue(q);
        if(here.w==0.){continue;}
        if(own.w==0.){own=here;}
        if(any(abs(here.xyz-own.xyz)>vec3f(OTHER))){return i;}
    }
    return most;
}
@fragment fn mark(@builtin(position) pos:vec4f)->@location(0) u32{
    let p=vec2i(pos.xy);
    let here=at(p);
    var m=0u;
    if(ends(p,here,vec2i(1,0))){m|=1u;}
    if(ends(p,here,vec2i(-1,0))){m|=2u;}
    if(ends(p,here,vec2i(0,1))){m|=4u;}
    if(ends(p,here,vec2i(0,-1))){m|=8u;}
    let most=i32(ceil(contour.size.z*SHARE));
    var strip=most;
    if((m&1u)!=0u){strip=min(strip,band(p,vec2i(-1,0),most));}
    if((m&2u)!=0u){strip=min(strip,band(p,vec2i(1,0),most));}
    if((m&4u)!=0u){strip=min(strip,band(p,vec2i(0,-1),most));}
    if((m&8u)!=0u){strip=min(strip,band(p,vec2i(0,1),most));}
    if(is_body(textureLoad(ids,p,0).x)){m|=OWN;}
    return m|(u32(strip)<<BAND);
}

@fragment fn tile(@builtin(position) pos:vec4f)->@location(0) u32{
    let lo=vec2i(pos.xy)*TILE;
    let to=min(lo+TILE,vec2i(contour.size.xy));
    for(var y=lo.y;y<to.y;y++){
        for(var x=lo.x;x<to.x;x++){
            if((mark_at(vec2i(x,y))&15u)!=0u){return 1u;}
        }
    }
    return 0u;
}
fn tile_at(p:vec2i)->u32{
    return textureLoad(tiles,clamp(p,vec2i(0),vec2i(contour.size.xy)-1)/TILE,0).x;
}

fn mark_at(p:vec2i)->u32{return textureLoad(marks,p,0).x;}
fn bit(way:vec2i)->u32{
    if(way.x!=0){return select(2u,1u,way.x>0);}
    return select(8u,4u,way.y>0);
}
// Whether two neighbours belong to different surfaces.
fn apart(p:vec2i,way:vec2i)->bool{
    return (mark_at(p)&bit(way))!=0u || (mark_at(p+way)&bit(-way))!=0u;
}
// Whether a surface goes on from p to q, along the pixels between them.
fn joined(p:vec2i,q:vec2i)->bool{
    var here=p;
    for(var i=0;i<32;i++){
        let left=q-here;
        if(all(left==vec2i(0))){return true;}
        let way=select(vec2i(0,sign(left.y)),vec2i(sign(left.x),0),abs(left.x)>=abs(left.y));
        if(apart(here,way)){return false;}
        here+=way;
    }
    return false;
}
// How many pixels the surface at p goes on along a way, p among them, up to `most`.
fn breadth(p:vec2i,way:vec2i,most:i32)->i32{
    for(var i=0;i<most;i++){
        let here=p+way*i;
        if(!within(here+way)){return most;}
        if(apart(here,way)){return i+1;}
    }
    return most;
}
@fragment fn line(@builtin(position) pos:vec4f)->@location(0) vec4f{
    let p=vec2i(pos.xy);
    if((mark_at(p)&OWN)==0u){discard;}
    let width=contour.size.z;
    let reach=i32(ceil(width))-1;
    let most=i32(ceil(width*SHARE));
    let r=vec2i(reach,-reach);
    if((tile_at(p+r.xx)|tile_at(p+r.xy)|tile_at(p+r.yx)|tile_at(p+r.yy))==0u){discard;}
    let ways=array<vec2i,4>(vec2i(1,0),vec2i(-1,0),vec2i(0,1),vec2i(0,-1));
    var cover=0.;
    for(var y=-reach;y<=reach;y++){
        for(var x=-reach;x<=reach;x++){
            let q=p+vec2i(x,y);
            let far=length(vec2f(f32(x),f32(y)));
            if(!within(q) || width-far<=cover){continue;}
            let m=mark_at(q);
            if((m&15u)==0u || !joined(p,q)){continue;}
            // On a narrow strip, or a narrow band of one colour, the line leaves most of it to its
            // colours, which are the data.
            var strip=i32(m>>BAND);
            for(var i=0u;i<4u;i++){
                if((m&(1u<<i))!=0u){strip=min(strip,breadth(q,-ways[i],most));}
            }
            cover=max(cover,min(width,f32(strip)/SHARE)-far);
        }
    }
    cover=min(cover,1.);
    if(cover<=0.){discard;}
    return vec4f(vec3f(0.02)*cover,cover);
}
