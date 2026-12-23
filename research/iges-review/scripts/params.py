from OCP.IGESControl import IGESControl_Controller, IGESControl_Writer
from OCP.Interface import Interface_Static as S
IGESControl_Controller.Init_s()
for k in "write.iges.brep.mode write.iges.unit write.iges.schema write.convertsurface.mode write.surfacecurve.mode write.precision.mode write.precision.val write.iges.plane.mode write.iges.offset.mode write.iges.resolution write.iges.sequence write.scale.unit write.iges.version read.iges.bspline.continuity xstep.cascade.unit write.iges.header.receiver".split():
    print(k, S.IsPresent_s(k), S.CVal_s(k) if S.IsPresent_s(k) else '')
print([m for m in dir(IGESControl_Writer) if m[0]!='_'])
