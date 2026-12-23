"""Writes AP242 parts with semantic PMI with an independent program (OCCT 7.9.3 through
cadquery-ocp 7.9.3.1.1, a tool to test against, never linked): python3 make_parts.py OUT [CASE]

What each case asks OCCT for is in `cases`; what it really writes is in README.md. The files are
CC-BY-4.0, Metrology Maven.
"""
import sys, pathlib
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.gp import gp_Ax2, gp_Pnt, gp_Dir
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.GeomAbs import GeomAbs_Plane, GeomAbs_Cylinder
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import TopAbs_FACE
from OCP.TopoDS import TopoDS
from OCP.TDocStd import TDocStd_Document
from OCP.TCollection import TCollection_ExtendedString, TCollection_HAsciiString
from OCP.XCAFApp import XCAFApp_Application
from OCP.XCAFDoc import XCAFDoc_DocumentTool, XCAFDoc_Dimension, XCAFDoc_GeomTolerance, XCAFDoc_Datum
from OCP import XCAFDimTolObjects as D
from OCP.TDF import TDF_LabelSequence
from OCP.STEPCAFControl import STEPCAFControl_Writer
from OCP.STEPControl import STEPControl_AsIs
from OCP.Interface import Interface_Static
from OCP.UnitsMethods import UnitsMethods_LengthUnit_Millimeter
K=lambda n:getattr(D,'XCAFDimTolObjects_'+n)

class Part:
    """A block 100 x 60 x 20 with two holes of 10 through z."""
    def __init__(s):
        shape=BRepPrimAPI_MakeBox(100.,60.,20.).Shape()
        for x in (25.,75.):
            c=BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x,30.,-1.),gp_Dir(0,0,1)),5.,22.).Shape()
            shape=BRepAlgoAPI_Cut(shape,c).Shape()
        s.doc=TDocStd_Document(TCollection_ExtendedString('XmlXCAF'))
        XCAFApp_Application.GetApplication_s().InitDocument(s.doc)
        # OCCT writes the values of geometric tolerances as metres all the same (README.md).
        XCAFDoc_DocumentTool.SetLengthUnit_s(s.doc,1.,UnitsMethods_LengthUnit_Millimeter)
        s.st=XCAFDoc_DocumentTool.ShapeTool_s(s.doc.Main()); s.dt=XCAFDoc_DocumentTool.DimTolTool_s(s.doc.Main())
        s.root=s.st.AddShape(shape,False); s.f={}
        e=TopExp_Explorer(shape,TopAbs_FACE); h=0
        while e.More():
            f=TopoDS.Face_s(e.Current()); a=BRepAdaptor_Surface(f)
            if a.GetType()==GeomAbs_Cylinder: h+=1; name='hole%d'%h
            else:
                p=a.Plane().Location(); d=a.Plane().Axis().Direction()
                k=max(range(3),key=lambda i:abs(d.Coord(i+1))); name='xyz'[k]+('1' if p.Coord(k+1)>1e-6 else '0')
            s.f[name]=s.st.AddSubShape(s.root,f); e.Next()
    def seq(s,names):
        q=TDF_LabelSequence()
        for n in names: q.Append(s.f[n])
        return q
    def dim(s,kind,first,second=(),value=0.,tol=None,mods=(),fit=None,qual=None,limits=None):
        l=s.dt.AddDimension(); s.dt.SetDimension(s.seq(first),s.seq(second),l)
        o=D.XCAFDimTolObjects_DimensionObject(); o.SetType(K('DimensionType_'+kind)); o.SetValue(value)
        if tol: o.SetLowerTolValue(tol[0]); o.SetUpperTolValue(tol[1])
        if limits: o.SetLowerBound(limits[0]); o.SetUpperBound(limits[1])
        for m in mods: o.AddModifier(K('DimensionModif_'+m))
        if fit: o.SetClassOfTolerance(fit[0],K('DimensionFormVariance_'+fit[1]),K('DimensionGrade_IT'+fit[2]))
        if qual: o.SetQualifier(K('DimensionQualifier_'+qual))
        XCAFDoc_Dimension.Set_s(l).SetObject(o)
    def tol(s,kind,on,value,zone='None',mat='None',mods=(),datums=()):
        l=s.dt.AddGeomTolerance(); s.dt.SetGeomTolerance(s.seq(on),l)
        o=D.XCAFDimTolObjects_GeomToleranceObject(); o.SetType(K('GeomToleranceType_'+kind)); o.SetValue(value)
        o.SetTypeOfValue(K('GeomToleranceTypeValue_'+zone)); o.SetMaterialRequirementModifier(K('GeomToleranceMatReqModif_'+mat))
        for m in mods: o.AddModifier(K('GeomToleranceModif_'+m))
        XCAFDoc_GeomTolerance.Set_s(l).SetObject(o)
        for pos,name,face,dm,*more in datums:
            d=s.dt.AddDatum(); s.dt.SetDatum(s.seq([face]),d)
            b=D.XCAFDimTolObjects_DatumObject(); b.SetName(TCollection_HAsciiString(name)); b.SetPosition(pos)
            for m in dm: b.AddModifier(K('DatumSingleModif_'+m))
            if more: more[0](b)
            XCAFDoc_Datum.Set_s(d).SetObject(b); s.dt.SetDatumToGeomTol(d,l)
    def write(s,path):
        w=STEPCAFControl_Writer(); w.SetDimTolMode(True)
        assert w.Transfer(s.doc,STEPControl_AsIs); print(path,w.Write(path))

def target(number,form,point,length=0.,width=0.):
    def f(b):
        b.IsDatumTarget(True); b.SetDatumTargetType(K('DatumTargetType_'+form)); b.SetDatumTargetNumber(number)
        b.SetDatumTargetAxis(gp_Ax2(gp_Pnt(*point),gp_Dir(0,0,1)))
        if length: b.SetDatumTargetLength(length)
        if width: b.SetDatumTargetWidth(width)
    return f
MMR=('MaximumMaterialRequirement',)
ABC=[(1,'A','z0',()),(2,'B','y0',()),(3,'C','x0',())]
cases={
 'dia_pm':lambda p:p.dim('Size_Diameter',['hole1'],value=10.,tol=(0.05,0.1)),
 'fit_h7':lambda p:p.dim('Size_Diameter',['hole1'],value=10.,fit=(True,'H','7')),
 'distance':lambda p:p.dim('Location_LinearDistance',['x0'],['x1'],value=100.,tol=(0.2,0.2)),
 'basic':lambda p:p.dim('Location_LinearDistance',['x0'],['hole1'],value=25.),
 'dim_modifiers':lambda p:p.dim('Size_Diameter',['hole1'],value=10.,tol=(0.05,0.1),mods=('StatisticalTolerance','FreeStateCondition')),
 'dim_max':lambda p:p.dim('Size_Diameter',['hole1'],value=10.,qual='Max'),
 'limits':lambda p:p.dim('Size_Diameter',['hole1'],limits=(9.95,10.05)),
 'angle':lambda p:p.dim('Location_Angular',['x0'],['y0'],value=90.,tol=(0.5,0.5)),
 'square':lambda p:p.dim('Size_Thickness',['x0','x1'],value=100.,tol=(0.1,0.1),mods=('Square','TwoPointSize')),
 'centre_outer':lambda p:p.dim('Location_LinearDistance_FromCenterToOuter',['hole1'],['x0'],value=25.,tol=(0.1,0.1)),
 'flatness':lambda p:p.tol('Flatness',['z0'],0.05),
 'position_mmc_abc':lambda p:p.tol('Position',['hole1','hole2'],0.1,'Diameter','M',datums=ABC),
 'position_mmb':lambda p:p.tol('Position',['hole1'],0.1,'Diameter',datums=[ABC[0],(2,'B','hole2',('MaximumMaterialRequirement',))]),
 'common_datum':lambda p:p.tol('TotalRunout',['z1'],0.1,datums=[(1,'A','hole1',()),(1,'B','hole2',())]),
 'profile_free_state':lambda p:p.tol('ProfileOfSurface',['z1'],0.4,mods=('Free_State',),datums=ABC[:1]),
 'common_mmb':lambda p:p.tol('Position',['z1'],0.1,datums=[(1,'A','hole1',MMR),(1,'B','hole2',MMR),(2,'C','z0',())]),
 'datum_modifiers':lambda p:p.tol('Position',['hole1'],0.1,'Diameter',datums=[(1,'A','z0',('Plane','ContactingFeature')),
   (2,'B','hole2',('AnyCrossSection','DegreeOfFreedomConstraintX','DegreeOfFreedomConstraintW')),(3,'C','x0',())]),
 'datum_targets':lambda p:p.tol('Position',['hole1'],0.1,'Diameter',datums=[(1,'A','z0',(),target(1,'Point',(10.,10.,0.))),
   (1,'A','z0',(),target(2,'Rectangle',(50.,30.,0.),10.,5.)),(1,'A','z0',(),target(3,'Circle',(90.,50.,0.),8.)),(2,'B','y0',())]),
}
if __name__=='__main__':
    from OCP.STEPCAFControl import STEPCAFControl_Controller
    STEPCAFControl_Controller.Init_s(); assert Interface_Static.SetCVal_s('write.step.schema','AP242DIS')
    out=pathlib.Path(sys.argv[1]); out.mkdir(exist_ok=True)
    for n,f in cases.items():
        if len(sys.argv)>2 and n!=sys.argv[2]: continue
        p=Part(); f(p); p.write(str(out/(n+'.stp')))
