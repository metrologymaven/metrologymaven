exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/lib2.py').read())
O=F+'/n1'; os.makedirs(O,exist_ok=True); L=[]; truth={}
def oval(n=9,k=1.,z=0.): return [(k*(20+3*math.sin(3*a))*math.cos(a),k*(9+2*math.cos(2*a))*math.sin(a),z) for a in [2*math.pi*i/n for i in range(n)]]
def shim(h): return prism(face(wire(E(spl(oval(),True)))),(0,0,h))
def ell(h): return prism(face(wire(BRepBuilderAPI_MakeEdge(gp_Elips(ax(0,0,0),12.,5.)).Edge())),(0,0,h))
def chamf(c): # spline hole with a chamfer c in a plate
    s=box(-30,-20,0,60,40,10); s=cut(s,prism(face(wire(E(spl(oval(9,.5,-1),True)))),(0,0,20)))
    f=BRepFilletAPI_MakeChamfer(s)
    for e in edges(s):
        m=mid(e)
        if abs(m[2]-10)<1e-6 and math.hypot(m[0],m[1])<14 and BRepAdaptor_Curve(e).GetType()==GeomAbs_CurveType.GeomAbs_BSplineCurve: f.Add(c,e)
    f.Build(); return f.Shape()
def rnd(c):
    s=ell(8); return fillet(s,c,lambda e: abs(mid(e)[2]-8)<1e-6)
for h in (.03,.05,.1,.15,.19,.21,.3,.5):
    SH[f'shim{h}']=lambda h=h:shim(h); SH[f'ell{h}']=lambda h=h:ell(h)
for c in (.05,.1,.13,.2): SH[f'chamf{c}']=lambda c=c:chamf(c); SH[f'rnd{c}']=lambda c=c:rnd(c)
for nm in [k for k in SH if k[:4] in('shim','cham') or k[:3]in('ell','rnd')]:
    try: s,T=base(nm,O)
    except Exception as e: print('RES',nm,repr(e)[:100]); continue
    truth[nm]=T
    for k in ('stp','brep','faces'): L.append(write(s,f'{O}/{nm}__d0__{k}',k)+' '+T['pts'])
json.dump(truth,open(O+'/truth.json','w'))
run(L,O+'/new.out',2,60,'r3_new'); run(L,O+'/near.out',2,60,'r3_near')
