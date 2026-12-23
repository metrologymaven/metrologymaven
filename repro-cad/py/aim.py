# points whose foot is the vertex on the seam: python aim.py SEED kinds variants N     side from the curve
import sys,json,numpy as np,subprocess,collections,truth,csec
q,ks,vs,N=sys.argv[1],sys.argv[2].split(','),sys.argv[3].split(','),int(sys.argv[4]);I=json.load(open('out/c_%s.json'%q));T={};W=[];M={}
for nm in sorted({x[0] for x in I.values() if x[3] in ks},key=lambda s:(s.split('_')[0],int(s.split('_')[2]))):
    names=[nm+'_'+v for v in vs if nm+'_'+v in I or v[0]=='h'];b=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm));k=nm[1:].split('_')[0];r=np.random.default_rng(9)
    V=np.array([b['vertices'][b['edges'][e][w]]['point'] for fi,e,cs in csec.seams(b) for w in('start','end')])*1e3
    d=r.normal(size=(N,3));d/=np.linalg.norm(d,axis=1)[:,None];P=V[r.integers(len(V),size=N)]+d*10**r.uniform(-2,.6,size=(N,1));(P*1e-3).astype('<f8').tofile('pts/aim_%s.bin'%q);tr=np.zeros(N)
    for n in names:
        for w in('so','sn'):
            for i,l in enumerate(x for x in subprocess.run(['./'+w,'sg','d/'+n,'pts/aim_%s.bin'%q],capture_output=True,text=True).stdout.split('\n') if x):
                l=l.split()
                if len(l)<9 or 'lost' in l[2:4]: continue
                f=np.array([float(x) for x in l[5:8]])*1e3
                if np.linalg.norm(V-f,axis=1).min()>1e-6: continue
                if not tr[i]: tr[i]=truth.side(nm,k,P[i])
                s='silent' if l[0]!='V' else 'right' if float(l[1])*tr[i]>0 else 'WRONG'
                T.setdefault((n[len(nm)+1:],w,l[8]),collections.Counter())[s]+=1
                if s=='WRONG' and w=='sn': M.setdefault((n[len(nm)+1:],I[nm+'_apart'][1],'tooth' if I[nm+'_apart'][2] else 'notch',l[8]),[]).append(abs(float(l[1]))*1e3);W.append((n,i,l[1],l[2],l[8],P[i].round(6).tolist(),'truth',tr[i]))
for k in sorted(T): print(k,dict(T[k]))
for k in sorted(M): print(k,len(M[k]),'max mm %.3f'%max(M[k]))
for w in W[::max(1,len(W)//8)]: print(*w)
