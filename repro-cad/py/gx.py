# bodies whose edges lie off their faces; JSON takes edges and pcurves of S0 and surfaces of S1. seeds: argv
import sys,math,copy,json,numpy as np,random,traceback
sys.path.insert(0,'py')
import conv,parts,pt
from OCP.gp import *;from OCP.BRepPrimAPI import *;from OCP.BRepAlgoAPI import *;from OCP.BRepBuilderAPI import *;from OCP.TopAbs import *
from OCP.BRepAdaptor import BRepAdaptor_Curve,BRepAdaptor_Surface;from OCP.BRep import BRep_Tool
from OCP.GeomAPI import GeomAPI_Interpolate;from OCP.TColgp import TColgp_HArray1OfPnt;from OCP.TColStd import TColStd_HArray1OfReal
from OCP.BRepLProp import BRepLProp_SLProps;from OCP.BRepCheck import BRepCheck_Analyzer;from OCP.BRepExtrema import BRepExtrema_DistShapeShape
old_pc=conv.pc
def pc(e,f,uvm,ts):
    r=old_pc(e,f,uvm,ts)
    if r is not None or BRepAdaptor_Surface(f).GetType().name!='GeomAbs_Plane': return r
    a=BRepAdaptor_Curve(conv.Edge(e.Oriented(TopAbs_FORWARD)));t0,t1=a.FirstParameter(),a.LastParameter();n=max(8,int(200*(t1-t0)/6.283))
    pl=BRepAdaptor_Surface(f).Plane();o=pl.Location();x=pl.XAxis().Direction();y=pl.YAxis().Direction()
    h=TColgp_HArray1OfPnt(1,n+1);T=TColStd_HArray1OfReal(1,n+1)
    for i in range(n+1):
        t=t0+(t1-t0)*i/n;q=gp_Vec(o,a.Value(t));h.SetValue(i+1,gp_Pnt(q.Dot(gp_Vec(x)),q.Dot(gp_Vec(y)),0));T.SetValue(i+1,t)
    g=GeomAPI_Interpolate(h,T,False,1e-9);g.Perform();c=g.Curve();k=conv.nurbs3(c,ts);(su,_),(sv,_)=uvm
    k['ctrl']=[[p[0]*1e3*su,p[1]*1e3*sv] for p in k['ctrl']];return k
conv.pc=pc
def S(x): return parts.solid1_or(x)
def prism(pl,h,z0=0): return S(BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(parts.poly([(x,y,z0) for x,y in pl])).Face(),gp_Vec(0,0,h)).Shape())
def shift(pl,g):  # counter-clockwise polygon; side i moves outwards by g[i]
    n=len(pl);L=[]
    for i in range(n):
        a,b=np.array(pl[i],float),np.array(pl[(i+1)%n],float);d=(b-a)/np.linalg.norm(b-a);m=np.array([d[1],-d[0]]);L.append((m,m@a+g[i]))
    return [tuple(np.linalg.solve(np.array([L[i-1][0],L[i][0]]),[L[i-1][1],L[i][1]])) for i in range(n)]
def half(m,c,B=2000.):  # solid m.x<c
    m=np.array(m)/np.linalg.norm(m);return BRepPrimAPI_MakeBox(gp_Ax2(gp_Pnt(*(m*c)),gp_Dir(*(-m))).Translated(gp_Vec(*(0*m))),1,1,1) ,m,c
def halves(H):  # intersection of half spaces
    s=BRepPrimAPI_MakeBox(gp_Pnt(-999,-999,-999),1998.,1998.,1998.).Shape()
    for m,c in H:
        m=np.array(m,float);m/=np.linalg.norm(m);f=BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(*(m*c)),gp_Dir(*m)),-4000.,4000.,-4000.,4000.).Face()
        s=BRepAlgoAPI_Cut(s,BRepPrimAPI_MakePrism(f,gp_Vec(*(m*5000))).Shape()).Shape()
    return S(s)
def sg(R,g): return R.choice([-1,1])*g
def fam(k,R,g):
    """returns S0,S1,(nurbs shift by face test) """
    if k=='tip1' or k=='tip2':
        T=math.radians(R.choice([90,60,45,30,20,15,10,7,5]));pl=[(0,0),(250,0),(250*math.cos(T),250*math.sin(T))]
        d=[sg(R,g),0,0] if k=='tip1' else [sg(R,g),0,sg(R,g*R.uniform(.3,1))]
        return prism(pl,180.),prism(shift(pl,d),180.)
    if k=='groove':  # a notch in a block, sharp and concave at its bottom, mixed vertices at its ends
        T=math.radians(R.choice([90,60,30,15,8]));h=40;w=h*math.tan(T/2);x=R.uniform(-20,20)
        pl=[(-120,-80),(120,-80),(120,50),(x+w,50),(0,50-h),(x-w,50),(-120,50)]
        d=[0]*7
        for i in(3,4): d[i]=R.choice([0,sg(R,g),sg(R,g*.5)])
        if d==[0]*7:d[3]=g
        return prism(pl,180.),prism(shift(pl,d),180.)
    if k=='mixed':  # an L and a step: convex and concave edges meet at vertices
        a=R.uniform(20,60);b=R.uniform(20,60);t=math.radians(R.uniform(-30,30))
        def mk(e):
            u=BRepPrimAPI_MakeBox(gp_Pnt(-100,-80,0),200.,160.,40+e[0]).Shape();ang=t
            pl=shift([(0,-80),(100+0.,-80),(100,80),(80*math.tan(ang),80)],[0,0,0,e[1]])
            p2=shift([(-100,-80),(100,-80),(100,b),(-100,b)],[0,0,e[2],0])
            v=BRepAlgoAPI_Common(prism(pl,60+a),prism(p2,60+a)).Shape()
            return S(BRepAlgoAPI_Fuse(u,v).Shape())
        return mk([0,0,0]),mk([sg(R,g),sg(R,g),sg(R,g*.6)])
    if k=='corner':  # tetrahedron with random, often sharp, corners: all faces may move
        while 1:
            P=np.array([[R.uniform(-1,1)*s for s in(150,120,R.choice([15,40,120]))] for _ in range(4)]);v=np.linalg.det(P[1:]-P[0])/6
            if abs(v)<2e4: continue
            c=P.mean(0);H=[]
            for i in range(4):
                q=[P[j] for j in range(4) if j!=i];m=np.cross(q[1]-q[0],q[2]-q[0]);m/=np.linalg.norm(m)
                if m@(c-q[0])>0:m=-m
                H.append((m,m@q[0]))
            d=[R.choice([0,sg(R,g),sg(R,g*R.random())]) for _ in range(4)]
            if any(d): break
        return halves(H),halves([(m,c+e) for (m,c),e in zip(H,d)])
    if k=='pyr':  # opposite walls of a pyramid meet only in its top; the four walls do not meet in one point any more
        h=150;a=h*math.tan(math.radians(R.choice([2.5,5,10,20])));b=h*math.tan(math.radians(R.choice([10,30,45])))
        W=[((h,0,a),a*h),((-h,0,a),a*h),((0,h,b),b*h),((0,-h,b),b*h)]
        H=[(np.array(m,float)/np.linalg.norm(m),c/np.linalg.norm(m)) for m,c in W]+[(np.array([0,0,-1.]),0.)]
        d=[sg(R,g)]*2+[0,0,0] if R.random()<.5 else [sg(R,g) if R.random()<.6 else 0 for _ in range(4)]+[0]
        if not any(d): d[0]=-g
        return halves(H),halves([(m,c+e) for (m,c),e in zip(H,d)])
    if k=='cylobl':
        r=R.uniform(40,70);t=math.radians(R.choice([15,25,40,60]))  # angle of the plane to the axis
        e=[sg(R,g),0] if R.random()<.5 else [0,sg(R,g)]
        def mk(e):
            c=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0,0,-600),gp_Dir(0,0,1)),r+e[0],1200.).Shape();m=np.array([math.cos(t),0,math.sin(t)])
            f=BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(*(m*e[1])),gp_Dir(*m)),-3000.,3000.,-3000.,3000.).Face();x=BRepAlgoAPI_Cut(c,BRepPrimAPI_MakePrism(f,gp_Vec(*(m*4000))).Shape()).Shape()
            return S(BRepAlgoAPI_Common(x,BRepPrimAPI_MakeBox(gp_Pnt(-500,-500,-500),1000.,1000.,1000.).Shape()).Shape())
        return mk([0,0]),mk(e)
    if k=='cone':
        r=R.uniform(70,120);h=r*math.tan(math.radians(R.choice([7,15,30,45])));e=R.choice([-1,1])*g;w=R.random()<.5
        def mk(x): # wall moved by x along its normal, or base by x
            sl=math.hypot(r,h);H=h+(x*sl/r if w else 0);Rr=r*H/h;z=0 if w else -x;R0=Rr*(H-z)/H
            return S(BRepPrimAPI_MakeCone(gp_Ax2(gp_Pnt(0,0,z),gp_Dir(0,0,1)),R0,R0*(20/(H-z)) if 0 else 0.,H-z).Shape())
        return mk(0),mk(e)
    if k=='lens':
        Q=R.uniform(120,200);a=math.radians(R.choice([10,20,35]));z=Q*math.cos(a);e=[sg(R,g),0] if R.random()<.5 else [0,sg(R,g)]
        def mk(e): return S(BRepAlgoAPI_Common(BRepPrimAPI_MakeSphere(Q+e[0]).Shape(),BRepPrimAPI_MakeBox(gp_Pnt(-300,-300,z+e[1]),600.,600.,600.).Shape()).Shape())
        return mk([0,0]),mk(e)
    if k=='tor':
        M=R.uniform(60,90);m=R.uniform(15,25);z=m*math.cos(math.radians(R.choice([12,20,35])));e=sg(R,g);w=R.random()<.5
        def mk(x): return S(BRepAlgoAPI_Common(BRepPrimAPI_MakeTorus(M,m+(x if w else 0)).Shape(),BRepPrimAPI_MakeBox(gp_Pnt(-300,-300,z+(0 if w else x)),600.,600.,600.).Shape()).Shape())
        return mk(0),mk(e)
    if k=='blade':  # two spline walls meet in two sharp edges
        T=R.uniform(6,25);c=R.uniform(-4,4)
        def up(s,o,ofs):
            h=TColgp_HArray1OfPnt(1,7)
            for i in range(7):
                x=-140+280*i/6.;h.SetValue(i+1,gp_Pnt(x,s*T*(1-(x/120)**2)+c*math.sin(x/50)+ofs,0))
            I=GeomAPI_Interpolate(h,False,1e-7);I.Perform();E=BRepBuilderAPI_MakeEdge(I.Curve()).Edge();a,b=I.Curve().StartPoint(),I.Curve().EndPoint()
            w=BRepBuilderAPI_MakeWire(E);p=[b,gp_Pnt(140,-s*200,0),gp_Pnt(-140,-s*200,0),a]
            for q,r_ in zip(p,p[1:]): w.Add(BRepBuilderAPI_MakeEdge(q,r_).Edge())
            return BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(w.Wire()).Face(),gp_Vec(0,0,200)).Shape()
        e=sg(R,g)
        return S(BRepAlgoAPI_Common(up(1,0,0),up(-1,0,0)).Shape()),S(BRepAlgoAPI_Common(up(1,0,e),up(-1,0,0)).Shape()),e
    if k in('wave','wave90'):  # the edge itself is bent out of both faces, more in the middle
        T=math.radians(90 if k=='wave90' else R.choice([60,45,30,15,8]));pl=[(0,0),(250,0),(250*math.cos(T),250*math.sin(T))];s=prism(pl,180.);return s,s
def points(s,n,r,g):
    E=[conv.Edge(e) for e in pt.each(s,TopAbs_EDGE) if not BRep_Tool.Degenerated_s(conv.Edge(e))];V=[conv.Vertex(v) for v in pt.each(s,TopAbs_VERTEX)];o=[]
    A=[BRepAdaptor_Curve(e) for e in E]
    # sharp edges first: measure the angle by the faces there is not needed, every edge gets its share
    def rd():v=r.normal(size=3);return v/np.linalg.norm(v)
    while len(o)<n:
        if r.uniform()<.3: q=BRep_Tool.Pnt_s(V[r.integers(len(V))]);t=None
        else:
            a=A[r.integers(len(A))];t=r.uniform(a.FirstParameter(),a.LastParameter());q=gp_Pnt();w=gp_Vec();a.D1(t,q,w)
        q=np.array([q.X(),q.Y(),q.Z()]);d=rd()
        if t is not None and w.Magnitude()>0: w=np.array([w.X(),w.Y(),w.Z()]);w/=np.linalg.norm(w);d-=(d@w)*w;d/=np.linalg.norm(d)
        o.append(q+d*10**r.uniform(math.log10(max(g,1e-4)*.5),.5))
    return np.array(o)
def main(seed,per,N,ks):
    names=[]
    for k in ks:
        for j in range(per):
            g=[.001,.003,.01,.03][j%4];nm='%s_%d_%d'%(k,seed,j);R=random.Random(nm)
            try:
                x=fam(k,R,g);s0,s1=x[0],x[1]
                if not(BRepCheck_Analyzer(s0).IsValid() and BRepCheck_Analyzer(s1).IsValid()): print(nm,'occ invalid');continue
                b=conv.body(s0,nm,pcurves=lambda e,f,t:True);diag=float(np.linalg.norm(np.ptp([v['point'] for v in b['vertices']],axis=0)))
                if k in('wave','wave90'):
                    for e in b['edges']:
                        if R.random()<.6:
                            a=np.array(b['vertices'][e['start']]['point']);c=np.array(b['vertices'][e['end']]['point']);u=(c-a)/np.linalg.norm(c-a);v=np.array([R.gauss(0,1) for _ in range(3)]);v-=v@u*u;v*=g*1e-3/np.linalg.norm(v)
                            t0,t1=e['range'];m=6;ctrl=[(a+(c-a)*i/m) for i in range(m+1)];hi=R.choice([[3],[1],[2,3,4],[5]]);
                            for i in hi: ctrl[i]=ctrl[i]+v
                            kn=[t0]*2+[t0+(t1-t0)*i/m for i in range(1,m)]+[t1]*2  # degree 1 polyline would crease: take degree 3 with uniform inner knots (Greville nodes linear)
                            p=3;kn=[t0]*4+[t0+(t1-t0)*i/(m-2) for i in range(1,m-2)]+[t1]*4;nn=m+1
                            gv=[sum(kn[i+1:i+4])/3 for i in range(nn)];cc=[a+(c-a)*(q-t0)/(t1-t0) for q in gv]
                            for i in hi: cc[i]=cc[i]+v
                            e['curve']=dict(type='nurbs',degree=3,periodic=False,knots=kn,ctrl=[list(map(float,q)) for q in cc],weights=None)
                else:
                    b1=conv.body(s1,nm,pcurves=lambda e,f,t:False)
                    if [f['surface']['type'] for f in b1['faces']]!=[f['surface']['type'] for f in b['faces']]:
                        if k!='pyr': print(nm,'other faces');continue
                    M=[]
                    for f in b['faces']:
                        q=f['surface']
                        if q['type']=='nurbs':
                            y=np.mean([c[1] for c in q['ctrl']]);
                            M.append(f);continue
                        # the face of S1 of the same kind and nearly the same place
                        best=None
                        for h in b1['faces']:
                            z=h['surface']
                            if z['type']!=q['type']: continue
                            if q['type']=='plane':
                                n0,n1=np.array(q['axis']),np.array(z['axis'])
                                if abs(abs(n0@n1)-1)>1e-9: continue
                                e=abs(n0@(np.array(z['origin'])-q['origin']));w=float(n0@(np.array(z['origin'])-q['origin']))
                                if best is None or e<best[0]: best=(e,'p',w*n0)
                            else:
                                y=copy.deepcopy(z);e=sum(abs(np.array(z['origin'])-q['origin']));best=(e,'s',y) if best is None or e<best[0] else best
                        if best is None or best[0]>1e-3: raise Exception('no face')
                        if best[1]=='p': q['origin']=[float(a+c) for a,c in zip(q['origin'],best[2])]
                        elif q['type']=='cone' and abs((best[2]['radius']/math.tan(q['half_angle'])-q['radius']/math.tan(q['half_angle']))-sum(-(a-c)*d for a,c,d in zip(best[2]['origin'],q['origin'],q['axis']))*-1)<1e-12: pass  # the same cone, only told from another place
                        else:
                            for key in('radius','origin','major_radius','minor_radius'):
                                if key in q: q[key]=best[2][key]
                    if M:
                        e=x[2]*1e-3;up=max(M,key=lambda f:np.mean([c[1] for c in f['surface']['ctrl']]));up['surface']['ctrl']=[[c[0],c[1]+e,c[2]] for c in up['surface']['ctrl']]
                conv.dump(b,'fixtures/geo/cad/topo/x/%s.json'%nm);r=np.random.default_rng(abs(hash((seed,j,len(k))))%2**32);P=points(s0,N,r,g)
                (P*1e-3).astype('<f8').tofile('pts/%s.bin'%nm);D0=pt.occ(s0,P);D1=D0 if s1 is s0 else pt.occ(s1,P);np.save('pts/%s.npy'%nm,np.c_[D0,D1]);names.append((nm,g,diag))
            except Exception as e: print(nm,repr(e)[:160])
    json.dump(names,open('out/x_%d.names'%seed,'w'));print(len(names))
if __name__=='__main__': main(int(sys.argv[1]),int(sys.argv[2]),int(sys.argv[3]),sys.argv[4:] or ['tip1','tip2','groove','mixed','corner','pyr','cylobl','cone','lens','tor','blade','wave','wave90'])
