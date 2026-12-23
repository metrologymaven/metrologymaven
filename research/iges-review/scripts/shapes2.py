from shapes import *
import shapes; S=shapes.S; S.clear()
from shapes import part
def sheetface(w=60,h=40,amp=6,n=6):
    # wavy B-spline face
    a=K.Array2_gp_Pnt(1,n+1,1,n+1)
    for i in range(n+1):
        for j in range(n+1): a.SetValue(i+1,j+1,P(w*i/n,h*j/n,20+amp*math.sin(2.2*i/n*math.pi)*math.cos(1.5*j/n*math.pi)))
    return GeomAPI_PointsToBSplineSurface(a,3,8,GeomAbs_C2,1e-6).Surface()
def wavy(amp):
    s=sheetface(60,40,amp); f=BRepBuilderAPI_MakeFace(s,1e-6).Face()
    return prism(f,(0,0,-15))
def shell(sh,t,pick,join=0):
    l=K.List_TopoDS_Shape()
    for f in faces(sh):
        if pick(f): l.Append(f)
    m=BRepOffsetAPI_MakeThickSolid(); m.MakeThickSolidByJoin(sh,l,float(t),1e-5); m.Build(); return m.Shape()
def side(f):
    a=BRepAdaptor_Surface(f); 
    p=a.Value((a.FirstUParameter()+a.LastUParameter())/2,(a.FirstVParameter()+a.LastVParameter())/2)
    return p.Z()<9.2 and p.Z()>-20 and False
from OCP.BRepOffset import *
from OCP.Geom import *
def thicken(srf,t):
    f=BRepBuilderAPI_MakeFace(srf,1e-6).Face()
    m=BRepOffset_MakeOffset(); m.Initialize(f,float(t),1e-5,BRepOffset_Skin,False,False,GeomAbs_Arc,True,False); m.MakeOffsetShape(); return m.Shape()
@part
def wavy6(): return wavy(6)
@part
def thick_wavy2(): return thicken(sheetface(60,40,2),2)
@part
def thick_wavy6(): return thicken(sheetface(60,40,6),2)
@part
def thick_wavy6in(): return thicken(sheetface(60,40,6),-3)
@part
def thick_wavy10(): return thicken(sheetface(60,40,10),1.5)
@part
def thick_cylpatch():
    c=E(spl([(0,0,0),(10,0,8),(25,0,3),(40,0,12)])); f=prism(c,(0,30,0)); 
    from OCP.BRep import BRep_Tool
    return thicken(BRep_Tool.Surface_s(faces(f)[0]) if hasattr(BRep_Tool,'Surface_s') else BRep_Tool.Surface(faces(f)[0]),2)
