# points over a face just beside a knife whose faces stand g off it: the edge, not the face, is their nearest place.
# python py/strip.py BEFORE AFTER NAMESFILE      (bodies of knife.py with GAP=1)
import sys;sys.path.insert(0,'py')
import numpy as np,subprocess,pt,collections,os
from OCP.gp import *;from OCP.TopAbs import *;from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepAdaptor import BRepAdaptor_Curve,BRepAdaptor_Surface;from OCP.BRep import BRep_Tool
from OCP.TopExp import TopExp;from OCP.TopTools import TopTools_IndexedDataMapOfShapeListOfShape
from OCP.TopoDS import TopoDS;from OCP.GeomAPI import GeomAPI_ProjectPointOnSurf
from OCP.BRepExtrema import BRepExtrema_DistShapeShape;from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeVertex
A,B=sys.argv[1:3];T={};S=[]
def nrm(f,p):
    q=GeomAPI_ProjectPointOnSurf(gp_Pnt(*p),BRep_Tool.Surface_s(f));u,v=q.LowerDistanceParameters();a=BRepAdaptor_Surface(f);P=gp_Pnt();x=gp_Vec();y=gp_Vec();a.D1(u,v,P,x,y);n=np.cross([x.X(),x.Y(),x.Z()],[y.X(),y.Y(),y.Z()]);n/=np.linalg.norm(n);return -n if f.Orientation()==TopAbs_REVERSED else n
for nm in open(sys.argv[3]).read().split():
    try: s=pt.read(nm);g=float(open('out/%s.g'%nm).read())
    except Exception as e: print('skip',nm,e);continue
    M=TopTools_IndexedDataMapOfShapeListOfShape();TopExp.MapShapesAndAncestors_s(s,TopAbs_EDGE,TopAbs_FACE,M);Q=[];I=[]
    c=BRepClass3d_SolidClassifier(s)
    for k in range(1,M.Extent()+1):
        e=TopoDS.Edge_s(M.FindKey(k));fs=list(M.FindFromIndex(k))
        if len(fs)!=2 or BRep_Tool.Degenerated_s(e): continue
        a=BRepAdaptor_Curve(e)
        for w in(.23,.5,.81):
            P=gp_Pnt();t=gp_Vec();a.D1(a.FirstParameter()*(1-w)+a.LastParameter()*w,P,t);p=np.array([P.X(),P.Y(),P.Z()]);t=np.array([t.X(),t.Y(),t.Z()]);t/=np.linalg.norm(t)
            try: n=[nrm(TopoDS.Face_s(f),p) for f in fs]
            except Exception: continue
            if n[0]@n[1]>-.9999995: continue
            i=np.cross(n[0],t)
            for d in(.05,.2,1.,5.):
                for sg in(1,-1):
                    for lt in(-.9,-.6,-.3,-.1,.1,.3,.6,.9):
                        q=p+sg*d*n[0]+lt*np.sqrt(2*d*g)*i
                        c.Perform(gp_Pnt(*q),1e-10);Q.append(q*1e-3);I.append((d,lt,c.State()==TopAbs_OUT,k))
    if not Q: continue
    np.array(Q).astype('<f8').tofile('pts/strip.bin');R=[]
    for b in(A,B): R.append([l.split() for l in subprocess.run(['./'+b,'foot','d/'+nm,'pts/strip.bin'],capture_output=True,text=True).stdout.split('\n') if l])
    for j,(x,y) in enumerate(zip(*R)):
        d,lt,out,k=I[j];z=[]
        for l in(x,y): z.append('silent' if l[0]!='V' else 'other foot' if abs(float(l[2])*1e3-d)>.02*d+3*g else 'right' if (float(l[1])>0)==out else 'WRONG')
        t=T.setdefault((nm.split('_')[0],d),collections.Counter());t['pts']+=1;t[z[0]+'->'+z[1]]+=1
        if z[1]=='WRONG': S.append((nm,g,j,d,round(lt*np.sqrt(2*d*g),5),z[0],'OUT' if out else 'IN',(np.array(Q[j])*1e3).round(6).tolist(),y[1],y[6:9]))
for k in sorted(T): print(k,dict(T[k]))
print(len(S),len({x[0] for x in S}),'bodies');[print(*x) for x in S[::max(1,len(S)//25)]]
