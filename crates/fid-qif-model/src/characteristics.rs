// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AngleBetweenCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}AngleBetweenCharacteristicDefinitionType");
model!(AngleBetweenCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}AngleBetweenCharacteristicItemType");
model!(AngleBetweenCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}AngleBetweenCharacteristicMeasurementType");
model!(AngleBetweenCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}AngleBetweenCharacteristicNominalType");
model!(AngleCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}AngleCharacteristicDefinitionType");
model!(AngleCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}AngleCharacteristicItemType");
model!(AngleCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}AngleCharacteristicMeasurementType");
model!(AngleCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}AngleCharacteristicNominalType");
model!(AngleFromCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}AngleFromCharacteristicDefinitionType");
model!(AngleFromCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}AngleFromCharacteristicItemType");
model!(AngleFromCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}AngleFromCharacteristicMeasurementType");
model!(AngleFromCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}AngleFromCharacteristicNominalType");
model!(AngularCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}AngularCharacteristicDefinitionBaseType");
model!(AngularCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}AngularCharacteristicItemBaseType");
model!(AngularCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}AngularCharacteristicMeasurementBaseType");
model!(AngularCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}AngularCharacteristicNominalBaseType");
model!(AngularCoordinateCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}AngularCoordinateCharacteristicDefinitionType");
model!(AngularCoordinateCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}AngularCoordinateCharacteristicItemType");
model!(AngularCoordinateCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}AngularCoordinateCharacteristicMeasurementType");
model!(AngularCoordinateCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}AngularCoordinateCharacteristicNominalType");
model!(AngularityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}AngularityCharacteristicDefinitionType");
model!(AngularityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}AngularityCharacteristicItemType");
model!(AngularityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}AngularityCharacteristicMeasurementType");
model!(AngularityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}AngularityCharacteristicNominalType");
model!(AreaCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}AreaCharacteristicDefinitionBaseType");
model!(AreaCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}AreaCharacteristicItemBaseType");
model!(AreaCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}AreaCharacteristicMeasurementBaseType");
model!(AreaCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}AreaCharacteristicNominalBaseType");
model!(ArrayNonDestructiveTestingType, "{http://qifstandards.org/xsd/qif3}ArrayNonDestructiveTestingType");
simple!(AssociatedTolerancedFeatureSpecificationElementEnumType, "{http://qifstandards.org/xsd/qif3}AssociatedTolerancedFeatureSpecificationElementEnumType");
model!(CharacteristicAspectsListsType, "{http://qifstandards.org/xsd/qif3}CharacteristicAspectsListsType");
simple!(CharacteristicBalloonLocationEnumType, "{http://qifstandards.org/xsd/qif3}CharacteristicBalloonLocationEnumType");
simple!(CharacteristicBalloonStyleEnumType, "{http://qifstandards.org/xsd/qif3}CharacteristicBalloonStyleEnumType");
model!(CharacteristicBalloonType, "{http://qifstandards.org/xsd/qif3}CharacteristicBalloonType");
model!(CharacteristicBaseType, "{http://qifstandards.org/xsd/qif3}CharacteristicBaseType");
model!(CharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}CharacteristicDefinitionBaseType");
model!(CharacteristicDefinitionsType, "{http://qifstandards.org/xsd/qif3}CharacteristicDefinitionsType");
pub enum CharacteristicDefinitionsTypeChoice {
    AngleBetweenCharacteristicDefinition(Content),
    AngleCharacteristicDefinition(Content),
    AngleFromCharacteristicDefinition(Content),
    AngularCoordinateCharacteristicDefinition(Content),
    AngularityCharacteristicDefinition(Content),
    ChordCharacteristicDefinition(Content),
    CircularRunoutCharacteristicDefinition(Content),
    CircularityCharacteristicDefinition(Content),
    CoaxialityCharacteristicDefinition(Content),
    ConcentricityCharacteristicDefinition(Content),
    ConicalTaperCharacteristicDefinition(Content),
    ConicityCharacteristicDefinition(Content),
    CurveLengthCharacteristicDefinition(Content),
    CylindricityCharacteristicDefinition(Content),
    DepthCharacteristicDefinition(Content),
    DiameterCharacteristicDefinition(Content),
    DistanceBetweenCharacteristicDefinition(Content),
    DistanceFromCharacteristicDefinition(Content),
    EllipticityCharacteristicDefinition(Content),
    FlatTaperCharacteristicDefinition(Content),
    FlatnessCharacteristicDefinition(Content),
    HeightCharacteristicDefinition(Content),
    LengthCharacteristicDefinition(Content),
    LineProfileCharacteristicDefinition(Content),
    LinearCoordinateCharacteristicDefinition(Content),
    OtherFormCharacteristicDefinition(Content),
    ParallelismCharacteristicDefinition(Content),
    PerpendicularityCharacteristicDefinition(Content),
    PointProfileCharacteristicDefinition(Content),
    PositionCharacteristicDefinition(Content),
    RadiusCharacteristicDefinition(Content),
    SphericalDiameterCharacteristicDefinition(Content),
    SphericalRadiusCharacteristicDefinition(Content),
    SphericityCharacteristicDefinition(Content),
    SquareCharacteristicDefinition(Content),
    StraightnessCharacteristicDefinition(Content),
    SurfaceProfileCharacteristicDefinition(Content),
    SurfaceProfileNonUniformCharacteristicDefinition(Content),
    SurfaceTextureCharacteristicDefinition(Content),
    SymmetryCharacteristicDefinition(Content),
    ThicknessCharacteristicDefinition(Content),
    ThreadCharacteristicDefinition(Content),
    ToroidicityCharacteristicDefinition(Content),
    TotalRunoutCharacteristicDefinition(Content),
    UserDefinedAngularCharacteristicDefinition(Content),
    UserDefinedAreaCharacteristicDefinition(Content),
    UserDefinedAttributeCharacteristicDefinition(Content),
    UserDefinedForceCharacteristicDefinition(Content),
    UserDefinedLinearCharacteristicDefinition(Content),
    UserDefinedMassCharacteristicDefinition(Content),
    UserDefinedPressureCharacteristicDefinition(Content),
    UserDefinedSpeedCharacteristicDefinition(Content),
    UserDefinedTemperatureCharacteristicDefinition(Content),
    UserDefinedTimeCharacteristicDefinition(Content),
    UserDefinedUnitCharacteristicDefinition(Content),
    WeldBevelCharacteristicDefinition(Content),
    WeldCompoundCharacteristicDefinition(Content),
    WeldEdgeCharacteristicDefinition(Content),
    WeldFilletCharacteristicDefinition(Content),
    WeldFlareBevelCharacteristicDefinition(Content),
    WeldFlareVCharacteristicDefinition(Content),
    WeldJCharacteristicDefinition(Content),
    WeldPlugCharacteristicDefinition(Content),
    WeldScarfCharacteristicDefinition(Content),
    WeldSeamCharacteristicDefinition(Content),
    WeldSlotCharacteristicDefinition(Content),
    WeldSpotCharacteristicDefinition(Content),
    WeldSquareCharacteristicDefinition(Content),
    WeldStudCharacteristicDefinition(Content),
    WeldSurfacingCharacteristicDefinition(Content),
    WeldUCharacteristicDefinition(Content),
    WeldVCharacteristicDefinition(Content),
    WidthCharacteristicDefinition(Content),
}
model!(CharacteristicDesignatorType, "{http://qifstandards.org/xsd/qif3}CharacteristicDesignatorType");
model!(CharacteristicGroupStatusType, "{http://qifstandards.org/xsd/qif3}CharacteristicGroupStatusType");
model!(CharacteristicGroupStatusesType, "{http://qifstandards.org/xsd/qif3}CharacteristicGroupStatusesType");
model!(CharacteristicGroupType, "{http://qifstandards.org/xsd/qif3}CharacteristicGroupType");
model!(CharacteristicGroupsType, "{http://qifstandards.org/xsd/qif3}CharacteristicGroupsType");
pub enum CharacteristicGroupsTypeChoice {
    CharacteristicGroup(Content),
    CharacteristicManufacturingProcessGroup(Content),
}
model!(CharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}CharacteristicItemBaseType");
model!(CharacteristicItemsType, "{http://qifstandards.org/xsd/qif3}CharacteristicItemsType");
pub enum CharacteristicItemsTypeChoice {
    AngleBetweenCharacteristicItem(Content),
    AngleCharacteristicItem(Content),
    AngleFromCharacteristicItem(Content),
    AngularCoordinateCharacteristicItem(Content),
    AngularityCharacteristicItem(Content),
    ChordCharacteristicItem(Content),
    CircularRunoutCharacteristicItem(Content),
    CircularityCharacteristicItem(Content),
    CoaxialityCharacteristicItem(Content),
    ConcentricityCharacteristicItem(Content),
    ConicalTaperCharacteristicItem(Content),
    ConicityCharacteristicItem(Content),
    CurveLengthCharacteristicItem(Content),
    CylindricityCharacteristicItem(Content),
    DepthCharacteristicItem(Content),
    DiameterCharacteristicItem(Content),
    DistanceBetweenCharacteristicItem(Content),
    DistanceFromCharacteristicItem(Content),
    EllipticityCharacteristicItem(Content),
    FlatTaperCharacteristicItem(Content),
    FlatnessCharacteristicItem(Content),
    HeightCharacteristicItem(Content),
    LengthCharacteristicItem(Content),
    LineProfileCharacteristicItem(Content),
    LinearCoordinateCharacteristicItem(Content),
    OtherFormCharacteristicItem(Content),
    ParallelismCharacteristicItem(Content),
    PerpendicularityCharacteristicItem(Content),
    PointProfileCharacteristicItem(Content),
    PositionCharacteristicItem(Content),
    RadiusCharacteristicItem(Content),
    SphericalDiameterCharacteristicItem(Content),
    SphericalRadiusCharacteristicItem(Content),
    SphericityCharacteristicItem(Content),
    SquareCharacteristicItem(Content),
    StraightnessCharacteristicItem(Content),
    SurfaceProfileCharacteristicItem(Content),
    SurfaceProfileNonUniformCharacteristicItem(Content),
    SurfaceTextureCharacteristicItem(Content),
    SymmetryCharacteristicItem(Content),
    ThicknessCharacteristicItem(Content),
    ThreadCharacteristicItem(Content),
    ToroidicityCharacteristicItem(Content),
    TotalRunoutCharacteristicItem(Content),
    UserDefinedAngularCharacteristicItem(Content),
    UserDefinedAreaCharacteristicItem(Content),
    UserDefinedAttributeCharacteristicItem(Content),
    UserDefinedForceCharacteristicItem(Content),
    UserDefinedLinearCharacteristicItem(Content),
    UserDefinedMassCharacteristicItem(Content),
    UserDefinedPressureCharacteristicItem(Content),
    UserDefinedSpeedCharacteristicItem(Content),
    UserDefinedTemperatureCharacteristicItem(Content),
    UserDefinedTimeCharacteristicItem(Content),
    UserDefinedUnitCharacteristicItem(Content),
    WeldBevelCharacteristicItem(Content),
    WeldCompoundCharacteristicItem(Content),
    WeldEdgeCharacteristicItem(Content),
    WeldFilletCharacteristicItem(Content),
    WeldFlareBevelCharacteristicItem(Content),
    WeldFlareVCharacteristicItem(Content),
    WeldJCharacteristicItem(Content),
    WeldPlugCharacteristicItem(Content),
    WeldScarfCharacteristicItem(Content),
    WeldSeamCharacteristicItem(Content),
    WeldSlotCharacteristicItem(Content),
    WeldSpotCharacteristicItem(Content),
    WeldSquareCharacteristicItem(Content),
    WeldStudCharacteristicItem(Content),
    WeldSurfacingCharacteristicItem(Content),
    WeldUCharacteristicItem(Content),
    WeldVCharacteristicItem(Content),
    WidthCharacteristicItem(Content),
}
model!(CharacteristicManufacturingProcessGroupType, "{http://qifstandards.org/xsd/qif3}CharacteristicManufacturingProcessGroupType");
model!(CharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}CharacteristicMeasurementBaseType");
model!(CharacteristicMeasurementsType, "{http://qifstandards.org/xsd/qif3}CharacteristicMeasurementsType");
pub enum CharacteristicMeasurementsTypeChoice {
    AngleBetweenCharacteristicMeasurement(Content),
    AngleCharacteristicMeasurement(Content),
    AngleFromCharacteristicMeasurement(Content),
    AngularCoordinateCharacteristicMeasurement(Content),
    AngularityCharacteristicMeasurement(Content),
    ChordCharacteristicMeasurement(Content),
    CircularRunoutCharacteristicMeasurement(Content),
    CircularityCharacteristicMeasurement(Content),
    CoaxialityCharacteristicMeasurement(Content),
    ConcentricityCharacteristicMeasurement(Content),
    ConicalTaperCharacteristicMeasurement(Content),
    ConicityCharacteristicMeasurement(Content),
    CurveLengthCharacteristicMeasurement(Content),
    CylindricityCharacteristicMeasurement(Content),
    DepthCharacteristicMeasurement(Content),
    DiameterCharacteristicMeasurement(Content),
    DistanceBetweenCharacteristicMeasurement(Content),
    DistanceFromCharacteristicMeasurement(Content),
    EllipticityCharacteristicMeasurement(Content),
    FlatTaperCharacteristicMeasurement(Content),
    FlatnessCharacteristicMeasurement(Content),
    HeightCharacteristicMeasurement(Content),
    LengthCharacteristicMeasurement(Content),
    LineProfileCharacteristicMeasurement(Content),
    LinearCoordinateCharacteristicMeasurement(Content),
    OtherFormCharacteristicMeasurement(Content),
    ParallelismCharacteristicMeasurement(Content),
    PerpendicularityCharacteristicMeasurement(Content),
    PointProfileCharacteristicMeasurement(Content),
    PositionCharacteristicMeasurement(Content),
    RadiusCharacteristicMeasurement(Content),
    SphericalDiameterCharacteristicMeasurement(Content),
    SphericalRadiusCharacteristicMeasurement(Content),
    SphericityCharacteristicMeasurement(Content),
    SquareCharacteristicMeasurement(Content),
    StraightnessCharacteristicMeasurement(Content),
    SurfaceProfileCharacteristicMeasurement(Content),
    SurfaceProfileNonUniformCharacteristicMeasurement(Content),
    SurfaceTextureCharacteristicMeasurement(Content),
    SymmetryCharacteristicMeasurement(Content),
    ThicknessCharacteristicMeasurement(Content),
    ThreadCharacteristicMeasurement(Content),
    ToroidicityCharacteristicMeasurement(Content),
    TotalRunoutCharacteristicMeasurement(Content),
    UserDefinedAngularCharacteristicMeasurement(Content),
    UserDefinedAreaCharacteristicMeasurement(Content),
    UserDefinedAttributeCharacteristicMeasurement(Content),
    UserDefinedForceCharacteristicMeasurement(Content),
    UserDefinedLinearCharacteristicMeasurement(Content),
    UserDefinedMassCharacteristicMeasurement(Content),
    UserDefinedPressureCharacteristicMeasurement(Content),
    UserDefinedSpeedCharacteristicMeasurement(Content),
    UserDefinedTemperatureCharacteristicMeasurement(Content),
    UserDefinedTimeCharacteristicMeasurement(Content),
    UserDefinedUnitCharacteristicMeasurement(Content),
    WeldBevelCharacteristicMeasurement(Content),
    WeldCompoundCharacteristicMeasurement(Content),
    WeldEdgeCharacteristicMeasurement(Content),
    WeldFilletCharacteristicMeasurement(Content),
    WeldFlareBevelCharacteristicMeasurement(Content),
    WeldFlareVCharacteristicMeasurement(Content),
    WeldJCharacteristicMeasurement(Content),
    WeldPlugCharacteristicMeasurement(Content),
    WeldScarfCharacteristicMeasurement(Content),
    WeldSeamCharacteristicMeasurement(Content),
    WeldSlotCharacteristicMeasurement(Content),
    WeldSpotCharacteristicMeasurement(Content),
    WeldSquareCharacteristicMeasurement(Content),
    WeldStudCharacteristicMeasurement(Content),
    WeldSurfacingCharacteristicMeasurement(Content),
    WeldUCharacteristicMeasurement(Content),
    WeldVCharacteristicMeasurement(Content),
    WidthCharacteristicMeasurement(Content),
}
model!(CharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}CharacteristicNominalBaseType");
model!(CharacteristicNominalsType, "{http://qifstandards.org/xsd/qif3}CharacteristicNominalsType");
pub enum CharacteristicNominalsTypeChoice {
    AngleBetweenCharacteristicNominal(Content),
    AngleCharacteristicNominal(Content),
    AngleFromCharacteristicNominal(Content),
    AngularCoordinateCharacteristicNominal(Content),
    AngularityCharacteristicNominal(Content),
    ChordCharacteristicNominal(Content),
    CircularRunoutCharacteristicNominal(Content),
    CircularityCharacteristicNominal(Content),
    CoaxialityCharacteristicNominal(Content),
    ConcentricityCharacteristicNominal(Content),
    ConicalTaperCharacteristicNominal(Content),
    ConicityCharacteristicNominal(Content),
    CurveLengthCharacteristicNominal(Content),
    CylindricityCharacteristicNominal(Content),
    DepthCharacteristicNominal(Content),
    DiameterCharacteristicNominal(Content),
    DistanceBetweenCharacteristicNominal(Content),
    DistanceFromCharacteristicNominal(Content),
    EllipticityCharacteristicNominal(Content),
    FlatTaperCharacteristicNominal(Content),
    FlatnessCharacteristicNominal(Content),
    HeightCharacteristicNominal(Content),
    LengthCharacteristicNominal(Content),
    LineProfileCharacteristicNominal(Content),
    LinearCoordinateCharacteristicNominal(Content),
    OtherFormCharacteristicNominal(Content),
    ParallelismCharacteristicNominal(Content),
    PerpendicularityCharacteristicNominal(Content),
    PointProfileCharacteristicNominal(Content),
    PositionCharacteristicNominal(Content),
    RadiusCharacteristicNominal(Content),
    SphericalDiameterCharacteristicNominal(Content),
    SphericalRadiusCharacteristicNominal(Content),
    SphericityCharacteristicNominal(Content),
    SquareCharacteristicNominal(Content),
    StraightnessCharacteristicNominal(Content),
    SurfaceProfileCharacteristicNominal(Content),
    SurfaceProfileNonUniformCharacteristicNominal(Content),
    SurfaceTextureCharacteristicNominal(Content),
    SymmetryCharacteristicNominal(Content),
    ThicknessCharacteristicNominal(Content),
    ThreadCharacteristicNominal(Content),
    ToroidicityCharacteristicNominal(Content),
    TotalRunoutCharacteristicNominal(Content),
    UserDefinedAngularCharacteristicNominal(Content),
    UserDefinedAreaCharacteristicNominal(Content),
    UserDefinedAttributeCharacteristicNominal(Content),
    UserDefinedForceCharacteristicNominal(Content),
    UserDefinedLinearCharacteristicNominal(Content),
    UserDefinedMassCharacteristicNominal(Content),
    UserDefinedPressureCharacteristicNominal(Content),
    UserDefinedSpeedCharacteristicNominal(Content),
    UserDefinedTemperatureCharacteristicNominal(Content),
    UserDefinedTimeCharacteristicNominal(Content),
    UserDefinedUnitCharacteristicNominal(Content),
    WeldBevelCharacteristicNominal(Content),
    WeldCompoundCharacteristicNominal(Content),
    WeldEdgeCharacteristicNominal(Content),
    WeldFilletCharacteristicNominal(Content),
    WeldFlareBevelCharacteristicNominal(Content),
    WeldFlareVCharacteristicNominal(Content),
    WeldJCharacteristicNominal(Content),
    WeldPlugCharacteristicNominal(Content),
    WeldScarfCharacteristicNominal(Content),
    WeldSeamCharacteristicNominal(Content),
    WeldSlotCharacteristicNominal(Content),
    WeldSpotCharacteristicNominal(Content),
    WeldSquareCharacteristicNominal(Content),
    WeldStudCharacteristicNominal(Content),
    WeldSurfacingCharacteristicNominal(Content),
    WeldUCharacteristicNominal(Content),
    WeldVCharacteristicNominal(Content),
    WidthCharacteristicNominal(Content),
}
simple!(CharacteristicStatusEnumType, "{http://qifstandards.org/xsd/qif3}CharacteristicStatusEnumType");
model!(CharacteristicStatusType, "{http://qifstandards.org/xsd/qif3}CharacteristicStatusType");
model!(ChordCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ChordCharacteristicDefinitionType");
model!(ChordCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ChordCharacteristicItemType");
model!(ChordCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ChordCharacteristicMeasurementType");
model!(ChordCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ChordCharacteristicNominalType");
model!(CircularRunoutCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}CircularRunoutCharacteristicDefinitionType");
model!(CircularRunoutCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}CircularRunoutCharacteristicItemType");
model!(CircularRunoutCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}CircularRunoutCharacteristicMeasurementType");
model!(CircularRunoutCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}CircularRunoutCharacteristicNominalType");
model!(CircularityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}CircularityCharacteristicDefinitionType");
model!(CircularityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}CircularityCharacteristicItemType");
model!(CircularityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}CircularityCharacteristicMeasurementType");
model!(CircularityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}CircularityCharacteristicNominalType");
model!(CoaxialityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}CoaxialityCharacteristicDefinitionType");
model!(CoaxialityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}CoaxialityCharacteristicItemType");
model!(CoaxialityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}CoaxialityCharacteristicMeasurementType");
model!(CoaxialityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}CoaxialityCharacteristicNominalType");
model!(CoaxialityDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}CoaxialityDiametricalZoneType");
model!(CoaxialityNonDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}CoaxialityNonDiametricalZoneType");
model!(CoaxialityZoneShapeType, "{http://qifstandards.org/xsd/qif3}CoaxialityZoneShapeType");
model!(CompositeSegmentDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentDefinitionBaseType");
simple!(CompositeSegmentLowerLevelEnumType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentLowerLevelEnumType");
model!(CompositeSegmentMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentMeasurementBaseType");
model!(CompositeSegmentPositionDefinitionType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentPositionDefinitionType");
model!(CompositeSegmentPositionMeasurementType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentPositionMeasurementType");
model!(CompositeSegmentProfileDefinitionType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentProfileDefinitionType");
model!(CompositeSegmentProfileMeasurementType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentProfileMeasurementType");
model!(CompositeSegmentSymmetryDefinitionType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentSymmetryDefinitionType");
model!(CompositeSegmentSymmetryMeasurementType, "{http://qifstandards.org/xsd/qif3}CompositeSegmentSymmetryMeasurementType");
model!(ConcentricityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ConcentricityCharacteristicDefinitionType");
model!(ConcentricityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ConcentricityCharacteristicItemType");
model!(ConcentricityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ConcentricityCharacteristicMeasurementType");
model!(ConcentricityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ConcentricityCharacteristicNominalType");
model!(ConcentricityDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}ConcentricityDiametricalZoneType");
model!(ConcentricityNonDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}ConcentricityNonDiametricalZoneType");
model!(ConcentricitySphericalZoneType, "{http://qifstandards.org/xsd/qif3}ConcentricitySphericalZoneType");
model!(ConcentricityZoneShapeType, "{http://qifstandards.org/xsd/qif3}ConcentricityZoneShapeType");
model!(ConicalTaperCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ConicalTaperCharacteristicDefinitionType");
model!(ConicalTaperCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ConicalTaperCharacteristicItemType");
model!(ConicalTaperCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ConicalTaperCharacteristicMeasurementType");
model!(ConicalTaperCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ConicalTaperCharacteristicNominalType");
model!(ConicityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ConicityCharacteristicDefinitionType");
model!(ConicityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ConicityCharacteristicItemType");
model!(ConicityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ConicityCharacteristicMeasurementType");
model!(ConicityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ConicityCharacteristicNominalType");
model!(CoordinateCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}CoordinateCharacteristicDefinitionBaseType");
model!(CoordinateCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}CoordinateCharacteristicItemBaseType");
model!(CoordinateCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}CoordinateCharacteristicMeasurementBaseType");
model!(CoordinateCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}CoordinateCharacteristicNominalBaseType");
simple!(CriticalityAreaEnumType, "{http://qifstandards.org/xsd/qif3}CriticalityAreaEnumType");
simple!(CriticalityLevelEnumType, "{http://qifstandards.org/xsd/qif3}CriticalityLevelEnumType");
model!(CriticalityType, "{http://qifstandards.org/xsd/qif3}CriticalityType");
model!(CurveLengthCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}CurveLengthCharacteristicDefinitionType");
model!(CurveLengthCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}CurveLengthCharacteristicItemType");
model!(CurveLengthCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}CurveLengthCharacteristicMeasurementType");
model!(CurveLengthCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}CurveLengthCharacteristicNominalType");
model!(CylindricityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}CylindricityCharacteristicDefinitionType");
model!(CylindricityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}CylindricityCharacteristicItemType");
model!(CylindricityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}CylindricityCharacteristicMeasurementType");
model!(CylindricityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}CylindricityCharacteristicNominalType");
model!(DepthCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}DepthCharacteristicDefinitionType");
model!(DepthCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}DepthCharacteristicItemType");
model!(DepthCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}DepthCharacteristicMeasurementType");
model!(DepthCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}DepthCharacteristicNominalType");
model!(DiameterCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}DiameterCharacteristicDefinitionType");
model!(DiameterCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}DiameterCharacteristicItemType");
model!(DiameterCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}DiameterCharacteristicMeasurementType");
model!(DiameterCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}DiameterCharacteristicNominalType");
model!(DimensionalCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}DimensionalCharacteristicDefinitionBaseType");
model!(DimensionalCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}DimensionalCharacteristicItemBaseType");
model!(DimensionalCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}DimensionalCharacteristicMeasurementBaseType");
model!(DimensionalCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}DimensionalCharacteristicNominalBaseType");
model!(DistanceBetweenCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}DistanceBetweenCharacteristicDefinitionType");
model!(DistanceBetweenCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}DistanceBetweenCharacteristicItemType");
model!(DistanceBetweenCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}DistanceBetweenCharacteristicMeasurementType");
model!(DistanceBetweenCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}DistanceBetweenCharacteristicNominalType");
model!(DistanceFromCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}DistanceFromCharacteristicDefinitionType");
model!(DistanceFromCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}DistanceFromCharacteristicItemType");
model!(DistanceFromCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}DistanceFromCharacteristicMeasurementType");
model!(DistanceFromCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}DistanceFromCharacteristicNominalType");
simple!(DualNestingIndexFilterSymbolEnumType, "{http://qifstandards.org/xsd/qif3}DualNestingIndexFilterSymbolEnumType");
model!(DualNestingIndexFilterType, "{http://qifstandards.org/xsd/qif3}DualNestingIndexFilterType");
model!(EllipticityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}EllipticityCharacteristicDefinitionType");
model!(EllipticityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}EllipticityCharacteristicItemType");
model!(EllipticityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}EllipticityCharacteristicMeasurementType");
model!(EllipticityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}EllipticityCharacteristicNominalType");
simple!(ExtentEnumType, "{http://qifstandards.org/xsd/qif3}ExtentEnumType");
model!(ExtentType, "{http://qifstandards.org/xsd/qif3}ExtentType");
model!(FilterType, "{http://qifstandards.org/xsd/qif3}FilterType");
model!(FlatTaperCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}FlatTaperCharacteristicDefinitionType");
model!(FlatTaperCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}FlatTaperCharacteristicItemType");
model!(FlatTaperCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}FlatTaperCharacteristicMeasurementType");
model!(FlatTaperCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}FlatTaperCharacteristicNominalType");
model!(FlatnessCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}FlatnessCharacteristicDefinitionType");
model!(FlatnessCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}FlatnessCharacteristicItemType");
model!(FlatnessCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}FlatnessCharacteristicMeasurementType");
model!(FlatnessCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}FlatnessCharacteristicNominalType");
model!(ForceCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}ForceCharacteristicDefinitionBaseType");
model!(ForceCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}ForceCharacteristicItemBaseType");
model!(ForceCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}ForceCharacteristicMeasurementBaseType");
model!(ForceCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}ForceCharacteristicNominalBaseType");
model!(FormCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}FormCharacteristicDefinitionBaseType");
model!(FormCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}FormCharacteristicItemBaseType");
model!(FormCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}FormCharacteristicMeasurementBaseType");
model!(FormCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}FormCharacteristicNominalBaseType");
model!(GeometricCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}GeometricCharacteristicDefinitionBaseType");
model!(GeometricCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}GeometricCharacteristicItemBaseType");
model!(GeometricCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}GeometricCharacteristicMeasurementBaseType");
model!(GeometricCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}GeometricCharacteristicNominalBaseType");
model!(HeightCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}HeightCharacteristicDefinitionType");
model!(HeightCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}HeightCharacteristicItemType");
model!(HeightCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}HeightCharacteristicMeasurementType");
model!(HeightCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}HeightCharacteristicNominalType");
model!(LengthCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}LengthCharacteristicDefinitionType");
model!(LengthCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}LengthCharacteristicItemType");
model!(LengthCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}LengthCharacteristicMeasurementType");
model!(LengthCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}LengthCharacteristicNominalType");
model!(LineProfileCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}LineProfileCharacteristicDefinitionType");
model!(LineProfileCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}LineProfileCharacteristicItemType");
model!(LineProfileCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}LineProfileCharacteristicMeasurementType");
model!(LineProfileCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}LineProfileCharacteristicNominalType");
model!(LinearCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}LinearCharacteristicDefinitionBaseType");
model!(LinearCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}LinearCharacteristicItemBaseType");
model!(LinearCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}LinearCharacteristicMeasurementBaseType");
model!(LinearCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}LinearCharacteristicNominalBaseType");
model!(LinearCoordinateCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}LinearCoordinateCharacteristicDefinitionType");
model!(LinearCoordinateCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}LinearCoordinateCharacteristicItemType");
model!(LinearCoordinateCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}LinearCoordinateCharacteristicMeasurementType");
model!(LinearCoordinateCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}LinearCoordinateCharacteristicNominalType");
model!(LocationCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}LocationCharacteristicDefinitionBaseType");
model!(LocationCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}LocationCharacteristicItemBaseType");
model!(LocationCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}LocationCharacteristicMeasurementBaseType");
model!(LocationCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}LocationCharacteristicNominalBaseType");
model!(LocationOnDrawingType, "{http://qifstandards.org/xsd/qif3}LocationOnDrawingType");
simple!(LocationSignificanceAllEnumType, "{http://qifstandards.org/xsd/qif3}LocationSignificanceAllEnumType");
simple!(LocationSignificanceOneSidesEnumType, "{http://qifstandards.org/xsd/qif3}LocationSignificanceOneSidesEnumType");
simple!(LocationSignificanceSpotSeamEnumType, "{http://qifstandards.org/xsd/qif3}LocationSignificanceSpotSeamEnumType");
model!(MassCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}MassCharacteristicDefinitionBaseType");
model!(MassCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}MassCharacteristicItemBaseType");
model!(MassCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}MassCharacteristicMeasurementBaseType");
model!(MassCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}MassCharacteristicNominalBaseType");
model!(MeasuredCharacteristicsType, "{http://qifstandards.org/xsd/qif3}MeasuredCharacteristicsType");
model!(MeasuredZoneRadiiType, "{http://qifstandards.org/xsd/qif3}MeasuredZoneRadiiType");
simple!(NonDestructiveTestingEnumType, "{http://qifstandards.org/xsd/qif3}NonDestructiveTestingEnumType");
model!(OrientationCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}OrientationCharacteristicDefinitionBaseType");
model!(OrientationCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}OrientationCharacteristicItemBaseType");
model!(OrientationCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}OrientationCharacteristicMeasurementBaseType");
model!(OrientationCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}OrientationCharacteristicNominalBaseType");
model!(OrientationDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}OrientationDiametricalZoneType");
model!(OrientationPlanarZoneType, "{http://qifstandards.org/xsd/qif3}OrientationPlanarZoneType");
model!(OrientationZoneShapeType, "{http://qifstandards.org/xsd/qif3}OrientationZoneShapeType");
model!(OriginReferenceType, "{http://qifstandards.org/xsd/qif3}OriginReferenceType");
model!(OtherFormCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}OtherFormCharacteristicDefinitionType");
model!(OtherFormCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}OtherFormCharacteristicItemType");
model!(OtherFormCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}OtherFormCharacteristicMeasurementType");
model!(OtherFormCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}OtherFormCharacteristicNominalType");
model!(ParallelismCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ParallelismCharacteristicDefinitionType");
model!(ParallelismCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ParallelismCharacteristicItemType");
model!(ParallelismCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ParallelismCharacteristicMeasurementType");
model!(ParallelismCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ParallelismCharacteristicNominalType");
model!(PerpendicularityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}PerpendicularityCharacteristicDefinitionType");
model!(PerpendicularityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}PerpendicularityCharacteristicItemType");
model!(PerpendicularityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}PerpendicularityCharacteristicMeasurementType");
model!(PerpendicularityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}PerpendicularityCharacteristicNominalType");
model!(PointDeviationType, "{http://qifstandards.org/xsd/qif3}PointDeviationType");
model!(PointDeviationsType, "{http://qifstandards.org/xsd/qif3}PointDeviationsType");
model!(PointProfileCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}PointProfileCharacteristicDefinitionType");
model!(PointProfileCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}PointProfileCharacteristicItemType");
model!(PointProfileCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}PointProfileCharacteristicMeasurementType");
model!(PointProfileCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}PointProfileCharacteristicNominalType");
model!(PositionCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}PositionCharacteristicDefinitionType");
model!(PositionCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}PositionCharacteristicItemType");
model!(PositionCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}PositionCharacteristicMeasurementType");
model!(PositionCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}PositionCharacteristicNominalType");
simple!(PositionCoordinateMethodEnumType, "{http://qifstandards.org/xsd/qif3}PositionCoordinateMethodEnumType");
model!(PositionCoordinateMethodType, "{http://qifstandards.org/xsd/qif3}PositionCoordinateMethodType");
model!(PositionDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}PositionDiametricalZoneType");
model!(PositionNonDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}PositionNonDiametricalZoneType");
model!(PositionSphericalZoneType, "{http://qifstandards.org/xsd/qif3}PositionSphericalZoneType");
model!(PositionZoneShapeType, "{http://qifstandards.org/xsd/qif3}PositionZoneShapeType");
model!(PressureCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}PressureCharacteristicDefinitionBaseType");
model!(PressureCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}PressureCharacteristicItemBaseType");
model!(PressureCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}PressureCharacteristicMeasurementBaseType");
model!(PressureCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}PressureCharacteristicNominalBaseType");
model!(ProfileCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}ProfileCharacteristicDefinitionBaseType");
model!(ProfileCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}ProfileCharacteristicItemBaseType");
model!(ProfileCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}ProfileCharacteristicMeasurementBaseType");
model!(ProfileCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}ProfileCharacteristicNominalBaseType");
model!(RadiusCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}RadiusCharacteristicDefinitionType");
model!(RadiusCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}RadiusCharacteristicItemType");
model!(RadiusCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}RadiusCharacteristicMeasurementType");
model!(RadiusCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}RadiusCharacteristicNominalType");
simple!(ReferenceFeatureAssociationSpecificationElementEnumType, "{http://qifstandards.org/xsd/qif3}ReferenceFeatureAssociationSpecificationElementEnumType");
model!(ReferenceFeatureAssociationSpecificationElementType, "{http://qifstandards.org/xsd/qif3}ReferenceFeatureAssociationSpecificationElementType");
simple!(ReferenceFeatureAssociationSpecificationParameterEnumType, "{http://qifstandards.org/xsd/qif3}ReferenceFeatureAssociationSpecificationParameterEnumType");
simple!(RoughnessApplicabilityEnumType, "{http://qifstandards.org/xsd/qif3}RoughnessApplicabilityEnumType");
simple!(RoughnessLayEnumType, "{http://qifstandards.org/xsd/qif3}RoughnessLayEnumType");
simple!(RoughnessObtentionEnumType, "{http://qifstandards.org/xsd/qif3}RoughnessObtentionEnumType");
model!(RunoutCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}RunoutCharacteristicDefinitionBaseType");
model!(RunoutCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}RunoutCharacteristicItemBaseType");
model!(RunoutCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}RunoutCharacteristicMeasurementBaseType");
model!(RunoutCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}RunoutCharacteristicNominalBaseType");
simple!(SimultaneousRequirementEnumType, "{http://qifstandards.org/xsd/qif3}SimultaneousRequirementEnumType");
model!(SimultaneousRequirementGroupType, "{http://qifstandards.org/xsd/qif3}SimultaneousRequirementGroupType");
model!(SimultaneousRequirementGroupsType, "{http://qifstandards.org/xsd/qif3}SimultaneousRequirementGroupsType");
simple!(SingleNestingIndexFilterSymbolEnumType, "{http://qifstandards.org/xsd/qif3}SingleNestingIndexFilterSymbolEnumType");
model!(SingleNestingIndexFilterType, "{http://qifstandards.org/xsd/qif3}SingleNestingIndexFilterType");
model!(SpeedCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}SpeedCharacteristicDefinitionBaseType");
model!(SpeedCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}SpeedCharacteristicItemBaseType");
model!(SpeedCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}SpeedCharacteristicMeasurementBaseType");
model!(SpeedCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}SpeedCharacteristicNominalBaseType");
model!(SphericalDiameterCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SphericalDiameterCharacteristicDefinitionType");
model!(SphericalDiameterCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SphericalDiameterCharacteristicItemType");
model!(SphericalDiameterCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SphericalDiameterCharacteristicMeasurementType");
model!(SphericalDiameterCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SphericalDiameterCharacteristicNominalType");
model!(SphericalRadiusCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SphericalRadiusCharacteristicDefinitionType");
model!(SphericalRadiusCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SphericalRadiusCharacteristicItemType");
model!(SphericalRadiusCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SphericalRadiusCharacteristicMeasurementType");
model!(SphericalRadiusCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SphericalRadiusCharacteristicNominalType");
model!(SphericityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SphericityCharacteristicDefinitionType");
model!(SphericityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SphericityCharacteristicItemType");
model!(SphericityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SphericityCharacteristicMeasurementType");
model!(SphericityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SphericityCharacteristicNominalType");
model!(SquareCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SquareCharacteristicDefinitionType");
model!(SquareCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SquareCharacteristicItemType");
model!(SquareCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SquareCharacteristicMeasurementType");
model!(SquareCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SquareCharacteristicNominalType");
model!(StraightnessCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}StraightnessCharacteristicDefinitionType");
model!(StraightnessCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}StraightnessCharacteristicItemType");
model!(StraightnessCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}StraightnessCharacteristicMeasurementType");
model!(StraightnessCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}StraightnessCharacteristicNominalType");
model!(StraightnessDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}StraightnessDiametricalZoneType");
model!(StraightnessNonDiametricalZoneType, "{http://qifstandards.org/xsd/qif3}StraightnessNonDiametricalZoneType");
model!(StraightnessZoneShapeType, "{http://qifstandards.org/xsd/qif3}StraightnessZoneShapeType");
model!(StringValuesType, "{http://qifstandards.org/xsd/qif3}StringValuesType");
model!(SurfaceProfileCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileCharacteristicDefinitionType");
model!(SurfaceProfileCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileCharacteristicItemType");
model!(SurfaceProfileCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileCharacteristicMeasurementType");
model!(SurfaceProfileCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileCharacteristicNominalType");
model!(SurfaceProfileNonUniformCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileNonUniformCharacteristicDefinitionType");
model!(SurfaceProfileNonUniformCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileNonUniformCharacteristicItemType");
model!(SurfaceProfileNonUniformCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileNonUniformCharacteristicMeasurementType");
model!(SurfaceProfileNonUniformCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SurfaceProfileNonUniformCharacteristicNominalType");
model!(SurfaceTextureCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SurfaceTextureCharacteristicDefinitionType");
model!(SurfaceTextureCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SurfaceTextureCharacteristicItemType");
model!(SurfaceTextureCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SurfaceTextureCharacteristicMeasurementType");
model!(SurfaceTextureCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SurfaceTextureCharacteristicNominalType");
model!(SymmetryCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}SymmetryCharacteristicDefinitionType");
model!(SymmetryCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}SymmetryCharacteristicItemType");
model!(SymmetryCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}SymmetryCharacteristicMeasurementType");
model!(SymmetryCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}SymmetryCharacteristicNominalType");
model!(TemperatureCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}TemperatureCharacteristicDefinitionBaseType");
model!(TemperatureCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}TemperatureCharacteristicItemBaseType");
model!(TemperatureCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}TemperatureCharacteristicMeasurementBaseType");
model!(TemperatureCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}TemperatureCharacteristicNominalBaseType");
model!(ThicknessCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ThicknessCharacteristicDefinitionType");
model!(ThicknessCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ThicknessCharacteristicItemType");
model!(ThicknessCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ThicknessCharacteristicMeasurementType");
model!(ThicknessCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ThicknessCharacteristicNominalType");
model!(ThreadCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ThreadCharacteristicDefinitionType");
model!(ThreadCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ThreadCharacteristicItemType");
model!(ThreadCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ThreadCharacteristicMeasurementType");
model!(ThreadCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ThreadCharacteristicNominalType");
model!(TimeCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}TimeCharacteristicDefinitionBaseType");
model!(TimeCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}TimeCharacteristicItemBaseType");
model!(TimeCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}TimeCharacteristicMeasurementBaseType");
model!(TimeCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}TimeCharacteristicNominalBaseType");
model!(ToleranceDefinitionsType, "{http://qifstandards.org/xsd/qif3}ToleranceDefinitionsType");
pub enum ToleranceDefinitionsTypeChoice {
    AngularTolerance(Content),
    LinearTolerance(Content),
}
model!(ToroidicityCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}ToroidicityCharacteristicDefinitionType");
model!(ToroidicityCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}ToroidicityCharacteristicItemType");
model!(ToroidicityCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}ToroidicityCharacteristicMeasurementType");
model!(ToroidicityCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}ToroidicityCharacteristicNominalType");
model!(TotalRunoutCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}TotalRunoutCharacteristicDefinitionType");
model!(TotalRunoutCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}TotalRunoutCharacteristicItemType");
model!(TotalRunoutCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}TotalRunoutCharacteristicMeasurementType");
model!(TotalRunoutCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}TotalRunoutCharacteristicNominalType");
model!(UserDefinedAngularCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedAngularCharacteristicDefinitionType");
model!(UserDefinedAngularCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedAngularCharacteristicItemType");
model!(UserDefinedAngularCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedAngularCharacteristicMeasurementType");
model!(UserDefinedAngularCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedAngularCharacteristicNominalType");
model!(UserDefinedAreaCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedAreaCharacteristicDefinitionType");
model!(UserDefinedAreaCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedAreaCharacteristicItemType");
model!(UserDefinedAreaCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedAreaCharacteristicMeasurementType");
model!(UserDefinedAreaCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedAreaCharacteristicNominalType");
model!(UserDefinedAttributeCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedAttributeCharacteristicDefinitionType");
model!(UserDefinedAttributeCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedAttributeCharacteristicItemType");
model!(UserDefinedAttributeCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedAttributeCharacteristicMeasurementType");
model!(UserDefinedAttributeCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedAttributeCharacteristicNominalType");
model!(UserDefinedForceCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedForceCharacteristicDefinitionType");
model!(UserDefinedForceCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedForceCharacteristicItemType");
model!(UserDefinedForceCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedForceCharacteristicMeasurementType");
model!(UserDefinedForceCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedForceCharacteristicNominalType");
model!(UserDefinedLinearCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedLinearCharacteristicDefinitionType");
model!(UserDefinedLinearCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedLinearCharacteristicItemType");
model!(UserDefinedLinearCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedLinearCharacteristicMeasurementType");
model!(UserDefinedLinearCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedLinearCharacteristicNominalType");
model!(UserDefinedMassCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedMassCharacteristicDefinitionType");
model!(UserDefinedMassCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedMassCharacteristicItemType");
model!(UserDefinedMassCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedMassCharacteristicMeasurementType");
model!(UserDefinedMassCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedMassCharacteristicNominalType");
model!(UserDefinedPressureCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedPressureCharacteristicDefinitionType");
model!(UserDefinedPressureCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedPressureCharacteristicItemType");
model!(UserDefinedPressureCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedPressureCharacteristicMeasurementType");
model!(UserDefinedPressureCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedPressureCharacteristicNominalType");
model!(UserDefinedSpeedCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedSpeedCharacteristicDefinitionType");
model!(UserDefinedSpeedCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedSpeedCharacteristicItemType");
model!(UserDefinedSpeedCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedSpeedCharacteristicMeasurementType");
model!(UserDefinedSpeedCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedSpeedCharacteristicNominalType");
model!(UserDefinedTemperatureCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedTemperatureCharacteristicDefinitionType");
model!(UserDefinedTemperatureCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedTemperatureCharacteristicItemType");
model!(UserDefinedTemperatureCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedTemperatureCharacteristicMeasurementType");
model!(UserDefinedTemperatureCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedTemperatureCharacteristicNominalType");
model!(UserDefinedTimeCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedTimeCharacteristicDefinitionType");
model!(UserDefinedTimeCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedTimeCharacteristicItemType");
model!(UserDefinedTimeCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedTimeCharacteristicMeasurementType");
model!(UserDefinedTimeCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedTimeCharacteristicNominalType");
model!(UserDefinedUnitCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}UserDefinedUnitCharacteristicDefinitionType");
model!(UserDefinedUnitCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}UserDefinedUnitCharacteristicItemType");
model!(UserDefinedUnitCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}UserDefinedUnitCharacteristicMeasurementType");
model!(UserDefinedUnitCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}UserDefinedUnitCharacteristicNominalType");
model!(WeldBevelCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldBevelCharacteristicDefinitionType");
model!(WeldBevelCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldBevelCharacteristicItemType");
model!(WeldBevelCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldBevelCharacteristicMeasurementType");
model!(WeldBevelCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldBevelCharacteristicNominalType");
model!(WeldCharacteristicDefinitionBaseType, "{http://qifstandards.org/xsd/qif3}WeldCharacteristicDefinitionBaseType");
model!(WeldCharacteristicItemBaseType, "{http://qifstandards.org/xsd/qif3}WeldCharacteristicItemBaseType");
model!(WeldCharacteristicMeasurementBaseType, "{http://qifstandards.org/xsd/qif3}WeldCharacteristicMeasurementBaseType");
model!(WeldCharacteristicNominalBaseType, "{http://qifstandards.org/xsd/qif3}WeldCharacteristicNominalBaseType");
model!(WeldCompoundCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldCompoundCharacteristicDefinitionType");
model!(WeldCompoundCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldCompoundCharacteristicItemType");
model!(WeldCompoundCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldCompoundCharacteristicMeasurementType");
model!(WeldCompoundCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldCompoundCharacteristicNominalType");
simple!(WeldContourSymbolEnumType, "{http://qifstandards.org/xsd/qif3}WeldContourSymbolEnumType");
model!(WeldEdgeCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldEdgeCharacteristicDefinitionType");
model!(WeldEdgeCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldEdgeCharacteristicItemType");
model!(WeldEdgeCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldEdgeCharacteristicMeasurementType");
model!(WeldEdgeCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldEdgeCharacteristicNominalType");
model!(WeldFilletBothSidesType, "{http://qifstandards.org/xsd/qif3}WeldFilletBothSidesType");
model!(WeldFilletCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldFilletCharacteristicDefinitionType");
model!(WeldFilletCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldFilletCharacteristicItemType");
model!(WeldFilletCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldFilletCharacteristicMeasurementType");
model!(WeldFilletCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldFilletCharacteristicNominalType");
model!(WeldFilletEqualLegLengthType, "{http://qifstandards.org/xsd/qif3}WeldFilletEqualLegLengthType");
model!(WeldFilletOneSideInBothSidesType, "{http://qifstandards.org/xsd/qif3}WeldFilletOneSideInBothSidesType");
model!(WeldFilletOneSideType, "{http://qifstandards.org/xsd/qif3}WeldFilletOneSideType");
model!(WeldFilletUnequalLegLengthType, "{http://qifstandards.org/xsd/qif3}WeldFilletUnequalLegLengthType");
simple!(WeldFinishingDesignatorEnumType, "{http://qifstandards.org/xsd/qif3}WeldFinishingDesignatorEnumType");
model!(WeldFinishingType, "{http://qifstandards.org/xsd/qif3}WeldFinishingType");
model!(WeldFlareBevelCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldFlareBevelCharacteristicDefinitionType");
model!(WeldFlareBevelCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldFlareBevelCharacteristicItemType");
model!(WeldFlareBevelCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldFlareBevelCharacteristicMeasurementType");
model!(WeldFlareBevelCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldFlareBevelCharacteristicNominalType");
model!(WeldFlareVCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldFlareVCharacteristicDefinitionType");
model!(WeldFlareVCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldFlareVCharacteristicItemType");
model!(WeldFlareVCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldFlareVCharacteristicMeasurementType");
model!(WeldFlareVCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldFlareVCharacteristicNominalType");
model!(WeldGrooveBothSidesBaseType, "{http://qifstandards.org/xsd/qif3}WeldGrooveBothSidesBaseType");
model!(WeldGrooveBothSidesExtendedType, "{http://qifstandards.org/xsd/qif3}WeldGrooveBothSidesExtendedType");
model!(WeldGrooveCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldGrooveCharacteristicMeasurementType");
model!(WeldGrooveCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldGrooveCharacteristicNominalType");
model!(WeldGrooveOneSideParametersType, "{http://qifstandards.org/xsd/qif3}WeldGrooveOneSideParametersType");
model!(WeldGrooveOneSideType, "{http://qifstandards.org/xsd/qif3}WeldGrooveOneSideType");
model!(WeldJCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldJCharacteristicDefinitionType");
model!(WeldJCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldJCharacteristicItemType");
model!(WeldJCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldJCharacteristicMeasurementType");
model!(WeldJCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldJCharacteristicNominalType");
model!(WeldOneSideParametersBaseType, "{http://qifstandards.org/xsd/qif3}WeldOneSideParametersBaseType");
model!(WeldOneSideParametersExtendSizeType, "{http://qifstandards.org/xsd/qif3}WeldOneSideParametersExtendSizeType");
model!(WeldOneSideParametersExtendType, "{http://qifstandards.org/xsd/qif3}WeldOneSideParametersExtendType");
model!(WeldPlugCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldPlugCharacteristicDefinitionType");
model!(WeldPlugCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldPlugCharacteristicItemType");
model!(WeldPlugCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldPlugCharacteristicMeasurementType");
model!(WeldPlugCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldPlugCharacteristicNominalType");
model!(WeldPlugOneSideParametersType, "{http://qifstandards.org/xsd/qif3}WeldPlugOneSideParametersType");
model!(WeldScarfCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldScarfCharacteristicDefinitionType");
model!(WeldScarfCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldScarfCharacteristicItemType");
model!(WeldScarfCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldScarfCharacteristicMeasurementType");
model!(WeldScarfCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldScarfCharacteristicNominalType");
model!(WeldSeamCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldSeamCharacteristicDefinitionType");
model!(WeldSeamCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldSeamCharacteristicItemType");
model!(WeldSeamCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldSeamCharacteristicMeasurementType");
model!(WeldSeamCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldSeamCharacteristicNominalType");
model!(WeldSlotCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldSlotCharacteristicDefinitionType");
model!(WeldSlotCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldSlotCharacteristicItemType");
model!(WeldSlotCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldSlotCharacteristicMeasurementType");
model!(WeldSlotCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldSlotCharacteristicNominalType");
model!(WeldSpotCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldSpotCharacteristicDefinitionType");
model!(WeldSpotCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldSpotCharacteristicItemType");
model!(WeldSpotCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldSpotCharacteristicMeasurementType");
model!(WeldSpotCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldSpotCharacteristicNominalType");
model!(WeldSpotOneSideParametersType, "{http://qifstandards.org/xsd/qif3}WeldSpotOneSideParametersType");
model!(WeldSquareCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldSquareCharacteristicDefinitionType");
model!(WeldSquareCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldSquareCharacteristicItemType");
model!(WeldSquareCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldSquareCharacteristicMeasurementType");
model!(WeldSquareCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldSquareCharacteristicNominalType");
model!(WeldStudCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldStudCharacteristicDefinitionType");
model!(WeldStudCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldStudCharacteristicItemType");
model!(WeldStudCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldStudCharacteristicMeasurementType");
model!(WeldStudCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldStudCharacteristicNominalType");
simple!(WeldSupplementarySymbolEnumType, "{http://qifstandards.org/xsd/qif3}WeldSupplementarySymbolEnumType");
model!(WeldSurfacingCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldSurfacingCharacteristicDefinitionType");
model!(WeldSurfacingCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldSurfacingCharacteristicItemType");
model!(WeldSurfacingCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldSurfacingCharacteristicMeasurementType");
model!(WeldSurfacingCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldSurfacingCharacteristicNominalType");
model!(WeldUCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldUCharacteristicDefinitionType");
model!(WeldUCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldUCharacteristicItemType");
model!(WeldUCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldUCharacteristicMeasurementType");
model!(WeldUCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldUCharacteristicNominalType");
model!(WeldVCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WeldVCharacteristicDefinitionType");
model!(WeldVCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WeldVCharacteristicItemType");
model!(WeldVCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WeldVCharacteristicMeasurementType");
model!(WeldVCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WeldVCharacteristicNominalType");
simple!(WeldingProcessEnumType, "{http://qifstandards.org/xsd/qif3}WeldingProcessEnumType");
simple!(WeldingProcessSuffixEnumType, "{http://qifstandards.org/xsd/qif3}WeldingProcessSuffixEnumType");
model!(WeldingProcessType, "{http://qifstandards.org/xsd/qif3}WeldingProcessType");
model!(WidthCharacteristicDefinitionType, "{http://qifstandards.org/xsd/qif3}WidthCharacteristicDefinitionType");
model!(WidthCharacteristicItemType, "{http://qifstandards.org/xsd/qif3}WidthCharacteristicItemType");
model!(WidthCharacteristicMeasurementType, "{http://qifstandards.org/xsd/qif3}WidthCharacteristicMeasurementType");
model!(WidthCharacteristicNominalType, "{http://qifstandards.org/xsd/qif3}WidthCharacteristicNominalType");
