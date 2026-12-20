// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(ApplicabilityBaseType, "{http://qifstandards.org/xsd/qif3}ApplicabilityBaseType");
model!(CirclePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}CirclePointSamplingStrategyType");
model!(CircularArcPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}CircularArcPointSamplingStrategyType");
model!(ConePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ConePointSamplingStrategyType");
model!(ConicalSegmentPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ConicalSegmentPointSamplingStrategyType");
model!(CylinderPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}CylinderPointSamplingStrategyType");
model!(CylindricalSegmentPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}CylindricalSegmentPointSamplingStrategyType");
model!(DMEDecisionBaseType, "{http://qifstandards.org/xsd/qif3}DMEDecisionBaseType");
pub enum DMEDecisionBaseTypeChoice {
    May(Content),
    Must(Content),
    MustNot(Content),
}
model!(DMEDecisionClassType, "{http://qifstandards.org/xsd/qif3}DMEDecisionClassType");
pub enum DMEDecisionClassTypeChoice {
    May(Content),
    Must(Content),
    MustNot(Content),
}
model!(DMEDecisionIdType, "{http://qifstandards.org/xsd/qif3}DMEDecisionIdType");
pub enum DMEDecisionIdTypeChoice {
    May(Content),
    Must(Content),
    MustNot(Content),
}
model!(DMEDecisionMakeModelType, "{http://qifstandards.org/xsd/qif3}DMEDecisionMakeModelType");
pub enum DMEDecisionMakeModelTypeChoice {
    May(Content),
    Must(Content),
    MustNot(Content),
}
model!(DMEParameterConstraintSetType, "{http://qifstandards.org/xsd/qif3}DMEParameterConstraintSetType");
model!(DMEParameterConstraintType, "{http://qifstandards.org/xsd/qif3}DMEParameterConstraintType");
pub enum DMEParameterConstraintTypeChoice {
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
model!(DMESelectionRulesType, "{http://qifstandards.org/xsd/qif3}DMESelectionRulesType");
model!(DMEThenType, "{http://qifstandards.org/xsd/qif3}DMEThenType");
pub enum DMEThenTypeChoice {
    DMEDecision(Content),
    DMEDecisionClass(Content),
    DMEDecisionId(Content),
    DMEDecisionMakeModel(Content),
}
model!(EllipsePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}EllipsePointSamplingStrategyType");
model!(EllipticalArcPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}EllipticalArcPointSamplingStrategyType");
model!(ElongatedCirclePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ElongatedCirclePointSamplingStrategyType");
model!(ElongatedCylinderPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ElongatedCylinderPointSamplingStrategyType");
model!(ElseRuleType, "{http://qifstandards.org/xsd/qif3}ElseRuleType");
model!(ExtrudedCrossSectionPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ExtrudedCrossSectionPointSamplingStrategyType");
model!(FeatureRulesType, "{http://qifstandards.org/xsd/qif3}FeatureRulesType");
model!(IfThenCircleRuleType, "{http://qifstandards.org/xsd/qif3}IfThenCircleRuleType");
pub enum IfThenCircleRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenCircularArcRuleType, "{http://qifstandards.org/xsd/qif3}IfThenCircularArcRuleType");
pub enum IfThenCircularArcRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenConeRuleType, "{http://qifstandards.org/xsd/qif3}IfThenConeRuleType");
pub enum IfThenConeRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenConicalSegmentRuleType, "{http://qifstandards.org/xsd/qif3}IfThenConicalSegmentRuleType");
pub enum IfThenConicalSegmentRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenCurveRuleType, "{http://qifstandards.org/xsd/qif3}IfThenCurveRuleType");
pub enum IfThenCurveRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenCylinderRuleType, "{http://qifstandards.org/xsd/qif3}IfThenCylinderRuleType");
pub enum IfThenCylinderRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenCylindricalSegmentRuleType, "{http://qifstandards.org/xsd/qif3}IfThenCylindricalSegmentRuleType");
pub enum IfThenCylindricalSegmentRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenDMERuleType, "{http://qifstandards.org/xsd/qif3}IfThenDMERuleType");
pub enum IfThenDMERuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenEllipseRuleType, "{http://qifstandards.org/xsd/qif3}IfThenEllipseRuleType");
pub enum IfThenEllipseRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenEllipticalArcRuleType, "{http://qifstandards.org/xsd/qif3}IfThenEllipticalArcRuleType");
pub enum IfThenEllipticalArcRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenElongatedCircleRuleType, "{http://qifstandards.org/xsd/qif3}IfThenElongatedCircleRuleType");
pub enum IfThenElongatedCircleRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenElongatedCylinderRuleType, "{http://qifstandards.org/xsd/qif3}IfThenElongatedCylinderRuleType");
pub enum IfThenElongatedCylinderRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenElseFeatureRulesType, "{http://qifstandards.org/xsd/qif3}IfThenElseFeatureRulesType");
pub enum IfThenElseFeatureRulesTypeChoice {
    IfThenCircleRule(Content),
    IfThenCircularArcRule(Content),
    IfThenConeRule(Content),
    IfThenConicalSegmentRule(Content),
    IfThenCurveRule(Content),
    IfThenCylinderRule(Content),
    IfThenCylindricalSegmentRule(Content),
    IfThenEllipseRule(Content),
    IfThenEllipticalArcRule(Content),
    IfThenElongatedCircleRule(Content),
    IfThenElongatedCylinderRule(Content),
    IfThenExtrudedCrossSectionRule(Content),
    IfThenFeatureRule(Content),
    IfThenLineRule(Content),
    IfThenOppositeAngledLinesRule(Content),
    IfThenOppositeAngledPlanesRule(Content),
    IfThenOppositeParallelLinesRule(Content),
    IfThenOppositeParallelPlanesRule(Content),
    IfThenPlaneRule(Content),
    IfThenPointDefinedCurveRule(Content),
    IfThenPointDefinedSurfaceRule(Content),
    IfThenPointRule(Content),
    IfThenSphereRule(Content),
    IfThenSphericalSegmentRule(Content),
    IfThenSurfaceOfRevolutionRule(Content),
    IfThenSurfaceRule(Content),
    IfThenToroidalSegmentRule(Content),
    IfThenTorusRule(Content),
}
model!(IfThenExtrudedCrossSectionRuleType, "{http://qifstandards.org/xsd/qif3}IfThenExtrudedCrossSectionRuleType");
pub enum IfThenExtrudedCrossSectionRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenFeatureRuleType, "{http://qifstandards.org/xsd/qif3}IfThenFeatureRuleType");
pub enum IfThenFeatureRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenLineRuleType, "{http://qifstandards.org/xsd/qif3}IfThenLineRuleType");
pub enum IfThenLineRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenOppositeAngledLinesRuleType, "{http://qifstandards.org/xsd/qif3}IfThenOppositeAngledLinesRuleType");
pub enum IfThenOppositeAngledLinesRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenOppositeAngledPlanesRuleType, "{http://qifstandards.org/xsd/qif3}IfThenOppositeAngledPlanesRuleType");
pub enum IfThenOppositeAngledPlanesRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenOppositeParallelLinesRuleType, "{http://qifstandards.org/xsd/qif3}IfThenOppositeParallelLinesRuleType");
pub enum IfThenOppositeParallelLinesRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenOppositeParallelPlanesRuleType, "{http://qifstandards.org/xsd/qif3}IfThenOppositeParallelPlanesRuleType");
pub enum IfThenOppositeParallelPlanesRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenPlaneRuleType, "{http://qifstandards.org/xsd/qif3}IfThenPlaneRuleType");
pub enum IfThenPlaneRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenPointDefinedCurveRuleType, "{http://qifstandards.org/xsd/qif3}IfThenPointDefinedCurveRuleType");
pub enum IfThenPointDefinedCurveRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenPointDefinedSurfaceRuleType, "{http://qifstandards.org/xsd/qif3}IfThenPointDefinedSurfaceRuleType");
pub enum IfThenPointDefinedSurfaceRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenPointRuleType, "{http://qifstandards.org/xsd/qif3}IfThenPointRuleType");
pub enum IfThenPointRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenSphereRuleType, "{http://qifstandards.org/xsd/qif3}IfThenSphereRuleType");
pub enum IfThenSphereRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenSphericalSegmentRuleType, "{http://qifstandards.org/xsd/qif3}IfThenSphericalSegmentRuleType");
pub enum IfThenSphericalSegmentRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenSurfaceOfRevolutionRuleType, "{http://qifstandards.org/xsd/qif3}IfThenSurfaceOfRevolutionRuleType");
pub enum IfThenSurfaceOfRevolutionRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenSurfaceRuleType, "{http://qifstandards.org/xsd/qif3}IfThenSurfaceRuleType");
pub enum IfThenSurfaceRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenToroidalSegmentRuleType, "{http://qifstandards.org/xsd/qif3}IfThenToroidalSegmentRuleType");
pub enum IfThenToroidalSegmentRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(IfThenTorusRuleType, "{http://qifstandards.org/xsd/qif3}IfThenTorusRuleType");
pub enum IfThenTorusRuleTypeChoice {
    And(Content),
    ArithmeticEqual(Content),
    BooleanEqual(Content),
    CharacteristicIs(Content),
    ConstantIs(Content),
    FeatureIsDatum(Content),
    FeatureIsInternal(Content),
    FeatureTypeIs(Content),
    GreaterOrEqual(Content),
    GreaterThan(Content),
    LessOrEqual(Content),
    LessThan(Content),
    Not(Content),
    Or(Content),
    SamplingCategoryIs(Content),
    ShapeClassIs(Content),
    TokenEqual(Content),
}
model!(LinePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}LinePointSamplingStrategyType");
model!(MaxFeatureRulesType, "{http://qifstandards.org/xsd/qif3}MaxFeatureRulesType");
pub enum MaxFeatureRulesTypeChoice {
    IfThenCircleRule(Content),
    IfThenCircularArcRule(Content),
    IfThenConeRule(Content),
    IfThenConicalSegmentRule(Content),
    IfThenCurveRule(Content),
    IfThenCylinderRule(Content),
    IfThenCylindricalSegmentRule(Content),
    IfThenEllipseRule(Content),
    IfThenEllipticalArcRule(Content),
    IfThenElongatedCircleRule(Content),
    IfThenElongatedCylinderRule(Content),
    IfThenExtrudedCrossSectionRule(Content),
    IfThenFeatureRule(Content),
    IfThenLineRule(Content),
    IfThenOppositeAngledLinesRule(Content),
    IfThenOppositeAngledPlanesRule(Content),
    IfThenOppositeParallelLinesRule(Content),
    IfThenOppositeParallelPlanesRule(Content),
    IfThenPlaneRule(Content),
    IfThenPointDefinedCurveRule(Content),
    IfThenPointDefinedSurfaceRule(Content),
    IfThenPointRule(Content),
    IfThenSphereRule(Content),
    IfThenSphericalSegmentRule(Content),
    IfThenSurfaceOfRevolutionRule(Content),
    IfThenSurfaceRule(Content),
    IfThenToroidalSegmentRule(Content),
    IfThenTorusRule(Content),
}
model!(OppositeAngledLinesPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}OppositeAngledLinesPointSamplingStrategyType");
model!(OppositeAngledPlanesPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}OppositeAngledPlanesPointSamplingStrategyType");
model!(OppositeParallelLinesPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}OppositeParallelLinesPointSamplingStrategyType");
model!(OppositeParallelPlanesPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}OppositeParallelPlanesPointSamplingStrategyType");
model!(PlanePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}PlanePointSamplingStrategyType");
model!(PointDefinedCurvePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}PointDefinedCurvePointSamplingStrategyType");
model!(PointDefinedSurfacePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}PointDefinedSurfacePointSamplingStrategyType");
model!(PointPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}PointPointSamplingStrategyType");
model!(PointRuleBaseType, "{http://qifstandards.org/xsd/qif3}PointRuleBaseType");
model!(QIFMayType, "{http://qifstandards.org/xsd/qif3}QIFMayType");
model!(QIFMustNotType, "{http://qifstandards.org/xsd/qif3}QIFMustNotType");
model!(QIFMustType, "{http://qifstandards.org/xsd/qif3}QIFMustType");
model!(QIFRuleBaseType, "{http://qifstandards.org/xsd/qif3}QIFRuleBaseType");
model!(QIFRulesType, "{http://qifstandards.org/xsd/qif3}QIFRulesType");
model!(RulesUnitsType, "{http://qifstandards.org/xsd/qif3}RulesUnitsType");
model!(SpherePointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}SpherePointSamplingStrategyType");
model!(SphericalSegmentPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}SphericalSegmentPointSamplingStrategyType");
model!(SurfaceOfRevolutionPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}SurfaceOfRevolutionPointSamplingStrategyType");
model!(ThenPointsType, "{http://qifstandards.org/xsd/qif3}ThenPointsType");
model!(ToroidalSegmentPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}ToroidalSegmentPointSamplingStrategyType");
model!(TorusPointSamplingStrategyType, "{http://qifstandards.org/xsd/qif3}TorusPointSamplingStrategyType");
simple!(ZeroToOneType, "{http://qifstandards.org/xsd/qif3}ZeroToOneType");
