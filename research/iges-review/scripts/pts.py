import sys,struct,random
from shapes import *
from OCP.BRepTools import BRepTools
from OCP.BRepMesh import BRepMesh_IncrementalMesh
random.seed(3)
def pts(s,out,d,defl=0.2,maxn=1500):
    BRepMesh_IncrementalMesh(s,defl,False,0.3,True); R=[]
    for f in faces(s):
        L=TopLoc_Location(); t=(BRep_Tool.Triangulation_s if hasattr(BRep_Tool,'Triangulation_s') else BRep_Tool.Triangulation)(f,L)
        A=BRepAdaptor_Surface(f); sg=-1 if f.Orientation()==TopAbs_REVERSED else 1
        ids=list(range(1,t.NbTriangles()+1)); random.shuffle(ids)
        for i in ids[:max(6,maxn//len(faces(s)))]:
            x=t.Triangle(i); k=[x.Value(j) for j in (1,2,3)]; uv=[t.UVNode(j) for j in k]; u=sum(q.X() for q in uv)/3; v=sum(q.Y() for q in uv)/3
            p=P();a=V();b=V(); A.D1(u,v,p,a,b); n=a.Crossed(b)
            if n.Magnitude()<1e-9: continue
            n.Normalize(); e=random.choice(d); w=e*sg
            R.append([(p.X()+w*n.X())/1e3,(p.Y()+w*n.Y())/1e3,(p.Z()+w*n.Z())/1e3,e/1e3])
    open(out,'wb').write(b''.join(struct.pack('<4d',*r) for r in R)); print(out,len(R))
if __name__=='__main__':
    for n in sys.argv[1:]:
        s=TopoDS_Shape(); BRepTools.Read_s(s,'brep/%s.brep'%n,BRep_Builder()); pts(s,'pts/'+n,(.05,-.05))
