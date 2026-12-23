use fid_io_iges::ent::{build, EntOptions}; use fid_io_iges::{parse_with, ParseOptions}; use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_geo_dist::*;
fn main(){ let a:Vec<String>=std::env::args().collect(); let b=std::fs::read(&a[1]).unwrap(); let mut bg=Budget::new(Principal::Script,&LimitRequest::default()).unwrap();
 let f=parse_with(&b,&mut bg,&ParseOptions::default()).unwrap(); let g=build(&f,&EntOptions::default(),&|n|{let mut b=[0u8;16]; b[..4].copy_from_slice(&n.to_le_bytes()); b},&mut bg,&||false).unwrap();
 let pts:Vec<f64>=std::fs::read(&a[2]).unwrap().chunks(8).map(|c|f64::from_le_bytes(c.try_into().unwrap())).collect(); let t0=std::time::Instant::now();
 let ts:Vec<_>=g.bodies.iter().map(|b|BodyTarget::new(&b.built.body,fid_geo_types::FrameRef::from_bytes([3;16]))).collect();
 for (i,t) in ts.iter().enumerate(){ if let Err(e)=t {println!("  body {i} no target: {}",format!("{e:?}").chars().take(200).collect::<String>());} }
 let (mut n,mut ok,mut miss,mut wrong,mut err)=(0,0,0,0,0); let mut worst=0f64; let mut ex:Vec<String>=vec![]; let mut near=0f64;
 for q in pts.chunks(4){ n+=1; let p=[q[0],q[1],q[2]]; let want=q[3]; let mut best:Option<(f64,f64)>=None; let mut er=None;
  for t in ts.iter().flatten(){ match t.project(p,&ProjectionOptions{max_distance:Some(2e-3),subset:None,direction:None}){ Ok(Projection::Hit(h))=>{ if best.map_or(true,|b|h.distance<b.0){best=Some((h.distance,h.signed_distance));} }, Ok(Projection::NoHit)=>{}, Err(e)=>er=Some(format!("{e:?}")) } }
  match best { None=>{ if let Some(e)=er{err+=1; if ex.len()<3{ex.push(e.chars().take(160).collect());}} else {miss+=1;} }, Some((d,s))=>{ let e=(s-want).abs(); if e<1e-6 {ok+=1; worst=worst.max(e);} else { wrong+=1; near=near.max(d); if ex.len()<3{ex.push(format!("{p:?} want {want:e} got {s:e}"));} } } } }
 println!("{} n {n} ok {ok} (worst {worst:.1e} m) wrong {wrong} nohit {miss} error {err} {} ms {ex:?}",a[1],t0.elapsed().as_millis()); }
