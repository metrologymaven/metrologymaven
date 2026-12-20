// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(Aggregate12CoreType, "{http://qifstandards.org/xsd/qif3}Aggregate12CoreType");
model!(Aggregate12Type, "{http://qifstandards.org/xsd/qif3}Aggregate12Type");
model!(Aggregate13CoreType, "{http://qifstandards.org/xsd/qif3}Aggregate13CoreType");
model!(Aggregate13Type, "{http://qifstandards.org/xsd/qif3}Aggregate13Type");
model!(ArcCircular12CoreType, "{http://qifstandards.org/xsd/qif3}ArcCircular12CoreType");
model!(ArcCircular12Type, "{http://qifstandards.org/xsd/qif3}ArcCircular12Type");
model!(ArcCircular13CoreType, "{http://qifstandards.org/xsd/qif3}ArcCircular13CoreType");
model!(ArcCircular13Type, "{http://qifstandards.org/xsd/qif3}ArcCircular13Type");
model!(ArcConic12CoreType, "{http://qifstandards.org/xsd/qif3}ArcConic12CoreType");
model!(ArcConic12Type, "{http://qifstandards.org/xsd/qif3}ArcConic12Type");
model!(ArcConic13CoreType, "{http://qifstandards.org/xsd/qif3}ArcConic13CoreType");
model!(ArcConic13Type, "{http://qifstandards.org/xsd/qif3}ArcConic13Type");
simple!(ArcConicFormEnumType, "{http://qifstandards.org/xsd/qif3}ArcConicFormEnumType");
model!(ArraySubCurve12Type, "{http://qifstandards.org/xsd/qif3}ArraySubCurve12Type");
model!(ArraySubCurve13Type, "{http://qifstandards.org/xsd/qif3}ArraySubCurve13Type");
model!(ArrayTriangleVertexNormalType, "{http://qifstandards.org/xsd/qif3}ArrayTriangleVertexNormalType");
simple!(Attr23CoreEnumType, "{http://qifstandards.org/xsd/qif3}Attr23CoreEnumType");
model!(Cone23CoreType, "{http://qifstandards.org/xsd/qif3}Cone23CoreType");
model!(Cone23Type, "{http://qifstandards.org/xsd/qif3}Cone23Type");
model!(Curve12BaseType, "{http://qifstandards.org/xsd/qif3}Curve12BaseType");
model!(Curve12OrientedType, "{http://qifstandards.org/xsd/qif3}Curve12OrientedType");
pub enum Curve12OrientedTypeChoice {
    Aggregate12Core(Content),
    ArcCircular12Core(Content),
    ArcConic12Core(Content),
    Nurbs12Core(Content),
    Polyline12Core(Content),
    Segment12Core(Content),
    Spline12Core(Content),
}
model!(Curve12SetType, "{http://qifstandards.org/xsd/qif3}Curve12SetType");
pub enum Curve12SetTypeChoice {
    Aggregate12(Content),
    ArcCircular12(Content),
    ArcConic12(Content),
    Nurbs12(Content),
    Polyline12(Content),
    Segment12(Content),
    Spline12(Content),
}
model!(Curve13BaseType, "{http://qifstandards.org/xsd/qif3}Curve13BaseType");
model!(Curve13CoreType, "{http://qifstandards.org/xsd/qif3}Curve13CoreType");
pub enum Curve13CoreTypeChoice {
    Aggregate13Core(Content),
    ArcCircular13Core(Content),
    ArcConic13Core(Content),
    Nurbs13Core(Content),
    Polyline13Core(Content),
    Segment13Core(Content),
    Spline13Core(Content),
}
model!(Curve13OrientedType, "{http://qifstandards.org/xsd/qif3}Curve13OrientedType");
pub enum Curve13OrientedTypeChoice {
    Aggregate13Core(Content),
    ArcCircular13Core(Content),
    ArcConic13Core(Content),
    Nurbs13Core(Content),
    Polyline13Core(Content),
    Segment13Core(Content),
    Spline13Core(Content),
}
model!(Curve13SetType, "{http://qifstandards.org/xsd/qif3}Curve13SetType");
pub enum Curve13SetTypeChoice {
    Aggregate13(Content),
    ArcCircular13(Content),
    ArcConic13(Content),
    Nurbs13(Content),
    Polyline13(Content),
    Segment13(Content),
    Spline13(Content),
}
model!(CurveCoreBaseType, "{http://qifstandards.org/xsd/qif3}CurveCoreBaseType");
model!(CurveMeshSetType, "{http://qifstandards.org/xsd/qif3}CurveMeshSetType");
model!(Cylinder23CoreType, "{http://qifstandards.org/xsd/qif3}Cylinder23CoreType");
model!(Cylinder23Type, "{http://qifstandards.org/xsd/qif3}Cylinder23Type");
model!(Extrude23CoreType, "{http://qifstandards.org/xsd/qif3}Extrude23CoreType");
model!(Extrude23Type, "{http://qifstandards.org/xsd/qif3}Extrude23Type");
model!(GeometryBaseType, "{http://qifstandards.org/xsd/qif3}GeometryBaseType");
model!(GeometrySetType, "{http://qifstandards.org/xsd/qif3}GeometrySetType");
model!(MeshTriangleCoreType, "{http://qifstandards.org/xsd/qif3}MeshTriangleCoreType");
model!(MeshTriangleType, "{http://qifstandards.org/xsd/qif3}MeshTriangleType");
model!(Nurbs12CoreType, "{http://qifstandards.org/xsd/qif3}Nurbs12CoreType");
model!(Nurbs12Type, "{http://qifstandards.org/xsd/qif3}Nurbs12Type");
model!(Nurbs13CoreType, "{http://qifstandards.org/xsd/qif3}Nurbs13CoreType");
model!(Nurbs13Type, "{http://qifstandards.org/xsd/qif3}Nurbs13Type");
model!(Nurbs23CoreType, "{http://qifstandards.org/xsd/qif3}Nurbs23CoreType");
model!(Nurbs23Type, "{http://qifstandards.org/xsd/qif3}Nurbs23Type");
model!(Offset23CoreType, "{http://qifstandards.org/xsd/qif3}Offset23CoreType");
model!(Offset23Type, "{http://qifstandards.org/xsd/qif3}Offset23Type");
model!(PathTriangulationCoreType, "{http://qifstandards.org/xsd/qif3}PathTriangulationCoreType");
model!(PathTriangulationType, "{http://qifstandards.org/xsd/qif3}PathTriangulationType");
model!(Plane23CoreType, "{http://qifstandards.org/xsd/qif3}Plane23CoreType");
model!(Plane23Type, "{http://qifstandards.org/xsd/qif3}Plane23Type");
model!(PointEntityType, "{http://qifstandards.org/xsd/qif3}PointEntityType");
model!(PointSetType, "{http://qifstandards.org/xsd/qif3}PointSetType");
model!(Polyline12CoreType, "{http://qifstandards.org/xsd/qif3}Polyline12CoreType");
model!(Polyline12Type, "{http://qifstandards.org/xsd/qif3}Polyline12Type");
model!(Polyline13CoreType, "{http://qifstandards.org/xsd/qif3}Polyline13CoreType");
model!(Polyline13Type, "{http://qifstandards.org/xsd/qif3}Polyline13Type");
model!(Revolution23CoreType, "{http://qifstandards.org/xsd/qif3}Revolution23CoreType");
model!(Revolution23Type, "{http://qifstandards.org/xsd/qif3}Revolution23Type");
model!(Ruled23CoreType, "{http://qifstandards.org/xsd/qif3}Ruled23CoreType");
model!(Ruled23Type, "{http://qifstandards.org/xsd/qif3}Ruled23Type");
model!(Segment12CoreType, "{http://qifstandards.org/xsd/qif3}Segment12CoreType");
model!(Segment12Type, "{http://qifstandards.org/xsd/qif3}Segment12Type");
model!(Segment13CoreType, "{http://qifstandards.org/xsd/qif3}Segment13CoreType");
model!(Segment13Type, "{http://qifstandards.org/xsd/qif3}Segment13Type");
model!(Sphere23CoreType, "{http://qifstandards.org/xsd/qif3}Sphere23CoreType");
model!(Sphere23Type, "{http://qifstandards.org/xsd/qif3}Sphere23Type");
model!(Spline12CoreType, "{http://qifstandards.org/xsd/qif3}Spline12CoreType");
model!(Spline12Type, "{http://qifstandards.org/xsd/qif3}Spline12Type");
model!(Spline13CoreType, "{http://qifstandards.org/xsd/qif3}Spline13CoreType");
model!(Spline13Type, "{http://qifstandards.org/xsd/qif3}Spline13Type");
model!(Spline23CoreType, "{http://qifstandards.org/xsd/qif3}Spline23CoreType");
model!(Spline23Type, "{http://qifstandards.org/xsd/qif3}Spline23Type");
model!(SurfaceBaseType, "{http://qifstandards.org/xsd/qif3}SurfaceBaseType");
model!(SurfaceCoreBaseType, "{http://qifstandards.org/xsd/qif3}SurfaceCoreBaseType");
model!(SurfaceCoreType, "{http://qifstandards.org/xsd/qif3}SurfaceCoreType");
pub enum SurfaceCoreTypeChoice {
    Cone23Core(Content),
    Cylinder23Core(Content),
    Extrude23Core(Content),
    Nurbs23Core(Content),
    Offset23Core(Content),
    Plane23Core(Content),
    Revolution23Core(Content),
    Ruled23Core(Content),
    Sphere23Core(Content),
    Spline23Core(Content),
    Torus23Core(Content),
}
model!(SurfaceMeshSetType, "{http://qifstandards.org/xsd/qif3}SurfaceMeshSetType");
model!(SurfaceSetType, "{http://qifstandards.org/xsd/qif3}SurfaceSetType");
pub enum SurfaceSetTypeChoice {
    Cone23(Content),
    Cylinder23(Content),
    Extrude23(Content),
    Nurbs23(Content),
    Offset23(Content),
    Plane23(Content),
    Revolution23(Content),
    Ruled23(Content),
    Sphere23(Content),
    Spline23(Content),
    Torus23(Content),
}
model!(Torus23CoreType, "{http://qifstandards.org/xsd/qif3}Torus23CoreType");
model!(Torus23Type, "{http://qifstandards.org/xsd/qif3}Torus23Type");
model!(TriangleVertexNormalType, "{http://qifstandards.org/xsd/qif3}TriangleVertexNormalType");
