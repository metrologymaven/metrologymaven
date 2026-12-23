# walls drawn as one closed spline with a corner on the seam: python csec.py SEED PER N [kinds] -> d/C<kind>_<seed>_<i>_<variant>, out/d_c<seed>.names, out/c_<seed>.json
import os,sys,math,json,random,copy,numpy as np;sys.path.insert(0,'py')
import conv,pt,parts
from OCP.gp import *;from OCP.BRepPrimAPI import *;from OCP.BRepAlgoAPI import *;from OCP.BRepBuilderAPI import *;from OCP.BRepOffsetAPI import *
from OCP.Geom import *;from OCP.BRepCheck import BRepCheck_Analyzer;from OCP.TopAbs import *;from OCP.TColgp import *;from OCP.TColStd import *;from OCP.BRep import BRep_Tool;from OCP.BRepGProp import BRepGProp;from OCP.GProp import GProp_GProps;from OCP.BRepTools import BRepTools
DEG=[.3,1.5,7,18,33,52,75,91,117,140,162,176]
def bs(p):
    n=len(p);a=TColgp_Array1OfPnt(1,n);k=TColStd_Array1OfReal(1,n-2);m=TColStd_Array1OfInteger(1,n-2)
    for i,q in enumerate(p): a.SetValue(i+1,gp_Pnt(q[0],q[1],q[2] if len(q)>2 else 0.))
    for i in range(n-2): k.SetValue(i+1,float(i));m.SetValue(i+1,4 if i in(0,n-3) else 1)
    return Geom_BSplineCurve(a,k,m,3)
def crosses(c,n=700):
    t=np.linspace(c.FirstParameter(),c.LastParameter(),n+1);P=np.array([[c.Value(x).X(),c.Value(x).Y()] for x in t]);a,b=P[:-1],P[1:];d=b-a
    cr=lambda u,v:u[...,0]*v[...,1]-u[...,1]*v[...,0]
    w=a[None]-a[:,None];den=cr(d[:,None],d[None]);den[den==0]=1e-300;s=cr(w,d[None])/den;u=cr(w,d[:,None])/den
    h=(s>=0)&(s<=1)&(u>=0)&(u<=1);i,j=np.where(h);k=np.abs(i-j);return bool(np.any((k>1)&(k<n-1)))
def section(R,deg,tooth,cx=0.,cy=0.,sc=1.,back=False):
    """closed curve whose ends meet at the angle deg: material (tooth) or space (notch) inside it"""
    for _ in range(200):
        a=math.radians(deg)/2;tip=np.array([R.uniform(16,24),R.uniform(-4,4)]) if tooth else np.array([R.uniform(5,11),R.uniform(-2,2)]);s=-1 if tooth else 1;w=R.uniform(-.2,.2)
        rot=lambda x:np.array([math.cos(w)*x[0]-math.sin(w)*x[1],math.sin(w)*x[0]+math.cos(w)*x[1]])
        l1,l2=R.uniform(4,9),R.uniform(4,9);u=tip+rot((s*l1*math.cos(a),l1*math.sin(a)));v=tip+rot((s*l2*math.cos(a),-l2*math.sin(a)))
        ring=[(R.uniform(11,17)*math.cos(t),R.uniform(11,17)*math.sin(t)) for t in np.linspace(1.0 if not tooth else 1.2,2*math.pi-(1.0 if not tooth else 1.2),R.choice([5,6,8]))]
        p=[tip,u]+([] if tooth else [(R.uniform(17,20),R.uniform(12,16))])+ring+([] if tooth else [(R.uniform(17,20),-R.uniform(12,16))])+[v,tip]
        th=R.uniform(0,2*math.pi);p=[(cx+sc*(math.cos(th)*x-math.sin(th)*y),cy+sc*(math.sin(th)*x+math.cos(th)*y)) for x,y in p]
        if back: p=p[::-1]
        c=bs(p)
        if not crosses(c): return c,p
    return None
W=lambda c:BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(c).Edge()).Wire()
def make(k,R,deg,tooth,back):
    r=section(R,deg,tooth,back=back)
    if r is None: return None
    c,p=r;f=BRepBuilderAPI_MakeFace(W(c)).Face();H=R.uniform(8,25)
    if k=='ext': return BRepPrimAPI_MakePrism(f,gp_Vec(0,0,H)).Shape(),p,H
    if k=='tilt': return BRepPrimAPI_MakePrism(f,gp_Vec(R.uniform(-6,6),R.uniform(-6,6),H)).Shape(),p,H
    if k in('rev','full'): return BRepPrimAPI_MakeRevol(f,gp_Ax1(gp_Pnt(-R.uniform(40,70),0,0),gp_Dir(0,1,0)),*([] if k=='full' else [R.uniform(.3,2.)])).Shape(),p,H
    if k in('loft','apex'):
        m=BRepOffsetAPI_ThruSections(True,k=='apex' or R.random()<.5,1e-7);m.CheckCompatibility(False);m.AddWire(W(c))
        if k=='apex': m.AddVertex(BRepBuilderAPI_MakeVertex(gp_Pnt(R.uniform(-3,3),R.uniform(-3,3),H)).Vertex())
        else:
            s,x,y=R.uniform(.5,1.2),R.uniform(-3,3),R.uniform(-3,3);m.AddWire(W(bs([(s*q[0]+x,s*q[1]+y,H) for q in p])))
        m.Build();return m.Shape(),p,H
    if k in('ring','ring2'):   # one face that closes both ways: the section carried round a smooth ring, or one with a corner of its own
        ro=R.uniform(45,70)
        if k=='ring': m=9;a=np.arange(m)*2*math.pi/m;g=TColgp_Array1OfPnt(1,m);[g.SetValue(i+1,gp_Pnt(math.cos(x),math.sin(x),0)) for i,x in enumerate(a)];kk=TColStd_Array1OfReal(1,m+1);mm=TColStd_Array1OfInteger(1,m+1);[(kk.SetValue(i+1,float(i)),mm.SetValue(i+1,1)) for i in range(m+1)];h=Geom_BSplineCurve(g,kk,mm,3,True);h.SetNotPeriodic()
        else: a=R.uniform(.5,1.2);h=bs([(1.5,0),(1.5-.6*math.cos(a),.6*math.sin(a)),(0,1.1),(-1,.6),(-1,-.6),(0,-1.1),(1.5-.6*math.cos(a),-.6*math.sin(a)),(1.5,0)])
        nu,nv=c.NbPoles(),h.NbPoles();G=TColgp_Array2OfPnt(1,nu,1,nv)
        for i in range(nu):
            for j in range(nv): q=h.Pole(j+1);G.SetValue(i+1,j+1,gp_Pnt((ro+p[i][0])*q.X(),(ro+p[i][0])*q.Y(),p[i][1]))
        def kn(x): 
            a=TColStd_Array1OfReal(1,x.NbKnots());b=TColStd_Array1OfInteger(1,x.NbKnots())
            for i in range(1,x.NbKnots()+1): a.SetValue(i,x.Knot(i));b.SetValue(i,x.Multiplicity(i))
            return a,b
        (ku,mu),(kv,mv)=kn(c),kn(h);srf=Geom_BSplineSurface(G,ku,kv,mu,mv,3,3)
        from OCP.BRep import BRep_Builder;from OCP.TopoDS import TopoDS_Shell
        B=BRep_Builder();sh=TopoDS_Shell();B.MakeShell(sh);B.Add(sh,BRepBuilderAPI_MakeFace(srf,1e-7).Face());sh.Closed(True);return BRepBuilderAPI_MakeSolid(sh).Solid(),p,H
    if k=='cut':
        s=BRepPrimAPI_MakePrism(f,gp_Vec(0,0,40)).Shape()
        for z,g in((8,-1),(30,1)):
            n=gp_Dir(R.uniform(-.8,.8),R.uniform(-.8,.8),1);h=BRepPrimAPI_MakeHalfSpace(BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(0,0,z),n)).Face(),gp_Pnt(0,0,z+100*g)).Solid();s=BRepAlgoAPI_Cut(s,h).Shape()
        return s,p,H
    if k=='roof':  # two planes and the wall in the vertex on the seam
        s=BRepPrimAPI_MakePrism(f,gp_Vec(0,0,30)).Shape();t=p[0];d=np.array(p[0])/np.hypot(*p[0]);sg=R.choice([1,-1])
        for q in(1,-1):
            a=R.uniform(.2,.9);n=gp_Dir(-d[1]*q*math.sin(a),d[0]*q*math.sin(a),sg*math.cos(a) if sg>0 else math.cos(a))
            h=BRepPrimAPI_MakeHalfSpace(BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(t[0],t[1],15),n)).Face(),gp_Pnt(t[0]+100*n.X(),t[1]+100*n.Y(),15+100*n.Z())).Solid()
            if sg>0: s=BRepAlgoAPI_Cut(s,h).Shape()
            else: vee=h if q==1 else BRepAlgoAPI_Common(BRepAlgoAPI_Common(BRepPrimAPI_MakeBox(gp_Pnt(-60,-60,-10),120.,120.,80.).Shape(),vee).Shape(),h).Shape()
        if sg<0: s=BRepAlgoAPI_Cut(s,vee).Shape()
        return s,p,H
    if k=='two':   # a spline bore in a spline wall: two seams in one body
        r2=section(R,R.choice(DEG),R.random()<.5,0,0,.35)
        if r2 is None: return None
        return BRepAlgoAPI_Cut(BRepPrimAPI_MakePrism(f,gp_Vec(0,0,H)).Shape(),BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(W(r2[0])).Face().Moved(loc(-1)),gp_Vec(0,0,H+2)).Shape()).Shape(),p,H
def loc(z):
    from OCP.TopLoc import TopLoc_Location
    t=gp_Trsf();t.SetTranslation(gp_Vec(0,0,z));return TopLoc_Location(t)
def seams(b):
    o=[]
    for fi,f in enumerate(b['faces']):
        u={}
        for l in f['loops']:
            for c in b['loops'][l]['coedges']: u.setdefault(b['coedges'][c]['edge'],[]).append(c)
        o+=[(fi,e,cs) for e,cs in u.items() if len(cs)==2]
    return o
def transpose(b):
    for f in b['faces']:
        s=f['surface']
        if s['type']!='nurbs': continue
        nu,nv=s['n_u'],s['n_v']
        for k in('ctrl','weights'):
            if s[k]: s[k]=[s[k][i*nv+j] for j in range(nv) for i in range(nu)]
        for a in('degree','n','periodic','knots'): s[a+'_u'],s[a+'_v']=s[a+'_v'],s[a+'_u']
        f['sense']='reversed' if f['sense']=='same' else 'same'
        for l in f['loops']:
            for c in b['loops'][l]['coedges']:
                p=b['coedges'][c]['pcurve']
                if p: p['ctrl']=[[y,x] for x,y in p['ctrl']]
def split(b):
    for fi,e,cs in seams(b):
        E=b['edges'][e];c=E['curve']
        if c['type'] not in('line','circle'): return False
        a,z=E['range'];m=a+.37*(z-a);O,X,A=(np.array(c[k]) for k in('origin','ref_dir','axis'))
        q=O+m*X if c['type']=='line' else O+c['radius']*(math.cos(m)*X+math.sin(m)*np.cross(A,X))
        v=len(b['vertices']);b['vertices'].append(dict(point=q.tolist()));e2=len(b['edges']);b['edges'].append(dict(start=v,end=E['end'],range=[m,z],curve=copy.deepcopy(c)));E['end']=v;E['range']=[a,m]
        for k in cs:
            C=b['coedges'][k];n=len(b['coedges']);b['coedges'].append(dict(C,edge=e2,pcurve=copy.deepcopy(C['pcurve'])))
            for l in b['loops']:
                if k in l['coedges']: i=l['coedges'].index(k);l['coedges'].insert(i+1 if C['sense']=='same' else i,n)
    return True
def closing(b,g):   # the last row of the wall g metres off the first
    for f in b['faces']:
        s=f['surface']
        if s['type']=='nurbs':
            nu,nv=s['n_u'],s['n_v'];A=np.array(s['ctrl']).reshape(nu,nv,3)
            v=np.array([.6,.64,.48])*g
            if np.abs(A[0]-A[-1]).max()<1e-9: A[-1]+=v
            elif np.abs(A[:,0]-A[:,-1]).max()<1e-9: A[:,-1]+=v
            s['ctrl']=A.reshape(-1,3).tolist()
def mark(b):
    for f in b['faces']:
        s=f['surface']
        if s['type']=='nurbs':
            A=np.array(s['ctrl']).reshape(s['n_u'],s['n_v'],3);s['periodic_u']=bool(np.abs(A[0]-A[-1]).max()<1e-9);s['periodic_v']=bool(np.abs(A[:,0]-A[:,-1]).max()<1e-9)
def same(b):
    for fi,e,cs in seams(b):
        if b['coedges'][cs[0]]['pcurve']: b['coedges'][cs[1]]['pcurve']=copy.deepcopy(b['coedges'][cs[0]]['pcurve'])
def points(s,N,r):
    from OCP.BRepAdaptor import BRepAdaptor_Curve
    E=[conv.Edge(e) for e in pt.each(s,TopAbs_EDGE) if not BRep_Tool.Degenerated_s(conv.Edge(e))]
    # seams come twice in the explorer's face loops: closed on a face
    S=[e for e in E if any(BRep_Tool.IsClosed_s(e,conv.Face(f)) for f in pt.each(s,TopAbs_FACE))];o=[]
    from OCP.TopExp import TopExp
    V=[BRep_Tool.Pnt_s(TopExp.FirstVertex_s(e)) for e in S]+[BRep_Tool.Pnt_s(TopExp.LastVertex_s(e)) for e in S];L=[]
    for i in range(N):
        d=r.normal(size=3);d/=np.linalg.norm(d);h=10**r.uniform(-3,.8);k=i%8
        if k<4: q=V[r.integers(len(V))];L.append(0)
        else:
            a=BRepAdaptor_Curve((S if k<7 else E)[r.integers(len(S if k<7 else E))]);q=a.Value(r.uniform(a.FirstParameter(),a.LastParameter()));L.append(1 if k<7 else 2)
        o.append(np.array([q.X(),q.Y(),q.Z()])+d*h)
    return np.array(o),L
KINDS=['ext','tilt','rev','full','loft','cut','roof','two','apex','ring','ring2']
def main(seed,per,N,ks):
    names=[];info={}
    for k in ks or KINDS:
        for i in range(per):
            nm='C%s_%d_%d'%(k,seed,i);R=random.Random(nm);deg=DEG[(i//2)%len(DEG)] if per>=24 else R.choice(DEG);tooth=i%2==0;back=R.random()<.5
            try:
                r=make(k,R,deg,tooth,back)
                if r is None: print(nm,deg,tooth,'no section');continue
                s,p,H=r;S=list(pt.each(s,TopAbs_SOLID))
                if len(S)!=1: print(nm,'solids',len(S));continue
                s=S[0]
                if not BRepCheck_Analyzer(s).IsValid(): print(nm,'occ invalid');continue
                g=GProp_GProps();BRepGProp.VolumeProperties_s(s,g)
                if g.Mass()<0: s=s.Reversed()
                base=conv.body(s,nm,pcurves=lambda e,f,t:True)
                if not seams(base): print(nm,'no seam left');continue
                Q,L=points(s,N,np.random.default_rng(seed*7919+i*31+KINDS.index(k)));D=pt.occ(s,Q);BRepTools.Write_s(s,'out/%s.brep'%nm)
                vs=['apart','same','per','pernone','Tapart','Tper','Tpernone','split','persplit','Tpersplit','g5e-8','g5e-7','g3e-6']
                for v in vs:
                    b=copy.deepcopy(base)
                    if v[0]=='g': closing(b,float(v[1:]));same(b)
                    if 'per' in v: mark(b)
                    if 'split' in v and not split(b): continue
                    if 'none' in v:
                        for c in b['coedges']: c['pcurve']=None
                    if 'same' in v or 'per' in v and 'none' not in v: same(b)
                    if v[0]=='T': transpose(b)
                    n=nm+'_'+v;b['name']=n;conv.dump(b,'fixtures/geo/cad/topo/d/%s.json'%n);names.append(n);info[n]=(nm,deg,tooth,k,v)
                (Q*1e-3).astype('<f8').tofile('pts/%s.bin'%nm);np.save('pts/%s.npy'%nm,D);json.dump(dict(level=L,poles=[list(map(float,q)) for q in p],H=H),open('out/%s.sec'%nm,'w'))
            except Exception as e: print(nm,repr(e)[:200])
    open('out/d_c%d.names'%seed,'w').write(' '.join(names));json.dump(info,open('out/c_%d.json'%seed,'w'));print(len(names),'bodies',len({x[0] for x in info.values()}),'shapes')
if __name__=='__main__': main(int(sys.argv[1]),int(sys.argv[2]),int(sys.argv[3]),sys.argv[4:])
