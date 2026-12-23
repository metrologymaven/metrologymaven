# parts with knife edges: python knife.py SEED PER N [kinds] -> d/K<kind>_<seed>_<i>, names d_k<seed>
import os,sys,math,json,random,numpy as np;sys.path.insert(0,'py')
import conv,parts,pt,dist,gx
from OCP.gp import *;from OCP.BRepPrimAPI import *;from OCP.BRepAlgoAPI import *;from OCP.BRepBuilderAPI import *;from OCP.BRepFilletAPI import *;from OCP.BRepOffsetAPI import *
from OCP.GC import GC_MakeArcOfCircle;from OCP.Geom import *;from OCP.BRepCheck import BRepCheck_Analyzer;from OCP.BRepTools import BRepTools;from OCP.TopAbs import *;from OCP.TopExp import TopExp_Explorer
from OCP.BRep import BRep_Tool;from OCP.BRepAdaptor import *;from OCP.TColgp import *;from OCP.ShapeFix import ShapeFix_Solid;from OCP.GeomAPI import GeomAPI_Interpolate
def P(x,y): return gp_Pnt(x,y,0)
def wire(segs):
    """segs: ('l',a,b) line, ('a',a,mid,b) arc, ('s',a,b,ta,tb) spline with end tangents, in the xy plane"""
    m=BRepBuilderAPI_MakeWire()
    for s in segs:
        if s[0]=='l': e=BRepBuilderAPI_MakeEdge(P(*s[1]),P(*s[2])).Edge()
        elif s[0]=='a': e=BRepBuilderAPI_MakeEdge(GC_MakeArcOfCircle(P(*s[1]),P(*s[2]),P(*s[3])).Value()).Edge()
        else:
            h=TColgp_HArray1OfPnt(1,2);h.SetValue(1,P(*s[1]));h.SetValue(2,P(*s[2]));g=GeomAPI_Interpolate(h,False,1e-9);g.Load(gp_Vec(*s[3],0),gp_Vec(*s[4],0),False);g.Perform();e=BRepBuilderAPI_MakeEdge(g.Curve()).Edge()
        m.Add(e)
    return m.Wire()
def poly(*p): return [('l',a,b) for a,b in zip(p,p[1:])]
def arcpt(r,a,s=1): return (r*math.sin(a),s*r*(1-math.cos(a)))   # on the circle that touches y=0 at the origin
def carry(R,w,how):
    f=BRepBuilderAPI_MakeFace(w).Face()
    if how=='ext': return BRepPrimAPI_MakePrism(f,gp_Vec(0,0,R.uniform(5,30))).Shape()
    if how=='tilt': return BRepPrimAPI_MakePrism(f,gp_Vec(R.uniform(-8,8),R.uniform(-8,8),R.uniform(10,30))).Shape()
    ax=gp_Ax1(gp_Pnt(-R.uniform(5,40),0,0),gp_Dir(0,1,0)) if how!='revy' else gp_Ax1(gp_Pnt(0,-R.uniform(25,60),0),gp_Dir(1,0,0))
    return BRepPrimAPI_MakeRevol(f,ax,*([] if how=='rev' else [R.uniform(.4,2.5)])).Shape()
def make(k,R):
    how=R.choice(['ext','tilt','rev','revpart','revy']);r=R.uniform(3,25);a=R.uniform(.3,1.3);q=arcpt(r,a);m=arcpt(r,a/2);L=q[0]+R.uniform(1,10);H=q[1]+R.uniform(2,10)
    if k=='cove': return carry(R,wire([('a',(0,0),m,q)]+poly(q,(q[0],H),(L,H),(L,0),(0,0))),how)           # material runs out: arc on a flat
    if k=='slit': return carry(R,wire([('a',(0,0),m,q)]+poly(q,(q[0],0),(L,0) ,(L,-5),(-6,-5),(-6,H),(q[0]-1e-9*0,H)) if 0 else [('l',(0,0),(q[0],0))]+poly((q[0],0),(q[0],-5),(-6,-5),(-6,H),(q[0],H),q)+[('a',q,m,(0,0))]),how)  # the space runs out
    if k in('two','twoslit'):   # two arcs of different radius that touch
        r2=r*R.uniform(1.3,3)*R.choice([1,1,-1]);a2=math.asin(min(.95,q[0]/abs(r2)));p2=arcpt(abs(r2),a2,1 if r2>0 else -1);m2=arcpt(abs(r2),a2/2,1 if r2>0 else -1)
        if k=='two': return carry(R,wire([('a',(0,0),m,q),('l',q,(q[0]+4,q[1])),('l',(q[0]+4,q[1]),(q[0]+4,p2[1])),('l',(q[0]+4,p2[1]),p2),('a',p2,m2,(0,0))]),how)
        return carry(R,wire([('a',(0,0),m2,p2),('l',p2,(p2[0],-abs(p2[1])-6)),('l',(p2[0],-abs(p2[1])-6),(-7,-abs(p2[1])-6)),('l',(-7,-abs(p2[1])-6),(-7,H+3)),('l',(-7,H+3),(q[0],H+3)),('l',(q[0],H+3),q),('a',q,m,(0,0))]),how)
    if k in('spl','splslit'):   # a free curve that leaves the flat at angle 0
        e=(R.uniform(5,20),R.uniform(1,6));n=math.hypot(*e);s=('s',(0,0),e,(1,0),(1,R.uniform(.1,.8)))
        if k=='spl': return carry(R,wire([s]+poly(e,(e[0]+3,e[1]),(e[0]+3,0),(0,0))),how)
        t=('s',e,(0,0),(-1,-R.uniform(.1,.8)),(-1,0));return carry(R,wire(poly((0,0),(e[0],0),(e[0],-5),(-6,-5),(-6,e[1]+4),(e[0],e[1]+4),e)+[t]),how)
    if k in('thr','thrslit'):   # straight wedges just above and below the limit of 1e-3
        t=R.choice([2e-4,5e-4,9e-4,9.9e-4,1.01e-3,1.1e-3,2e-3,1e-2]);X=R.uniform(10,25);h=X*t
        if k=='thr': return carry(R,wire(poly((0,0),(X,h),(X,8),(X+8,8),(X+8,0),(0,0))),how)
        return carry(R,wire(poly((0,0),(X,0),(X,-6),(-6,-6),(-6,8),(X,8),(X,h),(0,0))),how)
    if k in('twist','twistslit'):  # the angle grows along the edge from t0 to t1: a bilinear face on a flat
        t0,t1=R.choice([0,5e-4]),R.choice([2e-3,.05,.6]);X=R.uniform(8,20);Z=R.uniform(8,30);sg=1
        A=[(0,0,0),(X,0,0),(X,0,Z),(0,0,Z)];B=[(0,0,0),(X,X*t0+1e-9*0,0),(X,X*t1,Z),(0,0,Z)]
        def fc(p): 
            s=GeomAPI_ruled(p);return BRepBuilderAPI_MakeFace(s,1e-7).Face()
        # tool: wedge region between the flat and the bilinear face, closed by a block
        top=Bil(B);H=X*t1+5
        # block above the flat, its underside being the bilinear face: extrude the bilinear face up
        up=BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(top,1e-7).Face(),gp_Vec(0,40,0)).Shape()
        if k=='twist':
            b=BRepPrimAPI_MakeBox(gp_Pnt(0,0,0),X+6,H,Z).Shape();return BRepAlgoAPI_Cut(b,up).Shape()
        b=BRepAlgoAPI_Fuse(BRepAlgoAPI_Common(up,BRepPrimAPI_MakeBox(gp_Pnt(0,-1,0),X,H+1,Z).Shape()).Shape(),BRepPrimAPI_MakeBox(gp_Pnt(-6,0,0),6.,H,Z).Shape()).Shape()
        return BRepAlgoAPI_Fuse(b,BRepPrimAPI_MakeBox(gp_Pnt(-6,-5,0),X+6,5.,Z).Shape()).Shape()
    if k=='short':  # a short knife between two ordinary edges
        z1=R.uniform(3,10);d=R.choice([.02,.1,.5,2]);X=q[0];w=lambda s,z,l:BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(s).Face().Moved(gx_loc(z)),gp_Vec(0,0,l)).Shape()
        tri=lambda:wire(poly((0,0),q,(q[0],H),(L,H),(L,0),(0,0)));kn=wire([('a',(0,0),m,q)]+poly(q,(q[0],H),(L,H),(L,0),(0,0)))
        s=BRepAlgoAPI_Fuse(w(tri(),0,z1),w(kn,z1,d)).Shape();return BRepAlgoAPI_Fuse(s,w(tri(),z1+d,z1*1.3)).Shape()
    if k=='boss':  # a round boss that touches a wall flush: slit on one side
        s=BRepPrimAPI_MakeBox(gp_Pnt(-20,-r,-5),40.+r,2*r+10,5.).Shape();c=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,0,-2),gp_Dir(0,0,1)),r,12.).Shape();w=BRepPrimAPI_MakeBox(gp_Pnt(-12,r,-2),12.+r,8.,14.-R.choice([0,3])).Shape();f=BRepPrimAPI_MakeBox(gp_Pnt(-r*.9,0,-2),r*.9,r+.5,9.).Shape()
        for x in(c,w,f): s=BRepAlgoAPI_Fuse(s,x).Shape()
        return s
    if k=='hole':  # a bore that touches the side of a block from inside, opened to one side
        s=BRepPrimAPI_MakeBox(gp_Pnt(-30,0,0),60.,40.,R.uniform(5,20)).Shape();c=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,r,-1),gp_Dir(0,0,1)),r,50.).Shape();o=BRepPrimAPI_MakeBox(gp_Pnt(-35,-1,-1),35.,r+1,60.).Shape();return BRepAlgoAPI_Cut(BRepAlgoAPI_Cut(s,c).Shape(),o).Shape()
    if k=='torrun':  # a round groove in a flat whose cutter leaves along a circle
        s=BRepPrimAPI_MakeBox(gp_Pnt(-40,-20,-15),80.,40.,15.).Shape();Rr=R.uniform(25,60);rr=R.uniform(2,6);t=BRepPrimAPI_MakeTorus(gp_Ax2(gp_Pnt(0,0,Rr+R.uniform(-1,1)*rr*.8),gp_Dir(0,1,0)),Rr,rr).Shape();return BRepAlgoAPI_Cut(s,t).Shape()
    if k in('filflat','filcyl','filvar'):  # fillets that run out where the walls become tangent
        if k=='filcyl': s=BRepAlgoAPI_Fuse(BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,0,0),gp_Dir(0,0,1)),20.,30.).Shape(),BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,0,15),gp_Dir(1,0,0)),R.uniform(5,12),40.).Shape()).Shape()
        else: s=BRepAlgoAPI_Fuse(BRepPrimAPI_MakeBox(gp_Pnt(-30,-20,-8),60.,40.,8.).Shape(),BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(R.uniform(-5,5),0,-1),gp_Dir(R.uniform(-.3,.3),0,1)),R.uniform(4,10),20.).Shape()).Shape()
        f=BRepFilletAPI_MakeFillet(s);n=0
        for e in parts.edges(s):
            t=BRepAdaptor_Curve(e).GetType().name
            if t not in('GeomAbs_Line',) and not(k!='filcyl' and BRepAdaptor_Curve(e).Value(BRepAdaptor_Curve(e).FirstParameter()).Z()>1) and not(k=='filcyl' and t=='GeomAbs_Circle'):
                f.Add(*( (R.uniform(.5,2.),) if k!='filvar' else (R.uniform(.3,.8),R.uniform(1.,2.5))),e);n+=1
        return f.Shape()
    if k=='helix':  # a round groove along a rising path: runs out on a flat
        a=[( -25,0,1.9),(-10,2,-1),(8,-2,-1.5),(26,1,1.9)];rr=2.;h=TColgp_HArray1OfPnt(1,4)
        for i,p in enumerate(a): h.SetValue(i+1,gp_Pnt(p[0],p[1]+R.uniform(-1,1),p[2]))
        g=GeomAPI_Interpolate(h,False,1e-7);g.Perform();c=g.Curve();q0=gp_Pnt();v=gp_Vec();c.D1(c.FirstParameter(),q0,v)
        w=BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(gp_Circ(gp_Ax2(q0,gp_Dir(v)),rr)).Edge()).Wire();t=BRepOffsetAPI_MakePipe(BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(c).Edge()).Wire(),BRepBuilderAPI_MakeFace(w).Face()).Shape()
        return BRepAlgoAPI_Cut(BRepPrimAPI_MakeBox(gp_Pnt(-35,-12,-10),70.,24.,10.).Shape(),t).Shape()
def Bil(B):
    a=TColgp_Array2OfPnt(1,2,1,2);a.SetValue(1,1,gp_Pnt(*B[0]));a.SetValue(2,1,gp_Pnt(*B[1]));a.SetValue(2,2,gp_Pnt(*B[2]));a.SetValue(1,2,gp_Pnt(*B[3]));return Geom_BezierSurface(a)
def gx_loc(z):
    from OCP.TopLoc import TopLoc_Location
    t=gp_Trsf();t.SetTranslation(gp_Vec(0,0,z));return TopLoc_Location(t)
KINDS=['cove','slit','two','twoslit','spl','splslit','thr','thrslit','twist','twistslit','short','boss','hole','torrun','filflat','filcyl','filvar','helix']
def points(s,n,r):
    """half of them close to edges at which the two faces are nearly tangent and fold back"""
    from OCP.TopExp import TopExp;from OCP.TopTools import TopTools_IndexedDataMapOfShapeListOfShape
    A=[BRepAdaptor_Curve(conv.Edge(e)) for e in pt.each(s,TopAbs_EDGE) if not BRep_Tool.Degenerated_s(conv.Edge(e))];o=list(dist.points(s,n//2,r))
    while len(o)<n:
        a=A[r.integers(len(A))];t=r.uniform(a.FirstParameter(),a.LastParameter());
        if r.uniform()<.15: t=[a.FirstParameter(),a.LastParameter()][r.integers(2)]
        q=a.Value(t);v=r.normal(size=3);v/=np.linalg.norm(v);o.append(np.array([q.X(),q.Y(),q.Z()])+v*10**r.uniform(-3,.7))
    return np.array(o)
def main(seed,per,N,ks):
    names=[]
    for k in ks or KINDS:
        for i in range(per):
            nm='K%s_%d_%d'%(k,seed,i);nm=('G' if os.environ.get('GAP') else '')+nm;R=random.Random(nm.lstrip('G'))
            try:
                s=make(k,R);ex=TopExp_Explorer(s,TopAbs_SOLID);S=[]
                while ex.More(): S.append(ex.Current());ex.Next()
                if len(S)!=1: print(nm,'solids',len(S));continue
                s=S[0]
                if not BRepCheck_Analyzer(s).IsValid(): print(nm,'occ invalid');continue
                if i%2:
                    t=gp_Trsf();t.SetRotation(gp_Quaternion(*[R.gauss(0,1) for _ in range(4)]));t.SetTranslationPart(gp_Vec(*[R.uniform(-100,100) for _ in range(3)]));s=BRepBuilderAPI_Transform(s,t,True).Shape()
                from OCP.GProp import GProp_GProps;from OCP.BRepGProp import BRepGProp
                g=GProp_GProps();BRepGProp.VolumeProperties_s(s,g)
                if g.Mass()<0: s=s.Reversed()
                GAP=float(os.environ.get('GAP','0'))
                b=conv.body(s,nm,pcurves=(lambda e,f,t:True) if GAP else (lambda e,f,t:t=='nurbs'))
                if GAP:   # some faces stand a little off their edges, mm, at most the limit of the body
                    dg=float(np.linalg.norm(np.ptp([v['point'] for v in b['vertices']],axis=0)))*1e3;g=min(R.choice([.0003,.001,.003,.01]),.9e-4*dg)
                    for f in b['faces']:
                        q=f['surface'];w=R.choice([0,1,-1])*g*1e-3
                        if q['type']=='plane': q['origin']=[a+w*z for a,z in zip(q['origin'],q['axis'])]
                        elif q['type'] in('cylinder','sphere'): q['radius']+=w
                        elif q['type']=='torus': q['minor_radius']+=w
                    open('out/%s.g'%nm,'w').write(str(g))
                conv.dump(b,'fixtures/geo/cad/topo/d/%s.json'%nm);Q=points(s,N,np.random.default_rng(seed*104729+i*37+KINDS.index(k)))
                (Q*1e-3).astype('<f8').tofile('pts/%s.bin'%nm);np.save('pts/%s.npy'%nm,pt.occ(s,Q));BRepTools.Write_s(s,'out/%s.brep'%nm);names.append(nm)
            except Exception as e: print(nm,repr(e)[:150])
    open('out/d_k%d.names'%seed,'w').write(' '.join(names));print(len(names),'bodies')
if __name__=='__main__': main(int(sys.argv[1]),int(sys.argv[2]),int(sys.argv[3]),sys.argv[4:])
