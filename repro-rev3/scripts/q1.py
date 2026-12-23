exec(open('/tmp/claude-0/s/699945724106/scratchpad/rev3-files/lib2.py').read())
O=F+'/q1'; os.makedirs(O,exist_ok=True); L=[];N={}
for nm in ('ball','torus','boss'):
    s=SH[nm]()
    for i in range(60):
        m,w=moved1(s,1e-3,i)
        if m is None: break
        for k in ('stp','brep'):
            p=write(m,f'{O}/{nm}_{i}_{k}',k); L.append(p+' -'); N[p]=w
json.dump(N,open(O+'/n.json','w')); run(L,O+'/out'); run(L,O+'/outb',exe='r3_base')
