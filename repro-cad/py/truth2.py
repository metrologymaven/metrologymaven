# as truth.py, with rules for revolved walls and walls cut by two planes: python truth2.py SEED...
import json,numpy as np,sys,collections,truth
Z={}
def sec(nm):
    if nm not in Z:
        p=np.array(json.load(open('out/%s.sec'%nm))['poles']);n=len(p);k=np.concatenate([[0]*3,np.arange(n-2),[n-3]*3]).astype(float);b=json.load(open('fixtures/geo/cad/topo/d/%s_apart.json'%nm));Z[nm]=(truth.dB(p,k,truth.tt(k)),b)
    return Z[nm]
def side(nm,k,p):
    if k not in('rev','cut'): return truth.side(nm,k,p)
    C,b=sec(nm)
    if k=='cut':
        for f in b['faces']:
            s=f['surface']
            if s['type']=='plane' and ((p*1e-3-np.array(s['origin']))@np.array(s['axis']))*(1 if f['sense']=='same' else -1)>0: return 1
        return -1 if truth.inside(C,p) else 1
    c=[e['curve'] for e in b['edges'] if e['curve']['type']=='circle'][0];R=-c['origin'][0]*1e3;r=[e['range'] for e in b['edges'] if e['curve']['type']=='circle'][0]
    v=[b['vertices'][e[w]]['point'] for e in b['edges'] if e['curve']['type']=='circle' for w in('start','end')];an=[np.arctan2(-q[2],q[0]+R*1e-3) for q in v[:2]];a=np.arctan2(-p[2],p[0]+R);lo,hi=min(an),max(an)
    return -1 if lo<a<hi and truth.inside(C,(np.hypot(p[0]+R,p[2])-R,p[1])) else 1
if __name__=='__main__':
    c=collections.Counter();L=[]
    for q in sys.argv[1:]:
        for z in json.load(open('out/csecj_%s.json'%q)):
            if z[0]=='REFUSED' or 'WRONG' not in z[0]: continue
            nm,v=z[1].rsplit('_',1);k=nm[1:].split('_')[0]
            if v[0]=='g': continue
            s=side(nm,k,np.array(z[-1]));r=[x for x in z if isinstance(x,str) and len(x)>60][-1].split();w='we are right, OCCT wrong' if s==np.sign(float(r[1])) else 'really WRONG'
            g='same' if v=='same' else 'apart' if v in('apart','Tapart','split') else 'per'
            c[z[0],g,k,w]+=1
            if w[0]=='r' and g!='same': L.append((nm,v,z[4],z[5],r[1],r[8:10],z[-1]))
    for k in sorted(c): print(k,c[k])
    for l in L[::max(1,len(L)//14)]: print(*l)
