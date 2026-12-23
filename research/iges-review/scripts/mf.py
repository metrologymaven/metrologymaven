import zipfile,numpy as np
from shapes import *
from OCP.BRepTools import BRepTools
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepOffset import *
def w(f,T):
    v,ix=np.unique(np.round(T.reshape(-1,3),6),axis=0,return_inverse=True); t=ix.reshape(-1,3); t=t[(t[:,0]!=t[:,1])&(t[:,1]!=t[:,2])&(t[:,0]!=t[:,2])]
    m='<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices>'+''.join('<vertex x="%.6f" y="%.6f" z="%.6f"/>'%tuple(p) for p in v)+'</vertices><triangles>'+''.join('<triangle v1="%d" v2="%d" v3="%d"/>'%tuple(p) for p in t)+'</triangles></mesh></object></resources><build><item objectid="1"/></build></model>'
    z=zipfile.ZipFile(f,'w',zipfile.ZIP_DEFLATED)
    z.writestr('[Content_Types].xml','<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
    z.writestr('_rels/.rels','<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
    z.writestr('3D/3dmodel.model',m); z.close(); print(f,len(v),len(t))
w('cli/in/nominal.3mf',np.fromfile('tri/rounded-MM100.igs.0.tri').reshape(-1,3,3)*1e3)
s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/rounded.brep',BRep_Builder())
m=BRepOffsetAPI_MakeOffsetShape(); m.PerformByJoin(s,.1,1e-5,BRepOffset_Skin,False,False,GeomAbs_Arc); o=m.Shape(); BRepMesh_IncrementalMesh(o,.005,False,.1,True); R=[]
for f in faces(o):
    L=TopLoc_Location(); t=BRep_Tool.Triangulation_s(f,L) if hasattr(BRep_Tool,'Triangulation_s') else BRep_Tool.Triangulation(f,L); X=L.Transformation()
    for i in range(1,t.NbTriangles()+1):
        k=[t.Triangle(i).Value(j) for j in (1,2,3)]
        if f.Orientation()==TopAbs_REVERSED: k=k[::-1]
        R.append([(lambda q:(q.X(),q.Y(),q.Z()))(t.Node(j).Transformed(X)) for j in k])
w('cli/in/scan.3mf',np.array(R))
