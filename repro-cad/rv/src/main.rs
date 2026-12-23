#![allow(dead_code)]
mod common;
use fid_geo_cad::*; use fid_geo_types::*; use fid_geo_dist::*; use fid_scan_cmp::{deviation,DevParams,DevResult,NominalRef,Method};
use std::io::Write;
const FR: FrameRef = FrameRef::from_bytes([7;16]);
fn body(n:&str)->Body{ common::builder(&common::load(&format!("{n}.json"))).build().unwrap() }
fn pts(f:&str)->Vec<[f64;3]>{ let b=std::fs::read(f).unwrap(); b.chunks(24).map(|c|core::array::from_fn(|k|f64::from_le_bytes(c[k*8..k*8+8].try_into().unwrap()))).collect() }
fn main(){
  let a:Vec<String>=std::env::args().collect();
  let mut o=std::io::BufWriter::new(std::io::stdout());
  match a[1].as_str(){
   "valid"=>for n in &a[2..]{
      let tol: f64 = std::env::var("TOL").ok().and_then(|x|x.parse().ok()).unwrap_or(1e-7);
      let b=match std::panic::catch_unwind(||common::builder(&common::load(&format!("{n}.json"))).build()){Ok(Ok(b))=>b,Ok(Err(e))=>{writeln!(o,"{n} BUILD {}",format!("{e:?}").chars().take(80).collect::<String>()).unwrap();continue},Err(_)=>{writeln!(o,"{n} PANIC").unwrap();continue}};
      let t=std::time::Instant::now();
      match validate(&b,tol,None){Ok(r)=>{
        let d:std::collections::BTreeMap<String,usize>=r.defects.iter().fold(Default::default(),|mut m,d|{*m.entry(d.kind().code().to_string()).or_default()+=1;m});
        let u:std::collections::BTreeMap<String,usize>=r.unchecked.iter().fold(Default::default(),|mut m,d|{*m.entry(format!("{}/{}",d.check.code(),d.reason)).or_default()+=1;m});
        let full = if std::env::var("FULL").is_ok(){format!("{:?}",r.defects)}else{String::new()};
        eprintln!("{n} {:.3}s",t.elapsed().as_secs_f64());
        writeln!(o,"{n} valid={} {d:?} unchecked={u:?} {full}",r.is_valid()).unwrap()},
      Err(e)=>writeln!(o,"{n} ERR {e:?}").unwrap()}
   },
   // cmp body pts max [subset-of-nurbs]
   "cmp"=>{ let b=body(&a[2]); let p=pts(&a[3]); let max:f64=a[4].parse().unwrap();
      let only=a.get(5).map(|s|s.as_str());
      let fs:Vec<FaceIx>=b.faces().iter().filter(|f|only!=Some("nurbs")||f.surface().as_nurbs().is_some()).map(|f|match b.lookup(f.id()){Some(EntityIx::Face(i))=>i,_=>panic!()}).collect();
      let set=match FaceSetTarget::new(&b,FR,&fs){Ok(s)=>s,Err(e)=>{eprintln!("SET {e}");return}};
      let prm=DevParams{method:Method::Shortest,max_distance:max,max_angle:std::f64::consts::PI};
      let nt=3; let ch=p.len().div_ceil(nt).max(1);
      let out:Vec<Vec<String>>=std::thread::scope(|s|{let h:Vec<_>=p.chunks(ch).map(|c|{let set=&set;let prm=&prm;s.spawn(move||c.iter().map(|q|match deviation(*q,None,NominalRef::Cad(set),prm){
          Ok(DevResult::Valid(d))=>format!("V {d:e} {}",gap(set,*q,max)),Ok(x)=>format!("N {}",format!("{x:?}").replace(' ',"")),
          Err(e)=>format!("E {}",e.to_string().replace(' ',"_"))}).collect::<Vec<_>>())}).collect();h.into_iter().map(|x|x.join().unwrap()).collect()});
      for l in out.iter().flatten(){writeln!(o,"{l}").unwrap()}
   }
   // body pts: status, signed value, unsigned distance, foot, feature, surface kind, face, uv
   "foot"=>{ let b=body(&a[2]); let p=pts(&a[3]); let fs:Vec<FaceIx>=b.faces().iter().map(|f|match b.lookup(f.id()){Some(EntityIx::Face(i))=>i,_=>panic!()}).collect(); let set=FaceSetTarget::new(&b,FR,&fs).unwrap();
      let prm=DevParams{method:Method::Shortest,max_distance:100.,max_angle:std::f64::consts::PI};
      let ch=p.len().div_ceil(2).max(1);
      let out:Vec<Vec<String>>=std::thread::scope(|s|{let h:Vec<_>=p.chunks(ch).map(|c|{let set=&set;let prm=&prm;let b=&b;s.spawn(move||c.iter().map(|q|{
        let v=match deviation(*q,None,NominalRef::Cad(set),prm){Ok(DevResult::Valid(d))=>format!("V {d:e}"),Ok(x)=>format!("N {}",format!("{x:?}").replace(' ',"")),Err(e)=>format!("E {}",e.to_string().replace(' ',"_"))};
        match set.closest(*q,&ProjectionOptions::default()){Ok(Some((ix,h)))=>{let sf=b.face(ix).unwrap().surface(); let k=if sf.as_nurbs().is_some(){"nurbs".into()}else{format!("{:?}",sf.params().unwrap()).split([' ','{']).next().unwrap().to_string()};
          format!("{v} {:e} {:e} {:e} {:e} {} {k} {} {:?}",h.distance,h.foot[0],h.foot[1],h.foot[2],match h.feature{FaceFeature::Interior=>"interior",FaceFeature::Edge(_)=>"edge",_=>"vertex"},ix.index(),h.uv)}
          Ok(None)=>format!("{v} none"),Err(e)=>format!("{v} lost {}",format!("{e:?}").replace(' ',"").chars().take(60).collect::<String>())}}).collect::<Vec<_>>())}).collect();h.into_iter().map(|x|x.join().unwrap()).collect()});
      for l in out.iter().flatten(){writeln!(o,"{l}").unwrap()} }
   "inc"=>{ let b=body(&a[2]); let p=pts(&a[3]); let fs:Vec<FaceIx>=b.faces().iter().map(|f|match b.lookup(f.id()){Some(EntityIx::Face(i))=>i,_=>panic!()}).collect(); let set=FaceSetTarget::new(&b,FR,&fs).unwrap();
      let prm=DevParams{method:Method::Shortest,max_distance:100.,max_angle:std::f64::consts::PI};
      for q in &p { let (_,h)=set.closest(*q,&ProjectionOptions::default()).unwrap().unwrap(); let s=set.incidence().signed(*q,&h).unwrap(); let l=set.incidence().incident_from(*q,&h);
        writeln!(o,"{:?} {:e} {:?} {}",s.status,s.distance,l.map(|v|v.iter().map(|i|i.normal).collect::<Vec<_>>()).ok(),match deviation(*q,None,NominalRef::Cad(&set),&prm){Ok(DevResult::Valid(d))=>format!("dev {d:e}"),x=>format!("{x:?}")}).unwrap(); let pn=DevParams{method:Method::Normal,max_distance:100.,max_angle:std::f64::consts::PI}; writeln!(o,"    normal {:?}",deviation(*q,None,NominalRef::Cad(&set),&pn)).unwrap() } }
   // deviation | Incid::signed | distance foot feature face | method normal
   "sg"=>{ let b=body(&a[2]); let p=pts(&a[3]); let fs:Vec<FaceIx>=b.faces().iter().map(|f|match b.lookup(f.id()){Some(EntityIx::Face(i))=>i,_=>panic!()}).collect(); let set=match FaceSetTarget::new(&b,FR,&fs){Ok(s)=>s,Err(e)=>{writeln!(o,"SET {e:?}").unwrap();return}};
      let v=|q:&[f64;3],m|{let prm=DevParams{method:m,max_distance:100.,max_angle:std::f64::consts::PI};match deviation(*q,None,NominalRef::Cad(&set),&prm){Ok(DevResult::Valid(d))=>format!("V {d:e}"),Ok(x)=>format!("N {}",format!("{x:?}").replace(' ',"")),Err(e)=>format!("E {}",e.to_string().replace(' ',"_").chars().take(60).collect::<String>())}};
      for q in &p { let s=match set.closest(*q,&ProjectionOptions::default()){Ok(Some((ix,h)))=>{let g=match set.incidence().signed(*q,&h){Ok(s)=>format!("{:?} {:e}",s.status,s.distance).replace(", ",","),Err(e)=>format!("Err {}",format!("{e:?}").replace(' ',"").chars().take(50).collect::<String>())};format!("{g} {:e} {:e} {:e} {:e} {} {}",h.distance,h.foot[0],h.foot[1],h.foot[2],match h.feature{FaceFeature::Interior=>"interior",FaceFeature::Edge(_)=>"edge",_=>"vertex"},ix.index())},Ok(None)=>"none 0".into(),Err(e)=>format!("lost {}",format!("{e:?}").replace(' ',"").chars().take(60).collect::<String>())};
        writeln!(o,"{} {s} {}",v(q,Method::Shortest),v(q,Method::Normal)).unwrap() } }
   _=>panic!()}
}
#[cfg(feature="new")]
fn gap(set:&FaceSetTarget,p:[f64;3],max:f64)->f64{
  let op=ProjectionOptions{max_distance:Some(max),..Default::default()};
  let Ok(Some((_,h)))=set.closest(p,&op) else{return -1.};
  match set.incidence().incident_from(p,&h){Ok(v)=>v.iter().map(|i|i.gap_m).fold(0.,f64::max),Err(_)=>-2.}
}
#[cfg(not(feature="new"))]
fn gap(_:&FaceSetTarget,_:[f64;3],_:f64)->f64{0.}
