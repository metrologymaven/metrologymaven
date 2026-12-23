exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/lib2.py').read())
O=F+'/q7'; os.makedirs(O,exist_ok=True); L=[]
s=SH['flat_ell'](); a,w=skins(s); cl=BRepClass3d_SolidClassifier(s)
with open(O+'/p.pts','w') as f:
    for z in (-1,-.3,-.05,20.05,20.3):
        for t in [i*math.pi/18 for i in range(36)]+[-.05,.05,-.02]:
            for k in (.97,.99,.997):
                b=(2,3) if z>10 else (0,0); q=(b[0]+12*k*math.cos(t),b[1]+5*k*math.sin(t),z); D_,ft=dist(a,q); f.write(' '.join(map(repr,(*q,D_,dist(w,q)[0],dist(w,ft)[0])))+'\n')
for nm,sh in (('obl',s),('straight',prism(face(wire(BRepBuilderAPI_MakeEdge(gp_Elips(ax(0,0,0),12.,5.)).Edge())),(0,0,20)))):
  for k in ('stp','brep','faces'): L.append(write(sh,f'{O}/{nm}_{k}',k)+f' {O}/p.pts')
run(L[:3],O+'/out')
