# judge: python csecj.py BEFORE AFTER SEEDS...   side of deviation and of Incid::signed against OCCT (asked again at 41 places) and, for straight walls, against the curve
import sys;sys.path.insert(0,'py')
import json,numpy as np,subprocess,collections,pt,re
from concurrent.futures import ThreadPoolExecutor
from OCP.gp import gp_Pnt;from OCP.BRepClass3d import BRepClass3d_SolidClassifier;from OCP.TopAbs import *
A,B=sys.argv[1:3];I={}
for s in sys.argv[3:]: I.update(json.load(open('out/c_%s.json'%s)))
def ask(b,n):
    try: return [l.split() for l in subprocess.run(['nice','./'+b,'sg','d/'+n,'pts/%s.bin'%I[n][0]],capture_output=True,text=True,timeout=90).stdout.split('\n') if l]
    except subprocess.TimeoutExpired: return []
rg=np.random.default_rng(3)
def vote(c,p,d):
    n=0
    for _ in range(41):
        v=rg.normal(size=3);v*=.7*d*rg.uniform()**.33/np.linalg.norm(v);c.Perform(gp_Pnt(*(p+v)),1e-10);n+=c.State()==TopAbs_IN
    return 1 if n<=10 else -1 if n>=31 else 0
def poly(sec):   # cubic clamped spline of the poles, 6000 places
    p=np.array(sec['poles']);n=len(p);k=np.concatenate([[0]*3,np.arange(n-2),[n-3]*3]).astype(float);t=np.linspace(0,n-3,6001);j=np.clip(np.searchsorted(k,t,'right')-1,3,n-1);d=[p[j-3+i].copy() for i in range(4)]
    for r in range(1,4):
        for i in range(3,r-1,-1): a=((t-k[j-3+i])/(k[j+1+i-r]-k[j-3+i]))[:,None];d[i]=(1-a)*d[i-1]+a*d[i]
    return d[3]
def inside(P,q):
    a,b=P[:-1],P[1:];h=(a[:,1]>q[1])!=(b[:,1]>q[1]);x=a[h,0]+(q[1]-a[h,1])*(b[h,0]-a[h,0])/(b[h,1]-a[h,1]);return np.count_nonzero(x>q[0])%2==1
N=list(I);T={};S=[];K={};X=collections.Counter()
with ThreadPoolExecutor(3) as ex: R=ex.map(lambda n:(ask(A,n),ask(B,n)),N)
for n,(a,b) in zip(N,R):
    nm,deg,tooth,k,v=I[n]
    if nm not in K:
        D=np.load('pts/%s.npy'%nm);P=np.fromfile('pts/%s.bin'%nm).reshape(-1,3)*1e3;cl=BRepClass3d_SolidClassifier(pt.read(nm));sec=json.load(open('out/%s.sec'%nm));w=np.where(np.abs(D)>2e-5,np.sign(D),0).astype(int);asked=set()
        if k=='ext':
            C=poly(sec)
            for i,p in enumerate(P):
                if w[i] and abs(D[i])>1e-4:
                    s=-1 if 0<p[2]<sec['H'] and inside(C,p) else 1;X['curve = occt' if s==w[i] else 'curve != occt']+=1
                    if s!=w[i]: w[i]=s
                    asked.add(i)
        K[nm]=(D,P,w,sec['level'],asked,cl)
    D,P,w,L,asked,cl=K[nm];t=T.setdefault((k,v),collections.Counter());t['bodies']+=1
    if len(a)<2 or len(b)<2 or len(a)!=len(b): t['REFUSED %d %d'%(len(a),len(b))]+=1;S.append(('REFUSED',n,a[:1],b[:1]));continue
    g=float(v[1:])*1e3 if v[0]=='g' else 0
    for i,(x,y) in enumerate(zip(a,b)):
        if i not in asked and w[i] and any(l[0]=='V' and float(l[1])*w[i]<0 or l[2] in('Outside','Inside') and (l[2]=='Outside')!=(w[i]>0) for l in(y,)): asked.add(i);w[i]=vote(cl,P[i],abs(D[i]))
        t['pts']+=1;t['same']+=x==y;z=[]
        for l in(x,y):
            u=[]
            if l[0]=='E' or 'lost' in l[2:4]: u=['refused']*2
            elif len(l)>4 and abs(float(l[4])*1e3-abs(D[i]))>1e-4+2*g: u=['dist']*2
            else:
                u.append('silent' if l[0]!='V' else 'right' if not w[i] or float(l[1])*w[i]>0 or abs(D[i])<3*g else 'WRONG')
                u.append('silent' if l[2] not in('Outside','Inside') else 'right' if not w[i] or (l[2]=='Outside')==(w[i]>0) or abs(D[i])<3*g else 'WRONG')
            z.append(u)
        for q in(0,1):
            c='sg ' if q else ''
            if z[0][q]!=z[1][q]: t[c+z[0][q]+'->'+z[1][q]]+=1
            elif z[1][q]!='right': t[c+'still '+z[1][q]]+=1
        t['differ dev/signed']+=z[1][0]!=z[1][1]
        if 'WRONG' in z[1] or z[1][0]!=z[1][1] or (z[0][0]=='right' and z[1][0]!='right'): S.append((z[0][0]+'->'+z[1][0]+'/'+z[1][1],n,i,'deg',deg,'tooth' if tooth else 'notch',L[i],'occ',round(float(D[i]),5),'side',int(w[i]),' '.join(x[:3])[:60],'|',' '.join(y[:10]),P[i].round(5).tolist()))
for q in sorted(T): print(q,{a:b for a,b in T[q].items() if b})
print(dict(X));s=collections.Counter()
for q in T: s+=T[q]
print('ALL',dict(s));json.dump(S,open('out/csecj_%s.json'%sys.argv[3],'w'));c=collections.Counter()
for z in S:
    q=(z[0],z[1].split('_')[0]+z[1].split('_')[-1]);c[q]+=1
    if c[q]<2 and len(c)<40: print(*z)
