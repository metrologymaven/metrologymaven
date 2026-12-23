import re,subprocess,json,sys
def load(f):
    L=open(f).read().split('\n'); L=[l for l in L if l]; d={c:[l[:72] for l in L if l[72]==c] for c in 'SGDPT'}
    d['P']=[(l[:64],int(l[64:72])) for l in L if l[72]=='P']; return d
def fields(g):
    s=''.join(g); out=[];i=0;cur=''
    while i<len(s):
        m=re.match(r'\s*(\d+)H',s[i:]) if cur.strip()=='' else None
        if m: n=int(m[1]); e=i+m.end()+n; cur=s[i:e].strip(); i=e; continue
        if s[i]==',' : out.append(cur.strip()); cur=''
        elif s[i]==';': out.append(cur.strip()); break
        else: cur+=s[i]
        i+=1
    return out
def save(d,f,eol='\n',trim=False):
    o=[];cnt={}
    for c in 'SGDP':
        for i,x in enumerate(d[c]):
            b=x[0].ljust(64)[:64]+'%8d'%x[1] if c=='P' else x.ljust(72)[:72]
            o.append(b+c+'%7d'%(i+1))
        cnt[c]=len(d[c])
    o.append(('S%7dG%7dD%7dP%7d'%(cnt['S'],cnt['G'],cnt['D'],cnt['P'])).ljust(72)+'T%7d'%1)
    open(f,'w',newline='').write(eol.join(o)+eol)
def setg(d,g): 
    s=','.join(g)+';'; d['G']=[s[i:i+72] for i in range(0,len(s),72)]
def addent(d,t,pars,form=0):
    de=len(d['D'])+1; p=len(d['P'])+1; s='%d,%s;'%(t,pars); ls=[s[i:i+64] for i in range(0,len(s),64)]
    # keep tokens whole
    toks=s.split(','); ls=[]; cur=''
    for k,x in enumerate(toks):
        x=x+(',' if k<len(toks)-1 else '')
        if len(cur)+len(x)>64: ls.append(cur); cur=''
        cur+=x
    ls.append(cur)
    d['P']+=[(l,de) for l in ls]
    d['D']+=[''.join('%8d'%v for v in (t,p,0,0,0,0,0,0))+'00000000', ''.join('%8d'%v for v in (t,0,0,len(ls),form))+' '*16+' '*8+'       0']
    return de
def settr(d,types,de):
    n=0
    for i in range(0,len(d['D']),2):
        if int(d['D'][i][:8]) in types: d['D'][i]=d['D'][i][:48]+'%8d'%de+d['D'][i][56:]; n+=1
    return n
if __name__=='__main__':
    import math
    for b in ('bracket-MM100','bracket-MM000','cavity_two-MM100','cavity_two-MM000'):
        T=(186,) if '100' in b else (144,)
        g0=fields(load('igs/%s.igs'%b)['G']); 
        if b=='bracket-MM100': print(len(g0),g0)
        def G(tag,ch):
            d=load('igs/%s.igs'%b); g=g0[:]
            for k,v in ch.items(): g[k-1]=v
            setg(d,g); save(d,'mod/%s_%s.igs'%(b,tag))
        G('v51',{23:'9'}); G('v52',{23:'10'}); G('scale05',{13:'0.5'}); G('scale2',{13:'2.'}); G('u1noname',{14:'1',15:''}); G('u3MM',{14:'3',15:'2HMM'}); G('u3IN',{14:'3',15:'4HINCH'}); G('u6',{14:'6',15:'1HM'}); G('u10',{14:'10',15:'2HCM'}); G('u9',{14:'9',15:'2HUM'}); G('u11',{14:'11',15:'3HUIN'}); G('u4',{14:'4',15:'2HFT'}); G('umissing',{14:'',15:''}); G('u1MM',{14:'1',15:'2HMM'}); G('scale0',{13:'0.'}); G('udef15',{15:''}); G('u99',{14:'99',15:'2HMM'})
        c,s=math.cos(.7),math.sin(.7)
        for tag,m in (('rot',(c,-s,0,100,s,c,0,-20,0,0,1,5)),('mir',(-1,0,0,10,0,1,0,20,0,0,1,30)),('shear',(1,.2,0,0,0,1,0,0,0,0,1,0)),('scale',(2,0,0,0,0,2,0,0,0,0,2,0))):
            d=load('igs/%s.igs'%b); de=addent(d,124,','.join('%.12f'%x for x in m),1 if tag=='mir' else 0); n=settr(d,T,de); save(d,'mod/%s_tr%s.igs'%(b,tag))
        d=load('igs/%s.igs'%b); a=addent(d,124,','.join('%.12f'%x for x in (c,-s,0,100,s,c,0,-20,0,0,1,5))); e=addent(d,124,','.join('%.12f'%x for x in (1,0,0,7,0,0,-1,0,0,1,0,0))); 
        d['D'][a-1]=d['D'][a-1][:48]+'%8d'%e+d['D'][a-1][56:]; settr(d,T,a); save(d,'mod/%s_trchain.igs'%b)
        d=load('igs/%s.igs'%b); save(d,'mod/%s_crlf.igs'%b,'\r\n')
        # blanked / subfigure
        d=load('igs/%s.igs'%b)
        ids=[i+1 for i in range(0,len(d['D']),2) if int(d['D'][i][:8]) in T]
        tops=ids if '100' in b else ids
        sf=addent(d,308,'0,4HPART,%d,%s'%(len(tops),','.join(map(str,tops)))); addent(d,408,'%d,10.,20.,30.,1.'%sf); addent(d,408,'%d,-100.,0.,0.,1.'%sf); save(d,'mod/%s_subfig.igs'%b)
        d=load('igs/%s.igs'%b)
        for i in range(0,len(d['D']),2):
            if i+1==ids[0]: d['D'][i]=d['D'][i][:64]+'01'+d['D'][i][66:]
        save(d,'mod/%s_blank1.igs'%b)
