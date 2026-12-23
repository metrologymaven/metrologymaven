# the two ends of the wall g metres apart, trims name their own ends: python gapend.py SEED
import json,copy,csec,numpy as np,subprocess,collections,sys,truth
I=json.load(open('out/c_%s.json'%sys.argv[1]));T={}
for nm in sorted({x[0] for x in I.values() if x[3]=='ext'})[::2]:
    base=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm));P=np.fromfile('pts/%s.bin'%nm).reshape(-1,3)*1e3;D=np.load('pts/%s.npy'%nm);tr=np.array([truth.side(nm,'ext',p) for p in P])
    for g in(5e-7,9e-7,2e-6,1e-5):
        b=copy.deepcopy(base);csec.closing(b,g);json.dump(b,open('fixtures/geo/cad/topo/d/gape.json','w'));t=T.setdefault(g,collections.Counter());t['shapes']+=1
        for w in('so','sn'):
            for i,l in enumerate(x.split() for x in subprocess.run(['./'+w,'sg','d/gape','pts/%s.bin'%nm],capture_output=True,text=True).stdout.split('\n') if x):
                near=abs(D[i])<3e3*g+1e-3
                for u,q in(('dev','silent' if l[0]!='V' else 'right' if near or float(l[1])*tr[i]>0 else 'WRONG'),('signed','silent' if l[2] not in('Outside','Inside') else 'right' if near or (l[2]=='Outside')==(tr[i]>0) else 'WRONG')): t[w+' '+u+' '+q]+=1
for k in T: print(k,dict(T[k]))
