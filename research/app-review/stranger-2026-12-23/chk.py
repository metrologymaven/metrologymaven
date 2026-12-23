import sys;sys.path.insert(0,'.')
import numpy as np
from make import *
from scipy.spatial import cKDTree
def cptri(p,a,b,c):
    ab=b-a;ac=c-a;ap=p-a;d=lambda x,y:np.einsum('ij,ij->i',x,y)
    n=np.cross(ab,ac);best=None
    d1,d2=d(ab,ap),d(ac,ap);d00,d01,d11=d(ab,ab),d(ab,ac),d(ac,ac);den=d00*d11-d01**2
    v=(d11*d1-d01*d2)/den;w=(d00*d2-d01*d1)/den
    q=a+v[:,None]*ab+w[:,None]*ac;ins=(v>=0)&(w>=0)&(v+w<=1);D=np.where(ins,np.linalg.norm(p-q,axis=1),1e9);Q=q
    for s,e in((a,b),(b,c),(c,a)):
        t=np.clip(d(p-s,e-s)/d(e-s,e-s),0,1);r=s+t[:,None]*(e-s);dd=np.linalg.norm(p-r,axis=1);m=dd<D-1e-12;Q=np.where(m[:,None],r,Q);D=np.where(m,dd,D)
    return Q,D
class Tgt:
    def __init__(s,k=0):
        V,F,N=mesh(4,k);s.t=V[F];s.n=N;s.tree=cKDTree(s.t.mean(1))
    def near(s,p,k=24):
        _,I=s.tree.query(p,k);n=len(p);P=np.repeat(p,k,0);T=s.t[I.ravel()]
        Q,D=cptri(P,T[:,0],T[:,1],T[:,2]);D=D.reshape(n,k);j=D.argmin(1);r=np.arange(n)
        q=Q.reshape(n,k,3)[r,j];
        N=s.n[I];tie=np.abs(D-D.min(1)[:,None])<1e-7
        pr=np.abs(np.einsum('ij,ikj->ik',p-q,N));pr[~tie]=-1;jj=pr.argmax(1);nn=N[r,jj]
        return q,D.min(1),nn,np.sign(np.einsum('ij,ij->i',p-q,nn))
def icp(p,tg,it=60):
    Rr=np.eye(3);tt=np.zeros(3);x=p.copy()
    for _ in range(it):
        q,d,n,s=tg.near(x);u=x-q;m=d>1e-12;nn=n.copy();nn[m]=u[m]/d[m,None]
        c=x.mean(0);A=np.c_[np.cross(x-c,nn),nn];b=-np.einsum('ij,ij->i',u,nn);h=np.linalg.lstsq(A,b,rcond=None)[0]
        w=h[:3];a=np.linalg.norm(w);dR=rot(w,np.degrees(a)) if a>1e-14 else np.eye(3)
        x=(x-c)@dR.T+c+h[3:];Rr=dR@Rr;tt=dR@(tt-c)+c+h[3:]
        if a<1e-9 and np.linalg.norm(h[3:])<1e-9:break
    return x,Rr,tt
def st(s,d): 
    e=s*d;print('n',len(e),'min %.4f max %.4f mean %.4f rms %.4f meanabs %.4f std %.4f'%(e.min(),e.max(),e.mean(),np.sqrt((e**2).mean()),d.mean(),e.std()));return e
if __name__=='__main__':
    tg=Tgt();_,D,F,N=scan(1);p=mv(D)
    print('ordinary');x,Rr,tt=icp(p,tg);q,d,n,s=tg.near(x);e=st(s,d);print(' max at',x[e.argmax()],'min at',x[e.argmin()])
    print(' true pose:');q,d2,n2,s2=tg.near(D);st(s2,d2)
    # triangle centroid / area weighted
    for t in(.05,.1,.2):print(' within',t,(np.abs(e)<=t).sum(),(np.abs(e)<=t).mean())
    print(' angle',np.degrees(np.arccos((np.trace(Rr@R)-1)/2)),'rot',np.degrees(np.arccos((np.trace(Rr)-1)/2)),'t',tt, 'residual pos',np.linalg.norm(x-D,axis=1).max())
    print('oneside');dd=np.array([.3,-.2,1]);dd/=np.linalg.norm(dd);k=N@dd>.1;v,f=comp(p,F[k]);x,Rr,tt=icp(v,tg);q,d,n,s=tg.near(x);e=st(s,d);print(' max at',x[e.argmax()],'min at',x[e.argmin()])
