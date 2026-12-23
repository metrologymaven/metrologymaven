exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/lib2.py').read())
O=F+'/q2'; os.makedirs(O,exist_ok=True); L=[];N={}
for nm in ('ball','torus','boss'):
    s=SH[nm]()
    for i in range(60):
      m,w=moved1(s,1e-3,i)
      if m is None: break
      for sd in range(2,7):
        m,w=moved1(s,1e-3,i,sd)
        for k in ('stp',):
            p=write(m,f'{O}/{nm}_{i}_{sd}_{k}',k); L.append(p+' -'); N[p]=w
    for d in (1e-6,1e-5,1e-4,1e-3):
      for sd in range(1,6):
        p=write(moved(s,d,sd),f'{O}/{nm}_all{d:g}_{sd}_{k}',k); L.append(p+' -'); N[p]=(d,sd)
json.dump(N,open(O+'/n.json','w')); run(L,O+'/out'); run(L,O+'/outb',exe='r3_base')
