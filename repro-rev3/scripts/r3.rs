#[path = "../../fid-io-step/tests/common/measure.rs"]
mod measure;
use fid_geo_dist::{BodyTarget, HitSign, Projection, ProjectionOptions, ProjectionTarget};
use fid_geo_types::FrameRef;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{build_bodies, resolve_header, BrepOptions, HeaderOptions, StepBody};
use std::time::Instant;
// stdin: "file points|-"; args: threads limit_s
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a.get(1).map_or(2, |x| x.parse().unwrap());
    let lim: u64 = a.get(2).map_or(120, |x| x.parse().unwrap());
    let all: Vec<String> = std::io::stdin().lines().map(|l| l.unwrap()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| { for _ in 0..n { s.spawn(|| loop {
        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(l) = all.get(i) else { break };
        let (a, b) = l.split_once(' ').unwrap();
        let r = std::panic::catch_unwind(|| one(a, b, lim)).unwrap_or_else(|_| Err("PANIC".into()));
        println!("{}", r.unwrap_or_else(|e| format!("{{\"file\":{a:?},\"error\":{e:?}}}")));
    });}});
}
fn id(n: u64) -> [u8; 16] { let mut b = [7u8; 16]; b[..8].copy_from_slice(&n.to_le_bytes()); b }
fn one(path: &str, pts: &str, lim: u64) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let t = Instant::now();
    let stop = || t.elapsed().as_secs() > lim;
    let (mut warn, mut left) = (vec![], 0);
    let mut open = vec![];
    let bodies: Vec<StepBody> = if path.ends_with("stp") {
        let f = fid_io_step::parse(&bytes).map_err(|e| e.to_string())?;
        let h = resolve_header(&f, &HeaderOptions::default()).map_err(|e| e.to_string())?;
        build_bodies(&f, &h, &BrepOptions::default(), &id, &mut budget, &stop).map_err(|e| e.to_string())?.bodies
    } else {
        let f = fid_io_iges::parse(&bytes).map_err(|e| e.to_string())?;
        let b = fid_io_iges::ent::build(&f, &fid_io_iges::ent::EntOptions::default(), &|n| id(u64::from(n)), &mut budget, &stop).map_err(|e| e.to_string())?;
        left = b.left_out.len();
        warn = b.warnings.iter().map(|w| format!("{} {:?}", w.code, w.values)).collect();
        open = b.bodies.iter().map(|b| b.open_edges).collect();
        b.bodies.into_iter().map(|b| b.built).collect()
    };
    let ms = t.elapsed().as_millis();
    let mut out = vec![]; let mut targets = vec![];
    for b in &bodies {
        let mut adj = std::collections::BTreeMap::<String, (u32, f64)>::new();
        for a in &b.adjustments { let e = adj.entry(a.code.as_str().into()).or_default(); e.0 += 1; e.1 = e.1.max(a.value.unwrap_or(0.0)); }
        let adj: Vec<String> = adj.iter().map(|(k, v)| format!("{k:?}:[{},{:e}]", v.0, v.1)).collect();
        let mut def = std::collections::BTreeMap::<String, u32>::new();
        for d in b.validation.iter().flat_map(|v| &v.defects) { *def.entry(d.kind().code().to_string()).or_default() += 1; }
        let ext = |x: &Option<([f64; 3], [f64; 3])>| x.map_or("null".into(), |x| format!("[{:?},{:?}]", x.0, x.1));
        let vol = if std::env::var("VOL").is_ok() { let m = measure::measure(&b.body, [0.0; 3]); if m.volume.is_finite() && m.undecided.is_empty() { format!("{:e}", m.volume * 1e9) } else { "null".into() } } else { "null".into() };
        let least = ext(&b.at_least_m); //LEAST
        out.push(format!("{{\"kind\":{:?},\"faces\":{},\"shells\":{},\"ext\":{},\"least\":{least},\"vol\":{vol},\"omitted\":{},\"blind\":{},\"why\":{:?},\"turned\":{},\"unsure\":{},\"adj\":{{{}}},\"def\":{def:?}}}", b.kind.as_str(), b.body.faces().len(), b.body.shells().len(), ext(&b.extent_m), b.omitted.len(), b.blind.len(), format!("{:?} {:?}", b.omitted, b.blind).chars().take(200).collect::<String>(), b.turned.len(), b.unsure.len(), adj.join(",")));
        if let Ok(t) = BodyTarget::new(&b.body, FrameRef::from_bytes([1; 16])) { targets.push(t) }
    }
    let mut res = vec![];
    if pts != "-" {
        for l in std::fs::read_to_string(pts).unwrap().lines() {
            if t.elapsed().as_secs() > 2 * lim { res.push("\"late\"".into()); continue }
            let v: Vec<f64> = l.split_whitespace().take(3).map(|x| x.parse::<f64>().unwrap() * 1e-3).collect();
            let mut best: Option<fid_geo_dist::ProjectionHit> = None; let mut err = None;
            for t in &targets { match t.project([v[0], v[1], v[2]], &ProjectionOptions::default()) {
                Ok(Projection::Hit(h)) => if best.as_ref().is_none_or(|b| h.distance < b.distance) { best = Some(h) },
                Ok(_) => {}
                Err(e) => err = Some(format!("{e:?}").chars().filter(|c| c.is_alphabetic()).take(30).collect::<String>()),
            } }
            res.push(if let Some(e) = err { format!("{e:?}") } else { match best {
                None => "\"none\"".into(),
                Some(h) => match h.sign { HitSign::Cad(s) if h.sign_defined() => { let _ = s; format!("{:e}", h.signed_distance * 1e3) }, s => format!("\"{s:?} {:e}\"", h.distance * 1e3) } } });
        }
    }
    let all = t.elapsed().as_millis();
    Ok(format!("{{\"file\":{path:?},\"ms\":{ms},\"all_ms\":{all},\"left\":{left},\"warn\":{warn:?},\"open\":{open:?},\"bodies\":[{}],\"res\":[{}]}}", out.join(","), res.join(",")))
}
