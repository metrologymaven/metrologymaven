// qif-gen 0.0.1 sha256:1e0fa490fafe5df5d7f75843d69543d4bc2556279ddab4421254b7cbd8b592bf
use super::*;
model!(ItemType, "{urn:mini}ItemType");
model!(ItemsType, "{urn:mini}ItemsType");
pub enum ItemsTypeChoice {
    A(Content),
    B(Content),
}
simple!(MeasureType, "{urn:mini}MeasureType");
model!(RefType, "{urn:mini}RefType");
model!(SpecialType, "{urn:mini}SpecialType");
