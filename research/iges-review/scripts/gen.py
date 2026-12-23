import sys,json,os,traceback
import shapes as s
from shapes import *
from OCP.IGESControl import *
from OCP.Interface import Interface_Static as I
from OCP.BRepGProp import BRepGProp
from OCP.GProp import GProp_GProps
from OCP.Bnd import Bnd_Box
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.BRepTools import BRepTools
def meas(sh):
    v=GProp_GProps(); BRepGProp.VolumeProperties_s(sh,v,1e-9)
    a=GProp_GProps(); BRepGProp.SurfaceProperties_s(sh,a,1e-9)
    b=Bnd_Box(); BRepBndLib.AddOptimal_s(sh,b,False,False); 
    p,q=b.CornerMin(),b.CornerMax(); g=[p.X(),p.Y(),p.Z(),q.X(),q.Y(),q.Z()]
    c=v.CentreOfMass()
    return dict(vol=v.Mass(),area=a.Mass(),box=g,com=[c.X(),c.Y(),c.Z()],solids=len(exp(sh,TopAbs_SOLID)),faces=len(exp(sh,TopAbs_FACE)))
def main():
    IGESControl_Controller.Init_s(); out={}
    names=sys.argv[1:] or list(s.S)
    if os.path.exists('expect.json'): out=json.load(open('expect.json'))
    for n in names:
        try:
            sh=s.S[n](); ok=BRepCheck_Analyzer(sh).IsValid(); m=meas(sh); m['valid']=ok
            BRepTools.Write_s(sh,'brep/%s.brep'%n)
        except Exception as e: print(n,'SHAPE',repr(e)[:200]); continue
        out[n]=dict(shape=m,files={}); print(n,ok,m['solids'],m['faces'],round(m['vol'],3),flush=True)
        var=[('MM',0,0,0),('MM',1,0,0),('INCH',0,0,0),('INCH',1,0,0),('MM',0,1,0),('MM',1,1,0),('MM',0,0,1),('M',1,0,0)]
        for u,mode,conv,plane in var:
            I.SetIVal_s('write.convertsurface.mode',conv); I.SetIVal_s('write.iges.plane.mode',plane)
            w=IGESControl_Writer(u,mode); w.AddShape(sh); w.ComputeModel(); f='%s-%s%d%d%d.igs'%(n,u,mode,conv,plane); w.Write('igs/'+f)
            r=IGESControl_Reader(); r.ReadFile('igs/'+f); r.TransferRoots(); 
            try: out[n]['files'][f]=meas(r.OneShape())
            except Exception as e: out[n]['files'][f]=dict(err=repr(e)[:100])
        json.dump(out,open('expect.json','w'))
main()
