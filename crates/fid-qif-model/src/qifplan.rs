// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(ActionBaseType, "{http://qifstandards.org/xsd/qif3}ActionBaseType");
model!(ActionGroupBaseType, "{http://qifstandards.org/xsd/qif3}ActionGroupBaseType");
model!(ActionMethodBaseType, "{http://qifstandards.org/xsd/qif3}ActionMethodBaseType");
model!(ActionMethodsType, "{http://qifstandards.org/xsd/qif3}ActionMethodsType");
pub enum ActionMethodsTypeChoice {
    AutocollimatorMeasureFeatureMethod(Content),
    CalibratedComparatorMeasureFeatureMethod(Content),
    ComputedTomographyMeasureFeatureMethod(Content),
    CoordinateMeasureFeatureMethod(Content),
    ExternalReferenceMeasureFeatureMethod(Content),
    GageMeasureFeatureMethod(Content),
    LaserRadarMeasureFeatureMethod(Content),
    LaserTrackerMeasureFeatureMethod(Content),
    ManualMeasureFeatureMethod(Content),
    MicroscopeMeasureFeatureMethod(Content),
    OtherMeasureFeatureMethod(Content),
    ProfileProjectorMeasureFeatureMethod(Content),
    TheodoliteMeasureFeatureMethod(Content),
    UniversalLengthMeasureFeatureMethod(Content),
}
model!(ArithmeticParameterValueType, "{http://qifstandards.org/xsd/qif3}ArithmeticParameterValueType");
model!(AutocollimatorMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}AutocollimatorMeasureFeatureMethodType");
model!(CalibratedComparatorMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}CalibratedComparatorMeasureFeatureMethodType");
model!(ComputedTomographyMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}ComputedTomographyMeasureFeatureMethodType");
model!(CoordinateMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}CoordinateMeasureFeatureMethodType");
model!(DocumentFileInstructionType, "{http://qifstandards.org/xsd/qif3}DocumentFileInstructionType");
model!(ElseDoType, "{http://qifstandards.org/xsd/qif3}ElseDoType");
pub enum ElseDoTypeChoice {
    EvaluateSpecifiedCharacteristics(Content),
    Halt(Content),
    IfActionGroup(Content),
    MeasureEvaluateAll(Content),
    MeasureEvaluateSpecified(Content),
    MeasureSpecifiedFeatures(Content),
    MeasureSpecifiedMeasurands(Content),
    OneOfActionGroup(Content),
    OrderedActionGroup(Content),
    PartiallyOrderedActionGroup(Content),
    PickSomeActionGroup(Content),
    UnorderedActionGroup(Content),
    VariableSet(Content),
    WhileActionGroup(Content),
}
model!(EstablishDatumMeasurandType, "{http://qifstandards.org/xsd/qif3}EstablishDatumMeasurandType");
model!(EvaluateCharacteristicMeasurandType, "{http://qifstandards.org/xsd/qif3}EvaluateCharacteristicMeasurandType");
model!(EvaluateSpecifiedCharacteristicsActionType, "{http://qifstandards.org/xsd/qif3}EvaluateSpecifiedCharacteristicsActionType");
model!(ExternalReferenceMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}ExternalReferenceMeasureFeatureMethodType");
model!(GageMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}GageMeasureFeatureMethodType");
model!(HaltActionType, "{http://qifstandards.org/xsd/qif3}HaltActionType");
model!(IfActionGroupType, "{http://qifstandards.org/xsd/qif3}IfActionGroupType");
model!(ImageInstructionType, "{http://qifstandards.org/xsd/qif3}ImageInstructionType");
model!(LaserRadarMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}LaserRadarMeasureFeatureMethodType");
model!(LaserTrackerMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}LaserTrackerMeasureFeatureMethodType");
model!(LocalVariablesType, "{http://qifstandards.org/xsd/qif3}LocalVariablesType");
model!(ManualMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}ManualMeasureFeatureMethodType");
model!(MeasurandBaseType, "{http://qifstandards.org/xsd/qif3}MeasurandBaseType");
model!(MeasurandsType, "{http://qifstandards.org/xsd/qif3}MeasurandsType");
pub enum MeasurandsTypeChoice {
    EstablishDatumMeasurand(Content),
    EvaluateCharacteristicMeasurand(Content),
}
simple!(MeasureActionGroupFunctionEnumType, "{http://qifstandards.org/xsd/qif3}MeasureActionGroupFunctionEnumType");
model!(MeasureActionGroupFunctionType, "{http://qifstandards.org/xsd/qif3}MeasureActionGroupFunctionType");
model!(MeasureEvaluateAllActionType, "{http://qifstandards.org/xsd/qif3}MeasureEvaluateAllActionType");
model!(MeasureEvaluateSpecifiedActionType, "{http://qifstandards.org/xsd/qif3}MeasureEvaluateSpecifiedActionType");
model!(MeasureFeatureMethodBaseType, "{http://qifstandards.org/xsd/qif3}MeasureFeatureMethodBaseType");
model!(MeasureSpecifiedFeaturesActionType, "{http://qifstandards.org/xsd/qif3}MeasureSpecifiedFeaturesActionType");
model!(MeasureSpecifiedMeasurandsActionType, "{http://qifstandards.org/xsd/qif3}MeasureSpecifiedMeasurandsActionType");
model!(MicroscopeMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}MicroscopeMeasureFeatureMethodType");
model!(NumberedPlanElementType, "{http://qifstandards.org/xsd/qif3}NumberedPlanElementType");
pub enum NumberedPlanElementTypeChoice {
    EvaluateSpecifiedCharacteristics(Content),
    Halt(Content),
    IfActionGroup(Content),
    MeasureEvaluateAll(Content),
    MeasureEvaluateSpecified(Content),
    MeasureSpecifiedFeatures(Content),
    MeasureSpecifiedMeasurands(Content),
    OneOfActionGroup(Content),
    OrderedActionGroup(Content),
    PartiallyOrderedActionGroup(Content),
    PickSomeActionGroup(Content),
    UnorderedActionGroup(Content),
    VariableSet(Content),
    WhileActionGroup(Content),
}
model!(NumberedPlanElementsType, "{http://qifstandards.org/xsd/qif3}NumberedPlanElementsType");
model!(OneOfActionGroupType, "{http://qifstandards.org/xsd/qif3}OneOfActionGroupType");
model!(OrderedActionGroupType, "{http://qifstandards.org/xsd/qif3}OrderedActionGroupType");
model!(OtherMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}OtherMeasureFeatureMethodType");
model!(PartiallyOrderedActionGroupType, "{http://qifstandards.org/xsd/qif3}PartiallyOrderedActionGroupType");
model!(PickSomeActionGroupType, "{http://qifstandards.org/xsd/qif3}PickSomeActionGroupType");
model!(PlanElementBaseType, "{http://qifstandards.org/xsd/qif3}PlanElementBaseType");
model!(PlanType, "{http://qifstandards.org/xsd/qif3}PlanType");
pub enum PlanTypeChoice {
    OneOfPlanRoot(Content),
    OrderedPlanRoot(Content),
    PartiallyOrderedPlanRoot(Content),
    PickSomePlanRoot(Content),
    UnorderedPlanRoot(Content),
}
model!(PredecessorsType, "{http://qifstandards.org/xsd/qif3}PredecessorsType");
model!(ProfileProjectorMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}ProfileProjectorMeasureFeatureMethodType");
model!(StepWithPredecessorsType, "{http://qifstandards.org/xsd/qif3}StepWithPredecessorsType");
model!(StepsWithPredecessorsType, "{http://qifstandards.org/xsd/qif3}StepsWithPredecessorsType");
model!(TestAndPlanElementType, "{http://qifstandards.org/xsd/qif3}TestAndPlanElementType");
pub enum TestAndPlanElementTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    EvaluateSpecifiedCharacteristics(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    Halt(Content),
    IfActionGroup(Content),
    LessOrEqual(Content),
    LessThan(Content),
    MeasureEvaluateAll(Content),
    MeasureEvaluateSpecified(Content),
    MeasureSpecifiedFeatures(Content),
    MeasureSpecifiedMeasurands(Content),
    Not(Content),
    OneOfActionGroup(Content),
    Or(Content),
    OrderedActionGroup(Content),
    PartiallyOrderedActionGroup(Content),
    PickSomeActionGroup(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
    UnorderedActionGroup(Content),
    VariableSet(Content),
    WhileActionGroup(Content),
}
model!(TextInstructionType, "{http://qifstandards.org/xsd/qif3}TextInstructionType");
model!(TheodoliteMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}TheodoliteMeasureFeatureMethodType");
model!(TokenParameterValueType, "{http://qifstandards.org/xsd/qif3}TokenParameterValueType");
model!(UniversalLengthMeasureFeatureMethodType, "{http://qifstandards.org/xsd/qif3}UniversalLengthMeasureFeatureMethodType");
model!(UnnumberedPlanElementsType, "{http://qifstandards.org/xsd/qif3}UnnumberedPlanElementsType");
pub enum UnnumberedPlanElementsTypeChoice {
    EvaluateSpecifiedCharacteristics(Content),
    Halt(Content),
    IfActionGroup(Content),
    MeasureEvaluateAll(Content),
    MeasureEvaluateSpecified(Content),
    MeasureSpecifiedFeatures(Content),
    MeasureSpecifiedMeasurands(Content),
    OneOfActionGroup(Content),
    OrderedActionGroup(Content),
    PartiallyOrderedActionGroup(Content),
    PickSomeActionGroup(Content),
    UnorderedActionGroup(Content),
    VariableSet(Content),
    WhileActionGroup(Content),
}
model!(UnorderedActionGroupType, "{http://qifstandards.org/xsd/qif3}UnorderedActionGroupType");
model!(VariableDeclarationType, "{http://qifstandards.org/xsd/qif3}VariableDeclarationType");
model!(VariableSetType, "{http://qifstandards.org/xsd/qif3}VariableSetType");
pub enum VariableSetTypeChoice {
    ArithmeticCharacteristicParameter(Content),
    ArithmeticConstant(Content),
    ArithmeticDMEParameter(Content),
    ArithmeticFeatureParameter(Content),
    ArithmeticParameterValue(Content),
    ArithmeticPartParameter(Content),
    CharacteristicTolerance(Content),
    DividedBy(Content),
    FeatureArea(Content),
    FeatureLength(Content),
    FeatureSize(Content),
    Max(Content),
    Min(Content),
    Minus(Content),
    Negate(Content),
    Plus(Content),
    Times(Content),
    VariableValue(Content),
}
model!(VariableValueType, "{http://qifstandards.org/xsd/qif3}VariableValueType");
model!(VideoInstructionType, "{http://qifstandards.org/xsd/qif3}VideoInstructionType");
model!(WhileActionGroupType, "{http://qifstandards.org/xsd/qif3}WhileActionGroupType");
pub enum WhileActionGroupTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    EvaluateSpecifiedCharacteristics(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    Halt(Content),
    IfActionGroup(Content),
    LessOrEqual(Content),
    LessThan(Content),
    MeasureEvaluateAll(Content),
    MeasureEvaluateSpecified(Content),
    MeasureSpecifiedFeatures(Content),
    MeasureSpecifiedMeasurands(Content),
    Not(Content),
    OneOfActionGroup(Content),
    Or(Content),
    OrderedActionGroup(Content),
    PartiallyOrderedActionGroup(Content),
    PickSomeActionGroup(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
    UnorderedActionGroup(Content),
    VariableSet(Content),
    WhileActionGroup(Content),
}
model!(WorkInstructionBaseType, "{http://qifstandards.org/xsd/qif3}WorkInstructionBaseType");
model!(WorkInstructionsType, "{http://qifstandards.org/xsd/qif3}WorkInstructionsType");
pub enum WorkInstructionsTypeChoice {
    DocumentFileInstruction(Content),
    ImageInstruction(Content),
    TextInstruction(Content),
    VideoInstruction(Content),
}
