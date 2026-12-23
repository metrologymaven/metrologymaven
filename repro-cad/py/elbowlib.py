import math,numpy as np,conv
from OCP.GeomAPI import GeomAPI_Interpolate;from OCP.TColgp import TColgp_HArray1OfPnt;from OCP.TColStd import TColStd_HArray1OfReal;from OCP.gp import gp_Pnt
def inter(t,uv):
    h=TColgp_HArray1OfPnt(1,len(t));T=TColStd_HArray1OfReal(1,len(t))
    for i,(a,p) in enumerate(zip(t,uv)): h.SetValue(i+1,gp_Pnt(p[0],p[1],0));T.SetValue(i+1,float(a))
    g=GeomAPI_Interpolate(h,T,False,1e-12);g.Perform();k=conv.nurbs3(g.Curve());k['ctrl']=[[p[0]*1e3,p[1]*1e3] for p in k['ctrl']];return k
def fix(b,k,a):
    """seam edges: rational arcs of angle a about y, squeezed by k along x -> ellipses with the circle's angle as parameter; pcurves follow"""
    for f in b['faces']:
        q=f['surface'];C=[b['coedges'][c] for l in f['loops'] for c in b['loops'][l]['coedges']];E=[c['edge'] for c in C]
        for e in set(E):
            if E.count(e)<2: continue
            d=b['edges'][e];c=d['curve'];assert c['type']=='nurbs' and c['degree']==2 and len(c['ctrl'])==3 and c['weights'],c['type']
            p=np.array(c['ctrl']);u=p/[k,1,1]               # the circle before
            m=(u[0]+u[2])/2;cm=u[1]-m;al=2*math.acos(min(1,c['weights'][1]/c['weights'][0]));rr=np.linalg.norm(u[2]-u[0])/2/math.sin(al/2);ctr=u[1]-cm/np.linalg.norm(cm)*rr/math.cos(al/2)
            n=np.cross(u[0]-ctr,u[2]-ctr);n/=np.linalg.norm(n)      # +-y
            ph=lambda w:math.atan2(np.dot(np.cross(X,w-ctr),n),np.dot(w-ctr,X))
            X=np.array([0,0,1.]) ;t0=ph(u[0]);t1=ph(u[2]);t1=t1 if t1>t0 else t1+2*math.pi
            # circle: ctr+rr(cos t X + sin t nxX); x squeezed by k: axes rr along z, k*rr along x; z is the long one
            Y=np.cross(n,X);old0,old1=d['range']
            d['curve']=dict(type='ellipse',semi_axis_1=float(rr),semi_axis_2=float(k*rr),origin=(ctr*[k,1,1]).tolist(),axis=n.tolist(),ref_dir=X.tolist());d['range']=[t0,t1]
            for z in C:
                if z['edge']!=e: continue
                w=z['pcurve'];A,B=np.array(w['ctrl'][0]),np.array(w['ctrl'][-1]);t=np.linspace(t0,t1,301);s=(np.tan((t-(t0+t1)/2)/2)/math.tan(al/4)+1)/2
                z['pcurve']=inter(t,[A+(B-A)*x for x in s])
