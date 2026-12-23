import numpy as np, zipfile, sys, struct
P='w1/parts/'
def solid(x,y,z,k=0):
    if k==0:
        a=(0<x<120)&(0<y<80)&(0<z<12); a&= not((40<x<60)and(12<y<24)); a&= not((104<x)and(y<20))
        return a or ((0<x<12)and(0<y<56)and(0<z<60)) or ((72<x<100)and(48<y<72)and(0<z<28))
    a=(0<x<100)&(0<y<60)&(0<z<20)
    return (a and not((20<x<44)and(16<y<40))) or ((60<x<100)and(0<y<24)and(0<z<48))
def mesh(h,k=0):
    N=(int(120/h),int(80/h),int(60/h)); S=np.zeros([n+2 for n in N],bool)
    for i in range(N[0]):
        for j in range(N[1]):
            for l in range(N[2]): S[i+1,j+1,l+1]=solid((i+.5)*h,(j+.5)*h,(l+.5)*h,k)
    vid={};V=[];F=[];nrm=[]
    def v(p):
        p=tuple(p)
        if p not in vid: vid[p]=len(V);V.append([c*h for c in p])
        return vid[p]
    for ax in range(3):
        u,w=(ax+1)%3,(ax+2)%3
        for s in(1,-1):
            T=S&~np.roll(S,-s,ax)
            for c in np.argwhere(T):
                b=c-1; o=b.copy(); 
                if s>0:o[ax]+=1
                eu=np.eye(3,dtype=int)[u];ew=np.eye(3,dtype=int)[w]
                q=[v(o),v(o+eu),v(o+eu+ew),v(o+ew)]
                if s<0:q=q[::-1]
                F+=[[q[0],q[1],q[2]],[q[0],q[2],q[3]]]; n=np.zeros(3);n[ax]=s; nrm+=[n,n]
    return np.array(V,float),np.array(F),np.array(nrm)
DEF=[((84,28,12),(0,0,1),.30,5.),((0,28,40),(-1,0,0),-.45,5.),((88,60,28),(0,0,1),.20,4.),((30,60,12),(0,0,1),-.25,5.)]
def scan(seed,k=0,sig=.01):
    V,F,N=mesh(2,k); rng=np.random.default_rng(seed); D=V.copy()
    if k==0:
        for c,n,a,s in DEF:
            c=np.array(c,float);n=np.array(n,float); ax=np.argmax(abs(n))
            on=np.abs(V[:,ax]-c[ax])<1e-6; d=np.linalg.norm(V-c,axis=1)
            D[on]+=(a*np.exp(-d[on]**2/2/s**2))[:,None]*n
    D+=rng.normal(0,sig,D.shape); return V,D,F,N
def rot(ax,deg):
    ax=np.array(ax,float);ax/=np.linalg.norm(ax);t=np.radians(deg);K=np.array([[0,-ax[2],ax[1]],[ax[2],0,-ax[0]],[-ax[1],ax[0],0]])
    return np.eye(3)+np.sin(t)*K+(1-np.cos(t))*K@K
R=rot((1,2,3),4.);T=np.array([5.,-3.,2.])
def mf(name,V,F,unit='millimeter'):
    x='<?xml version="1.0" encoding="UTF-8"?>\n<model unit="%s" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices>'%unit
    x+=''.join('<vertex x="%.6f" y="%.6f" z="%.6f"/>'%tuple(p) for p in V)+'</vertices><triangles>'+''.join('<triangle v1="%d" v2="%d" v3="%d"/>'%tuple(f) for f in F)
    x+='</triangles></mesh></object></resources><build><item objectid="1"/></build></model>'
    with zipfile.ZipFile(P+name,'w',zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml','<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels','<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model',x)
def stl(name,V,F):
    t=V[F].astype('<f4');n=np.cross(t[:,1]-t[:,0],t[:,2]-t[:,0]);n/=np.linalg.norm(n,axis=1)[:,None]
    a=np.zeros(len(F),dtype=[('n','<f4',3),('t','<f4',(3,3)),('a','<u2')]);a['n']=n;a['t']=t
    open(P+name,'wb').write(b'x'*80+struct.pack('<I',len(F))+a.tobytes())
def mv(D):return D@R.T+T
def comp(D,F):
    u,i=np.unique(F,return_inverse=True);return D[u],i.reshape(F.shape)
if __name__=='__main__':
    V,F,N=mesh(4); mf('bracket-target.3mf',V,F); stl('bracket-target.stl',V,F); print('target',len(V),len(F),V.min(0),V.max(0))
    _,D,F,N=scan(1); mf('bracket-scan.3mf',mv(D),F); stl('bracket-scan.stl',mv(D),F); print('scan',len(D),len(F),mv(D).min(0),mv(D).max(0))
    d=np.array([.3,-.2,1]);d/=np.linalg.norm(d);k=N@d>.1; v,f=comp(mv(D),F[k]); mf('bracket-oneside.3mf',v,f); print('oneside',len(v),len(f))
    mf('bracket-inside-out.3mf',mv(D),F[:,::-1])
    mf('bracket-inch.3mf',mv(D)/25.4,F,'inch'); stl('bracket-inch.stl',mv(D)/25.4,F)
    _,D2,F2,_=scan(2); D2=D2@rot((0,1,0),-3).T+[1,8,-4]; mf('bracket-scan-second.3mf',D2,F2)
    V,F,N=mesh(4,1); mf('other-part-target.3mf',V,F)
    b=open(P+'bracket-scan.3mf','rb').read(); open(P+'broken.3mf','wb').write(b[:len(b)//2]); open(P+'letter.3mf','w').write('Dear customer,\n'); open(P+'notes.txt','w').write('hello')
