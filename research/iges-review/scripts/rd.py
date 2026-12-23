import sys
from OCP.IGESControl import *
from OCP.Interface import Interface_Static as I
from OCP.BRepBuilderAPI import BRepBuilderAPI_Sewing,BRepBuilderAPI_MakeSolid
from gen0 import meas
from shapes import *
for f in sys.argv[1:]:
    r=IGESControl_Reader(); r.ReadFile(f); r.TransferRoots(); s=r.OneShape(); 
    w=BRepBuilderAPI_Sewing(0.02)
    for x in exp(s,TopAbs_FACE): w.Add(x)
    w.Perform(); q=w.SewedShape(); print(f,'free edges',w.NbFreeEdges(),'shells',len(exp(q,TopAbs_SHELL)), 'raw',meas(s)); print('sewn',meas(q))
