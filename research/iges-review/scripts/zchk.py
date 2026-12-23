from OCP.IGESControl import *
from shapes import *
from OCP.BRepMesh import BRepMesh_IncrementalMesh
r=IGESControl_Reader(); r.ReadFile('web/pyiges/pyiges/examples/impeller.igs'); r.TransferRoots(); s=r.OneShape()
BRepMesh_IncrementalMesh(s,0.02,False,0.2,True)
from OCP.TopLoc import TopLoc_Location
lo=[1e9]*3;hi=[-1e9]*3; miss=0; low=None
for f in faces(s):
    L=TopLoc_Location(); t=(BRep_Tool.Triangulation_s if hasattr(BRep_Tool,'Triangulation_s') else BRep_Tool.Triangulation)(f,L)
    if t is None: miss+=1; continue
    for i in range(1,t.NbNodes()+1):
        p=t.Node(i).Transformed(L.Transformation()); c=(p.X(),p.Y(),p.Z())
        for k in range(3): 
            lo[k]=min(lo[k],c[k])
            if c[k]>hi[k]: hi[k]=c[k]
print('occt mesh nodes box',lo,hi,'faces without mesh',miss)
vz=[]
for e in edges(s):
    c=BRepAdaptor_Curve(e)
    for i in range(21): p=c.Value(c.FirstParameter()+(c.LastParameter()-c.FirstParameter())*i/20); vz.append(p.Z())
print('edge z range',min(vz),max(vz))
