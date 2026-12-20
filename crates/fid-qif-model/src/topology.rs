// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
simple!(BodyFormEnumType, "{http://qifstandards.org/xsd/qif3}BodyFormEnumType");
model!(BodySetType, "{http://qifstandards.org/xsd/qif3}BodySetType");
model!(BodyType, "{http://qifstandards.org/xsd/qif3}BodyType");
model!(CoEdgeMeshType, "{http://qifstandards.org/xsd/qif3}CoEdgeMeshType");
model!(CoEdgeType, "{http://qifstandards.org/xsd/qif3}CoEdgeType");
model!(CoEdgesMeshType, "{http://qifstandards.org/xsd/qif3}CoEdgesMeshType");
model!(CoEdgesType, "{http://qifstandards.org/xsd/qif3}CoEdgesType");
model!(EdgeSetType, "{http://qifstandards.org/xsd/qif3}EdgeSetType");
model!(EdgeType, "{http://qifstandards.org/xsd/qif3}EdgeType");
model!(FaceBaseType, "{http://qifstandards.org/xsd/qif3}FaceBaseType");
model!(FaceMeshType, "{http://qifstandards.org/xsd/qif3}FaceMeshType");
model!(FaceSetType, "{http://qifstandards.org/xsd/qif3}FaceSetType");
pub enum FaceSetTypeChoice {
    Face(Content),
    FaceMesh(Content),
}
model!(FaceType, "{http://qifstandards.org/xsd/qif3}FaceType");
model!(LoopBaseType, "{http://qifstandards.org/xsd/qif3}LoopBaseType");
simple!(LoopFormEnumType, "{http://qifstandards.org/xsd/qif3}LoopFormEnumType");
model!(LoopMeshType, "{http://qifstandards.org/xsd/qif3}LoopMeshType");
model!(LoopSetType, "{http://qifstandards.org/xsd/qif3}LoopSetType");
pub enum LoopSetTypeChoice {
    Loop(Content),
    LoopMesh(Content),
}
model!(LoopType, "{http://qifstandards.org/xsd/qif3}LoopType");
model!(PointCloudSetType, "{http://qifstandards.org/xsd/qif3}PointCloudSetType");
model!(PointCloudType, "{http://qifstandards.org/xsd/qif3}PointCloudType");
simple!(ShellFormEnumType, "{http://qifstandards.org/xsd/qif3}ShellFormEnumType");
model!(ShellSetType, "{http://qifstandards.org/xsd/qif3}ShellSetType");
model!(ShellType, "{http://qifstandards.org/xsd/qif3}ShellType");
model!(TopologyBaseType, "{http://qifstandards.org/xsd/qif3}TopologyBaseType");
model!(TopologySetType, "{http://qifstandards.org/xsd/qif3}TopologySetType");
model!(ValidationBodyType, "{http://qifstandards.org/xsd/qif3}ValidationBodyType");
model!(ValidationEdgeType, "{http://qifstandards.org/xsd/qif3}ValidationEdgeType");
model!(ValidationFaceType, "{http://qifstandards.org/xsd/qif3}ValidationFaceType");
model!(VertexSetType, "{http://qifstandards.org/xsd/qif3}VertexSetType");
model!(VertexType, "{http://qifstandards.org/xsd/qif3}VertexType");
