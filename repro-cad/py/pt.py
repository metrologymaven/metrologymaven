import sys,numpy as np,conv,math
from OCP.BRepTools import BRepTools
from OCP.TopoDS import TopoDS_Shape
from OCP.BRep import BRep_Builder,BRep_Tool
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import *
from OCP.BRepAdaptor import *
from OCP.BRepLProp import BRepLProp_SLProps
from OCP.BRepClass import BRepClass_FaceClassifier
from OCP.gp import *
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeVertex
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
def read(n):
    s=TopoDS_Shape();BRepTools.Read_s(s,'out/%s.brep'%n,BRep_Builder());return s
def each(s,k):
    ex=TopExp_Explorer(s,k);o=[]
    while ex.More():
        c=ex.Current()
        if not any(c.IsSame(x) for x in o): o.append(c)
        ex.Next()
    return o
def pts(s,n,seed=1):
    r=np.random.default_rng(seed);out=[];kind=[]
    F=[conv.Face(f) for f in each(s,TopAbs_FACE)]
    def off(): 
        k=r.integers(0,4)
        return [0.,10**r.uniform(-6,-2),10**r.uniform(-3,-.5),r.uniform(0,3)][k]*r.choice([-1,1])
    def rd(): v=r.normal(size=3);return v/np.linalg.norm(v)
    E=[e for e in each(s,TopAbs_EDGE) if not BRep_Tool.Degenerated_s(conv.Edge(e))]
    V=[conv.Vertex(v) for v in each(s,TopAbs_VERTEX)]
    while len(out)<n:
        k=r.uniform()
        if k<.55:
            f=F[r.integers(len(F))];b=BRepTools.UVBounds_s(f);u,v=r.uniform(b[0],b[1]),r.uniform(b[2],b[3])
            if k>.45: u=[b[0],b[1],(b[0]+b[1])/2][r.integers(3)] 
            if BRepClass_FaceClassifier(f,gp_Pnt2d(u,v),1e-7).State() not in(TopAbs_IN,TopAbs_ON): continue
            a=BRepAdaptor_Surface(f);p=BRepLProp_SLProps(a,u,v,2,1e-9)
            if not p.IsNormalDefined(): continue
            q=p.Value();N=np.array(conv.D(p.Normal()));q=np.array([q.X(),q.Y(),q.Z()])
            if k<.3: out.append(q+N*off());kind.append('face')
            else:
                c=[p.MaxCurvature(),p.MinCurvature()] if p.IsCurvatureDefined() else [0,0]
                c=[x for x in c if abs(x)>1/60]
                if not c: continue
                x=c[r.integers(len(c))]
                e=[0,0,10**r.uniform(-9,-2)*r.choice([-1,1])][r.integers(3)]
                out.append(q+N*(1/x+e)); kind.append('focal')   # gp curvature sign: centre = p + N/k
        elif k<.8:
            e=conv.Edge(E[r.integers(len(E))]);a=BRepAdaptor_Curve(e);q=a.Value(r.uniform(a.FirstParameter(),a.LastParameter()));out.append(np.array([q.X(),q.Y(),q.Z()])+rd()*off());kind.append('edge')
        else:
            q=BRep_Tool.Pnt_s(V[r.integers(len(V))]);out.append(np.array([q.X(),q.Y(),q.Z()])+rd()*off());kind.append('vert')
    return np.array(out),kind
def allf(s):
    from OCP.TopoDS import TopoDS_Compound
    B=BRep_Builder();c=TopoDS_Compound();B.MakeCompound(c)
    for f in each(s,TopAbs_SHELL): B.Add(c,f)
    return c
def occ(s,P):
    cl=BRepClass3d_SolidClassifier(s);d=[]
    sh=allf(s); ds=BRepExtrema_DistShapeShape(); ds.LoadS2(sh)
    for q in P:
        v=BRepBuilderAPI_MakeVertex(gp_Pnt(*q)).Vertex(); ds.LoadS1(v)
        ds.Perform(); x=ds.Value() if ds.IsDone() else float('nan')
        cl.Perform(gp_Pnt(*q),1e-9); st=cl.State(); d.append(-x if st==TopAbs_IN else x)
    return np.array(d)
if __name__=='__main__':
    n=int(sys.argv[1])
    for p in sys.argv[2:]:
        s=read(p);P,k=pts(s,n);(P*1e-3).astype('<f8').tofile('pts/%s.bin'%p)
        import time;t=time.time();np.save('pts/%s.npy'%p,np.linalg.norm(P,axis=1)-9 if p=='sph_n' else occ(s,P));open('pts/%s.kind'%p,'w').write('\n'.join(k));print(p,time.time()-t,flush=True)
