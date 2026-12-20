// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
simple!(AlignmentEnumType, "{http://qifstandards.org/xsd/qif3}AlignmentEnumType");
model!(AnnotationViewSetType, "{http://qifstandards.org/xsd/qif3}AnnotationViewSetType");
model!(AnnotationViewType, "{http://qifstandards.org/xsd/qif3}AnnotationViewType");
model!(Area2dType, "{http://qifstandards.org/xsd/qif3}Area2dType");
model!(Areas2dType, "{http://qifstandards.org/xsd/qif3}Areas2dType");
simple!(CameraFormEnumType, "{http://qifstandards.org/xsd/qif3}CameraFormEnumType");
model!(CameraSetType, "{http://qifstandards.org/xsd/qif3}CameraSetType");
model!(CameraType, "{http://qifstandards.org/xsd/qif3}CameraType");
simple!(DisplayStyleFormEnumType, "{http://qifstandards.org/xsd/qif3}DisplayStyleFormEnumType");
model!(DisplayStyleGroupType, "{http://qifstandards.org/xsd/qif3}DisplayStyleGroupType");
model!(DisplayStyleGroupsType, "{http://qifstandards.org/xsd/qif3}DisplayStyleGroupsType");
model!(DisplayStyleModeType, "{http://qifstandards.org/xsd/qif3}DisplayStyleModeType");
model!(DisplayStyleSetType, "{http://qifstandards.org/xsd/qif3}DisplayStyleSetType");
model!(DisplayStyleType, "{http://qifstandards.org/xsd/qif3}DisplayStyleType");
model!(ExplodedViewMoveGroupType, "{http://qifstandards.org/xsd/qif3}ExplodedViewMoveGroupType");
model!(ExplodedViewMoveGroupsType, "{http://qifstandards.org/xsd/qif3}ExplodedViewMoveGroupsType");
model!(ExplodedViewRotateType, "{http://qifstandards.org/xsd/qif3}ExplodedViewRotateType");
model!(ExplodedViewSetType, "{http://qifstandards.org/xsd/qif3}ExplodedViewSetType");
model!(ExplodedViewTranslateType, "{http://qifstandards.org/xsd/qif3}ExplodedViewTranslateType");
model!(ExplodedViewType, "{http://qifstandards.org/xsd/qif3}ExplodedViewType");
model!(FontType, "{http://qifstandards.org/xsd/qif3}FontType");
model!(FontsType, "{http://qifstandards.org/xsd/qif3}FontsType");
model!(FrameBaseType, "{http://qifstandards.org/xsd/qif3}FrameBaseType");
model!(FrameCircularType, "{http://qifstandards.org/xsd/qif3}FrameCircularType");
model!(FrameFlagType, "{http://qifstandards.org/xsd/qif3}FrameFlagType");
model!(FrameHexagonalType, "{http://qifstandards.org/xsd/qif3}FrameHexagonalType");
model!(FrameIrregularFormType, "{http://qifstandards.org/xsd/qif3}FrameIrregularFormType");
model!(FrameOctagonalType, "{http://qifstandards.org/xsd/qif3}FrameOctagonalType");
model!(FramePentagonalType, "{http://qifstandards.org/xsd/qif3}FramePentagonalType");
model!(FrameRectangularType, "{http://qifstandards.org/xsd/qif3}FrameRectangularType");
model!(FrameTriangleType, "{http://qifstandards.org/xsd/qif3}FrameTriangleType");
model!(FrameWeldSymbolTailType, "{http://qifstandards.org/xsd/qif3}FrameWeldSymbolTailType");
model!(FrameWeldSymbolType, "{http://qifstandards.org/xsd/qif3}FrameWeldSymbolType");
model!(FramesType, "{http://qifstandards.org/xsd/qif3}FramesType");
pub enum FramesTypeChoice {
    FrameCircular(Content),
    FrameFlag(Content),
    FrameHexagonal(Content),
    FrameIrregularForm(Content),
    FrameOctagonal(Content),
    FramePentagonal(Content),
    FrameRectangular(Content),
    FrameTriangle(Content),
    FrameWeldSymbol(Content),
}
model!(GraphicsType, "{http://qifstandards.org/xsd/qif3}GraphicsType");
model!(HatchPatternType, "{http://qifstandards.org/xsd/qif3}HatchPatternType");
model!(HatchPatternsType, "{http://qifstandards.org/xsd/qif3}HatchPatternsType");
simple!(HatchStyleFormEnumType, "{http://qifstandards.org/xsd/qif3}HatchStyleFormEnumType");
model!(HatchStyleSetType, "{http://qifstandards.org/xsd/qif3}HatchStyleSetType");
model!(HatchStyleType, "{http://qifstandards.org/xsd/qif3}HatchStyleType");
model!(LeaderCircularType, "{http://qifstandards.org/xsd/qif3}LeaderCircularType");
model!(LeaderDoubleHeadCircularType, "{http://qifstandards.org/xsd/qif3}LeaderDoubleHeadCircularType");
model!(LeaderDoubleHeadExtendType, "{http://qifstandards.org/xsd/qif3}LeaderDoubleHeadExtendType");
model!(LeaderDoubleHeadType, "{http://qifstandards.org/xsd/qif3}LeaderDoubleHeadType");
model!(LeaderExtendType, "{http://qifstandards.org/xsd/qif3}LeaderExtendType");
simple!(LeaderHeadFormEnumType, "{http://qifstandards.org/xsd/qif3}LeaderHeadFormEnumType");
model!(LeaderHeadFormType, "{http://qifstandards.org/xsd/qif3}LeaderHeadFormType");
simple!(LeaderModifierEnumType, "{http://qifstandards.org/xsd/qif3}LeaderModifierEnumType");
model!(LeaderType, "{http://qifstandards.org/xsd/qif3}LeaderType");
simple!(LogicalOperationEnumType, "{http://qifstandards.org/xsd/qif3}LogicalOperationEnumType");
model!(LogicalOperationType, "{http://qifstandards.org/xsd/qif3}LogicalOperationType");
pub enum LogicalOperationTypeChoice {
    LogicalOperationResult(Content),
    SectionPlane(Content),
}
model!(LogicalOperationsType, "{http://qifstandards.org/xsd/qif3}LogicalOperationsType");
model!(Loops2dType, "{http://qifstandards.org/xsd/qif3}Loops2dType");
model!(OriginType, "{http://qifstandards.org/xsd/qif3}OriginType");
model!(PMIDisplaySetType, "{http://qifstandards.org/xsd/qif3}PMIDisplaySetType");
model!(PMIDisplayType, "{http://qifstandards.org/xsd/qif3}PMIDisplayType");
pub enum PMIDisplayTypeChoice {
    Leader(Content),
    LeaderCircular(Content),
    LeaderDoubleHead(Content),
    LeaderDoubleHeadCircular(Content),
    LeaderDoubleHeadExtend(Content),
    LeaderExtend(Content),
}
model!(PlanePMIDisplayType, "{http://qifstandards.org/xsd/qif3}PlanePMIDisplayType");
model!(Polyline2dType, "{http://qifstandards.org/xsd/qif3}Polyline2dType");
model!(Polylines2dType, "{http://qifstandards.org/xsd/qif3}Polylines2dType");
model!(SavedViewSetType, "{http://qifstandards.org/xsd/qif3}SavedViewSetType");
model!(SavedViewType, "{http://qifstandards.org/xsd/qif3}SavedViewType");
model!(SectionAreaType, "{http://qifstandards.org/xsd/qif3}SectionAreaType");
model!(SectionAreasType, "{http://qifstandards.org/xsd/qif3}SectionAreasType");
model!(SectionEdgesType, "{http://qifstandards.org/xsd/qif3}SectionEdgesType");
model!(SectionGroupType, "{http://qifstandards.org/xsd/qif3}SectionGroupType");
model!(SectionGroupsType, "{http://qifstandards.org/xsd/qif3}SectionGroupsType");
model!(SectionLoopsType, "{http://qifstandards.org/xsd/qif3}SectionLoopsType");
model!(SectionPathType, "{http://qifstandards.org/xsd/qif3}SectionPathType");
model!(SectionPathsType, "{http://qifstandards.org/xsd/qif3}SectionPathsType");
simple!(SimplifiedRepresentationFormEnumType, "{http://qifstandards.org/xsd/qif3}SimplifiedRepresentationFormEnumType");
model!(SimplifiedRepresentationGroupType, "{http://qifstandards.org/xsd/qif3}SimplifiedRepresentationGroupType");
model!(SimplifiedRepresentationGroupsType, "{http://qifstandards.org/xsd/qif3}SimplifiedRepresentationGroupsType");
model!(SimplifiedRepresentationSetType, "{http://qifstandards.org/xsd/qif3}SimplifiedRepresentationSetType");
model!(SimplifiedRepresentationType, "{http://qifstandards.org/xsd/qif3}SimplifiedRepresentationType");
model!(TextType, "{http://qifstandards.org/xsd/qif3}TextType");
model!(TextsType, "{http://qifstandards.org/xsd/qif3}TextsType");
model!(TrailingZeroDimensionalCharacteristicDisplayGroupType, "{http://qifstandards.org/xsd/qif3}TrailingZeroDimensionalCharacteristicDisplayGroupType");
model!(TrailingZeroDimensionalCharacteristicDisplayGroupsType, "{http://qifstandards.org/xsd/qif3}TrailingZeroDimensionalCharacteristicDisplayGroupsType");
model!(TrailingZeroDisplayType, "{http://qifstandards.org/xsd/qif3}TrailingZeroDisplayType");
model!(TrailingZeroGeometricCharacteristicDisplayGroupType, "{http://qifstandards.org/xsd/qif3}TrailingZeroGeometricCharacteristicDisplayGroupType");
model!(TrailingZeroGeometricCharacteristicDisplayGroupsType, "{http://qifstandards.org/xsd/qif3}TrailingZeroGeometricCharacteristicDisplayGroupsType");
model!(Triangulation2dType, "{http://qifstandards.org/xsd/qif3}Triangulation2dType");
model!(ViewSetType, "{http://qifstandards.org/xsd/qif3}ViewSetType");
model!(VisualizationSetType, "{http://qifstandards.org/xsd/qif3}VisualizationSetType");
model!(WeldContourSymbolType, "{http://qifstandards.org/xsd/qif3}WeldContourSymbolType");
simple!(WeldMainSymbolEnumType, "{http://qifstandards.org/xsd/qif3}WeldMainSymbolEnumType");
model!(WeldMainSymbolType, "{http://qifstandards.org/xsd/qif3}WeldMainSymbolType");
model!(WeldSupplementarySymbolType, "{http://qifstandards.org/xsd/qif3}WeldSupplementarySymbolType");
model!(WitnessLinesType, "{http://qifstandards.org/xsd/qif3}WitnessLinesType");
model!(ZoneSectionPlaneType, "{http://qifstandards.org/xsd/qif3}ZoneSectionPlaneType");
model!(ZoneSectionPlanesType, "{http://qifstandards.org/xsd/qif3}ZoneSectionPlanesType");
model!(ZoneSectionSetType, "{http://qifstandards.org/xsd/qif3}ZoneSectionSetType");
model!(ZoneSectionType, "{http://qifstandards.org/xsd/qif3}ZoneSectionType");
