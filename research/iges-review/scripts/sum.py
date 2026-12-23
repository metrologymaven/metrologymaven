import json,numpy as np,os,sys
ex=json.load(open(sys.argv[1] if len(sys.argv)>1 else 'expect2.json')); res=json.load(open(sys.argv[2] if len(sys.argv)>2 else 'res.json'))
def tri(f,i):
    p='tri/%s.%d.tri'%(f,i)
    a=np.fromfile(p).reshape(-1,3,3); n=np.cross(a[:,1]-a[:,0],a[:,2]-a[:,0]); v=np.einsum('ij,ij->i',a[:,0],n)/6
    return np.linalg.norm(n,axis=1).sum()/2,v.sum(),(a.sum(1)*v[:,None]/4).sum(0)
for n in ex:
    s=ex[n]['shape']; size=max(s['box'][k+3]-s['box'][k] for k in range(3)); g={}
    for f in ex[n]['files']:
        r=res.get(f)
        if not r: continue
        if 'bodies' not in r: g.setdefault('NO RESULT '+str(r)[:200],[]).append([0]*8+[f]); continue
        B=r['bodies']; so=sum(b['kind']=='solid' for b in B)
        key='solids %d/%d bodies %d %s left%s %s'%(so,s['solids'],len(B),sorted({w.split()[0] for w in r['warnings']}),sorted({l for l in r['left']}),sorted({c for b in B for c in b['codes']}))
        A=sum(b.get('area',np.nan) for b in B)*1e6/s['area']-1; V=sum(b.get('volume',np.nan) for b in B)*1e9/s['vol']-1
        un=sum(len(b.get('unmeshed',[])) for b in B)
        db=max(abs(np.r_[np.min([b['min'] for b in B],0),np.max([b['max'] for b in B],0)]*1e3-np.array(s['box'])))/size if B else 9
        if all(b.get('tris') for b in B) and not un:
            m=[tri(f,i) for i in range(len(B))]; mA=sum(x[0] for x in m)*1e6/s['area']-1; mv=sum(x[1] for x in m)*1e9; mV=mv/s['vol']-1; com=abs(sum(x[2] for x in m)*1e12/mv-np.array(s['com'])).max()/size
        else: mA=mV=com=np.nan
        g.setdefault(key,[]).append([A,V,mA,mV,com,db,un,r['ms'],f.split('-')[1][:-4]])
    print(n)
    for k,v in g.items():
        x=np.array([q[:8] for q in v],float); w=np.nanmax(np.abs(x),0) if len(x) else 0
        print('   %d files'%len(v),','.join(q[8] for q in v),k); print('      exact dA %.1e dV %.1e | mesh dA %.1e dV %.1e com %.1e | box %.1e | unmeshed %d | ms %d'%tuple(w))
