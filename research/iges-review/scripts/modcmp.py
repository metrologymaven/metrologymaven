import json,glob,subprocess,sys
from gen0 import *
from OCP.TopExp import TopExp_Explorer
IGESControl_Controller.Init_s()
for f in sorted(glob.glob('mod/*.igs')):
    r=IGESControl_Reader(); st=r.ReadFile(f); r.TransferRoots()
    try:
        s=r.OneShape(); b=meas(s); v=GProp_GProps(); BRepGProp.VolumeProperties_s(s,v); o='F%d A%.4f V%.4f %s'%(b['faces'],b['area'],v.Mass(),[round(x,3) for x in b['box']])
    except Exception as e: o='none'
    p=subprocess.run(['/home/user/mm-review-target/debug/h','1e-3','-',f],capture_output=True,text=True).stdout
    q=json.loads(p)
    if 'bodies' in q: h=' + '.join('%s F%d A%.4f V%.4f %s'%(x['kind'],x['faces'],x['area']*1e6,x['volume']*1e9,[round(y*1e3,3) for y in x['min']+x['max']]) for x in q['bodies'])+' W'+str(q['warnings'])+' L'+str(q['left'])[:200]
    else: h=q['error']
    print('@@',f[4:-4],'\n@@   occt',o,'\n@@   mm  ',h)
