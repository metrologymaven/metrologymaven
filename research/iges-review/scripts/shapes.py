import math
from OCP.gp import *
from OCP.BRepPrimAPI import *
from OCP.BRepAlgoAPI import *
from OCP.BRepBuilderAPI import *
from OCP.BRepFilletAPI import *
from OCP.BRepOffsetAPI import *
from OCP.GeomAPI import *
from OCP.TopoDS import *
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import *
from OCP.TopLoc import TopLoc_Location
from OCP.BRep import BRep_Builder, BRep_Tool
from OCP.BRepAdaptor import BRepAdaptor_Surface, BRepAdaptor_Curve
from OCP.GeomAbs import *
from OCP import collections as K
P=gp_Pnt; V=gp_Vec; D=gp_Dir
def ax(x,y,z,dx=0,dy=0,dz=1): return gp_Ax2(P(x,y,z),D(dx,dy,dz))
def box(x,y,z,a,b,c): return BRepPrimAPI_MakeBox(P(x,y,z),float(a),float(b),float(c)).Shape()
def cyl(x,y,z,r,h,d=(0,0,1)): return BRepPrimAPI_MakeCylinder(ax(x,y,z,*d),float(r),float(h)).Shape()
def cone(x,y,z,r1,r2,h,d=(0,0,1)): return BRepPrimAPI_MakeCone(ax(x,y,z,*d),float(r1),float(r2),float(h)).Shape()
def sph(x,y,z,r): return BRepPrimAPI_MakeSphere(P(x,y,z),float(r)).Shape()
def cut(a,*bs):
    for b in bs: a=BRepAlgoAPI_Cut(a,b).Shape()
    return a
def fuse(a,*bs):
    for b in bs: a=BRepAlgoAPI_Fuse(a,b).Shape()
    from OCP.ShapeUpgrade import ShapeUpgrade_UnifySameDomain as U
    u=U(a,True,True,False); u.Build(); return u.Shape()
def common(a,b): return BRepAlgoAPI_Common(a,b).Shape()
def exp(s,t):
    e=TopExp_Explorer(s,t); r=[]
    while e.More():
        c=e.Current()
        if not any(c.IsSame(q) for q in r): r.append(c)
        e.Next()
    return r
def edges(s): return [TopoDS.Edge_s(e) if hasattr(TopoDS,'Edge_s') else TopoDS.Edge(e) for e in exp(s,TopAbs_EDGE)]
def faces(s): return [TopoDS.Face_s(e) if hasattr(TopoDS,'Face_s') else TopoDS.Face(e) for e in exp(s,TopAbs_FACE)]
def fillet(s,r,sel=lambda e:True):
    f=BRepFilletAPI_MakeFillet(s)
    for e in edges(s):
        if sel(e): f.Add(float(r),e)
    f.Build(); return f.Shape()
def chamfer(s,r,sel):
    f=BRepFilletAPI_MakeChamfer(s)
    for e in edges(s):
        if sel(e): f.Add(float(r),e)
    f.Build(); return f.Shape()
def mid(e):
    c=BRepAdaptor_Curve(e); p=c.Value((c.FirstParameter()+c.LastParameter())/2); return p.X(),p.Y(),p.Z()
def isz(e):
    c=BRepAdaptor_Curve(e)
    return c.GetType()==GeomAbs_Line and abs(c.Line().Direction().Z())>.999
def comp(*ss):
    b=BRep_Builder(); c=TopoDS_Compound(); b.MakeCompound(c)
    for s in ss: b.Add(c,s)
    return c
def rot(o,d,deg,t=(0,0,0)):
    a=gp_Trsf(); a.SetRotation(gp_Ax1(P(*o),D(*d)),math.radians(deg)); b=gp_Trsf(); b.SetTranslation(V(*map(float,t))); return b.Multiplied(a)
def loc(s,t): return s.Moved(TopLoc_Location(t))
def copy(s,t): return BRepBuilderAPI_Transform(s,t,True).Shape()
def poly(pts):
    m=BRepBuilderAPI_MakePolygon()
    for p in pts: m.Add(P(*map(float,p)))
    m.Close(); return m.Wire()
def face(w): return BRepBuilderAPI_MakeFace(w,True).Shape()
def prism(s,v): return BRepPrimAPI_MakePrism(s,V(*map(float,v))).Shape()
def revol(s,o,d,deg=360): 
    a=gp_Ax1(P(*map(float,o)),D(*d))
    return BRepPrimAPI_MakeRevol(s,a).Shape() if deg==360 else BRepPrimAPI_MakeRevol(s,a,math.radians(deg)).Shape()
def spl(pts,per=False):
    a=K.HArray1_gp_Pnt(1,len(pts))
    for i,p in enumerate(pts): a.SetValue(i+1,P(*map(float,p)))
    g=GeomAPI_Interpolate(a,per,1e-7); g.Perform(); return g.Curve()
def wire(*es):
    m=BRepBuilderAPI_MakeWire()
    for e in es: m.Add(e)
    return m.Wire()
def E(*a): return BRepBuilderAPI_MakeEdge(*a).Edge()
def loft(ws,solid=True,ruled=False):
    t=BRepOffsetAPI_ThruSections(solid,ruled)
    for w in ws: t.AddWire(w)
    t.Build(); return t.Shape()
def ring(z,f,n=8): return wire(E(spl([(f(i/n*2*math.pi)[0],f(i/n*2*math.pi)[1],z) for i in range(n)],True)))
S={}
def part(f): S[f.__name__]=f; return f
@part
def box_off(): return box(11,-7,3,20,30,40)
@part
def bracket():
    s=fuse(box(0,0,0,60,40,8),box(0,0,0,8,40,50))
    s=fillet(s,6,lambda e: abs(mid(e)[0]-8)<1e-6 and abs(mid(e)[2]-8)<1e-6)
    s=fillet(s,5,lambda e: isz(e) and mid(e)[0]>59)
    return cut(s,cyl(40,12,-1,3.3,20),cyl(40,28,-1,3.3,20),cone(40,12,5,3.3,6.6,3.3),cyl(-1,20,35,5.5,20,(1,0,0)))
@part
def flange():
    s=fuse(cyl(0,0,0,60,12),cyl(0,0,0,30,40)); s=cut(s,cyl(0,0,-1,20,60))
    for i in range(8): s=cut(s,cyl(46*math.cos(i*math.pi/4+.1),46*math.sin(i*math.pi/4+.1),-1,4.5,20))
    s=chamfer(s,1.5,lambda e: abs(mid(e)[2]-40)<1e-6 and math.hypot(*mid(e)[:2])>29)
    return fillet(s,4,lambda e: abs(mid(e)[2]-12)<1e-6 and abs(math.hypot(*mid(e)[:2])-30)<1e-3)
@part
def flange_tilted(): return copy(flange(),rot((1,2,3),(1,2,-1.5),37,(100,-50,20)))
@part
def shaft():
    s=face(poly([(0,0,0),(10,0,0),(10,0,20),(15,0,20),(15,0,45),(13,0,45),(13,0,48),(15,0,48),(15,0,70),(14,0,71),(0,0,71)]))
    s=revol(s,(0,0,0),(0,0,1)); return cut(s,box(12,-2.5,50,10,5,14))
@part
def threads():
    s=box(0,0,0,80,40,25)
    for i,(d,h) in enumerate(((2.5,8),(4.2,12),(6.8,18),(8.5,20))):
        x=12+18*i; s=cut(s,fuse(cyl(x,15,25-h,d/2,h+1),cone(x,15,25-h-d/2*math.tan(math.radians(31)),0,d/2,d/2*math.tan(math.radians(31)))))
    return cut(s,cyl(12,32,-1,2,40),cyl(60,32,13,6,20),cyl(60,32,-1,3,40))
@part
def sheet():
    t=2.;ri=3.;ro=ri+t
    def prof(r,off):
        c=[]
        return c
    # U channel, profile in XZ, extruded along Y
    def arc(cx,cz,r,a0,a1): 
        p=lambda a:P(cx+r*math.cos(a),0,cz+r*math.sin(a)); 
        from OCP.GC import GC_MakeArcOfCircle
        return E(GC_MakeArcOfCircle(p(a0),p((a0+a1)/2),p(a1)).Value())
    L=lambda a,b:E(P(a[0],0,a[1]),P(b[0],0,b[1]))
    pi=math.pi; W=60.;H=30.
    es=[L((ro,0),(W-ro,0)),arc(W-ro,ro,ro,-pi/2,0),L((W,ro),(W,H)),L((W,H),(W-t,H)),L((W-t,H),(W-t,ro)),arc(W-ro,ro,ri,0,-pi/2),L((W-ro,t),(ro,t)),arc(ro,ro,ri,-pi/2,-pi),L((t,ro),(t,H)),L((t,H),(0,H)),L((0,H),(0,ro)),arc(ro,ro,ro,pi,1.5*pi)]
    s=prism(face(wire(*es)),(0,100,0))
    s=cut(s,cyl(30,20,-1,4,10),cyl(-1,50,18,5,10,(1,0,0)),cyl(50,70,18,3,20,(1,0,0)),box(15,60,-1,30,12,5))
    return cut(s, cyl(4,85,-1,2.5,8)) # hole across a bend
@part
def loft_smooth(): return loft([ring(0,lambda a:(30*math.cos(a),20*math.sin(a))),ring(25,lambda a:(22*math.cos(a)+4,24*math.sin(a))),ring(60,lambda a:(12*math.cos(a)+8,9*math.sin(a)-3))])
@part
def loft_twist():
    sq=lambda z,r,a:poly([(r*math.cos(a+i*math.pi/2),r*math.sin(a+i*math.pi/2),z) for i in range(4)])
    return loft([sq(0,30,0),sq(30,25,.3),sq(60,20,.7)])
@part
def loft_ruled(): return loft([poly([(0,0,0),(40,0,0),(40,30,0),(0,30,0)]),poly([(5,8,25),(30,5,25),(33,26,25),(7,22,25)])],True,True)
@part
def rounded(): return fillet(box(5,5,5,40,30,20),4)
@part
def rounded_pocket():
    s=cut(box(0,0,0,80,60,20),fillet(box(10,10,8,60,40,30),6,isz))
    return fillet(s,2,lambda e: abs(mid(e)[2]-8)<1e-6)
@part
def cavity_box(): return cut(box(0,0,0,50,40,30),box(10,8,6,20,15,12))
@part
def cavity_two(): return cut(box(0,0,0,80,40,30),sph(20,20,15,9),cyl(60,20,5,8,18))
@part
def tank(): 
    o=fuse(cyl(0,0,0,30,60),sph(0,0,60,30)); i=fuse(cyl(0,0,3,27,57),sph(0,0,60,27)); return cut(o,i)
@part
def ellipse():
    return prism(face(wire(E(gp_Elips(ax(3,4,0),20.,11.)))),(0,0,15))
@part
def spline_prism():
    w=wire(E(spl([(0,0,0),(20,-5,0),(40,8,0),(35,30,0),(10,25,0)],True))); return cut(prism(face(w),(3,2,18)),cyl(20,12,-5,5,40))
@part
def sweep():
    path=wire(E(spl([(0,0,0),(0,10,40),(30,20,70),(80,20,80)])))
    from OCP.GeomAPI import GeomAPI_ProjectPointOnCurve
    c=spl([(0,0,0),(0,10,40),(30,20,70),(80,20,80)]); p=P(); v=V(); c.D1(0.,p,v)
    pr=face(wire(E(gp_Circ(gp_Ax2(p,gp_Dir(v)),6.))))
    return BRepOffsetAPI_MakePipe(path,pr).Shape()
@part
def elbow():
    a=revol(face(wire(E(gp_Circ(ax(40,0,0,0,1,0),10.)))),(0,0,0),(0,0,1),90)
    b=revol(face(wire(E(gp_Circ(ax(40,0,0,0,1,0),8.)))),(0,0,0),(0,0,1),90); return cut(a,b)
@part
def oring(): return BRepPrimAPI_MakeTorus(ax(3,2,1,0,1,1),25.,3.).Shape()
@part
def torus_cut(): return cut(BRepPrimAPI_MakeTorus(ax(0,0,0),25.,8.).Shape(),box(-50,-50,2,100,100,30))
@part
def torus_groove(): return cut(cyl(0,0,0,30,20),BRepPrimAPI_MakeTorus(ax(0,0,10),30.,3.).Shape())
@part
def sphere(): return sph(5,-6,7,12)
@part
def hemi(): return cut(sph(0,0,0,20),box(-30,-30,-30,60,60,30))
@part
def ball_drilled(): return cut(sph(0,0,0,20),cyl(0,0,-30,5,60),cyl(-30,3,2,4,60,(1,0,0)))
@part
def ball_flat_side(): return cut(sph(0,0,0,20),box(12,-30,-30,30,60,60),box(-30,-30,-40,60,60,25))
@part
def cone_apex(): return cone(2,3,4,15,0,30,(1,1,0))
@part
def cone_cut(): return cut(cone(0,0,0,20,8,40),box(5,-30,20,40,60,50),cyl(-30,0,12,3,60,(1,0,0)))
@part
def cross_drill(): return cut(cyl(0,0,0,20,80),cyl(-30,0,30,8,60,(1,0,0)),cyl(0,-30,55,20*.6,60,(0,1,0)),cyl(0,0,-1,6,100))
@part
def cross_equal(): return cut(cyl(0,0,0,20,80),cyl(-30,0,40,12,30,(1,0,0)),cyl(0,0,-1,12,100))
@part
def pipe_tee(): return cut(fuse(cyl(0,0,0,20,80),cyl(0,0,40,15,50,(1,0,0))),cyl(0,0,-1,17,100),cyl(0,0,40,12,60,(1,0,0)))
@part
def varfillet():
    s=box(0,0,0,50,30,20); f=BRepFilletAPI_MakeFillet(s)
    for e in edges(s):
        m=mid(e)
        if abs(m[2]-20)<1e-6 and abs(m[1])<1e-6: f.Add(2.,7.,e)
    return f.Shape()
@part
def draft_pocket():
    return cut(box(0,0,0,70,50,25),loft([poly([(12,10,6),(58,10,6),(58,40,6),(12,40,6)]),poly([(8,6,30),(62,6,30),(62,44,30),(8,44,30)])],True,True))
@part
def revol_spline():
    c=E(spl([(20,0,0),(26,0,15),(18,0,35),(24,0,50)])); 
    w=wire(E(P(0,0,0),P(20,0,0)),c,E(P(24,0,50),P(0,0,50)),E(P(0,0,50),P(0,0,0))); return revol(face(w),(0,0,0),(0,0,1))
@part
def revol_part(): 
    c=E(spl([(20,0,0),(26,0,15),(18,0,35),(24,0,50)])); 
    w=wire(E(P(10,0,0),P(20,0,0)),c,E(P(24,0,50),P(10,0,50)),E(P(10,0,50),P(10,0,0))); return revol(face(w),(0,0,0),(0,0,1),200)
@part
def offset_shell():
    s=loft_smooth(); l=K.List_TopoDS_Shape()
    for f in faces(s):
        a=BRepAdaptor_Surface(f)
        if a.GetType()==GeomAbs_Plane and abs(a.Plane().Location().Z()-60)<1e-6: l.Append(f)
    m=BRepOffsetAPI_MakeThickSolid(); m.MakeThickSolidByJoin(s,l,-2.,1e-4); m.Build(); return m.Shape()
@part
def perf():
    # many holes by a face with inner wires
    f=BRepBuilderAPI_MakeFace(poly([(0,0,0),(210,0,0),(210,110,0),(0,110,0)]),True)
    for i in range(20):
        for j in range(10):
            w=wire(E(gp_Circ(ax(10+10*i,10+10*j,0),3.))); w.Reverse(); f.Add(w)
    return prism(f.Face(),(0,0,3))
@part
def gear():
    pts=[]
    for i in range(40):
        a=2*math.pi*i/40
        for r,d in ((36,0),(40,.04),(40,.08),(36,.12)): pts.append((r*math.cos(a+d),r*math.sin(a+d),0))
    return cut(prism(face(poly(pts)),(0,0,14)),cyl(0,0,-1,10,20),box(8,-3,-1,6,6,20))
@part
def helix_blade():
    return copy(loft([ring(z,lambda a,z=z:(20*math.cos(a)*math.cos(z/40)-3*math.sin(a)*math.sin(z/40),20*math.cos(a)*math.sin(z/40)+3*math.sin(a)*math.cos(z/40)),12) for z in (0,20,40,60)]),rot((0,0,0),(1,0,1),40))
@part
def big(): return cut(box(1000,2000,-500,3200,1500,800),cyl(2000,2500,-600,150,2000),cyl(3500,2700,-600,40,2000))
@part
def tiny(): return cut(box(0,0,0,.8,.5,.3),cyl(.4,.25,-1,.1,3))
# assemblies
asym=lambda:cut(fuse(box(0,0,0,30,20,6),box(0,0,0,6,20,18)),cyl(22,6,-1,3,20))
MIR=gp_Trsf(); MIR.SetMirror(gp_Ax2(P(-5,0,0),D(1,0,0)))
@part
def asm_moved(): return comp(asym(),loc(asym(),rot((0,0,0),(0,0,1),90,(100,0,0))),loc(asym(),rot((3,2,1),(1,1,1),50,(-80,40,20))))
@part
def asm_mirror_loc(): return comp(asym(),loc(asym(),MIR)) 
@part
def asm_mirror_copy(): return comp(asym(),copy(asym(),MIR))
@part
def asm_nested():
    a=asm_moved(); return comp(loc(a,rot((0,0,0),(0,1,0),30,(0,0,200))),a,loc(flange(),rot((0,0,0),(1,0,0),90,(0,300,0))))
@part
def mirror_only(): return copy(bracket(),MIR)
@part
def scaled():
    t=gp_Trsf(); t.SetScale(P(1,1,1),2.5); return copy(bracket(),t)
@part
def asm_ball_in_housing(): return comp(cut(box(0,0,0,50,50,50),sph(25,25,25,20)),sph(25,25,25,8))
@part
def asm_block_in_housing(): return comp(cut(box(0,0,0,50,50,50),box(10,10,10,30,30,30)),box(20,21,22,5,6,7))
@part
def asm_touch(): return comp(box(0,0,0,20,20,20),box(20,0,0,30,20,20))
@part
def asm_touch_part(): return comp(box(0,0,0,40,40,10),box(10,10,10,15,15,12))
@part
def asm_shaft_in_hole(): return comp(cut(box(0,0,0,40,40,20),cyl(20,20,-1,8,40)),cyl(20,20,-10,8,50))
@part
def asm_bolts():
    b=fuse(cyl(0,0,0,4,30),cyl(0,0,-5,7,5)); f=flange()
    return comp(f,*[loc(b,rot((0,0,0),(0,0,1),0,(46*math.cos(i*math.pi/4+.1),46*math.sin(i*math.pi/4+.1),-3))) for i in range(8)])
@part
def open_sheet(): return faces(loft_smooth())[0]
