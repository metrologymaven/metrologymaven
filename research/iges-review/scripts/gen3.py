import json,sys
from gen0 import *
from OCP.BRepTools import BRepTools
IGESControl_Controller.Init_s()
def rd(n): q=TopoDS_Shape(); BRepTools.Read_s(q,'brep/%s.brep'%n,BRep_Builder()); return q
ex=json.load(open('expect2.json')); out={}
def wr(n,tag,sh,mode,split=False,**kw):
    df={'write.surfacecurve.mode':1,'write.iges.offset.mode':1,'write.convertsurface.mode':0,'write.iges.plane.mode':0,'write.precision.mode':0}; df.update({k.replace('_','.'):v for k,v in kw.items()})
    for k,v in df.items(): I.SetIVal_s(k,v)
    w=IGESControl_Writer('MM',mode)
    for x in (exp(sh,TopAbs_FACE) if split else [sh]): w.AddShape(x)
    w.ComputeModel(); f='%s-%s.igs'%(n,tag); w.Write('igs/'+f)
    out.setdefault(n,dict(shape=ex[n]['shape'],files={}))['files'][f]={}
for n in ('bracket','shaft','asm_moved','cavity_two','sweep','pipe_tee','flange_tilted','offset_shell','sphere','rounded','elbow'):
    s_=rd(n)
    wr(n,'nopc0',s_,0,**{'write_surfacecurve_mode':0}); wr(n,'nopc1',s_,1,**{'write_surfacecurve_mode':0})
    wr(n,'off0',s_,0,**{'write_iges_offset_mode':0}); wr(n,'conv',s_,0,**{'write_convertsurface_mode':1,'write_iges_plane_mode':1})
for n in ('bracket','asm_moved','cavity_two','asm_touch','asm_touch_part','asm_shaft_in_hole','asm_ball_in_housing','asm_block_in_housing','asm_bolts','tank','elbow','oring','sheet','asm_mirror_copy','flange_tilted','threads','pipe_tee'): wr(n,'split',rd(n),0,True)
json.dump(out,open('exp3.json','w'))
