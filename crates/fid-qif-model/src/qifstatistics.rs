// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AbsoluteLimitsByUnitType, "{http://qifstandards.org/xsd/qif3}AbsoluteLimitsByUnitType");
model!(AbsoluteMeasurementsByUnitType, "{http://qifstandards.org/xsd/qif3}AbsoluteMeasurementsByUnitType");
model!(BiasStudyPlanType, "{http://qifstandards.org/xsd/qif3}BiasStudyPlanType");
model!(BiasStudyResultsType, "{http://qifstandards.org/xsd/qif3}BiasStudyResultsType");
model!(CapabilityStudyPlanType, "{http://qifstandards.org/xsd/qif3}CapabilityStudyPlanType");
model!(CapabilityStudyResultsType, "{http://qifstandards.org/xsd/qif3}CapabilityStudyResultsType");
model!(ControlMethodType, "{http://qifstandards.org/xsd/qif3}ControlMethodType");
model!(ControlMethodsType, "{http://qifstandards.org/xsd/qif3}ControlMethodsType");
model!(CorrectiveActionPlanType, "{http://qifstandards.org/xsd/qif3}CorrectiveActionPlanType");
model!(CorrectiveActionPlansType, "{http://qifstandards.org/xsd/qif3}CorrectiveActionPlansType");
model!(CriteriaByUnitType, "{http://qifstandards.org/xsd/qif3}CriteriaByUnitType");
model!(FirstArticleStudyPlanType, "{http://qifstandards.org/xsd/qif3}FirstArticleStudyPlanType");
model!(FirstArticleStudyResultsType, "{http://qifstandards.org/xsd/qif3}FirstArticleStudyResultsType");
simple!(GageRandRStudyEnumType, "{http://qifstandards.org/xsd/qif3}GageRandRStudyEnumType");
model!(GageRandRStudyPlanType, "{http://qifstandards.org/xsd/qif3}GageRandRStudyPlanType");
model!(GageRandRStudyResultsType, "{http://qifstandards.org/xsd/qif3}GageRandRStudyResultsType");
model!(LinearityStudyPlanType, "{http://qifstandards.org/xsd/qif3}LinearityStudyPlanType");
model!(LinearityStudyResultsType, "{http://qifstandards.org/xsd/qif3}LinearityStudyResultsType");
model!(MultipleProductInstanceStudyPlanBaseType, "{http://qifstandards.org/xsd/qif3}MultipleProductInstanceStudyPlanBaseType");
model!(MultipleProductInstanceStudyResultsBaseType, "{http://qifstandards.org/xsd/qif3}MultipleProductInstanceStudyResultsBaseType");
model!(ProcessDifferenceStudyPlanType, "{http://qifstandards.org/xsd/qif3}ProcessDifferenceStudyPlanType");
model!(ProcessDifferenceStudyResultsType, "{http://qifstandards.org/xsd/qif3}ProcessDifferenceStudyResultsType");
model!(ProductionStudyPlanType, "{http://qifstandards.org/xsd/qif3}ProductionStudyPlanType");
model!(ProductionStudyResultsType, "{http://qifstandards.org/xsd/qif3}ProductionStudyResultsType");
model!(SimpleStudyPlanType, "{http://qifstandards.org/xsd/qif3}SimpleStudyPlanType");
model!(SimpleStudyResultsType, "{http://qifstandards.org/xsd/qif3}SimpleStudyResultsType");
model!(StabilityStudyPlanType, "{http://qifstandards.org/xsd/qif3}StabilityStudyPlanType");
model!(StabilityStudyResultsType, "{http://qifstandards.org/xsd/qif3}StabilityStudyResultsType");
model!(StatisticalStudiesResultsType, "{http://qifstandards.org/xsd/qif3}StatisticalStudiesResultsType");
pub enum StatisticalStudiesResultsTypeChoice {
    BiasStudyResults(Content),
    CapabilityStudyResults(Content),
    FirstArticleStudyResults(Content),
    GageRandRStudyResults(Content),
    LinearityStudyResults(Content),
    ProcessDifferenceStudyResults(Content),
    ProductionStudyResults(Content),
    SimpleStudyResults(Content),
    StabilityStudyResults(Content),
}
model!(StatisticalStudyPlanBaseType, "{http://qifstandards.org/xsd/qif3}StatisticalStudyPlanBaseType");
model!(StatisticalStudyPlansType, "{http://qifstandards.org/xsd/qif3}StatisticalStudyPlansType");
pub enum StatisticalStudyPlansTypeChoice {
    BiasStudyPlan(Content),
    CapabilityStudyPlan(Content),
    FirstArticleStudyPlan(Content),
    GageRandRStudyPlan(Content),
    LinearityStudyPlan(Content),
    ProcessDifferenceStudyPlan(Content),
    ProductionStudyPlan(Content),
    SimpleStudyPlan(Content),
    StabilityStudyPlan(Content),
}
model!(StatisticalStudyResultsBaseType, "{http://qifstandards.org/xsd/qif3}StatisticalStudyResultsBaseType");
model!(StatisticsType, "{http://qifstandards.org/xsd/qif3}StatisticsType");
