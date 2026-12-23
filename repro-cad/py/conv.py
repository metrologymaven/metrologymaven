import json,math
from OCP.TopExp import TopExp_Explorer, TopExp
from OCP.TopAbs import *
from OCP.TopoDS import TopoDS
from OCP.BRep import BRep_Tool
from OCP.BRepAdaptor import BRepAdaptor_Surface, BRepAdaptor_Curve
from OCP.BRepTools import BRepTools_WireExplorer, BRepTools
from OCP.GeomAbs import *
from OCP.GeomConvert import GeomConvert
from OCP.Geom import *
from OCP.Geom2d import *
from OCP.Geom2dConvert import Geom2dConvert
from OCP.TopLoc import TopLoc_Location
K=1e-3
def cast(kind):
    for n in (kind+'_s',kind):
        if hasattr(TopoDS,n): return getattr(TopoDS,n)
Face,Edge,Vertex,Wire,Shell=[cast(k) for k in('Face','Edge','Vertex','Wire','Shell')]
def P(p): return [p.X()*K,p.Y()*K,p.Z()*K]
def D(d): return [d.X(),d.Y(),d.Z()]
def flat(knots,mults):
    out=[]
    for k,m in zip(knots,mults): out+= [k]*m
    return out
def nurbs3(c,ks=1.0):
    if c.IsPeriodic(): c.SetNotPeriodic()
    n=c.NbPoles()
    kn=flat([c.Knot(i)*ks for i in range(1,c.NbKnots()+1)],[c.Multiplicity(i) for i in range(1,c.NbKnots()+1)])
    w=[c.Weight(i) for i in range(1,n+1)] if c.IsRational() else None
    return dict(type='nurbs',degree=c.Degree(),periodic=False,knots=kn,ctrl=[P(c.Pole(i)) for i in range(1,n+1)],weights=w)
def curve(e):
    a=BRepAdaptor_Curve(e); t0,t1=a.FirstParameter(),a.LastParameter(); ty=a.GetType()
    if ty==GeomAbs_Line:
        l=a.Line(); d=l.Direction(); o=l.Location()
        from OCP.gp import gp_Ax2
        ax=gp_Ax2(o,d)
        return dict(type='line',origin=P(o),axis=D(ax.XDirection()),ref_dir=D(d)),[t0*K,t1*K],K
    if ty==GeomAbs_Circle:
        c=a.Circle(); return dict(type='circle',radius=c.Radius()*K,origin=P(c.Location()),axis=D(c.Axis().Direction()),ref_dir=D(c.XAxis().Direction())),[t0,t1],1.0
    if ty==GeomAbs_Ellipse:
        c=a.Ellipse(); return dict(type='ellipse',semi_axis_1=c.MajorRadius()*K,semi_axis_2=c.MinorRadius()*K,origin=P(c.Location()),axis=D(c.Axis().Direction()),ref_dir=D(c.XAxis().Direction())),[t0,t1],1.0
    if ty in(GeomAbs_BSplineCurve,GeomAbs_BezierCurve):
        g=BRep_Tool.Curve_s(e,0.,0.)
        c=a.BSpline() if ty==GeomAbs_BSplineCurve else GeomConvert.CurveToBSplineCurve_s(Geom_TrimmedCurve(a.Bezier(),t0,t1))
        c=c.Copy() if hasattr(c,'Copy') else c
        # clamp to range
        c=GeomConvert.CurveToBSplineCurve_s(Geom_TrimmedCurve(c,t0,t1)) 
        return nurbs3(c),[c.FirstParameter(),c.LastParameter()],1.0
    raise Exception('curve type %s'%ty)
def surf(f):
    a=BRepAdaptor_Surface(f,True); ty=a.GetType()
    def fr(p):
        return dict(origin=P(p.Location()),axis=D(p.Axis().Direction()),ref_dir=D(p.XAxis().Direction())), p.Direct()
    if ty==GeomAbs_Plane:
        f_,d=fr(a.Plane()); return dict(type='plane',**f_),d,([K,0],[(1 if d else -1)*K,0])
    if ty==GeomAbs_Cylinder:
        c=a.Cylinder(); f_,d=fr(c); return dict(type='cylinder',radius=c.Radius()*K,**f_),d,([1 if d else -1,0],[K,0])
    if ty==GeomAbs_Sphere:
        c=a.Sphere(); p=c.Position(); f_=dict(origin=P(p.Location()),axis=D(p.Direction()),ref_dir=D(p.XDirection())); d=p.Direct(); return dict(type='sphere',radius=c.Radius()*K,**f_),d,([1 if d else -1,0],[1,0])
    if ty==GeomAbs_Torus:
        c=a.Torus(); f_,d=fr(c); return dict(type='torus',major_radius=c.MajorRadius()*K,minor_radius=c.MinorRadius()*K,**f_),d,([1 if d else -1,0],[1,0])
    if ty==GeomAbs_Cone:
        c=a.Cone(); f_,d=fr(c); an=c.SemiAngle(); vs=math.cos(an)*K; us=1 if d else -1
        if an<0: f_['axis']=[-x for x in f_['axis']]; vs=-vs; us=-us; an=-an
        return dict(type='cone',radius=c.RefRadius()*K,half_angle=an,**f_),d,([us,0],[vs,0])
    g=BRep_Tool.Surface_s(f)
    if ty!=GeomAbs_BSplineSurface or True:
        s=GeomConvert.SurfaceToBSplineSurface_s(g if ty==GeomAbs_BSplineSurface else Geom_RectangularTrimmedSurface(g,*BRepTools_uv(f)))
    if s.IsUPeriodic(): s.SetUNotPeriodic()
    if s.IsVPeriodic(): s.SetVNotPeriodic()
    nu,nv=s.NbUPoles(),s.NbVPoles()
    rat=s.IsURational() or s.IsVRational()
    return dict(type='nurbs',degree_u=s.UDegree(),degree_v=s.VDegree(),n_u=nu,n_v=nv,periodic_u=False,periodic_v=False,
      knots_u=flat([s.UKnot(i) for i in range(1,s.NbUKnots()+1)],[s.UMultiplicity(i) for i in range(1,s.NbUKnots()+1)]),
      knots_v=flat([s.VKnot(i) for i in range(1,s.NbVKnots()+1)],[s.VMultiplicity(i) for i in range(1,s.NbVKnots()+1)]),
      ctrl=[P(s.Pole(i,j)) for i in range(1,nu+1) for j in range(1,nv+1)],
      weights=[s.Weight(i,j) for i in range(1,nu+1) for j in range(1,nv+1)] if rat else None),True,([1,0],[1,0])
def BRepTools_uv(f):
    r=BRepTools.UVBounds_s(f)
    return r
def pc(e,f,uvmap,tscale):
    r=BRep_Tool.CurveOnSurface_s(e,f,0.,0.)
    c=r[0] if isinstance(r,tuple) else r
    if c is None: return None
    rng=BRep_Tool.Range_s(e,f) if True else None
    try: t0,t1=rng[-2:]
    except Exception: return None
    b=c
    while isinstance(b,Geom2d_TrimmedCurve): b=b.BasisCurve()
    if not isinstance(b,(Geom2d_Line,Geom2d_BSplineCurve,Geom2d_BezierCurve)): return None
    c=Geom2dConvert.CurveToBSplineCurve_s(Geom2d_TrimmedCurve(b,t0,t1))
    if c.IsPeriodic(): c.SetNotPeriodic()
    n=c.NbPoles(); (su,_),(sv,_)=uvmap
    kn=flat([c.Knot(i)*tscale for i in range(1,c.NbKnots()+1)],[c.Multiplicity(i) for i in range(1,c.NbKnots()+1)])
    return dict(type='nurbs',degree=c.Degree(),periodic=False,knots=kn,ctrl=[[c.Pole(i).X()*su,c.Pole(i).Y()*sv] for i in range(1,n+1)],weights=[c.Weight(i) for i in range(1,n+1)] if c.IsRational() else None)
def body(shape,name,pcurves=lambda e,f,stype:False,closed=True):
    vm=[];em=[];
    def ix(lst,s):
        for i,x in enumerate(lst):
            if x.IsSame(s): return i
        lst.append(s); return len(lst)-1
    V=[];E=[];C=[];L=[];F=[];es={}
    ex=TopExp_Explorer(shape,TopAbs_FACE)
    faces=[]
    while ex.More(): faces.append(Face(ex.Current())); ex.Next()
    hv={};he={}
    def vix(v):
        h=v.HashCode(2**30) if hasattr(v,'HashCode') else hash(v)
        for i in hv.setdefault(h,[]):
            if vm[i].IsSame(v): return i
        vm.append(v);V.append(dict(point=P(BRep_Tool.Pnt_s(v))));hv[h].append(len(vm)-1);return len(vm)-1
    def eix(e):
        h=e.HashCode(2**30) if hasattr(e,'HashCode') else hash(e)
        for i in he.setdefault(h,[]):
            if em[i].IsSame(e): return i
        fe=Edge(e.Oriented(TopAbs_FORWARD))
        c,r,ts=curve(fe)
        a=vix(TopExp.FirstVertex_s(fe,True)); b=vix(TopExp.LastVertex_s(fe,True))
        em.append(e);E.append(dict(start=a,end=b,range=r,curve=c));es[len(em)-1]=ts;he[h].append(len(em)-1);return len(em)-1
    for f in faces:
        s,direct,uvm=surf(f); rev=f.Orientation()==TopAbs_REVERSED
        same=(not rev)==direct
        ls=[]
        ow=BRepTools.OuterWire_s(f)
        w=TopExp_Explorer(f,TopAbs_WIRE)
        while w.More():
            wi=Wire(w.Current()); cs=[]
            we=BRepTools_WireExplorer(wi,f)
            seq=[]
            while we.More(): seq.append(we.Current()); we.Next()
            for e in seq:
                if BRep_Tool.Degenerated_s(e): continue
                i=eix(e); sm=(e.Orientation()==TopAbs_FORWARD)
                p=None
                if pcurves(e,f,s['type']):
                    p=pc(e,f,uvm,es[i])
                C.append(dict(edge=i,sense='same' if sm else 'reversed',pcurve=p)); cs.append(len(C)-1)
            def ends(c):
                e=E[C[c]['edge']]; return (e['start'],e['end']) if C[c]['sense']=='same' else (e['end'],e['start'])
            def ok(l): return all(ends(l[k])[1]==ends(l[(k+1)%len(l)])[0] for k in range(len(l)))
            if not ok(cs):
                r=cs[::-1]
                assert ok(r),'loop'
                n=[C[k] for k in r]
                for k,v in zip(cs,n): C[k]=v
            if cs: L.append(dict(coedges=cs,outer=wi.IsSame(ow))); ls.append(len(L)-1)
            w.Next()
        F.append(dict(sense='same' if same else 'reversed',loops=ls,surface=s))
    return dict(name=name,tolerance_m=1e-7,body_id='57'*16,vertices=V,edges=E,coedges=C,loops=L,faces=F,shells=[dict(faces=list(range(len(F))),closed=closed)])
def dump(b,path): json.dump(b,open(path,'w'))
