import random,subprocess,sys,json,time
from concurrent.futures import ThreadPoolExecutor
H='/home/user/mm-review-target/debug/h'
def lines(f): return open(f,'rb').read().split(b'\n')
import os; os.makedirs('bad',exist_ok=True)
C={}
def put(n,b): open('bad/%s.igs'%n,'wb').write(b); C[n]=1
base={'b':'igs/bracket-MM100.igs','f':'igs/bracket-MM000.igs','c':'igs/cavity_two-MM100.igs'}
random.seed(7)
for k,p in base.items():
    raw=open(p,'rb').read(); L=raw.rstrip(b'\n').split(b'\n'); sec=lambda c:[i for i,l in enumerate(L) if l[72:73]==c]
    for fr in (0,0.001,.01,.1,.3,.5,.7,.9,.99): put('%s_cut%g'%(k,fr),raw[:int(len(raw)*fr)])
    put(k+'_noT',b'\n'.join(L[:-1])+b'\n'); put(k+'_noG',b'\n'.join(l for l in L if l[72:73]!=b'G'))
    put(k+'_shortline',b'\n'.join(L[:30]+[L[30][:60]]+L[31:])); put(k+'_longline',b'\n'.join(L[:30]+[L[30]+b'xxxx']+L[31:]))
    put(k+'_dropline',b'\n'.join(L[:30]+L[31:])); put(k+'_dupline',b'\n'.join(L[:30]+[L[30]]+L[30:]))
    ps=sec(b'P'); ds=sec(b'D')
    def rep(i,f): 
        M=L[:]; M[i]=f(M[i]); assert len(M[i])==len(L[i]); return b'\n'.join(M)+b'\n'
    for j in range(8):
        i=random.choice(ps); put('%s_letter%d'%(k,j),rep(i,lambda l:l[:6]+b'x'+l[7:]))
    T=L[-1]; put(k+'_T_wrong',b'\n'.join(L[:-1]+[T[:16]+b'D9999999'+T[24:]])); put(k+'_T_wrongP',b'\n'.join(L[:-1]+[T[:24]+b'P0000001'+T[32:]])); put(k+'_T_huge',b'\n'.join(L[:-1]+[T[:24]+b'P99999999999'[:8]+T[32:]])); put(k+'_T_letters',b'\n'.join(L[:-1]+[T[:16]+b'Dabcdefg'+T[24:]]))
    put(k+'_crlf',b'\r\n'.join(L)+b'\r\n'); put(k+'_nul',raw.replace(b' ',b'\0',50)); put(k+'_utf8',b'\xef\xbb\xbf'+raw)
    # parameter level edits: rewrite P record of an entity in same number of lines
    ent={}
    for i in ps:
        de=int(L[i][64:72]); ent.setdefault(de,[]).append(i)
    typ={de:int(L[v[0]][:64].split(b',')[0]) for de,v in ent.items()}
    def edit(de,fn):
        idx=ent[de]; t=b''.join(L[i][:64] for i in idx).rstrip(); 
        a=t.rstrip(b' ;').split(b','); a=fn(a); s=b','.join(a)+b';'; n=len(idx); 
        if len(s)>64*n:
            # append lines: use shorter spaces
            return None
        M=L[:]
        for q,i in enumerate(idx): M[i]=s[64*q:64*q+64].ljust(64)+L[i][64:]
        return b'\n'.join(M)+b'\n'
    seen={}
    for de,t in sorted(typ.items()):
        if seen.get(t,0)>=2: continue
        seen[t]=seen.get(t,0)+1
        d=str(de).encode()
        def mut(name,f):
            b=edit(de,f)
            if b: put('%s_e%d_%d_%s'%(k,t,de,name),b)
        N=len(edit(de,lambda a:a) and b''.join(L[i][:64] for i in ent[de]).rstrip(b' ;').split(b','))
        for pos in range(1,min(N,9)):
            for nm,v in (('self',d),('huge',b'999999999'),('neg',b'-7'),('miss',b'99999'),('zero',b'0'),('nan',b'1.E999'),('empty',b''),('even',b'2')):
                mut('p%d%s'%(pos,nm),lambda a:a[:pos]+[v]+a[pos+1:])
        mut('trunc',lambda a:a[:max(2,len(a)//2)]); mut('only',lambda a:a[:1])
    # directory level
    i=ds[4]
    put(k+'_ptr0',rep(i,lambda l:l[:8]+b'99999999'+l[16:])); put(k+'_plines',rep(i+1,lambda l:l[:24]+b'99999999'+l[32:])); put(k+'_type',rep(i,lambda l:b'     999'+l[8:])); put(k+'_trself',rep(i,lambda l:l[:48]+(b'%8d'%5)+l[56:]))
print(len(C),'cases')
def run(n):
    t=time.time()
    p=subprocess.run(['bash','-c','ulimit -v 4000000; exec timeout 60 %s 0 - bad/%s.igs'%(H,n)],capture_output=True,text=True)
    return n,p.returncode,time.time()-t,p.stdout,p.stderr[-300:]
if __name__=='__main__':
    R=[]
    with ThreadPoolExecutor(3) as t: R=list(t.map(run,C))
    json.dump(R,open('bad.json','w'))
    from collections import Counter
    cc=Counter()
    for n,c,t,o,e in R:
        if c or t>5: print('FAULT',n,c,round(t,1),e)
        k='rc%d'%c
        try:
            r=json.loads(o); k=r.get('stage','built')+' '+(r.get('error','')[:40] or ' '.join(sorted({b['kind'] for b in r['bodies']}))+(' W' if r['warnings'] else '')+(' L' if r['left'] else ''))
        except Exception: k+=' nojson'
        cc[k]+=1
    for a,b in cc.most_common(60): print(b,a)
