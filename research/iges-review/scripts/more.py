import random,subprocess,json,os,time
from mod import *
H='/home/user/mm-review-target/debug/h'
def h(f,c='1e-3',mem=4000000):
    t=time.time(); p=subprocess.run(['bash','-c','ulimit -v %d; exec timeout 60 %s %s - "%s"'%(mem,H,c,f)],capture_output=True,text=True); return p.returncode,time.time()-t,p.stdout,p.stderr[-300:]
os.makedirs('m2',exist_ok=True)
# drop one outer face of cavity box (faces mode): empties 144 by deleting from group -> use DE blanking or type change
b='igs/cavity_box-MM000.igs'
d=load(b); ids=[i for i in range(0,len(d['D']),2) if int(d['D'][i][:8])==144]; 
for k in (0,len(ids)-1):
    d=load(b)
    i=ids[k]; de=i+1
    # move the face away: replace its 144 by a null entity (type 0)
    for j in (i,i+1): d['D'][j]='       0'+d['D'][j][8:]
    d['P']=[('0;' if q==de and p.startswith('144') else p,q) for p,q in d['P']]
    save(d,'m2/drop%d.igs'%k); r=json.loads(h('m2/drop%d.igs'%k)[2]); print('drop',k,[(x['kind'],x['derived'],x['faces'],'%.1f'%(x['volume']*1e9),[round(y*1e3,2) for y in x['min']+x['max']]) for x in r['bodies']],r['warnings'],r['left'])
# cycles
d=load('igs/bracket-MM100.igs'); a=addent(d,124,'1,0,0,0,0,1,0,0,0,0,1,0'.replace(',','.,')+'.'); e=addent(d,124,'1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.')
d['D'][a-1]=d['D'][a-1][:48]+'%8d'%e+d['D'][a-1][56:]; d['D'][e-1]=d['D'][e-1][:48]+'%8d'%a+d['D'][e-1][56:]; settr(d,(186,),a); save(d,'m2/cyc.igs'); print('cycle124',h('m2/cyc.igs')[:2],h('m2/cyc.igs')[2][:400])
d=load('igs/bracket-MM000.igs'); n=len(d['D'])+1; x=addent(d,102,'2,%d,%d'%(n+2,n+2)); y=addent(d,102,'2,%d,%d'%(n,n)); s=addent(d,308,'0,1HA,1,%d'%(n+6)); c=addent(d,408,'%d,0.,0.,0.,1.'%s); save(d,'m2/cyc2.igs'); r=h('m2/cyc2.igs'); print('cycle102/308',r[:2],r[2][-420:])
# deep doubling: 102 tree 40 levels, each referring twice to the next
d=load('igs/box_off-MM100.igs'); n=len(d['D'])+1
for i in range(40): addent(d,102,'2,%d,%d'%(n+2*i+2,n+2*i+2))
addent(d,110,'0.,0.,0.,1.,0.,0.'); save(d,'m2/bomb.igs'); r=h('m2/bomb.igs'); print('bomb102',r[:2],r[2][-300:],r[3])
# random byte noise
random.seed(11); R=[]; from concurrent.futures import ThreadPoolExecutor
fs=[]
for k in range(600):
    src=random.choice(['bracket-MM100','bracket-MM000','cavity_two-MM000','sweep-MM000','elbow-INCH100','loft_smooth-MM100','cone_cut-MM000']); B=bytearray(open('igs/%s.igs'%src,'rb').read()); 
    m=random.choice([1,3,20])
    for _ in range(m):
        i=random.randrange(len(B)); 
        if B[i]!=10: B[i]=random.choice(b'0123456789.,;-+EDH x')
    f='m2/n%d.igs'%k; open(f,'wb').write(B); fs.append(f)
with ThreadPoolExecutor(2) as t: R=list(t.map(lambda f:(f,)+h(f,'0'),fs))
from collections import Counter
print(Counter((r[1], 'parse' if '"stage"' in r[3] else 'built') for r in R),'slowest',max(r[2] for r in R)); print([r for r in R if r[1]][:5])
