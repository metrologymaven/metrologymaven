# bodies for the DISTANCE check: python dist.py SEED PER N [kinds]; names d/<kind>_<seed>_<i>. Fixed seeds.
import sys,math,json,random,numpy as np,copy;sys.path.insert(0,'py')
import conv,parts,pt,gx
from OCP.gp import *;from OCP.BRepPrimAPI import *;from OCP.BRepAlgoAPI import *;from OCP.BRepBuilderAPI import *;from OCP.BRepOffsetAPI import *;from OCP.BRepFilletAPI import *
from OCP.BRepCheck import BRepCheck_Analyzer;from OCP.TopAbs import *;from OCP.BRepAdaptor import *;from OCP.BRep import BRep_Tool;from OCP.BRepTools import BRepTools
from OCP.BRepExtrema import BRepExtrema_DistShapeShape;from OCP.Geom import *;from OCP.GC import *;from OCP.TopExp import TopExp_Explorer
def oval(R,r,k=.15,z=0,c=(0,0),n=9):
    ph=[R.uniform(-k,k) for _ in range(n)];e=R.uniform(.5,1.);a0=R.uniform(0,6.28)
    return lambda s=1.,z=z,off=0.:parts.spline_wire([(c[0]+s*(r*(1+ph[i])+off)*math.cos(a0+6.2832*i/n),c[1]+s*e*(r*(1+ph[i])+off)*math.sin(a0+6.2832*i/n),z) for i in range(n)])
def face(o,*inn):
    f=BRepBuilderAPI_MakeFace(o)
    for w in inn: f.Add(gx.conv.Wire(w.Reversed()))
    return f.Face()
def ext(f,v): return BRepPrimAPI_MakePrism(f,gp_Vec(*v)).Shape()
def rot(f,ang,x): return BRepPrimAPI_MakeRevol(f,gp_Ax1(gp_Pnt(x,0,0),gp_Dir(0,1,0)),ang).Shape()
def cutbox(s,x,y,z,a,b,c): return BRepAlgoAPI_Cut(s,BRepPrimAPI_MakeBox(gp_Pnt(x,y,z),a,b,c).Shape()).Shape()
def make(k,R):
    r=R.uniform(6,25);h=R.uniform(5,40);o=oval(R,r)
    if k=='ext': return ext(face(o()),(0,0,h))
    if k=='exttilt': return ext(face(o()),(R.uniform(-15,15),R.uniform(-15,15),h))
    if k=='exthollow': return ext(face(o(),o(.6)),(0,0,h))
    if k=='exttaper':
        m=BRepOffsetAPI_ThruSections(True,True,1e-6);m.AddWire(o());m.AddWire(o(R.uniform(.5,.9),h));m.Build();return m.Shape()
    if k=='extcut': return cutbox(ext(face(o()),(0,0,h)),R.uniform(-r,r),R.uniform(-r,r),h*R.uniform(-.5,.7),R.uniform(3,15),R.uniform(3,15),h*R.uniform(.3,1.))
    if k=='extslant':
        s=ext(face(o()),(0,0,h));m=np.array([R.uniform(-.5,.5),R.uniform(-.5,.5),1.]);f=BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(0,0,h*.6),gp_Dir(*m)),-200.,200.,-200.,200.).Face();return BRepAlgoAPI_Cut(s,ext(f,m*300)).Shape()
    if k=='elbow': return rot(face(o()),math.radians(R.choice([20,45,80])),r*R.uniform(1.6,3))
    if k=='elbowhollow': return rot(face(o(),o(.6)),math.radians(R.choice([20,45,80])),r*R.uniform(1.6,3))
    if k=='elbowcut': return cutbox(rot(face(o()),math.radians(70),r*2),R.uniform(-r,r),-r,-r*2,R.uniform(4,20),2*r,4*r)
    if k=='pipe':
        sp=gx.TColgp_HArray1OfPnt(1,4)
        for i,p in enumerate(((0,0,0),(2,R.uniform(-5,5),h),(R.uniform(5,15),0,2*h),(20,5,3*h))): sp.SetValue(i+1,gp_Pnt(*p))
        g=gx.GeomAPI_Interpolate(sp,False,1e-6);g.Perform();return BRepOffsetAPI_MakePipe(BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(g.Curve()).Edge()).Wire(),face(o(.35))).Shape()
    if k=='loft':
        m=BRepOffsetAPI_ThruSections(True,False,1e-6)
        for i,s in enumerate((1,R.uniform(.5,1.2),R.uniform(.5,1.2))): m.AddWire(o(s,i*h/2))
        m.Build();return m.Shape()
    if k=='box': return BRepPrimAPI_MakeBox(r,h,R.uniform(3,20)).Shape()
    if k=='holes':
        s=BRepPrimAPI_MakeBox(gp_Pnt(-40,-30,0),80.,60.,h).Shape()
        for _ in range(4): s=BRepAlgoAPI_Cut(s,ext(face(oval(R,R.uniform(2,8),c=(R.uniform(-25,25),R.uniform(-15,15)))(1.,-1.)),(0,0,h*R.choice([.5,2])))).Shape()
        return s
    if k=='eltube':
        el=gp_Elips(gp_Ax2(gp_Pnt(0,0,0),gp_Dir(0,0,1)),r,r*R.uniform(.3,.9));w=BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(el).Edge()).Wire();return ext(BRepBuilderAPI_MakeFace(w).Face(),(R.choice([0,5]),0,h))
    base={'cyl':lambda:BRepPrimAPI_MakeCylinder(r,h).Shape(),'cone':lambda:BRepPrimAPI_MakeCone(r,R.choice([0.,r*.4]),h).Shape(),'sph':lambda:BRepPrimAPI_MakeSphere(r).Shape(),'tor':lambda:BRepPrimAPI_MakeTorus(r*1.5,r*.4).Shape(),
      'cylpart':lambda:BRepPrimAPI_MakeCylinder(r,h,R.uniform(.5,6)).Shape(),'conepart':lambda:BRepPrimAPI_MakeCone(r,r*.3,h,R.uniform(.5,6)).Shape(),'sphpart':lambda:BRepPrimAPI_MakeSphere(r,R.uniform(-1.4,0),R.uniform(.2,1.4),R.uniform(1,6)).Shape(),'torpart':lambda:BRepPrimAPI_MakeTorus(r*1.5,r*.4,R.uniform(.5,6)).Shape()}
    if k in base: return base[k]()
    if k[-3:]=='cut' and k[:-3] in base:
        s=base[k[:-3]]()
        for _ in range(R.choice([1,2])):
            c=R.choice(['b','c','o']);x,y,z=R.uniform(-r,r)*1.3,R.uniform(-r,r)*1.3,R.uniform(-.2,1)*h
            if c=='b': t=BRepPrimAPI_MakeBox(gp_Ax2(gp_Pnt(x,y,z),gp_Dir(R.gauss(0,1),R.gauss(0,1),R.gauss(0,1))),r*.8,r*.7,h*.6).Shape()
            elif c=='c': t=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x*.4,y*.4,-r*2),gp_Dir(R.uniform(-.4,.4),R.uniform(-.4,.4),1)),r*.3,200.).Shape()
            else: t=ext(face(oval(R,r*.4,c=(x*.5,y*.5))(1.,-r*2)),(0,0,200.))
            s=BRepAlgoAPI_Cut(s,t).Shape()
        return s
    if k=='fillet': return parts.filleted(R.uniform(15,40),R.uniform(15,40),R.uniform(10,20),R.uniform(1,4))
    if k=='filletext':
        s=ext(face(o()),(0,0,h));m=BRepFilletAPI_MakeFillet(s)
        for e in parts.edges(s):
            if BRepAdaptor_Curve(e).GetType().name!='GeomAbs_Line': m.Add(min(r,h)*.08,e)
        return m.Shape()
    if k=='revspl':
        sp=gx.TColgp_HArray1OfPnt(1,4)
        for i in range(4): sp.SetValue(i+1,gp_Pnt(r*R.uniform(.5,1.2),0,i*h/3))
        g=gx.GeomAPI_Interpolate(sp,False,1e-6);g.Perform();a,b=g.Curve().StartPoint(),g.Curve().EndPoint();E=lambda p,q:BRepBuilderAPI_MakeEdge(p,q).Edge()
        w=BRepBuilderAPI_MakeWire(E(gp_Pnt(0,0,a.Z()),a),BRepBuilderAPI_MakeEdge(g.Curve()).Edge(),E(b,gp_Pnt(0,0,b.Z())),E(gp_Pnt(0,0,b.Z()),gp_Pnt(0,0,a.Z()))).Wire()
        return BRepPrimAPI_MakeRevol(BRepBuilderAPI_MakeFace(w).Face(),gp_Ax1(gp_Pnt(0,0,0),gp_Dir(0,0,1)),R.uniform(.5,1.5)).Shape()
    if k=='wavy': return parts.wavy(R.uniform(2,15))
KINDS=['ext','exttilt','exthollow','exttaper','extcut','extslant','elbow','elbowhollow','elbowcut','pipe','loft','holes','eltube','box','cyl','cylcut','cylpart','cone','conecut','conepart','sph','sphcut','sphpart','tor','torcut','torpart','fillet','filletext','revspl','wavy']
def points(s,n,r):
    E=[conv.Edge(e) for e in pt.each(s,TopAbs_EDGE) if not BRep_Tool.Degenerated_s(conv.Edge(e))];V=[conv.Vertex(v) for v in pt.each(s,TopAbs_VERTEX)];A=[BRepAdaptor_Curve(e) for e in E];o=[]
    B=np.array([[p.X(),p.Y(),p.Z()] for p in (BRep_Tool.Pnt_s(v) for v in V)]);lo,hi=B.min(0)-15,B.max(0)+15
    for i in range(n):
        k=i%8
        if k==0: o.append(r.uniform(lo,hi));continue
        if k==1: q=BRep_Tool.Pnt_s(V[r.integers(len(V))])
        elif k<4: a=A[r.integers(len(A))];t=[a.FirstParameter(),a.LastParameter()][r.integers(2)];q=a.Value(t+(a.LastParameter()-a.FirstParameter())*r.uniform(-.05,.05)*(0 if a.IsClosed() else 0))
        else: a=A[r.integers(len(A))];q=a.Value(r.uniform(a.FirstParameter(),a.LastParameter()))
        v=r.normal(size=3);v/=np.linalg.norm(v);o.append(np.array([q.X(),q.Y(),q.Z()])+v*r.uniform(0,5))
    return np.array(o)
def main(seed,per,N,ks):
    names=[]
    for k in ks or KINDS:
        for i in range(per):
            nm='%s_%d_%d'%(k,seed,i);R=random.Random(nm)
            try:
                s=make(k,R);ex=TopExp_Explorer(s,TopAbs_SOLID);S=[]
                while ex.More(): S.append(ex.Current());ex.Next()
                if len(S)!=1 or not BRepCheck_Analyzer(S[0]).IsValid(): print(nm,'skipped',len(S));continue
                s=S[0]
                if i%2:
                    t=gp_Trsf();t.SetRotation(gp_Quaternion(*[R.gauss(0,1) for _ in range(4)]));t.SetTranslationPart(gp_Vec(*[R.uniform(-100,100) for _ in range(3)]));s=BRepBuilderAPI_Transform(s,t,True).Shape()
                b=conv.body(s,nm,pcurves=lambda e,f,t:t=='nurbs')
                # a straight edge that OCCT keeps as a spline of degree 1 is a LINE in most files
                for e in b['edges']:
                    c=e['curve']
                    if c['type']=='nurbs' and c['degree']==1 and len(c['ctrl'])==2 and not c['weights']:
                        a,d=np.array(c['ctrl'][0]),np.array(c['ctrl'][1]);l=np.linalg.norm(d-a);x=(d-a)/l
                        if abs(e['range'][1]-e['range'][0]-l)<1e-12*1: 
                            z=np.cross(x,[1,0,0] if abs(x[0])<.7 else [0,1,0]);z/=np.linalg.norm(z);o=a-e['range'][0]*x;e['curve']=dict(type='line',origin=o.tolist(),axis=z.tolist(),ref_dir=x.tolist())
                conv.dump(b,'fixtures/geo/cad/topo/d/%s.json'%nm);P=points(s,N,np.random.default_rng(seed*7919+i*31+KINDS.index(k)))
                (P*1e-3).astype('<f8').tofile('pts/%s.bin'%nm);np.save('pts/%s.npy'%nm,pt.occ(s,P));BRepTools.Write_s(s,'out/%s.brep'%nm);names.append(nm)
            except Exception as e: print(nm,repr(e)[:130])
    open('out/d_%d.names'%seed,'w').write(' '.join(names));print(len(names),'bodies')
if __name__=='__main__': main(int(sys.argv[1]),int(sys.argv[2]),int(sys.argv[3]),sys.argv[4:])
