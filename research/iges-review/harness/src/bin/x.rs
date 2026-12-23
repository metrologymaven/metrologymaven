use fid_io_iges::ent::{build, EntOptions}; use fid_io_iges::{parse_with, ParseOptions}; use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_geo_cad::*;
fn main(){ let p=std::env::args().nth(1).unwrap(); let b=std::fs::read(&p).unwrap(); let mut bg=Budget::new(Principal::Script,&LimitRequest::default()).unwrap();
 let f=parse_with(&b,&mut bg,&ParseOptions::default()).unwrap(); let g=build(&f,&EntOptions::default(),&|_|[0;16],&mut bg,&||false).unwrap();
 for b in &g.bodies { let bd=&b.built.body; let z:Vec<f64>=bd.vertices().iter().map(|v|v.point()[2]).collect(); println!("vertex z {:?} {:?}",z.iter().cloned().fold(9.,f64::min),z.iter().cloned().fold(-9.,f64::max)); println!("extent {:?}",b.built.extent_m);
  let p=derive_pcurves(bd,DEFAULT_TOL_M).unwrap(); println!("pcurve errors {}",p.errors().len()); for e in p.errors().iter().take(4){println!("  {e:?}")}
  let mut n=0; for (i,f) in bd.faces().iter().enumerate(){ let Some(EntityIx::Face(ix))=bd.lookup(f.id()) else {continue}; let t=TrimIndex::build(bd,&p,ix); if let Ok(t)=&t { if let Some(u)=t.undecidable(){ n+=1; if n<4 {println!("  face {i} {} {:?}",f.id(),u);} } } else {println!("  face {i} {} ERR",f.id())} } println!("undecidable {n}"); } }
