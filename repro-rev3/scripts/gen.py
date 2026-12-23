import math,random,sys,os,json,time
sys.path.insert(0,'/tmp/claude-0/s/699945724106/scratchpad/irev/research/iges-review/scripts')
from OCP.BRepBndLib import BRepBndLib
from OCP.Bnd import Bnd_Box
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps
from OCP.Geom import Geom_TrimmedCurve
from OCP.GeomConvert import GeomConvert
from OCP.IGESControl import IGESControl_Writer
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TopExp import TopExp
from OCP.TopTools import TopTools_IndexedMapOfShape
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.Interface import Interface_Static
src=open('/tmp/claude-0/s/699945724106/scratchpad/irev/research/iges-review/scripts/shapes.py').read().split('S={}')[0]
src=src.replace('from OCP import collections as K','from OCP.TColgp import TColgp_HArray1OfPnt').replace('K.HArray1_gp_Pnt','TColgp_HArray1OfPnt')
from OCP.TopoDS import TopoDS
exec(src)
from OCP.TopoDS import TopoDS,TopoDS_Compound
from OCP.gp import *
def each(shape,kind):
    e=TopExp_Explorer(shape,kind)
    while e.More():
        yield e.Current(); e.Next()
def uniq(shape,kind):
    m=TopTools_IndexedMapOfShape(); TopExp.MapShapes_s(shape,kind,m)
    return [m.FindKey(i) for i in range(1,m.Extent()+1)]
def vol(s):
    g=GProp_GProps(); BRepGProp.VolumeProperties_s(s,g,1e-6) if False else BRepGProp.VolumeProperties_s(s,g); return g.Mass()
def moved(shape,d,seed=1,frac=1.0,verts=False,mode='bump'):
    shape=BRepBuilderAPI_Copy(shape,True,False).Shape()
    random.seed(seed); b=BRep_Builder()
    rv=lambda s:(lambda v:[c/math.hypot(*v)*s for c in v])([random.gauss(0,1) for _ in range(3)])
    vm=[]
    if verts:
        for v in uniq(shape,TopAbs_VERTEX):
            v=TopoDS.Vertex_s(v); vm.append((v,rv(d*random.random())))
    off=lambda v: next((o for w,o in vm if w.IsSame(v)),[0,0,0])
    for e in uniq(shape,TopAbs_EDGE):
        e=TopoDS.Edge_s(e)
        if BRep_Tool.Degenerated_s(e): continue
        hit=random.random()<frac
        if not hit and not verts: continue
        a=BRepAdaptor_Curve(e); f,g=a.FirstParameter(),a.LastParameter()
        c=GeomConvert.CurveToBSplineCurve_s(Geom_TrimmedCurve(BRep_Tool.Curve_s(e,f,g),f,g))
        if c.IsPeriodic(): c.SetNotPeriodic()
        while c.NbPoles()<6:
            if c.Degree()<5: c.IncreaseDegree(c.Degree()+1)
            else: c.InsertKnot((c.FirstParameter()+c.LastParameter())/2)
        n=c.NbPoles(); v=rv(d) if hit else [0,0,0]
        fe=TopoDS.Edge_s(e.Oriented(TopAbs_FORWARD))
        A=off(TopExp.FirstVertex_s(fe)); B=off(TopExp.LastVertex_s(fe))
        for k in range(1,n+1):
            x=(k-1)/(n-1); q=c.Pole(k); w=math.sin(math.pi*x) if 1<k<n else 0
            if mode=='wiggle': w*=math.cos(5*math.pi*x)
            c.SetPole(k,P(*[p+v[i]*w+A[i]*(1-x)+B[i]*x for i,p in enumerate((q.X(),q.Y(),q.Z()))]))
        b.UpdateEdge(e,c,TopLoc_Location(),max(2*d,1e-7)); b.Range(e,f,g,False)
        for x in each(e,TopAbs_VERTEX): b.UpdateVertex(TopoDS.Vertex_s(x),max(2*d,1e-7))
    for v,o in vm:
        p=BRep_Tool.Pnt_s(v); b.UpdateVertex(v,P(p.X()+o[0],p.Y()+o[1],p.Z()+o[2]),max(2*d,1e-7))
    return shape
def skins(shape):
    a,w,b=TopoDS_Compound(),TopoDS_Compound(),BRep_Builder(); b.MakeCompound(a); b.MakeCompound(w)
    for f in uniq(shape,TopAbs_FACE): b.Add(a,f)
    for e in uniq(shape,TopAbs_EDGE):
        if not BRep_Tool.Degenerated_s(TopoDS.Edge_s(e)): b.Add(w,e)
    return a,w
def dist(s,q):
    d=BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(P(*q)).Vertex(),s); p=d.PointOnShape2(1); return d.Value(),(p.X(),p.Y(),p.Z())
def points(shape,n=120,seed=3):
    r=random.Random(seed); a,w=skins(shape); BRepMesh_IncrementalMesh(shape,0.2,False,0.4); out=[]
    fs=uniq(shape,TopAbs_FACE); per=max(3,n//len(fs))
    cl=BRepClass3d_SolidClassifier(shape)
    for f in fs:
        f=TopoDS.Face_s(f); t=BRep_Tool.Triangulation_s(f,TopLoc_Location()); s=BRepAdaptor_Surface(f)
        if t is None: continue
        for _ in range(per):
            k=r.randrange(1,t.NbTriangles()+1); uv=[t.UVNode(j) for j in t.Triangle(k).Get()]
            x=sorted([r.random(),r.random()]); b=[x[0],x[1]-x[0],1-x[1]]
            p,du,dv=P(),V(),V(); s.D1(sum(c*q.X() for c,q in zip(b,uv)),sum(c*q.Y() for c,q in zip(b,uv)),p,du,dv)
            m=du.Crossed(dv)
            if m.Magnitude()<1e-9: continue
            m.Normalize(); h=r.choice([-1,1])*r.choice([.03,.1,.1,.3,1,3])
            q=[round(c+h*e,9) for c,e in zip((p.X(),p.Y(),p.Z()),(m.X(),m.Y(),m.Z()))]
            cl.Perform(P(*q),1e-7); st=cl.State()
            if st not in (TopAbs_IN,TopAbs_OUT): continue
            d,foot=dist(a,q)
            if d<1e-3: continue
            out.append((*q,-d if st==TopAbs_IN else d,dist(w,q)[0],dist(w,foot)[0]))
    return out
# ---------- shapes
def blade(z0=0,h=24,chord=20,thick=1.6,turn=.25,n=5,m=24,cam=.08):
    t=BRepOffsetAPI_ThruSections(True,False,1e-6); t.CheckCompatibility(False)
    for k in range(n):
        c,a,th=chord*(1-.1*k),turn*k,thick*(1-.12*k); p=[]
        for i in range(m):
            s=2*math.pi*i/m; x=c*.5*math.cos(s); y=th*math.sin(s)*(1+.35*math.cos(s))+cam*c*math.sin(s/2)**2
            p.append((x*math.cos(a)-y*math.sin(a),x*math.sin(a)+y*math.cos(a),z0+h*k/(n-1)))
        t.AddWire(wire(E(spl(p,True))))
    t.Build(); return t.Shape()
def impeller(nb=3,th=.9):
    prof=wire(E(P(0,0,0),P(14,0,0)),E(P(14,0,0),P(14,0,2)),E(spl([(14,0,2),(9,0,4),(6,0,9),(5,0,15)])),E(P(5,0,15),P(0,0,15)),E(P(0,0,15),P(0,0,0)))
    hub=BRepPrimAPI_MakeRevol(face(prof),gp_Ax1(P(0,0,0),D(0,0,1))).Shape()
    s=hub
    for i in range(nb):
        b=blade(0,12,9,th,.2,4,16,.1)
        b=copy(b,rot((0,0,0),(0,1,0),90,(3,0,6.5)))
        b=common(b,cyl(0,0,0,13,14))
        s=BRepAlgoAPI_Fuse(s,copy(b,rot((0,0,0),(0,0,1),360*i/nb))).Shape()
    return cut(s,cyl(0,0,-1,2,30))
def slots():
    s=box(0,0,0,40,30,6)
    for i,w in enumerate((.3,.6,1.2,3)):
        s=cut(s,box(5+8*i,6,-1,w,18,10),cyl(5+8*i+w/2,6,-1,w/2,10),cyl(5+8*i+w/2,24,-1,w/2,10))
    from OCP.ShapeUpgrade import ShapeUpgrade_UnifySameDomain as U
    u=U(s,True,True,False); u.Build(); return u.Shape()
def wavy(t=3,n=6):
    ts=BRepOffsetAPI_ThruSections(True,False,1e-6)
    for k in range(n):
        top=[(float(x),8.*k,2*math.sin(x/6+k)) for x in range(0,41,5)]; low=[(x,y,z-t) for x,y,z in top]
        ts.AddWire(wire(E(spl(top)),E(P(*top[-1]),P(*low[-1])),E(spl(low)),E(P(*top[0]),P(*low[0]))))
    ts.Build(); return ts.Shape()
def tube(z0=0,R=10,k=1.,h=30):
    ts=BRepOffsetAPI_ThruSections(True,False,1e-6); ts.CheckCompatibility(False)
    for i in range(5):
        r=(R+2*math.sin(i))*k; ts.AddWire(ring(z0+h*i/4,lambda a:(r*math.cos(a)*(1+.1*math.cos(3*a)),r*math.sin(a)),12))
    ts.Build(); return ts.Shape()
from OCP.GeomAbs import GeomAbs_CurveType
GeomAbs_Line=GeomAbs_CurveType.GeomAbs_Line
allc=lambda e:BRepAdaptor_Curve(e).GetType()==GeomAbs_CurveType.GeomAbs_Circle
SH=dict(
 impeller=lambda:impeller(), impeller_thin=lambda:impeller(2,.35),
 slots=slots,
 thinbox=lambda:cut(box(0,0,0,20,15,10),box(.25,.25,.25,19.5,14.5,20)),
 thintube=lambda:cut(cyl(0,0,0,8,20),cyl(0,0,-1,7.75,30),cyl(0,0,10,2,20,(1,0,0))),
 rounds=lambda:fillet(box(0,0,0,20,15,8),.2),
 rounds2=lambda:cut(fillet(box(0,0,0,20,15,8),1.),cyl(10,7,-1,3,20)),
 cone=lambda:cut(cone(0,0,0,10,4,15),cyl(0,0,8,2,20,(1,0,0)),box(-20,5,-1,40,20,30)),
 conetip=lambda:cut(cone(0,0,0,10,0,15),cyl(0,0,4,1.5,20,(1,0,0))),
 ball=lambda:cut(sph(0,0,0,10),cyl(0,0,-20,3,40),box(4,-20,-20,20,40,40)),
 ballbox=lambda:common(sph(0,0,0,10),box(-8,-7,-6,16,14,12)),
 torus=lambda:cut(BRepPrimAPI_MakeTorus(12.,4.).Shape(),box(-30,-30,2,60,60,20),cyl(12,0,-20,1.5,40)),
 torq=lambda:cut(BRepPrimAPI_MakeTorus(12.,4.,2.5).Shape(),cyl(12*math.cos(1),12*math.sin(1),-20,1.5,40)),
 boss=lambda:fillet(fuse(box(-20,-20,0,40,40,8),cyl(0,0,8,8,12)),1.5,lambda e:allc(e)),
 tube=lambda:cut(tube(),cyl(0,0,15,3,40,(1,.3,0))),
 tubeshell=lambda:cut(tube(),tube(-1,10,.9,32)),
 blade=lambda:blade(), blade_thin=lambda:blade(0,24,14,.35,.2),
 blade_drill=lambda:cut(blade(0,24,20,2.4,.15),cyl(0,0,-1,.8,40)),
 wavydrill=lambda:cut(wavy(),cyl(20,20,-20,4,40),cyl(8,12,-20,1,40),box(28,25,-9,20,20,20)),
 wavythin=lambda:cut(wavy(.3),cyl(20,20,-20,4,40)),
 wavyfil=lambda:fillet(cut(wavy(4),cyl(20,20,-20,5,40)),.6,lambda e:abs(math.hypot(mid(e)[0]-20,mid(e)[1]-20)-5)<.1 and mid(e)[2]>-1.5),
 void_ball=lambda:cut(box(-15,-15,-15,30,30,30),common(sph(0,0,0,10),box(-8,-20,-20,16,40,40))),
 void_tube=lambda:cut(box(-20,-20,-5,40,40,45),tube()),
 two=lambda:comp(cut(box(0,0,0,20,20,5),cyl(10,10,-1,4,10)),copy(blade(),rot((0,0,0),(0,0,1),20,(50,10,0)))),
 crossdrill=lambda:cut(cyl(0,0,0,10,40),cyl(-20,0,20,4,40,(1,0,0)),cyl(0,-20,20,2,40,(0,1,0))),
 fused=lambda:fuse(cyl(0,0,0,10,40),cyl(0,0,20,6,30,(1,.2,.1))),
 flat_ell=lambda:prism(face(wire(BRepBuilderAPI_MakeEdge(gp_Elips(ax(0,0,0),12.,5.)).Edge())),(2,3,20)),
)
def mir(s):
    t=gp_Trsf(); t.SetMirror(gp_Ax2(P(3,1,2),D(1,.3,.2))); return copy(s,t)
def tilt(s): return copy(s,rot((1,2,3),(1,2,-1.5),37,(150,-80,20)))
def write(s,path,kind,inch=False):
    if inch and kind=='stp':
        t=gp_Trsf(); t.SetScale(P(0,0,0),1/25.4); s=copy(s,t)
    if kind=='stp':
        Interface_Static.SetCVal_s('write.step.unit','INCH' if inch else 'MM')
        w=STEPControl_Writer(); w.Transfer(s,STEPControl_AsIs); w.Write(path+'.stp'); return path+'.stp'
    w=IGESControl_Writer('IN' if inch else 'MM',1 if kind=='brep' else 0); w.AddShape(s); w.ComputeModel(); w.Write(path+'.igs'); return path+'.igs'
def base(name,O,tr=''):
    s=SH[name]()
    if tr=='mir': s=mir(s)
    if tr=='tilt': s=tilt(s)
    ok=BRepCheck_Analyzer(s).IsValid(); v=vol(s)
    pts=points(s); pf=f'{O}/{name}{tr}.pts'
    with open(pf,'w') as f:
        for p in pts: f.write(' '.join(f'{x!r}' for x in p)+'\n')
    b=Bnd_Box(); BRepBndLib.AddOptimal_s(s,b,False,False); lo,hi=b.CornerMin(),b.CornerMax()
    T=dict(ok=ok,vol=v,faces=len(uniq(s,TopAbs_FACE)),solids=len(uniq(s,TopAbs_SOLID)),shells=len(uniq(s,TopAbs_SHELL)),lo=[lo.X(),lo.Y(),lo.Z()],hi=[hi.X(),hi.Y(),hi.Z()],n=len(pts),pts=pf)
    return s,T
