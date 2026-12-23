exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/lib2.py').read())
from OCP.BRepBuilderAPI import BRepBuilderAPI_NurbsConvert
from OCP.Geom import Geom_BSplineSurface
O=F+'/n2'; os.makedirs(O,exist_ok=True); L=[]; T={}

import re,shutil
def gaptext(path,g,seed):
    t=open(path).read(); flat=re.sub(r"\n\s*","",t); ents=dict(re.findall(r"#(\d+) ?= ?([^;]*);",flat)); r=random.Random(seed); n=0
    pt=lambda i:[float(x) for x in re.search(r"\(([^()]*)\)\)",ents[i]).group(1).split(',')]
    for k,v in ents.items():
        m=re.search(r"B_SPLINE_SURFACE(?:_WITH_KNOTS)?\((?:'',)?\d+,\d+,\(((?:\((?:#\d+,?\s*)+\),?\s*)+)\)",v)
        if not m: continue
        net=[re.findall(r"#(\d+)",x) for x in re.findall(r"\(([^()]*)\)",m.group(1))]
        for rows in (net,[list(c) for c in zip(*net)]):
            A,B=rows[0],rows[-1]
            if max(math.dist(pt(a),pt(b)) for a,b in zip(A,B))>1e-6: continue
            if max(math.dist(pt(A[0]),pt(a)) for a in A)<1e-6: continue
            w=[r.gauss(0,1) for _ in range(3)]; h=math.hypot(*w); n+=1
            for b in B:
                q=pt(b); ents[b]="CARTESIAN_POINT('',(%r,%r,%r))"%tuple(x+y*g/h for x,y in zip(q,w))
    done=set()
    for k,v in ents.items():
        if not v.startswith('SURFACE_OF_LINEAR_EXTRUSION'): continue
        c=re.findall(r"#(\d+)",v)[0]; w=ents[c]
        m=re.search(r"B_SPLINE_CURVE(?:_WITH_KNOTS)?\((?:'',)?\d+,\(([^()]*)\)",w)
        if not m or c in done: continue
        q=re.findall(r"#(\d+)",m.group(1))
        if math.dist(pt(q[0]),pt(q[-1]))>1e-6: continue
        shared=sum(1 for z in ents.values() if re.search(r"#%s\b"%c,z)); 
        if shared>1: print('RES shared',c)
        w=[r.gauss(0,1) for _ in range(3)]; h=math.hypot(*w); n+=1; done.add(c)
        ents[q[-1]]="CARTESIAN_POINT('',(%r,%r,%r))"%tuple(x+y*g/h for x,y in zip(pt(q[-1]),w))
    if g:
        for k,v in ents.items():
            if v.startswith('CARTESIAN_POINT'): flat=re.sub(r"#%s ?= ?CARTESIAN_POINT[^;]*;"%k,"#%s=%s;"%(k,v),flat,count=1) if False else flat
        flat=re.sub(r"#(\d+) ?= ?CARTESIAN_POINT[^;]*;",lambda m:"#%s=%s;"%(m.group(1),ents[m.group(1)]),flat)
        open(path,'w').write(flat.replace(';',';\n'))
    return n
nconv=lambda s:BRepBuilderAPI_NurbsConvert(s,True).Shape()
def spl0(p):
    c=spl(p,True); c.SetNotPeriodic(); c.Segment(c.FirstParameter(),c.LastParameter()); return c
def oval(n=9,k=1.,z=0.): return [(k*(20+3*math.sin(3*a))*math.cos(a),k*(9+2*math.cos(2*a))*math.sin(a),z) for a in [2*math.pi*i/n for i in range(n)]]
ov=lambda h=20.:prism(face(wire(E(spl0(oval())))),(0,0,h))
def slot(w,h=20.):
    p=oval(12); x,y,_=p[0]; p.append((x,y-w,0.)); return prism(face(wire(E(spl(p)),E(P(*p[-1]),P(*p[0])))),(0,0,h))
def holes():
    s=ov(30.)
    for i in range(12):
        a=2*math.pi*(i+.5)/12
        for z in (4,9,14,19,24): s=cut(s,BRepPrimAPI_MakeCylinder(gp_Ax2(P(0,0,z),D(math.cos(a),math.sin(a),0)),.8,40.).Shape())
    return s
X=dict(oval=ov,half=lambda:common(ov(),box(-60,-60,-10,120,60,60)),half2=lambda:common(ov(),box(-60,0,-10,120,60,60)),third=lambda:common(ov(),box(5,-60,-10,60,60.,60)),notch=lambda:cut(ov(),box(15,-1,12,60,4,60)),
 ell=SH['flat_ell'],blade=SH['blade'],tube=SH['tube'],torus=lambda:BRepPrimAPI_MakeTorus(12.,4.).Shape(),torcut=lambda:cut(BRepPrimAPI_MakeTorus(12.,4.).Shape(),box(-30,-30,2,60,60,20)),ballcut=lambda:cut(sph(0,0,0,10),box(-30,-30,4,60,60,20)),holes=holes)
def ring2():
    from OCP.Geom import Geom_BSplineSurface
    from OCP.TColgp import TColgp_HArray2OfPnt
    from OCP.TColStd import TColStd_HArray1OfReal,TColStd_HArray1OfInteger
    n=16
    def solve(rows): # periodic uniform cubic: (p[i-1]+4p[i]+p[i+1])/6=q[i], by iteration
        p=[list(r) for r in rows]
        for _ in range(80): p=[[ (6*q-a-c)/4 for q,a,c in zip(rows[i],p[i-1],p[(i+1)%n])] for i in range(n)]
        return p
    g=[[((12+(4+.6*math.cos(2*b))*math.cos(b))*math.cos(a),(12+(4+.6*math.cos(2*b))*math.cos(b))*math.sin(a),4*math.sin(b)) for b in [2*math.pi*j/n for j in range(n)]] for a in [2*math.pi*i/n for i in range(n)]]
    g=solve([[c for q in r for c in q] for r in g]); g=[[r[3*j:3*j+3] for j in range(n)] for r in g]
    t=[list(x) for x in zip(*g)]; t=solve([[c for q in r for c in q] for r in t]); t=[[r[3*j:3*j+3] for j in range(n)] for r in t]; g=[list(x) for x in zip(*t)]
    A=TColgp_HArray2OfPnt(1,n,1,n); K1=TColStd_HArray1OfReal(1,n+1); M=TColStd_HArray1OfInteger(1,n+1)
    for i in range(n):
        for j in range(n): A.SetValue(i+1,j+1,P(*g[i][j]))
    for i in range(n+1): K1.SetValue(i+1,float(i)); M.SetValue(i+1,1)
    sf=Geom_BSplineSurface(A,K1,K1,M,M,3,3,True,True); sf.SetUNotPeriodic(); sf.SetVNotPeriodic(); sf.Segment(0.,float(n),0.,float(n),1e-9,1e-9)
    f=BRepBuilderAPI_MakeFace(sf,1e-7).Face(); b=BRep_Builder(); sh=TopoDS_Shell(); b.MakeShell(sh); b.Add(sh,f); sh.Closed(True); so=TopoDS_Solid(); b.MakeSolid(so); b.Add(so,sh)
    if vol(so)<0: so=TopoDS_Solid(); b.MakeSolid(so); b.Add(so,sh.Reversed())
    print('RES ring',vol(so),BRepCheck_Analyzer(so).IsValid()); return so
X['ring']=ring2; X['ringcut']=lambda:cut(ring2(),cyl(0,0,-20,1,60,(1,0.2,.3)),box(-30,-30,2.5,60,60,20))
def add(nm,s,m,d,tag,ks=('stp','faces'),g=0):
    pf=f'{O}/{nm}.pts'
    if not os.path.exists(pf): 
        pts=points(s,60 if nm=='holes' else 100); open(pf,'w').write(''.join(' '.join(map(repr,p))+'\n' for p in pts))
    for k in ks:
        p=write(m,f'{O}/{nm}_{tag}_{k}',k) if not isinstance(m,str) else shutil.copy(m,f'{O}/{nm}_{tag}_{k}.stp'); print('RES',p.split('/')[-1],gaptext(p,g,5)) if k=='stp' else 0; open(O+'/T.jsonl','a').write(json.dumps([p,pf,d,nm+'_'+tag])+'\n')
for nm,f in [(k,v) for k,v in X.items() if k==sys.argv[1]]:
    s=f()
    import shutil; N=(s if nm[:4] in ('ring','half','thir') else nconv(s)); base0=write(N,f'{O}/{nm}_base','stp')
    for g in (0,3e-6,1e-4,3e-3,.02,.05,.09,.15,.28):
        if nm=='holes' and g not in (0,3e-3,.05): continue
        add(nm,s,base0,g,f'g{g:g}',('stp',),g)
    for g,d in ((.01,.05),(.05,.01),(.05,.05)):
        if nm!='holes': add(nm,s,moved(N,d,4),max(g,d),f'g{g:g}m{d}',('stp',),g)
for w in ((.005,.01,.02,.05,.1,.2) if sys.argv[1]=='slot' else ()):
    s=slot(w)
    for d in (0,.003,.01,.03,.1): add(f'slot{w}',s,moved(s,d,8) if d else s,d,f'm{d:g}',('stp','faces'))
