exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/n2.py').read().split("for nm,f in [")[0])
O=F+'/n3'; os.makedirs(O,exist_ok=True); L=[]; truth={}
# real-life like: a base plate part, plate with spline hole chamfered 0.1 both sides; a 0.1 shim with bolt holes; a boss with 0.15 step
SH2=dict(shimholes=lambda:cut(prism(face(wire(E(spl0(oval())))),(0,0,.1)),cyl(0,0,-1,2,5),cyl(10,2,-1,1.5,5)),
 step=lambda:fuse(box(-30,-20,0,60,40,5),prism(face(wire(E(spl0(oval(9,.8,5.))))),(0,0,.15))),
 ellchamf=lambda:(lambda f:(f.Add(.1,[e for e in edges(cyl(0,0,0,5,10)) ][0]),f)[0])(BRepFilletAPI_MakeChamfer(cyl(0,0,0,5,10))) and None)
del SH2['ellchamf']
for nm,f in SH2.items():
    SH[nm]=f; s,T=base(nm,O); truth[nm]=T
    for k in ('stp','brep','faces'): L.append(write(s,f'{O}/{nm}__d0__{k}',k)+' '+T['pts'])
json.dump(truth,open(O+'/truth.json','w'))
for e in ('base','new','near'): run(L,f'{O}/{e}.out',2,60,'r3_'+e)
