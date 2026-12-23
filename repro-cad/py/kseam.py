# a knife ON the seam: points whose foot is h beside it inside the face, d away: python kseam.py SEED
import json,numpy as np,subprocess,collections,sys,truth
I=json.load(open('out/c_%s.json'%sys.argv[1]));bad=set(json.load(open('out/xsec_%s.json'%sys.argv[1])));T={};X=[]
for nm in sorted({x[0] for x in I.values()}-bad):
    C=truth.loops(nm,'ext')[0][0];z=json.load(open('out/%s.sec'%nm))['H'];Q=[];L=[]
    for e,E in((C,'first'),(C[::-1],'last')):
        s=np.concatenate([[0],np.cumsum(np.linalg.norm(np.diff(e[:3000,:2],axis=0),axis=1))])
        for h in(1e-4,3e-4,6e-4,2e-3):
            j=np.searchsorted(s,h);w=(h-s[j-1])/(s[j]-s[j-1]);f=(1-w)*e[j-1,:2]+w*e[j,:2];t=e[j,:2]-e[j-1,:2];t/=np.hypot(*t);n=np.array([t[1],-t[0]])
            for d in(.05,.5,3.):
                for g in(1,-1): Q.append([*(f+g*d*n),z*.4]);L.append((h,d))
    Q=np.array(Q);(Q*1e-3).astype('<f8').tofile('pts/ks.bin');tr=[truth.side(nm,'ext',q) for q in Q]
    for v in('apart','per','pernone','same'):
        for w in('so','sn'):
            for i,l in enumerate(x.split() for x in subprocess.run(['./'+w,'sg','d/%s_%s'%(nm,v),'pts/ks.bin'],capture_output=True,text=True).stdout.split('\n') if x):
                q=['silent' if l[0]!='V' else 'right' if float(l[1])*tr[i]>0 else 'WRONG','silent' if l[2] not in('Outside','Inside') else 'right' if (l[2]=='Outside')==(tr[i]>0) else 'WRONG']
                T.setdefault((v,'beside' if L[i][0]<1e-3 else '2 um off',w),collections.Counter()).update(['deviation '+q[0],'signed '+q[1]])
                if q[0]=='WRONG' and w=='sn': X.append((nm,v,I[nm+'_apart'][1:3],L[i],l[:3],q[1],'truth',tr[i],Q[i].round(7).tolist()))
for k in sorted(T): print(k,dict(T[k]))
for x in X[::max(1,len(X)//6)]: print(*x)
