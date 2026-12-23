import json,numpy as np,math
from shapes import *
ex=json.load(open('expect.json'))
e=ex['ellipse']['shape']; print(e, 'V',math.pi*220*15)
t=np.linspace(0,2*np.pi,400001); p=np.c_[20*np.cos(t),11*np.sin(t)]; P=np.linalg.norm(np.diff(p,axis=0),axis=1).sum(); print('true ellipse area',2*math.pi*220+15*P)
c=spl([(0,0,0),(20,-5,0),(40,8,0),(35,30,0),(10,25,0)],True); a,b=c.FirstParameter(),c.LastParameter()
q=np.array([(lambda r:(r.X(),r.Y()))(c.Value(x)) for x in np.linspace(a,b,200001)])
A=abs((q[:-1,0]*q[1:,1]-q[1:,0]*q[:-1,1]).sum()/2); L=np.linalg.norm(np.diff(q,axis=0),axis=1).sum()
print('spline V',(A-math.pi*25)*18,'len',L, 'area true', 2*(A-math.pi*25)+L*math.sqrt(9+4+324)*0,ex['spline_prism']['shape'])
