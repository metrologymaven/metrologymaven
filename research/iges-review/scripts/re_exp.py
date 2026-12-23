import json
from OCP.BRepTools import BRepTools
from OCP.BRep import BRep_Builder
from OCP.TopoDS import TopoDS_Shape
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps
ex=json.load(open('expect.json'))
for n in ex:
    s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/%s.brep'%n,BRep_Builder())
    v=GProp_GProps(); BRepGProp.VolumeProperties_s(s,v); a=GProp_GProps(); BRepGProp.SurfaceProperties_s(s,a)
    e=ex[n]['shape']; dv=e['vol']/v.Mass()-1; da=e['area']/a.Mass()-1
    if max(abs(dv),abs(da))>1e-6: print(n,'eps-vs-gauss dV %.1e dA %.1e'%(dv,da), v.Mass(),a.Mass())
    e['vol'],e['area']=v.Mass(),a.Mass(); c=v.CentreOfMass(); e['com']=[c.X(),c.Y(),c.Z()]
json.dump(ex,open('expect2.json','w'))
