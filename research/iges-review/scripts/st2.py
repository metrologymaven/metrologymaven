from shapes import *
from OCP.BRepTools import BRepTools
from OCP.STEPControl import *
for n in ('sheet','asm_nested','tiny','varfillet','spline_prism','revol_part','perf','offset_shell','asm_moved'):
    s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/%s.brep'%n,BRep_Builder()); w=STEPControl_Writer(); w.Transfer(s,STEPControl_AsIs); w.Write('st_'+n+'.stp')
