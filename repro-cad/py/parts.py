import math,numpy as np
from OCP.gp import *
from OCP.BRepPrimAPI import *
from OCP.BRepFilletAPI import *
from OCP.BRepAlgoAPI import *
from OCP.BRepBuilderAPI import *
from OCP.BRepOffsetAPI import *
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import *
from OCP.TColgp import TColgp_Array2OfPnt, TColgp_HArray1OfPnt
from OCP.GeomAPI import *
from OCP.BRep import BRep_Tool
from OCP.GeomAbs import *
import conv
def edges(s):
    out=[];ex=TopExp_Explorer(s,TopAbs_EDGE)
    while ex.More():
        e=conv.Edge(ex.Current())
        if not any(e.IsSame(o) for o in out): out.append(e)
        ex.Next()
    return out
def poly(pts):
    m=BRepBuilderAPI_MakePolygon()
    for p in pts: m.Add(gp_Pnt(*p))
    m.Close(); return m.Wire()
def spline_wire(pts):
    h=TColgp_HArray1OfPnt(1,len(pts))
    for i,p in enumerate(pts): h.SetValue(i+1,gp_Pnt(*p))
    g=GeomAPI_Interpolate(h,True,1e-6); g.Perform()
    return BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(g.Curve()).Edge()).Wire()
def free_face(fn,x0,x1,y0,y1,n=9):
    a=TColgp_Array2OfPnt(1,n,1,n)
    for i in range(n):
        for j in range(n):
            x=x0+(x1-x0)*i/(n-1);y=y0+(y1-y0)*j/(n-1);a.SetValue(i+1,j+1,gp_Pnt(x,y,fn(x,y)))
    s=GeomAPI_PointsToBSplineSurface(a,3,5,GeomAbs_C2,1e-4).Surface()
    return BRepBuilderAPI_MakeFace(s,1e-6).Face(),s
def solid1(s):
    ex=TopExp_Explorer(s,TopAbs_SOLID); return ex.Current()
def split(s):
    from OCP.ShapeUpgrade import ShapeUpgrade_ShapeDivideAngle
    d=ShapeUpgrade_ShapeDivideAngle(math.pi/2+1e-6,s); d.Perform(); return solid1(d.Result())
def c1(s):
    from OCP.ShapeUpgrade import ShapeUpgrade_ShapeDivideContinuity
    d=ShapeUpgrade_ShapeDivideContinuity(s); d.SetSurfaceCriterion(GeomAbs_C1);d.SetBoundaryCriterion(GeomAbs_C1); d.SetTolerance(1e-7); d.Perform(); return solid1(d.Result())
def nurbsify(s): s=split(s); return solid1(BRepBuilderAPI_NurbsConvert(s,True).Shape())
def filleted(a,b,c,r):
    s=BRepPrimAPI_MakeBox(gp_Pnt(0,0,0),a,b,c).Shape(); m=BRepFilletAPI_MakeFillet(s)
    for e in edges(s): m.Add(r,e)
    return solid1(m.Shape())
def varfillet():
    s=BRepPrimAPI_MakeBox(gp_Pnt(0,0,0),30.,20.,10.).Shape(); m=BRepFilletAPI_MakeFillet(s)
    for e in edges(s)[:1]: m.Add(1.,4.,e)
    return solid1(m.Shape())
def loft():
    m=BRepOffsetAPI_ThruSections(True,False,1e-6)
    for z,r,k in((0,10,1.5),(12,7,-1),(25,9,2.),(40,5,.5)):
        m.AddWire(spline_wire([((r+k*math.cos(3*t))*math.cos(t),(r+k*math.cos(3*t))*math.sin(t),z) for t in np.arange(8)*math.pi/4]))
    m.Build(); return solid1(m.Shape())
def loft_sq():
    m=BRepOffsetAPI_ThruSections(True,False,1e-6)
    for z,a,b,tw in((0,20,14,0),(15,12,16,.2),(30,16,9,.4)):
        m.AddWire(poly([(math.cos(tw)*x-math.sin(tw)*y,math.sin(tw)*x+math.cos(tw)*y,z) for x,y in((-a/2,-b/2),(a/2,-b/2),(a/2,b/2),(-a/2,b/2))]))
    m.Build(); return solid1(m.Shape())
def wavy(th=None):
    f,_=free_face(lambda x,y:12+2*math.sin(x/6)+1.5*math.cos(y/5),0,40,0,30)
    return solid1_or(BRepPrimAPI_MakePrism(f,gp_Vec(0,0,-(th or 10))).Shape())
def solid1_or(s):
    return s if s.ShapeType()==TopAbs_SOLID else solid1(s)
def cross():
    a=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,0,0),gp_Dir(0,0,1)),12.,40.).Shape()
    b=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(-30,2,20),gp_Dir(1,0,0.2)),6.,60.).Shape()
    s=solid1(BRepAlgoAPI_Fuse(a,b).Shape())
    return s
def cross_f():
    s=cross(); m=BRepFilletAPI_MakeFillet(s)
    n=0
    for e in edges(s):
        if BRepAdaptor(e)==GeomAbs_BSplineCurve: m.Add(1.5,e);n+=1
    return solid1(m.Shape())
def BRepAdaptor(e):
    from OCP.BRepAdaptor import BRepAdaptor_Curve
    return BRepAdaptor_Curve(e).GetType()
def dome():
    a=np.linspace(-20,20,9)
    f,_=free_face(lambda x,y:18-0.03*(x*x+y*y),-15,15,-15,15,7)
    return solid1_or(BRepPrimAPI_MakePrism(f,gp_Vec(0,0,-30)).Shape())
def pocket(gap):
    # two walls that nearly touch: slot of width gap
    s=BRepPrimAPI_MakeBox(gp_Pnt(0,0,0),30.,20.,10.).Shape()
    c=BRepPrimAPI_MakeBox(gp_Pnt(15,-1,3),gap,22.,10.).Shape()
    return solid1(BRepAlgoAPI_Cut(s,c).Shape())
def drilled_block():
    s=filleted(50.,40.,20.,3.)
    for x,y,r in((12,12,4),(35,15,6),(25,28,3)):
        s=BRepAlgoAPI_Cut(s,BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x,y,-1),gp_Dir(0,0,1)),float(r),30.).Shape()).Shape()
    return solid1(s)
P={
 'filbox':lambda:filleted(30.,20.,10.,2.),'filbox_n':lambda:nurbsify(filleted(30.,20.,10.,2.)),
 'varfil':lambda:c1(varfillet()),'varfil_n':lambda:nurbsify(varfillet()),'loft':loft,'loftsq':loft_sq,'wavy':wavy,'thin':lambda:wavy(.05),'thin1um':lambda:wavy(.001),
 'cross':cross,'cross_n':lambda:nurbsify(cross()),'crossf':lambda:c1(cross_f()),'dome':dome,'slot1um':lambda:pocket(.001),'slot20um':lambda:pocket(.02),
 'slotf':lambda:nurbsify(pocket(.02)),'cyl_n':lambda:nurbsify(BRepPrimAPI_MakeCylinder(8.,20.).Shape()),'tor_n':lambda:nurbsify(BRepPrimAPI_MakeTorus(15.,4.).Shape()),
 'sph_n':lambda:nurbsify(BRepPrimAPI_MakeSphere(9.).Shape()),'cone_n':lambda:nurbsify(BRepPrimAPI_MakeCone(9.,4.,14.).Shape()),'drill':drilled_block,'drill_n':lambda:nurbsify(drilled_block()),
}
