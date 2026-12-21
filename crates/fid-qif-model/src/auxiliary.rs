// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AuxiliaryBaseType, "{http://qifstandards.org/xsd/qif3}AuxiliaryBaseType");
model!(AuxiliaryPlaneBaseType, "{http://qifstandards.org/xsd/qif3}AuxiliaryPlaneBaseType");
model!(AuxiliarySetType, "{http://qifstandards.org/xsd/qif3}AuxiliarySetType");
pub enum AuxiliarySetTypeChoice {
    LineAuxiliary(Content),
    PlaneReference(Content),
    PointAuxiliary(Content),
}
model!(CADCoordinateSystemType, "{http://qifstandards.org/xsd/qif3}CADCoordinateSystemType");
model!(CoordinateSystemSetType, "{http://qifstandards.org/xsd/qif3}CoordinateSystemSetType");
model!(LineAuxiliaryType, "{http://qifstandards.org/xsd/qif3}LineAuxiliaryType");
model!(PlaneReferenceType, "{http://qifstandards.org/xsd/qif3}PlaneReferenceType");
model!(PointAuxiliaryType, "{http://qifstandards.org/xsd/qif3}PointAuxiliaryType");
