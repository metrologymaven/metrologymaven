import json,subprocess,sys,os,re,math
from concurrent.futures import ThreadPoolExecutor
H='/home/user/mm-review-target/debug/h'
ex=json.load(open('expect.json')); chord=sys.argv[1]; names=sys.argv[2:] or list(ex)
jobs=[(n,f) for n in names for f in ex[n]['files']]
def run(j):
    p=subprocess.run(['bash','-c','ulimit -v 6000000; exec timeout 120 %s %s tri igs/%s'%(H,chord,j[1])],capture_output=True,text=True)
    try: return j,json.loads(re.sub(r'\\u\{',r'u{',p.stdout))
    except Exception as e: return j,dict(crash=(p.returncode,p.stdout[-200:],p.stderr[-300:]))
res=json.load(open('res.json')) if os.path.exists('res.json') else {}
with ThreadPoolExecutor(3) as t:
    for j,r in t.map(run,jobs): res[j[1]]=r
json.dump(res,open('res.json','w'))
import numpy as np
def tri(f,i):
    a=np.fromfile('tri/%s.%d.tri'%(f,i)).reshape(-1,3,3); 
    n=np.cross(a[:,1]-a[:,0],a[:,2]-a[:,0]); v=np.einsum('ij,ij->i',a[:,0],n)/6
    c=(a.sum(1)*v[:,None]/4).sum(0)
    return np.linalg.norm(n,axis=1).sum()/2,v.sum(),c,a.reshape(-1,3).min(0),a.reshape(-1,3).max(0)
worst=[0]*5
for n,f in jobs:
    r=res[f]; s=ex[n]['shape']; o=ex[n]['files'][f]
    if 'bodies' not in r: print('!!',f,r); continue
    B=r['bodies']; L=(s['vol'] or 1)**(1/3)
    solids=sum(b['kind']=='solid' for b in B)
    und=sum(b.get('undecided',9) for b in B); un=sum(len(b.get('unmeshed',[])) for b in B)
    A=sum(b.get('area',0) for b in B)*1e6; Vv=sum(b.get('volume',0) for b in B)*1e9
    size=max(s['box'][k+3]-s['box'][k] for k in range(3))
    m=[tri(f,i) for i in range(len(B))]
    mA=sum(x[0] for x in m)*1e6; mV=sum(x[1] for x in m)*1e9; com=sum(x[2] for x in m)*1e12/mV if mV else np.zeros(3)
    lo=np.min([b.get('min',[9]*3) for b in B],0)*1e3 if B else np.zeros(3); hi=np.max([b.get('max',[-9]*3) for b in B],0)*1e3 if B else np.zeros(3)
    db=max(abs(np.r_[lo,hi]-np.array(s['box'])))/size
    q=[(A-s['area'])/s['area'],(Vv-s['vol'])/s['vol'],(mA-s['area'])/s['area'],(mV-s['vol'])/s['vol'],db,np.abs(com-np.array(s['com'])).max()/size]
    ok=solids==s['solids']==len(B) and not r['warnings'] and not r['left'] and db<1e-5 and (un==0 and max(abs(q[2]),abs(q[3]),q[5])<3e-3) and (und or max(abs(q[0]),abs(q[1]))<1e-5)
    fo='' if 'err' in o else 'occt-reread s%d dV%.1e dA%.1e'%(o['solids'],(o['vol']-s['vol'])/s['vol'],(o['area']-s['area'])/s['area'])
    print('ok ' if ok else '** ',f.ljust(34),'solids %d/%d bodies %d'%(solids,s['solids'],len(B)),'dA %.1e dV %.1e | mesh dA %.1e dV %.1e | box %.1e com %.1e'%tuple(q),'und%d unm%d'%(und,un),fo,r['ms'],'ms')
    if not ok: print('      ',r['warnings'][:4],r['left'],[b['codes'] for b in B if b['codes']][:3],[ (b['kind'],b['open']) for b in B if b['kind']!='solid'][:4],[b['unmeshed'] for b in B if b.get('unmeshed')][:2])
