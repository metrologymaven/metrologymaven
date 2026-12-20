// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AACMMAccuraciesType, "{http://qifstandards.org/xsd/qif3}AACMMAccuraciesType");
model!(AACMMAccuracyType, "{http://qifstandards.org/xsd/qif3}AACMMAccuracyType");
pub enum AACMMAccuracyTypeChoice {
    AACMMB89Test(Content),
    AACMMISO10360Test(Content),
    AACMMPointAccuracyTest(Content),
}
model!(AACMMB89TestType, "{http://qifstandards.org/xsd/qif3}AACMMB89TestType");
model!(AACMMType, "{http://qifstandards.org/xsd/qif3}AACMMType");
pub enum AACMMTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(ABCResolutionType, "{http://qifstandards.org/xsd/qif3}ABCResolutionType");
simple!(AccuracySourceEnumType, "{http://qifstandards.org/xsd/qif3}AccuracySourceEnumType");
model!(AccuracySourceType, "{http://qifstandards.org/xsd/qif3}AccuracySourceType");
model!(AngleFunctionDiscreteType, "{http://qifstandards.org/xsd/qif3}AngleFunctionDiscreteType");
model!(AngularErrorType, "{http://qifstandards.org/xsd/qif3}AngularErrorType");
model!(AutocollimatorType, "{http://qifstandards.org/xsd/qif3}AutocollimatorType");
pub enum AutocollimatorTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(CMMAccuracyTestBaseType, "{http://qifstandards.org/xsd/qif3}CMMAccuracyTestBaseType");
model!(CMMAxisDirectionsBaseType, "{http://qifstandards.org/xsd/qif3}CMMAxisDirectionsBaseType");
simple!(CMMDirectionEnumType, "{http://qifstandards.org/xsd/qif3}CMMDirectionEnumType");
model!(CMMSpeedsBaseType, "{http://qifstandards.org/xsd/qif3}CMMSpeedsBaseType");
model!(CMMType, "{http://qifstandards.org/xsd/qif3}CMMType");
pub enum CMMTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(CalibrationMasterType, "{http://qifstandards.org/xsd/qif3}CalibrationMasterType");
model!(CalibrationType, "{http://qifstandards.org/xsd/qif3}CalibrationType");
model!(CalibrationsType, "{http://qifstandards.org/xsd/qif3}CalibrationsType");
model!(CaliperDialType, "{http://qifstandards.org/xsd/qif3}CaliperDialType");
model!(CaliperDigitalType, "{http://qifstandards.org/xsd/qif3}CaliperDigitalType");
model!(CaliperType, "{http://qifstandards.org/xsd/qif3}CaliperType");
model!(CapacitiveSensorType, "{http://qifstandards.org/xsd/qif3}CapacitiveSensorType");
model!(CarriageType, "{http://qifstandards.org/xsd/qif3}CarriageType");
model!(CarriagesType, "{http://qifstandards.org/xsd/qif3}CarriagesType");
model!(CartesianCMMAccuraciesType, "{http://qifstandards.org/xsd/qif3}CartesianCMMAccuraciesType");
model!(CartesianCMMAccuracyType, "{http://qifstandards.org/xsd/qif3}CartesianCMMAccuracyType");
pub enum CartesianCMMAccuracyTypeChoice {
    CartesianCMMB89Test(Content),
    CartesianCMMFPSTest(Content),
    CartesianCMMISO10360Test(Content),
    CartesianCMMPointAccuracyTest(Content),
}
model!(CartesianCMMAxisDirectionsType, "{http://qifstandards.org/xsd/qif3}CartesianCMMAxisDirectionsType");
model!(CartesianCMMB89TestType, "{http://qifstandards.org/xsd/qif3}CartesianCMMB89TestType");
simple!(CartesianCMMGeometryEnumType, "{http://qifstandards.org/xsd/qif3}CartesianCMMGeometryEnumType");
model!(CartesianCMMGeometryType, "{http://qifstandards.org/xsd/qif3}CartesianCMMGeometryType");
model!(CartesianCMMSpeedsType, "{http://qifstandards.org/xsd/qif3}CartesianCMMSpeedsType");
model!(CartesianCMMType, "{http://qifstandards.org/xsd/qif3}CartesianCMMType");
pub enum CartesianCMMTypeChoice {
    CartesianCMMAxisDirections(Content),
    CartesianCMMSpeeds(Content),
    CartesianMeasurementDeviceScales(Content),
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    ParallelLinkCMMSpeeds(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(CartesianMeasurementDeviceScalesType, "{http://qifstandards.org/xsd/qif3}CartesianMeasurementDeviceScalesType");
model!(CartesianResolutionType, "{http://qifstandards.org/xsd/qif3}CartesianResolutionType");
model!(CartesianWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}CartesianWorkingVolumeType");
model!(ChargeCoupledDeviceCameraSensorType, "{http://qifstandards.org/xsd/qif3}ChargeCoupledDeviceCameraSensorType");
model!(ClosedShellSetType, "{http://qifstandards.org/xsd/qif3}ClosedShellSetType");
model!(ClosedShellSetWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}ClosedShellSetWorkingVolumeType");
model!(CombinedSphericalResolutionType, "{http://qifstandards.org/xsd/qif3}CombinedSphericalResolutionType");
model!(CombinedUserDefinedResolutionType, "{http://qifstandards.org/xsd/qif3}CombinedUserDefinedResolutionType");
model!(ComplexTactileProbeSensorType, "{http://qifstandards.org/xsd/qif3}ComplexTactileProbeSensorType");
model!(ComputedTomographyType, "{http://qifstandards.org/xsd/qif3}ComputedTomographyType");
pub enum ComputedTomographyTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(ConfocalChromaticSensorType, "{http://qifstandards.org/xsd/qif3}ConfocalChromaticSensorType");
model!(CylindricalWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}CylindricalWorkingVolumeType");
model!(DetachableSensorBaseType, "{http://qifstandards.org/xsd/qif3}DetachableSensorBaseType");
model!(DetachableSensorsType, "{http://qifstandards.org/xsd/qif3}DetachableSensorsType");
pub enum DetachableSensorsTypeChoice {
    ComplexTactileProbeSensor(Content),
    DetachableCapacitiveSensor(Content),
    DetachableLVDTSensor(Content),
    DetachableTactileProbeSensor(Content),
    SimpleTactileProbeSensor(Content),
}
model!(DifferentialVariableReluctanceTransducerSensorType, "{http://qifstandards.org/xsd/qif3}DifferentialVariableReluctanceTransducerSensorType");
model!(DrawWireSensorType, "{http://qifstandards.org/xsd/qif3}DrawWireSensorType");
model!(EddyCurrentSensorType, "{http://qifstandards.org/xsd/qif3}EddyCurrentSensorType");
model!(EffectiveCartesianWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}EffectiveCartesianWorkingVolumeType");
model!(EffectiveClosedShellSetWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}EffectiveClosedShellSetWorkingVolumeType");
model!(EffectiveCylindricalWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}EffectiveCylindricalWorkingVolumeType");
model!(EffectiveDiameterPerformanceTestType, "{http://qifstandards.org/xsd/qif3}EffectiveDiameterPerformanceTestType");
model!(EffectiveSphericalWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}EffectiveSphericalWorkingVolumeType");
model!(EffectiveUserDefinedWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}EffectiveUserDefinedWorkingVolumeType");
model!(EffectiveWorkingVolumeBaseType, "{http://qifstandards.org/xsd/qif3}EffectiveWorkingVolumeBaseType");
model!(EnvironmentalRangeType, "{http://qifstandards.org/xsd/qif3}EnvironmentalRangeType");
model!(FPSTestType, "{http://qifstandards.org/xsd/qif3}FPSTestType");
model!(FixtureType, "{http://qifstandards.org/xsd/qif3}FixtureType");
model!(FixturesType, "{http://qifstandards.org/xsd/qif3}FixturesType");
model!(FunctionDiscreteType, "{http://qifstandards.org/xsd/qif3}FunctionDiscreteType");
model!(GageDeviceType, "{http://qifstandards.org/xsd/qif3}GageDeviceType");
model!(ISO10360TestType, "{http://qifstandards.org/xsd/qif3}ISO10360TestType");
model!(LaserRadarType, "{http://qifstandards.org/xsd/qif3}LaserRadarType");
pub enum LaserRadarTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(LaserTrackerType, "{http://qifstandards.org/xsd/qif3}LaserTrackerType");
pub enum LaserTrackerTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(LaserTriangulationSensorType, "{http://qifstandards.org/xsd/qif3}LaserTriangulationSensorType");
model!(LaserType, "{http://qifstandards.org/xsd/qif3}LaserType");
model!(LengthFunctionDiscreteType, "{http://qifstandards.org/xsd/qif3}LengthFunctionDiscreteType");
model!(LesserErrorType, "{http://qifstandards.org/xsd/qif3}LesserErrorType");
model!(LightPenCMMType, "{http://qifstandards.org/xsd/qif3}LightPenCMMType");
pub enum LightPenCMMTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(LinearAxisType, "{http://qifstandards.org/xsd/qif3}LinearAxisType");
model!(LinearErrorType, "{http://qifstandards.org/xsd/qif3}LinearErrorType");
model!(LinearOrRotaryAxisType, "{http://qifstandards.org/xsd/qif3}LinearOrRotaryAxisType");
pub enum LinearOrRotaryAxisTypeChoice {
    LinearAxis(Content),
    RotaryAxis(Content),
}
model!(LinearResolutionType, "{http://qifstandards.org/xsd/qif3}LinearResolutionType");
simple!(LinearVariableDifferentialTransformerEnumType, "{http://qifstandards.org/xsd/qif3}LinearVariableDifferentialTransformerEnumType");
model!(LinearVariableDifferentialTransformerSensorType, "{http://qifstandards.org/xsd/qif3}LinearVariableDifferentialTransformerSensorType");
model!(LocatedTipType, "{http://qifstandards.org/xsd/qif3}LocatedTipType");
model!(LocatedTipsType, "{http://qifstandards.org/xsd/qif3}LocatedTipsType");
model!(MagnetoInductiveSensorType, "{http://qifstandards.org/xsd/qif3}MagnetoInductiveSensorType");
model!(ManualMeasurementDeviceType, "{http://qifstandards.org/xsd/qif3}ManualMeasurementDeviceType");
model!(MeasurementDeviceAccuracyBaseType, "{http://qifstandards.org/xsd/qif3}MeasurementDeviceAccuracyBaseType");
model!(MeasurementDeviceScaleType, "{http://qifstandards.org/xsd/qif3}MeasurementDeviceScaleType");
model!(MeasurementDeviceScalesBaseType, "{http://qifstandards.org/xsd/qif3}MeasurementDeviceScalesBaseType");
model!(MeasurementDeviceType, "{http://qifstandards.org/xsd/qif3}MeasurementDeviceType");
model!(MeasurementDevicesType, "{http://qifstandards.org/xsd/qif3}MeasurementDevicesType");
pub enum MeasurementDevicesTypeChoice {
    AACMM(Content),
    Autocollimator(Content),
    CMM(Content),
    Caliper(Content),
    CaliperDial(Content),
    CaliperDigital(Content),
    CartesianCMM(Content),
    ComputedTomography(Content),
    GageDevice(Content),
    LaserRadar(Content),
    LaserTracker(Content),
    LightPenCMM(Content),
    ManualMeasurementDevice(Content),
    MeasurementDevice(Content),
    Micrometer(Content),
    MicrometerAnalog(Content),
    MicrometerDigital(Content),
    Microscope(Content),
    MultipleCarriageCartesianCMM(Content),
    OpticalComparator(Content),
    ParallelLinkCMM(Content),
    SineBar(Content),
    Theodolite(Content),
    UniversalLengthMeasuring(Content),
}
model!(MeasurementResourceBaseType, "{http://qifstandards.org/xsd/qif3}MeasurementResourceBaseType");
model!(MeasurementResourcesType, "{http://qifstandards.org/xsd/qif3}MeasurementResourcesType");
model!(MeasurementRoomType, "{http://qifstandards.org/xsd/qif3}MeasurementRoomType");
model!(MeasurementRoomsType, "{http://qifstandards.org/xsd/qif3}MeasurementRoomsType");
model!(MicrometerAnalogType, "{http://qifstandards.org/xsd/qif3}MicrometerAnalogType");
model!(MicrometerDigitalType, "{http://qifstandards.org/xsd/qif3}MicrometerDigitalType");
model!(MicrometerType, "{http://qifstandards.org/xsd/qif3}MicrometerType");
model!(MicroscopeType, "{http://qifstandards.org/xsd/qif3}MicroscopeType");
pub enum MicroscopeTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(MultipleCarriageCartesianCMMType, "{http://qifstandards.org/xsd/qif3}MultipleCarriageCartesianCMMType");
pub enum MultipleCarriageCartesianCMMTypeChoice {
    CartesianCMMAxisDirections(Content),
    CartesianCMMSpeeds(Content),
    CartesianMeasurementDeviceScales(Content),
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    ParallelLinkCMMSpeeds(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(NumericalLengthAccuracyType, "{http://qifstandards.org/xsd/qif3}NumericalLengthAccuracyType");
model!(OpticalComparatorType, "{http://qifstandards.org/xsd/qif3}OpticalComparatorType");
pub enum OpticalComparatorTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(ParallelLinkCMMSpeedsType, "{http://qifstandards.org/xsd/qif3}ParallelLinkCMMSpeedsType");
model!(ParallelLinkCMMType, "{http://qifstandards.org/xsd/qif3}ParallelLinkCMMType");
pub enum ParallelLinkCMMTypeChoice {
    CartesianCMMSpeeds(Content),
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    ParallelLinkCMMSpeeds(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(PointAccuracyTestType, "{http://qifstandards.org/xsd/qif3}PointAccuracyTestType");
model!(ProbeTipType, "{http://qifstandards.org/xsd/qif3}ProbeTipType");
model!(QualificationType, "{http://qifstandards.org/xsd/qif3}QualificationType");
model!(QualificationsType, "{http://qifstandards.org/xsd/qif3}QualificationsType");
model!(RAPZResolutionType, "{http://qifstandards.org/xsd/qif3}RAPZResolutionType");
model!(ResolutionBaseType, "{http://qifstandards.org/xsd/qif3}ResolutionBaseType");
model!(RotaryAxisType, "{http://qifstandards.org/xsd/qif3}RotaryAxisType");
model!(RotaryTableType, "{http://qifstandards.org/xsd/qif3}RotaryTableType");
simple!(ScaleReferenceEnumType, "{http://qifstandards.org/xsd/qif3}ScaleReferenceEnumType");
model!(SensorType, "{http://qifstandards.org/xsd/qif3}SensorType");
model!(SimpleTactileProbeSensorType, "{http://qifstandards.org/xsd/qif3}SimpleTactileProbeSensorType");
model!(SineBarType, "{http://qifstandards.org/xsd/qif3}SineBarType");
model!(SinglePointArticulationPerformanceTestType, "{http://qifstandards.org/xsd/qif3}SinglePointArticulationPerformanceTestType");
model!(SphericalResolutionType, "{http://qifstandards.org/xsd/qif3}SphericalResolutionType");
model!(SphericalWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}SphericalWorkingVolumeType");
model!(StiffnessType, "{http://qifstandards.org/xsd/qif3}StiffnessType");
model!(StructuredLightSensorType, "{http://qifstandards.org/xsd/qif3}StructuredLightSensorType");
pub enum StructuredLightSensorTypeChoice {
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    SphericalWorkingVolume(Content),
    UserDefinedWorkingVolume(Content),
}
model!(TableErrorsType, "{http://qifstandards.org/xsd/qif3}TableErrorsType");
model!(TactileProbeSensorBaseType, "{http://qifstandards.org/xsd/qif3}TactileProbeSensorBaseType");
simple!(TargetMirrorEnumType, "{http://qifstandards.org/xsd/qif3}TargetMirrorEnumType");
simple!(TemperatureCompensationEnumType, "{http://qifstandards.org/xsd/qif3}TemperatureCompensationEnumType");
model!(TemperatureCompensationType, "{http://qifstandards.org/xsd/qif3}TemperatureCompensationType");
model!(TemperatureType, "{http://qifstandards.org/xsd/qif3}TemperatureType");
model!(TemperaturesType, "{http://qifstandards.org/xsd/qif3}TemperaturesType");
model!(TheodoliteType, "{http://qifstandards.org/xsd/qif3}TheodoliteType");
pub enum TheodoliteTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
simple!(TipEndGeometryEnumType, "{http://qifstandards.org/xsd/qif3}TipEndGeometryEnumType");
model!(TipEndGeometryType, "{http://qifstandards.org/xsd/qif3}TipEndGeometryType");
model!(ToolBaseType, "{http://qifstandards.org/xsd/qif3}ToolBaseType");
model!(ToolWithCCDCameraSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithCCDCameraSensorType");
model!(ToolWithCapacitiveSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithCapacitiveSensorType");
model!(ToolWithComplexTactileProbeSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithComplexTactileProbeSensorType");
model!(ToolWithConfocalChromaticSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithConfocalChromaticSensorType");
model!(ToolWithDVRTSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithDVRTSensorType");
model!(ToolWithDetachableSensorsType, "{http://qifstandards.org/xsd/qif3}ToolWithDetachableSensorsType");
model!(ToolWithDrawWireSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithDrawWireSensorType");
model!(ToolWithEddyCurrentSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithEddyCurrentSensorType");
model!(ToolWithIntegratedSensorBaseType, "{http://qifstandards.org/xsd/qif3}ToolWithIntegratedSensorBaseType");
model!(ToolWithLVDTSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithLVDTSensorType");
model!(ToolWithLaserTriangulationSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithLaserTriangulationSensorType");
model!(ToolWithMagnetoInductiveSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithMagnetoInductiveSensorType");
model!(ToolWithSimpleTactileProbeSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithSimpleTactileProbeSensorType");
model!(ToolWithStructuredLightSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithStructuredLightSensorType");
model!(ToolWithUltrasonicSensorType, "{http://qifstandards.org/xsd/qif3}ToolWithUltrasonicSensorType");
model!(ToolsType, "{http://qifstandards.org/xsd/qif3}ToolsType");
pub enum ToolsTypeChoice {
    ToolWithCCDCameraSensor(Content),
    ToolWithCapacitiveSensor(Content),
    ToolWithComplexTactileProbeSensor(Content),
    ToolWithConfocalChromaticSensor(Content),
    ToolWithDVRTSensor(Content),
    ToolWithDetachableSensors(Content),
    ToolWithDrawWireSensor(Content),
    ToolWithEddyCurrentSensor(Content),
    ToolWithIntegratedSensor(Content),
    ToolWithLVDTSensor(Content),
    ToolWithLaserTriangulationSensor(Content),
    ToolWithMagnetoInductiveSensor(Content),
    ToolWithSimpleTactileProbeSensor(Content),
    ToolWithStructuredLightSensor(Content),
    ToolWithUltrasonicSensor(Content),
}
model!(TwentyLinearValuesType, "{http://qifstandards.org/xsd/qif3}TwentyLinearValuesType");
simple!(TypeOfScaleEnumType, "{http://qifstandards.org/xsd/qif3}TypeOfScaleEnumType");
model!(TypeOfScaleType, "{http://qifstandards.org/xsd/qif3}TypeOfScaleType");
model!(UltrasonicSensorType, "{http://qifstandards.org/xsd/qif3}UltrasonicSensorType");
model!(UniversalDeviceType, "{http://qifstandards.org/xsd/qif3}UniversalDeviceType");
pub enum UniversalDeviceTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(UniversalLengthMeasuringType, "{http://qifstandards.org/xsd/qif3}UniversalLengthMeasuringType");
pub enum UniversalLengthMeasuringTypeChoice {
    CartesianResolution(Content),
    CartesianWorkingVolume(Content),
    ClosedShellSetWorkingVolume(Content),
    CylindricalWorkingVolume(Content),
    EffectiveCartesianWorkingVolume(Content),
    EffectiveClosedShellSetWorkingVolume(Content),
    EffectiveCylindricalWorkingVolume(Content),
    EffectiveSphericalWorkingVolume(Content),
    EffectiveUserDefinedWorkingVolume(Content),
    LinearResolution(Content),
    SphericalResolution(Content),
    SphericalWorkingVolume(Content),
    UserDefinedResolution(Content),
    UserDefinedWorkingVolume(Content),
}
model!(UserAxisBaseType, "{http://qifstandards.org/xsd/qif3}UserAxisBaseType");
model!(UserDefinedAxisType, "{http://qifstandards.org/xsd/qif3}UserDefinedAxisType");
pub enum UserDefinedAxisTypeChoice {
    LinearAxis(Content),
    RotaryAxis(Content),
}
model!(UserDefinedResolutionType, "{http://qifstandards.org/xsd/qif3}UserDefinedResolutionType");
model!(UserDefinedWorkingVolumeType, "{http://qifstandards.org/xsd/qif3}UserDefinedWorkingVolumeType");
model!(VolumetricPerformanceTestType, "{http://qifstandards.org/xsd/qif3}VolumetricPerformanceTestType");
model!(WorkingVolumeBaseType, "{http://qifstandards.org/xsd/qif3}WorkingVolumeBaseType");
model!(XYZLinearSpecificationType, "{http://qifstandards.org/xsd/qif3}XYZLinearSpecificationType");
model!(XYZResolutionType, "{http://qifstandards.org/xsd/qif3}XYZResolutionType");
