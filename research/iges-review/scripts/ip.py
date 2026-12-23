from pts import *
from OCP.IGESControl import *
r=IGESControl_Reader(); r.ReadFile('web/pyiges/pyiges/examples/impeller.igs'); r.TransferRoots(); pts(r.OneShape(),'pts/impeller',(.02,),.05,1660)
r=IGESControl_Reader(); r.ReadFile('web/deal/usr/share/doc/libdeal.ii-doc/examples/step-54/input/DTMB-5415_bulbous_bow.iges'); r.TransferRoots(); X=[]
for e in edges(r.OneShape()):
    c=BRepAdaptor_Curve(e)
    for i in range(201): p=c.Value(c.FirstParameter()+(c.LastParameter()-c.FirstParameter())*i/200); X.append((p.X(),p.Y(),p.Z()))
print('BOW edges',[min(x[k] for x in X) for k in range(3)],[max(x[k] for x in X) for k in range(3)])
