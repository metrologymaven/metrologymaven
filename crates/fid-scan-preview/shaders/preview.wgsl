// Camera-relative metres. A segment w component flags an open boundary.
struct Node { low: vec3f, first: u32, high: vec3f, count: u32 }
struct Triangle { a: vec4f, b: vec4f, c: vec4f }
struct Point { position: vec4f, normal: vec4f }
@group(0) @binding(0) var<storage, read> nodes: array<Node>;
@group(0) @binding(1) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(2) var<storage, read> points: array<Point>;
// Signed LUT coordinate in [-1,1], validity alpha (0 = no match).
@group(0) @binding(3) var<storage, read_write> ramp_alpha: array<vec2f>;
@group(0) @binding(4) var<uniform> params: vec4f;

fn box_distance(p: vec3f, n: Node) -> f32 {
    let d = max(max(n.low-p, p-n.high), vec3f(0));
    return dot(d,d);
}
fn segment(p: vec3f, a: vec4f, b: vec4f) -> vec4f {
    let d = b.xyz - a.xyz;
    let t = clamp(dot(p-a.xyz,d) / dot(d,d), 0.0, 1.0);
    return vec4f(mix(a.xyz,b.xyz,t), a.w);
}
fn closest(p: vec3f, t: Triangle, n: vec3f) -> vec4f {
    let q = p - dot(p-t.a.xyz,n)*n;
    let abc = dot(cross(t.b.xyz-t.a.xyz,q-t.a.xyz),n);
    let bca = dot(cross(t.c.xyz-t.b.xyz,q-t.b.xyz),n);
    let cab = dot(cross(t.a.xyz-t.c.xyz,q-t.c.xyz),n);
    if min(min(abc,bca),cab)>0.0 { return vec4f(q,0.0); }
    var best = segment(q,t.a,t.b);
    var d = dot(q-best.xyz,q-best.xyz);
    let edges = array<vec4f,2>(segment(q,t.b,t.c),segment(q,t.c,t.a));
    for(var j=0u; j<2u; j++){
        let delta = q-edges[j].xyz;
        let r = dot(delta,delta);
        if r<d || (r==d && edges[j].w>best.w) { best=edges[j]; d=r; }
    }
    return best;
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i>=arrayLength(&points) { return; }
    let p = points[i].position.xyz;
    var limit = params.x*params.x;
    var near_normal = vec3f(0);
    var projection = 0.0;
    var border = false;
    var stack: array<u32,64>;
    var size = 1u;
    stack[0] = 0u;
    while size>0u {
        size--;
        let node = nodes[stack[size]];
        if box_distance(p,node)>limit { continue; }
        if node.count==0u {
            let l = node.first;
            let r = l+1u;
            let left_near = box_distance(p,nodes[l]) < box_distance(p,nodes[r]);
            stack[size] = select(l,r,left_near);
            stack[size+1u] = select(r,l,left_near);
            size+=2u;
            continue;
        }
        for(var j=0u; j<node.count; j++){
            let t = triangles[node.first+j];
            let face = cross(t.b.xyz-t.a.xyz,t.c.xyz-t.a.xyz);
            if dot(face,face)==0.0 { continue; }
            let n = normalize(face);
            let q = closest(p,t,n);
            let delta = p-q.xyz;
            let d2 = dot(delta,delta);
            if d2<=limit {
                border = q.w>0.0 || (d2==limit && border);
                limit = d2;
                projection = dot(delta,n);
                near_normal = n;
            }
        }
    }
    let actual = points[i].normal;
    let angled = actual.w>0.0 && dot(actual.xyz,near_normal)<params.y;
    let normal_mode = params.z>0.0;
    if all(near_normal==vec3f(0)) || angled || (normal_mode && border) {
        ramp_alpha[i] = vec2f(0);
    } else {
        let d = select(sqrt(limit),-sqrt(limit),projection<0.0 && !border);
        ramp_alpha[i] = vec2f(select(d,projection,normal_mode)/params.x,1.0);
    }
}
