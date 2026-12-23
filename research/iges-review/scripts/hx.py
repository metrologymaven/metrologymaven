import struct
from shapes import *
from OCP.BRepTools import BRepTools
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.STEPControl import *
from OCP.GeomAbs import *
def rd(n): s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/%s.brep'%n,BRep_Builder()); return s
s=rd('helix_blade')
for p in ([6.369454390009024,-20.45340748795837,42.39668443251964],[6.795496618721781,-24.376839250578704,48.64991049805455],[6.616738796697025,-18.91381800078979,41.04893361789792]):
    c=BRepClass3d_SolidClassifier(s,P(*p),1e-7); d=BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(P(*p)).Vertex(),s if False else exp(s,TopAbs_SHELL)[0]); print(p,c.State(),d.Value())
for f in faces(s): a=BRepAdaptor_Surface(f); print(a.GetType(),f.Orientation())
for n in ('revol_spline','revol_part','bracket'):
    w=STEPControl_Writer(); w.Transfer(rd(n),STEPControl_AsIs); w.Write(n+'.stp')
