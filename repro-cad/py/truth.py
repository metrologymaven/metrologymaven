# side from the curve itself (no OCCT) for every WRONG that csecj.py listed: python truth.py SEED...
import json,numpy as np,sys
A_=sys.argv;sys.argv=['x'];exec(open('py/xsec.py').read().split('bad={}')[0]);sys.argv=A_
def inside(P,q):
    a,b=P[:-1],P[1:];h=(a[:,1]>q[1])!=(b[:,1]>q[1]);x=a[h,0]+(q[1]-a[h,1])*(b[h,0]-a[h,0])/(b[h,1]-a[h,1]);return np.count_nonzero(x>q[0])%2==1
def tt(k): 
    L=k[-1]-k[0];g=np.geomspace(1e-7,.5,600)*L;return np.unique(np.concatenate([[k[0]],k[0]+g,k[-1]-g,[k[-1]],np.linspace(k[0],k[-1],6001)]))
C={}
def loops(nm,k):
    if nm in C: return C[nm]
    b=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm));o=[]
    for f in b['faces']:
        s=f['surface']
        if s['type']!='nurbs': continue
        A=np.array(s['ctrl']).reshape(s['n_u'],s['n_v'],3)*1e3;ku,kv=np.array(s['knots_u']),np.array(s['knots_v'])
        if k in('ring','ring2'): o=(dB(np.stack([np.hypot(A[:,0,0],A[:,0,1])/np.hypot(*(A[0,0,:2]/A[0,0,0]))/ (1),A[:,0,2]],1),ku,tt(ku)),A,ku,kv)
        else:
            if s['n_u']<s['n_v']: A=A.transpose(1,0,2);ku,kv=kv,ku
            t=tt(ku);o.append((dB(A[:,0,:],ku,t),dB(A[:,-1,:],ku,t)))
    C[nm]=o;return o
def side(nm,k,p):
    o=loops(nm,k)
    if k in('ext','two','tilt','loft'):   # straight walls: the section at the height of p
        z0=o[0][0][0,2];z1=o[0][1][0,2]
        if (p[2]-z0)*(p[2]-z1)>=0: return 1
        n=0
        for a,b in o: w=(p[2]-a[0,2])/(b[0,2]-a[0,2]);n+=inside(((1-w)*a+w*b)[:,:2],p)
        return -1 if n%2 else 1
    if k in('ring','ring2'):
        P,A,ku,kv=o;v=np.linspace(kv[0],kv[-1],400001);i0=int(np.argmax(np.abs(A[:,0,0])));H=dB(A[i0,:,:2]/A[i0,0,0],kv,v);an=np.unwrap(np.arctan2(H[:,1],H[:,0]));
        if an[-1]<an[0]: an,H=an[::-1],H[::-1]
        x=an[0]+(np.arctan2(p[1],p[0])-an[0])%(2*np.pi);rho=np.hypot(np.interp(x,an,H[:,0]),np.interp(x,an,H[:,1]));P2=dB(np.stack([A[:,0,0],A[:,0,2]],1),ku,tt(ku));return -1 if inside(P2,(np.hypot(p[0],p[1])/rho,p[2])) else 1
    return 0
if __name__=='__main__':
    import collections;c=collections.Counter();L=[]
    for q in sys.argv[1:]:
        for z in json.load(open('out/csecj_%s.json'%q)):
            if z[0]=='REFUSED' or 'WRONG' not in z[0]: continue
            nm,v=z[1].rsplit('_',1);k=nm[1:].split('_')[0]
            if v.startswith('g3'): continue
            s=side(nm,k,np.array(z[-1]));r=[x for x in z if isinstance(x,str) and len(x)>60][-1].split();mine=np.sign(float(r[1])) if r[0]=='V' else 0
            w='no formula' if s==0 else 'curve agrees with us, OCCT is wrong' if s==mine else 'really WRONG'
            c[z[0],v,w]+=1
            if w!='curve agrees with us, OCCT is wrong': L.append((w,*z))
    for k in sorted(c): print(k,c[k])
    for l in L[:25]: print(*l)
