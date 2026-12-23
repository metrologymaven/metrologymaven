# the closed wall of csec.py bodies cut into two faces that share the closed surface: python chalf.py FROMSEED TOSEED kinds   (JSON only; same points)
import sys,json,copy;sys.path.insert(0,'py')
import numpy as np,csec
from OCP.gp import *
I=json.load(open('out/c_%s.json'%sys.argv[1]));O={}
def ev(c,t):
    n=len(c['ctrl']);p=c['degree'];k=c['knots'];w=c['weights'] or [1.]*n;Q=[np.append(np.array(a)*b,b) for a,b in zip(c['ctrl'],w)];j=min(max(np.searchsorted(k,t,'right')-1,p),n-1);d=[Q[j-p+i].copy() for i in range(p+1)]
    for r in range(1,p+1):
        for i in range(p,r-1,-1): a=(t-k[j-p+i])/(k[j+1+i-r]-k[j-p+i]);d[i]=(1-a)*d[i-1]+a*d[i]
    return d[p][:3]/d[p][3]
def half(b):
    fi,e,cs=csec.seams(b)[0];F=b['faces'][fi]
    if len(F['loops'])!=1 or len(b['loops'][F['loops'][0]]['coedges'])!=4: return False
    lp=F['loops'][0];M=[]
    for k in [k for k in b['loops'][lp]['coedges'] if k not in cs]:
        i=b['coedges'][k]['edge'];E=b['edges'][i];c=E['curve']
        if c['type']!='nurbs' or E['start']!=E['end']: return False
        a,z=E['range'];m=a+(z-a)*.5;v=len(b['vertices']);b['vertices'].append(dict(point=ev(c,m).tolist()));M.append((v,m,a,z));i2=len(b['edges']);b['edges'].append(dict(start=v,end=E['end'],range=[m,z],curve=copy.deepcopy(c)));E['end']=v;E['range']=[a,m]
        for q in range(len(b['coedges'])):
            C=b['coedges'][q]
            if C['edge']==i:
                n=len(b['coedges']);b['coedges'].append(dict(C,edge=i2,pcurve=copy.deepcopy(C['pcurve'])))
                for l in b['loops']:
                    if q in l['coedges']: x=l['coedges'].index(q);l['coedges'].insert(x+1 if C['sense']=='same' else x,n)
    L=b['loops'][lp]['coedges']
    s2=L.index(cs[1]);L=L[s2+1:]+L[:s2+1]      # X1 X2 S1 Y1 Y2 S2
    ends=lambda c:(lambda E,s:(E['start'],E['end']) if s=='same' else (E['end'],E['start']))(b['edges'][b['coedges'][c]['edge']],b['coedges'][c]['sense'])
    v0,v1=ends(L[0])[1],ends(L[3])[1];p,q=(np.array(b['vertices'][v]['point']) for v in(v0,v1));d=q-p;h=float(np.linalg.norm(d));A=gp_Ax2(gp_Pnt(0,0,0),gp_Dir(*d)).XDirection()
    ei=len(b['edges']);b['edges'].append(dict(start=v0,end=v1,range=[0.,h],curve=dict(type='line',origin=p.tolist(),axis=[A.X(),A.Y(),A.Z()],ref_dir=(d/h).tolist())))
    n=len(b['coedges']);b['coedges']+=[dict(edge=ei,sense='same',pcurve=None),dict(edge=ei,sense='reversed',pcurve=None)]
    b['loops'][lp]['coedges']=[L[0],n,L[4],L[5]];b['loops'].append(dict(coedges=[L[1],L[2],L[3],n+1],outer=True));b['faces'].append(dict(sense=F['sense'],loops=[len(b['loops'])-1],surface=copy.deepcopy(F['surface'])));b['shells'][0]['faces'].append(len(b['faces'])-1)
    return [L[2],L[5]]
for n,(nm,deg,tooth,k,v) in I.items():
    if k not in sys.argv[3:] or v!='apart': continue
    base=json.load(open('fixtures/geo/cad/topo/d/%s.json'%n))
    for w in('apart','none','same','per','pernone'):
        b=copy.deepcopy(base)
        if 'per' in w: csec.mark(b)
        s=half(b)
        if not s: print(n,'not four edges');break
        if 'none' in w:
            for c in b['coedges']: c['pcurve']=None
        if w in('same','per'): b['coedges'][s[1]]['pcurve']=copy.deepcopy(b['coedges'][s[0]]['pcurve'])
        x=nm+'_h'+w;b['name']=x;json.dump(b,open('fixtures/geo/cad/topo/d/%s.json'%x,'w'));O[x]=(nm,deg,tooth,k,'h'+w)
json.dump(O,open('out/c_%s.json'%sys.argv[2],'w'));print(len(O))
