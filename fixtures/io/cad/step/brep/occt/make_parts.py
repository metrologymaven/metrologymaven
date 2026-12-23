#!/usr/bin/env python3
"""Reference parts for IO.CAD.STEP.BREP, written by an independent program (Metrology Maven, CC-BY-4.0).

Needs OCCT through its Python binding, as a tool only: nothing of it is linked or copied here.
  python3 -m venv /tmp/occ && /tmp/occ/bin/pip install "cadquery-ocp==7.9.3.1.1"
  /tmp/occ/bin/python make_parts.py OUTDIR

Writes one STEP file per part and `reference.json` with what the program says about it.
"""
import sys, json, math, os, re
from OCP.gp import *
from OCP.BRepPrimAPI import *
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse, BRepAlgoAPI_Common
from OCP.BRepFilletAPI import BRepFilletAPI_MakeFillet, BRepFilletAPI_MakeChamfer
from OCP.BRepBuilderAPI import *
from OCP.BRepOffsetAPI import BRepOffsetAPI_ThruSections, BRepOffsetAPI_MakePipe, BRepOffsetAPI_MakeThickSolid
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps
from OCP.Bnd import Bnd_Box
from OCP.BRepBndLib import BRepBndLib
from OCP.TopExp import TopExp_Explorer, TopExp
from OCP.TopTools import TopTools_IndexedMapOfShape
from OCP.TopAbs import *
from OCP.TopoDS import TopoDS, TopoDS_Compound
from OCP.BRep import BRep_Builder, BRep_Tool
from OCP.STEPControl import STEPControl_Writer, STEPControl_AsIs, STEPControl_ShellBasedSurfaceModel
from OCP.Interface import Interface_Static
from OCP.Geom import *
from OCP.GeomAPI import *
from OCP.TColgp import *
from OCP.TColStd import *
from OCP.IFSelect import IFSelect_RetDone

out = sys.argv[1]; os.makedirs(out, exist_ok=True)
P=lambda x,y,z: gp_Pnt(x,y,z)
ax=lambda p=(0,0,0),d=(0,0,1): gp_Ax2(P(*p),gp_Dir(*d))
box=lambda *a:BRepPrimAPI_MakeBox(*a).Shape()
def boxat(p,a,b,c): return BRepPrimAPI_MakeBox(P(*p),a,b,c).Shape()
cyl=lambda r,h,p=(0,0,0),d=(0,0,1):BRepPrimAPI_MakeCylinder(ax(p,d),r,h).Shape()
cut=lambda a,b:BRepAlgoAPI_Cut(a,b).Shape()
fuse=lambda a,b:BRepAlgoAPI_Fuse(a,b).Shape()
def edges(s):
    e=TopExp_Explorer(s,TopAbs_EDGE); m=TopTools_IndexedMapOfShape(); TopExp.MapShapes_s(s,TopAbs_EDGE,m)
    return [TopoDS.Edge_s(m.FindKey(i)) for i in range(1,m.Extent()+1)]
def fillet(s,r,idx=None):
    f=BRepFilletAPI_MakeFillet(s)
    for i,e in enumerate(edges(s)):
        if idx is None or i in idx: f.Add(r,e)
    return f.Shape()
def wire(pts,close=True):
    w=BRepBuilderAPI_MakePolygon()
    for p in pts: w.Add(P(*p))
    if close: w.Close()
    return w.Wire()
def circ(r,z,c=(0,0)):
    return BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(gp_Circ(ax((c[0],c[1],z)),r)).Edge()).Wire()
def loft(ws,solid=True,ruled=False):
    t=BRepOffsetAPI_ThruSections(solid,ruled)
    for w in ws: t.AddWire(w)
    t.Build(); return t.Shape()
def bsurf(rational=False):
    a=TColgp_Array2OfPnt(1,5,1,5); w=TColStd_Array2OfReal(1,5,1,5)
    for i in range(5):
        for j in range(5):
            a.SetValue(i+1,j+1,P(10*i,10*j,4*math.sin(i*0.9)*math.cos(j*0.7)))
            w.SetValue(i+1,j+1,1+0.4*((i*j)%3))
    k=TColStd_Array1OfReal(1,3); m=TColStd_Array1OfInteger(1,3)
    for i,(x,y) in enumerate([(0,4),(0.5,1),(1,4)]): k.SetValue(i+1,x); m.SetValue(i+1,y)
    return Geom_BSplineSurface(a,w,k,k,m,m,3,3) if rational else Geom_BSplineSurface(a,k,k,m,m,3,3)
def bface(r=False): return BRepBuilderAPI_MakeFace(bsurf(r),1e-7).Face()
def prism(f,z): return BRepPrimAPI_MakePrism(f,gp_Vec(0,0,z)).Shape()
def revolve_spline(ang=None):
    a=TColgp_Array1OfPnt(1,5)
    for i,(x,z) in enumerate([(10,0),(14,8),(8,16),(12,24),(9,30)]): a.SetValue(i+1,P(x,0,z))
    c=GeomAPI_PointsToBSpline(a).Curve()
    e=BRepBuilderAPI_MakeEdge(c).Edge()
    w=BRepBuilderAPI_MakeWire(e,BRepBuilderAPI_MakeEdge(P(9,0,30),P(0,0,30)).Edge(),BRepBuilderAPI_MakeEdge(P(0,0,30),P(0,0,0)).Edge(),BRepBuilderAPI_MakeEdge(P(0,0,0),P(10,0,0)).Edge()).Wire()
    f=BRepBuilderAPI_MakeFace(w).Face()
    A=gp_Ax1(P(0,0,0),gp_Dir(0,0,1))
    return (BRepPrimAPI_MakeRevol(f,A) if ang is None else BRepPrimAPI_MakeRevol(f,A,ang)).Shape()
def plate():
    s=box(120,80,12)
    for x,y,r in [(15,15,4),(105,15,4),(15,65,4),(105,65,4),(60,40,16)]: s=cut(s,cyl(r,12,(x,y,0)))
    s=cut(s,cyl(24,4,(60,40,8)))
    return s
def bracket():
    s=fuse(box(60,40,8),boxat((0,0,0),8,40,50)); s=cut(s,cyl(6,8,(40,20,0))); s=cut(s,cyl(9,8,(0,20,32),(1,0,0)))
    return s
def pipe():
    c=GC=GeomAPI_PointsToBSpline
    a=TColgp_Array1OfPnt(1,4)
    for i,p in enumerate([(0,0,0),(0,5,20),(10,10,40),(30,10,50)]): a.SetValue(i+1,P(*p))
    crv=GeomAPI_PointsToBSpline(a).Curve()
    p0=gp_Pnt(); v=gp_Vec(); crv.D1(crv.FirstParameter(),p0,v)
    prof=BRepBuilderAPI_MakeFace(BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(gp_Circ(gp_Ax2(p0,gp_Dir(v)),4)).Edge()).Wire()).Face()
    sp=BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(crv).Edge()).Wire()
    return BRepOffsetAPI_MakePipe(sp,prof).Shape()
def compound(*s):
    c=TopoDS_Compound(); b=BRep_Builder(); b.MakeCompound(c)
    for x in s: b.Add(c,x)
    return c
def move(s,x,y,z,axis=None,ang=0):
    t=gp_Trsf(); t.SetTranslation(gp_Vec(x,y,z))
    if axis: r=gp_Trsf(); r.SetRotation(gp_Ax1(P(0,0,0),gp_Dir(*axis)),ang); t=t.Multiplied(r)
    return BRepBuilderAPI_Transform(s,t,True).Shape()
sph=lambda r,*a:BRepPrimAPI_MakeSphere(r,*a).Shape()
parts={
 'box':lambda:box(10,20,30),
 'cylinder':lambda:cyl(10,25),
 'cylinder_half':lambda:BRepPrimAPI_MakeCylinder(10,25,math.pi).Shape(),
 'cone_frustum':lambda:BRepPrimAPI_MakeCone(10,4,20).Shape(),
 'cone_apex':lambda:BRepPrimAPI_MakeCone(10,0,20).Shape(),
 'cone_down':lambda:BRepPrimAPI_MakeCone(0,10,20).Shape(),
 'cone_side_cut':lambda:cut(BRepPrimAPI_MakeCone(10,4,20).Shape(),boxat((5,-20,-1),30,40,40)),
 'cylinder_oblique':lambda:cut(cyl(10,40),move(boxat((-50,-50,0),100,100,50),0,0,25,(1,0,0),0.5)),
 'sphere':lambda:sph(12),
 'sphere_zone':lambda:sph(12,-0.5,0.8),
 'sphere_octant':lambda:sph(12,0,math.pi/2,math.pi/2),
 'sphere_tilted':lambda:move(sph(12),5,6,7,(1,1,0.3),0.7),
 'torus':lambda:BRepPrimAPI_MakeTorus(20,5).Shape(),
 'torus_part':lambda:BRepPrimAPI_MakeTorus(20,5,math.pi*0.75).Shape(),
 'torus_cut':lambda:cut(BRepPrimAPI_MakeTorus(20,5).Shape(),boxat((0,-40,-40),80,80,80)),
 'fillet_box':lambda:fillet(box(40,30,20),3),
 'fillet_one':lambda:fillet(box(40,30,20),3,[0,3]),
 'plate':plate,'plate_fillet':lambda:fillet(plate(),1.0,[0,1,2,3]),'bracket':bracket,
 'cross_drill':lambda:cut(cyl(20,60),cyl(8,60,(-30,0,30),(1,0,0))),
 'cross_drill_eq':lambda:cut(cyl(20,60),cyl(15,60,(-30,0,30),(1,0.2,0.1))),
 'sphere_box':lambda:cut(box(30,30,30),move(sph(12),30,30,30)),
 'sphere_drill':lambda:cut(sph(20),cyl(6,60,(0,0,-30))),
 'sphere_drill_side':lambda:cut(sph(20),cyl(6,60,(-30,0,0),(1,0,0))),
 'hollow':lambda:cut(box(40,40,40),boxat((10,10,10),20,20,20)),
 'hollow_sphere':lambda:cut(sph(20),sph(10)),
 'loft':lambda:loft([circ(10,0),circ(6,15),circ(12,30,(4,0))]),
 'loft_ruled':lambda:loft([wire([(0,0,0),(20,0,0),(20,20,0),(0,20,0)]),wire([(5,5,20),(15,5,20),(18,18,20),(5,15,20)])],True,True),
 'revolve':revolve_spline,'revolve_part':lambda:revolve_spline(2.0),
 'bspline_prism':lambda:prism(bface(),-15),'bspline_rational_prism':lambda:prism(bface(True),-15),
 'pipe':pipe,
 'two_solids':lambda:compound(box(10,10,10),move(cyl(5,10),30,0,0)),
 'open_face':lambda:bface(),
 'ellipse_prism':lambda:prism(BRepBuilderAPI_MakeFace(BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(gp_Elips(ax(),12,7)).Edge()).Wire()).Face(),9),
 'extrusion_spline':lambda:prism(BRepBuilderAPI_MakeFace(BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(GeomAPI_PointsToBSpline(arr([(0,0,0),(10,8,0),(25,-4,0),(40,0,0)])).Curve()).Edge(),BRepBuilderAPI_MakeEdge(P(40,0,0),P(40,-20,0)).Edge(),BRepBuilderAPI_MakeEdge(P(40,-20,0),P(0,-20,0)).Edge(),BRepBuilderAPI_MakeEdge(P(0,-20,0),P(0,0,0)).Edge()).Wire()).Face(),12),
 'small':lambda:fillet(box(0.5,0.4,0.3),0.05),
 'big_far':lambda:move(plate(),5000,-3000,1200,(1,2,3),0.9),
}
def arr(p):
    a=TColgp_Array1OfPnt(1,len(p))
    for i,q in enumerate(p): a.SetValue(i+1,P(*q))
    return a
def count(s,k):
    m=TopTools_IndexedMapOfShape(); TopExp.MapShapes_s(s,k,m); return m.Extent()
def facts(s):
    g=GProp_GProps(); BRepGProp.SurfaceProperties_s(s,g,1e-10); a=g.Mass()
    g=GProp_GProps(); BRepGProp.VolumeProperties_s(s,g,1e-10); v=g.Mass()
    b=Bnd_Box(); BRepBndLib.AddOptimal_s(s,b,False,False); b.SetGap(0); lo=b.CornerMin(); hi=b.CornerMax()
    deg=sum(1 for e in edges(s) if BRep_Tool.Degenerated_s(e))
    return dict(area=a,volume=v,min=[lo.X(),lo.Y(),lo.Z()],max=[hi.X(),hi.Y(),hi.Z()],faces=count(s,TopAbs_FACE),edges=count(s,TopAbs_EDGE)-deg,degenerate=deg,vertices=count(s,TopAbs_VERTEX),solids=count(s,TopAbs_SOLID),shells=count(s,TopAbs_SHELL))
def write(s,name,schema='AP214IS',unit='MM',pcurves=1,mode=STEPControl_AsIs):
    w=STEPControl_Writer()
    Interface_Static.SetCVal_s('write.step.schema',schema); Interface_Static.SetCVal_s('write.step.unit',unit)
    Interface_Static.SetIVal_s('write.surfacecurve.mode',pcurves); Interface_Static.SetCVal_s('write.step.product.name',name)
    w=STEPControl_Writer()
    assert w.Transfer(s,mode)==IFSelect_RetDone,name
    path=os.path.join(out,name+'.stp')
    assert w.Write(path)==IFSelect_RetDone,name
    text=open(path).read()
    # The time and a running number are not part of the part.
    text=re.sub(r"'20\d\d-\d\d-\d\dT[\d:]+'","'2026-12-22T00:00:00'",text)
    text=text.replace("FILE_DESCRIPTION","/* Written with OCCT by make_parts.py of Metrology Maven, CC-BY-4.0. */\nFILE_DESCRIPTION",1)
    open(path,'w').write(text)
if __name__=='__main__':
    ref={}
    for n,f in parts.items():
        try: s=f()
        except Exception as e: print('FAIL',n,repr(e)[:200]); continue
        ref[n]=facts(s); write(s,n)
        if n in ('plate', 'revolve', 'cone_apex', 'cross_drill'):
            for sch in('AP203','AP242DIS'):
                write(s,f'{n}__{sch}',sch); ref[f'{n}__{sch}']=ref[n]
            for u in('INCH','M'):
                write(s,f'{n}__{u}',unit=u); ref[f'{n}__{u}']=ref[n]
            write(s,f'{n}__nopc',pcurves=0); ref[f'{n}__nopc']=ref[n]
    json.dump(ref,open(os.path.join(out,'reference.json'),'w'),indent=1)
    print(len(ref))
