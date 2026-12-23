# exact bodies (no gap): points whose foot is INSIDE a face, a fraction of a micrometre beside a knife. python py/beside.py BEFORE AFTER NAMESFILE
import sys;sys.path.insert(0,'py')
import numpy as np,subprocess,pt,collections
from OCP.gp import *;from OCP.TopAbs import *;from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepAdaptor import BRepAdaptor_Curve,BRepAdaptor_Surface;from OCP.BRep import BRep_Tool
from OCP.TopExp import TopExp;from OCP.TopTools import TopTools_IndexedDataMapOfShapeListOfShape
from OCP.TopoDS import TopoDS;from OCP.GeomAPI import GeomAPI_ProjectPointOnSurf;from OCP.BRepClass import BRepClass_FaceClassifier
A,B=sys.argv[1:3];T={};S=[]
def on(f,p):
    q=GeomAPI_ProjectPointOnSurf(gp_Pnt(*p),BRep_Tool.Surface_s(f));u,v=q.LowerDistanceParameters();a=BRepAdaptor_Surface(f);P=gp_Pnt();x=gp_Vec();y=gp_Vec();a.D1(u,v,P,x,y);n=np.cross([x.X(),x.Y(),x.Z()],[y.X(),y.Y(),y.Z()]);n/=np.linalg.norm(n)
    return np.array([P.X(),P.Y(),P.Z()]),(-n if f.Orientation()==TopAbs_REVERSED else n)
def vote(c,p,d):
    n=0
    for _ in range(41):
        v=rg.normal(size=3);v*=.6*d*rg.uniform()**.33/np.linalg.norm(v);c.Perform(gp_Pnt(*(p+v)),1e-10);n+=c.State()==TopAbs_IN
    return n
rg=np.random.default_rng(5)
for nm in open(sys.argv[3]).read().split():
    if nm.split('_')[0] not in('Kcove','Kslit','Ktwo','Ktwoslit','Kspl','Kboss','Khole','Kshort'): continue
    try: s=pt.read(nm)
    except Exception as e: print('skip',nm);continue
    M=TopTools_IndexedDataMapOfShapeListOfShape();TopExp.MapShapesAndAncestors_s(s,TopAbs_EDGE,TopAbs_FACE,M);Q=[];I=[];c=BRepClass3d_SolidClassifier(s)
    for k in range(1,M.Extent()+1):
        e=TopoDS.Edge_s(M.FindKey(k));fs=[TopoDS.Face_s(f) for f in M.FindFromIndex(k)]
        if len(fs)!=2 or BRep_Tool.Degenerated_s(e): continue
        a=BRepAdaptor_Curve(e)
        for w in(.23,.5,.81):
            P=gp_Pnt();t=gp_Vec();a.D1(a.FirstParameter()*(1-w)+a.LastParameter()*w,P,t);p=np.array([P.X(),P.Y(),P.Z()]);t=np.array([t.X(),t.Y(),t.Z()]);t/=np.linalg.norm(t)
            try: n=[on(f,p)[1] for f in fs]
            except Exception: continue
            if n[0]@n[1]>-.9999995: continue
            i=np.cross(n[0],t)
            b=BRepClass_FaceClassifier(fs[0],gp_Pnt(*on(fs[0],p+.01*i)[0]),1e-6)
            if b.State()!=TopAbs_IN: i=-i
            for f in fs:
                for h in(1e-4,3e-4,6e-4):
                    r,m=on(f,p+h*i)
                    for d in(.05,.5,3.,10.):
                        for sg in(1,-1): Q.append((r+sg*d*m)*1e-3);I.append((d,h,sg))
    if not Q: continue
    np.array(Q).astype('<f8').tofile('pts/bes.bin');R=[[l.split() for l in subprocess.run(['./'+b,'foot','d/'+nm,'pts/bes.bin'],capture_output=True,text=True).stdout.split('\n') if l] for b in(A,B)]
    for j,(x,y) in enumerate(zip(*R)):
        d,h,sg=I[j];z=[];n=None
        for l in(x,y):
            if len(l)<6 or l[0]!='V': z.append('silent' if l[0]=='N' else 'refused');continue
            if n is None: n=vote(c,np.array(Q[j])*1e3,float(l[2])*1e3)
            z.append('unsure' if 10<n<31 else 'right' if (float(l[1])<0)==(n>=31) else 'WRONG')
        t=T.setdefault((nm.split('_')[0],y[6] if len(y)>6 else '-'),collections.Counter());t['pts']+=1;t[z[0]+'->'+z[1]]+=1
        if z[1]=='WRONG' or z==['right','silent']: S.append((z[0]+'->'+z[1],nm,j,d,h,sg,(np.array(Q[j])*1e3).round(7).tolist(),x[1][:30],y[1],y[6:9]))
for k in sorted(T): print(k,dict(T[k]))
for q in('right->silent','right->WRONG','silent->WRONG','WRONG->WRONG'):
    W=[x for x in S if x[0]==q];print(q,len(W),len({x[1] for x in W}),'bodies');[print(*x) for x in W[::max(1,len(W)//7)]]
