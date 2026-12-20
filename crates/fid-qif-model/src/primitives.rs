// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AngleRangeType, "{http://qifstandards.org/xsd/qif3}AngleRangeType");
model!(ArrayBinaryQIFReferenceFullType, "{http://qifstandards.org/xsd/qif3}ArrayBinaryQIFReferenceFullType");
model!(ArrayBinaryQIFReferenceType, "{http://qifstandards.org/xsd/qif3}ArrayBinaryQIFReferenceType");
model!(ArrayBinaryType, "{http://qifstandards.org/xsd/qif3}ArrayBinaryType");
model!(ArrayDoubleType, "{http://qifstandards.org/xsd/qif3}ArrayDoubleType");
model!(ArrayI2Type, "{http://qifstandards.org/xsd/qif3}ArrayI2Type");
model!(ArrayI3Type, "{http://qifstandards.org/xsd/qif3}ArrayI3Type");
model!(ArrayIntType, "{http://qifstandards.org/xsd/qif3}ArrayIntType");
model!(ArrayNaturalType, "{http://qifstandards.org/xsd/qif3}ArrayNaturalType");
model!(ArrayPairReferenceFullType, "{http://qifstandards.org/xsd/qif3}ArrayPairReferenceFullType");
model!(ArrayPoint2dType, "{http://qifstandards.org/xsd/qif3}ArrayPoint2dType");
model!(ArrayPointType, "{http://qifstandards.org/xsd/qif3}ArrayPointType");
model!(ArrayQPIdFullReferenceType, "{http://qifstandards.org/xsd/qif3}ArrayQPIdFullReferenceType");
model!(ArrayReferenceActiveType, "{http://qifstandards.org/xsd/qif3}ArrayReferenceActiveType");
model!(ArrayReferenceFullType, "{http://qifstandards.org/xsd/qif3}ArrayReferenceFullType");
model!(ArrayReferenceType, "{http://qifstandards.org/xsd/qif3}ArrayReferenceType");
model!(ArrayUnitVectorType, "{http://qifstandards.org/xsd/qif3}ArrayUnitVectorType");
model!(ArrayUnsignedByteType, "{http://qifstandards.org/xsd/qif3}ArrayUnsignedByteType");
model!(AttributeBaseType, "{http://qifstandards.org/xsd/qif3}AttributeBaseType");
model!(AttributeBoolType, "{http://qifstandards.org/xsd/qif3}AttributeBoolType");
model!(AttributeD1Type, "{http://qifstandards.org/xsd/qif3}AttributeD1Type");
model!(AttributeD2Type, "{http://qifstandards.org/xsd/qif3}AttributeD2Type");
model!(AttributeD3Type, "{http://qifstandards.org/xsd/qif3}AttributeD3Type");
model!(AttributeI1Type, "{http://qifstandards.org/xsd/qif3}AttributeI1Type");
model!(AttributeI2Type, "{http://qifstandards.org/xsd/qif3}AttributeI2Type");
model!(AttributeI3Type, "{http://qifstandards.org/xsd/qif3}AttributeI3Type");
model!(AttributeQPIdType, "{http://qifstandards.org/xsd/qif3}AttributeQPIdType");
model!(AttributeStrType, "{http://qifstandards.org/xsd/qif3}AttributeStrType");
model!(AttributeTimeType, "{http://qifstandards.org/xsd/qif3}AttributeTimeType");
model!(AttributeUserType, "{http://qifstandards.org/xsd/qif3}AttributeUserType");
model!(AttributesType, "{http://qifstandards.org/xsd/qif3}AttributesType");
pub enum AttributesTypeChoice {
    AttributeBool(Content),
    AttributeD1(Content),
    AttributeD2(Content),
    AttributeD3(Content),
    AttributeI1(Content),
    AttributeI2(Content),
    AttributeI3(Content),
    AttributeQPId(Content),
    AttributeStr(Content),
    AttributeTime(Content),
    AttributeUser(Content),
}
model!(AxisType, "{http://qifstandards.org/xsd/qif3}AxisType");
model!(BinaryDataType, "{http://qifstandards.org/xsd/qif3}BinaryDataType");
model!(BoundingBoxAxisAlignedType, "{http://qifstandards.org/xsd/qif3}BoundingBoxAxisAlignedType");
model!(CoordinateSystemCoreType, "{http://qifstandards.org/xsd/qif3}CoordinateSystemCoreType");
simple!(D2Type, "{http://qifstandards.org/xsd/qif3}D2Type");
simple!(D3Type, "{http://qifstandards.org/xsd/qif3}D3Type");
simple!(D4Type, "{http://qifstandards.org/xsd/qif3}D4Type");
simple!(DoublePositiveType, "{http://qifstandards.org/xsd/qif3}DoublePositiveType");
model!(ElementReferenceFullType, "{http://qifstandards.org/xsd/qif3}ElementReferenceFullType");
model!(ElementReferenceType, "{http://qifstandards.org/xsd/qif3}ElementReferenceType");
model!(FractionType, "{http://qifstandards.org/xsd/qif3}FractionType");
simple!(I2Type, "{http://qifstandards.org/xsd/qif3}I2Type");
simple!(I3Type, "{http://qifstandards.org/xsd/qif3}I3Type");
model!(LatitudeLongitudeSweepType, "{http://qifstandards.org/xsd/qif3}LatitudeLongitudeSweepType");
model!(LineSegment2dType, "{http://qifstandards.org/xsd/qif3}LineSegment2dType");
model!(LineSegmentType, "{http://qifstandards.org/xsd/qif3}LineSegmentType");
simple!(ListBooleanType, "{http://qifstandards.org/xsd/qif3}ListBooleanType");
simple!(ListDateTimeType, "{http://qifstandards.org/xsd/qif3}ListDateTimeType");
simple!(ListDoubleType, "{http://qifstandards.org/xsd/qif3}ListDoubleType");
simple!(ListIntType, "{http://qifstandards.org/xsd/qif3}ListIntType");
simple!(ListNaturalType, "{http://qifstandards.org/xsd/qif3}ListNaturalType");
model!(ListQIFReferenceFullType, "{http://qifstandards.org/xsd/qif3}ListQIFReferenceFullType");
simple!(ListQIFReferenceSimpleType, "{http://qifstandards.org/xsd/qif3}ListQIFReferenceSimpleType");
model!(ListQIFReferenceType, "{http://qifstandards.org/xsd/qif3}ListQIFReferenceType");
simple!(ListTokenType, "{http://qifstandards.org/xsd/qif3}ListTokenType");
simple!(ListUnsignedByteType, "{http://qifstandards.org/xsd/qif3}ListUnsignedByteType");
simple!(Natural2Type, "{http://qifstandards.org/xsd/qif3}Natural2Type");
simple!(NaturalType, "{http://qifstandards.org/xsd/qif3}NaturalType");
model!(OrientedLatitudeLongitudeSweepType, "{http://qifstandards.org/xsd/qif3}OrientedLatitudeLongitudeSweepType");
simple!(ParameterRangeType, "{http://qifstandards.org/xsd/qif3}ParameterRangeType");
model!(PlaneType, "{http://qifstandards.org/xsd/qif3}PlaneType");
model!(PlaneXType, "{http://qifstandards.org/xsd/qif3}PlaneXType");
simple!(Point2dSimpleType, "{http://qifstandards.org/xsd/qif3}Point2dSimpleType");
simple!(PointSimpleType, "{http://qifstandards.org/xsd/qif3}PointSimpleType");
model!(PointType, "{http://qifstandards.org/xsd/qif3}PointType");
model!(PolyLineType, "{http://qifstandards.org/xsd/qif3}PolyLineType");
model!(QIFFeaturePairType, "{http://qifstandards.org/xsd/qif3}QIFFeaturePairType");
simple!(QIFIdAndReferenceBaseType, "{http://qifstandards.org/xsd/qif3}QIFIdAndReferenceBaseType");
simple!(QIFIdType, "{http://qifstandards.org/xsd/qif3}QIFIdType");
model!(QIFReferenceActiveType, "{http://qifstandards.org/xsd/qif3}QIFReferenceActiveType");
simple!(QIFReferenceBaseType, "{http://qifstandards.org/xsd/qif3}QIFReferenceBaseType");
model!(QIFReferenceFullType, "{http://qifstandards.org/xsd/qif3}QIFReferenceFullType");
simple!(QIFReferenceSimpleType, "{http://qifstandards.org/xsd/qif3}QIFReferenceSimpleType");
model!(QIFReferenceType, "{http://qifstandards.org/xsd/qif3}QIFReferenceType");
model!(QPIdFullReferenceType, "{http://qifstandards.org/xsd/qif3}QPIdFullReferenceType");
simple!(QPIdReferenceType, "{http://qifstandards.org/xsd/qif3}QPIdReferenceType");
simple!(QPIdType, "{http://qifstandards.org/xsd/qif3}QPIdType");
model!(SweepType, "{http://qifstandards.org/xsd/qif3}SweepType");
model!(TransformMatrixType, "{http://qifstandards.org/xsd/qif3}TransformMatrixType");
model!(TransformRotationType, "{http://qifstandards.org/xsd/qif3}TransformRotationType");
simple!(UnitVector2dSimpleType, "{http://qifstandards.org/xsd/qif3}UnitVector2dSimpleType");
simple!(UnitVectorSimpleType, "{http://qifstandards.org/xsd/qif3}UnitVectorSimpleType");
model!(UnitVectorType, "{http://qifstandards.org/xsd/qif3}UnitVectorType");
model!(UserDataXMLType, "{http://qifstandards.org/xsd/qif3}UserDataXMLType");
model!(ValidationPointsType, "{http://qifstandards.org/xsd/qif3}ValidationPointsType");
simple!(ValidityEnumType, "{http://qifstandards.org/xsd/qif3}ValidityEnumType");
simple!(VectorSimpleType, "{http://qifstandards.org/xsd/qif3}VectorSimpleType");
model!(VectorType, "{http://qifstandards.org/xsd/qif3}VectorType");
