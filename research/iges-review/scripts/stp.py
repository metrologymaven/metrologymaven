from shapes import *
from OCP.STEPControl import *
from OCP.IGESControl import *
from OCP.BRepTools import BRepTools
def w(s,f): x=STEPControl_Writer(); x.Transfer(s,STEPControl_AsIs); x.Write(f)
for n in ('flange_tilted','flange'): 
    s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/%s.brep'%n,BRep_Builder()); w(s,n+'.stp')
from OCP.BRepBuilderAPI import BRepBuilderAPI_Sewing
r=IGESControl_Reader(); r.ReadFile('web/pyiges/pyiges/examples/impeller.igs'); r.TransferRoots(); 
q=BRepBuilderAPI_Sewing(0.02)
for f in faces(r.OneShape()): q.Add(f)
q.Perform(); w(q.SewedShape(),'impeller.stp')
