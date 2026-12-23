# seam trims that name their own end but run a little unevenly along the seam (dev mm at its middle): python lag.py SEED
import json,copy,csec,numpy as np,subprocess,collections,sys,truth
I=json.load(open('out/c_%s.json'%sys.argv[1]));T={};X=[]
for nm in sorted({x[0] for x in I.values() if x[3]=='ext'}):
    base=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm));P=np.fromfile('pts/%s.bin'%nm).reshape(-1,3)*1e3;D=np.load('pts/%s.npy'%nm);tr=np.array([truth.side(nm,'ext',p) for p in P])
    for dev in(0,.0005,.002,.005,.02):
        b=copy.deepcopy(base)
        for fi,e,cs in csec.seams(b):
            for c in cs:
                p=b['coedges'][c]['pcurve'];a,z=np.array(p['ctrl'][0]),np.array(p['ctrl'][-1]);k0,k1=p['knots'][0],p['knots'][-1];d=(z-a)/np.linalg.norm(z-a)*2*dev;sg=1
                b['coedges'][c]['pcurve']=dict(type='nurbs',degree=2,periodic=False,knots=[k0]*3+[k1]*3,ctrl=[a.tolist(),((a+z)/2+d*np.sign((z-a)[np.argmax(abs(z-a))])).tolist(),z.tolist()],weights=None)
        json.dump(b,open('fixtures/geo/cad/topo/d/lag.json','w'))
        v=subprocess.run(['./sn','valid','d/lag'],capture_output=True,text=True).stdout.split(' unch')[0][6:]
        t=T.setdefault(dev,collections.Counter());t['shapes '+v]+=1
        for w in('so','sn'):
            for i,l in enumerate(x.split() for x in subprocess.run(['./'+w,'sg','d/lag','pts/%s.bin'%nm],capture_output=True,text=True).stdout.split('\n') if x):
                q='silent' if l[0]!='V' else 'right' if abs(D[i])<1e-3 or float(l[1])*tr[i]>0 else 'WRONG'
                t[w+' '+q]+=1
                if q=='WRONG' and w=='sn': X.append((dev,nm,I[nm+'_apart'][1:3],i,l[1],l[2],'truth',tr[i],P[i].round(5).tolist()))
for k in T: print(k,dict(T[k]))
for x in X[::max(1,len(X)//6)]: print(*x)
