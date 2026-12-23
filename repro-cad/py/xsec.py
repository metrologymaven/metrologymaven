# do the closed sections of csec bodies cross themselves, also right at the tip: every nurbs wall of <shape>_apart; prints the bad shapes, writes out/xsec.json
import json,sys,numpy as np
def dB(p,k,t):
    n=len(p);j=np.clip(np.searchsorted(k,t,'right')-1,3,n-1);d=[p[j-3+i].copy() for i in range(4)]
    for r in range(1,4):
        for i in range(3,r-1,-1): a=((t-k[j-3+i])/(k[j+1+i-r]-k[j-3+i]))[:,None];d[i]=(1-a)*d[i-1]+a*d[i]
    return d[3]
def crosses(P):
    a,b=P[:-1],P[1:];d=b-a;n=len(a);cr=lambda u,v:u[...,0]*v[...,1]-u[...,1]*v[...,0]
    w=a[None]-a[:,None];den=cr(d[:,None],d[None]);den[den==0]=1e-300;s=cr(w,d[None])/den;u=cr(w,d[:,None])/den
    i,j=np.where((s>=0)&(s<=1)&(u>=0)&(u<=1));k=np.abs(i-j);m=(k>1)&(k<n-1);return [(a[x]).round(5).tolist() for x in i[m]][:2]
bad={}
for q in sys.argv[1:]:
    I=json.load(open('out/c_%s.json'%q))
    for nm in sorted({x[0] for x in I.values()}):
        try: b=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm))
        except OSError: continue
        for f in b['faces']:
            s=f['surface']
            if s['type']!='nurbs' or s['weights']: continue
            A=np.array(s['ctrl']).reshape(s['n_u'],s['n_v'],3)*1e3
            for v in(0,1):
                if np.abs((A[0]-A[-1]) if v==0 else (A[:,0]-A[:,-1])).max()>1e-9: continue
                p=A[:,0] if v==0 else A[0];k=np.array(s['knots_u'] if v==0 else s['knots_v']);c=p-p.mean(0);u,sv,V=np.linalg.svd(c);
                if sv[2]>1e-6*sv[0] or sv[1]<1e-6: continue
                g=np.geomspace(1e-6,.5,350)*(k[-1]-k[0]);t=np.concatenate([[k[0]],k[0]+g,k[-1]-g[::-1],[k[-1]]]);t=np.unique(np.concatenate([t,np.linspace(k[0],k[-1],700)]))
                x=crosses(dB(c@V[:2].T,k,t))
                if x: bad[nm]=x
print(len(bad),sorted(bad));json.dump(sorted(bad),open('out/xsec_%s.json'%sys.argv[1],'w'))
