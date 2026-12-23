import subprocess,contextlib
exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/gen.py').read())
_only=None
def moved1(shape,d,i,seed=1,mode='bump'):
    """only edge number i"""
    shape=BRepBuilderAPI_Copy(shape,True,False).Shape(); random.seed(seed); b=BRep_Builder()
    es=[TopoDS.Edge_s(e) for e in uniq(shape,TopAbs_EDGE)]; es=[e for e in es if not BRep_Tool.Degenerated_s(e)]
    if i>=len(es): return None,None
    e=es[i]; a=BRepAdaptor_Curve(e); f,g=a.FirstParameter(),a.LastParameter()
    c=GeomConvert.CurveToBSplineCurve_s(Geom_TrimmedCurve(BRep_Tool.Curve_s(e,f,g),f,g))
    if c.IsPeriodic(): c.SetNotPeriodic()
    while c.NbPoles()<6:
        if c.Degree()<5: c.IncreaseDegree(c.Degree()+1)
        else: c.InsertKnot((c.FirstParameter()+c.LastParameter())/2)
    n=c.NbPoles(); v=[random.gauss(0,1) for _ in range(3)]; h=math.hypot(*v)
    for k in range(2,n):
        q=c.Pole(k); w=math.sin(math.pi*(k-1)/(n-1))*d/h; c.SetPole(k,P(q.X()+v[0]*w,q.Y()+v[1]*w,q.Z()+v[2]*w))
    b.UpdateEdge(e,c,TopLoc_Location(),max(2*d,1e-7)); b.Range(e,f,g,False)
    for x in each(e,TopAbs_VERTEX): b.UpdateVertex(TopoDS.Vertex_s(x),max(2*d,1e-7))
    seam=sum(1 for q in each(shape,TopAbs_EDGE) if q.IsSame(e))
    m=mid(e); return shape,(BRepAdaptor_Curve(e).GetType().name,[round(x,3) for x in m])
def run(lst,out,th=3,lim=60,exe='r3_new'):
    open(out+'.l','w').write('\n'.join(lst)+'\n')
    subprocess.run([F+'/'+exe,str(th),str(lim)],stdin=open(out+'.l'),stdout=open(out,'w'))
F='/tmp/claude-0/s/699945724106/scratchpad/rev3-files'
