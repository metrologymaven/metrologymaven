use fid_io_iges::ent::{build, EntOptions}; use fid_io_iges::{parse_with, ParseOptions}; use fid_io_reg::{Budget, LimitRequest, Principal};
fn main(){ for p in std::env::args().skip(1){ let b=std::fs::read(&p).unwrap(); let mut bg=Budget::new(Principal::Script,&LimitRequest::default()).unwrap();
 let f=parse_with(&b,&mut bg,&ParseOptions::default()).unwrap(); let g=build(&f,&EntOptions::default(),&|_|[0;16],&mut bg,&||false).unwrap();
 println!("== {p} {:?}",g.warnings);
 for b in &g.bodies { println!("body {} {:?} tol {:e} extent {:?} faces {:?}",b.entity,b.built.kind,b.built.tolerance_m,b.built.extent_m,b.faces);
  for a in b.built.adjustments.iter().take(12){println!("  adj {a:?}")} for (k,a) in &b.built.approximations {println!("  approx {k} {a:?}")}
  if let Ok(v)=&b.built.validation { for d in v.defects.iter().take(12){println!("  {d:?}")} println!("  unchecked {:?}", v.unchecked.iter().take(5).collect::<Vec<_>>()); }
  for f in b.built.body.faces(){ let s=f.surface(); let t=if let Some(n)=s.as_nurbs(){format!("nurbs {:?} periodic {} {} ctrl {}",n.domain(),n.periodic_u(),n.periodic_v(),n.ctrl().len())}else{format!("{:?}",s.as_analytic()).chars().take(20).collect()}; if b.built.body.faces().len()<12 {println!("  face {} {} {:?} loops {:?}",f.id(),t,f.sense(),f.loops().iter().map(|l|b.built.body.r#loop(*l).unwrap().coedges().len()).collect::<Vec<_>>());} }
 } } }
