import json,subprocess
from concurrent.futures import ThreadPoolExecutor
H='/home/user/mm-review-target/debug/h'
R=json.load(open('bad.json')); base={'b':'bracket-MM100','f':'bracket-MM000','c':'cavity_two-MM100'}
def m(p):
    o=subprocess.run(['timeout','60',H,'2e-4','-',p],capture_output=True,text=True).stdout
    try: r=json.loads(o)
    except Exception: return None
    return [ (b['kind'],b['faces'],b['volume'],b['area'],[round(x,7) for x in b.get('min',[])+b.get('max',[])]) for b in r['bodies']]
B={k:m('igs/%s.igs'%v) for k,v in base.items()}
clean=[]
for n,c,t,o,e in R:
    try: r=json.loads(o)
    except Exception: continue
    if 'bodies' in r and not r['warnings'] and r['bodies'] and all(b['kind']=='solid' for b in r['bodies']): clean.append((n,r['left']))
with ThreadPoolExecutor(3) as t: M=list(t.map(lambda c:m('bad/%s.igs'%c[0]),clean))
d=0
for (n,l),x in zip(clean,M):
    b=B[n[0]]
    if len(x)!=len(b) or any(p[1]!=q[1] or abs(p[2]-q[2])>1e-6*q[2] or abs(p[3]-q[3])>1e-6*q[3] for p,q in zip(x,b)):
        d+=1; print(n,l,[(p[0],p[1],'%.4f'%(p[2]/b[0][2]),'%.4f'%(p[3]/b[0][3])) for p in x])
print(len(clean),'without warning;',d,'differ',B)
