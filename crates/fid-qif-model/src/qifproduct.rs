// qif-gen 0.0.1 sha256:25043622bfa1958d1f3ff509a5896dc8039b979bec2cba3f7a24aaa16b44382c
use super::*;
model!(AsmPathType, "{http://qifstandards.org/xsd/qif3}AsmPathType");
model!(AsmPathsType, "{http://qifstandards.org/xsd/qif3}AsmPathsType");
model!(AssemblySetType, "{http://qifstandards.org/xsd/qif3}AssemblySetType");
model!(AssemblyType, "{http://qifstandards.org/xsd/qif3}AssemblyType");
model!(ComponentSetType, "{http://qifstandards.org/xsd/qif3}ComponentSetType");
model!(ComponentType, "{http://qifstandards.org/xsd/qif3}ComponentType");
model!(DefinitionExternalType, "{http://qifstandards.org/xsd/qif3}DefinitionExternalType");
pub enum DefinitionExternalTypeChoice {
    DigitalDrawing(Content),
    DigitalModel(Content),
    PhysicalModel(Content),
    PrintedDrawing(Content),
}
model!(DigitalDrawingType, "{http://qifstandards.org/xsd/qif3}DigitalDrawingType");
model!(DigitalModelType, "{http://qifstandards.org/xsd/qif3}DigitalModelType");
model!(FileInternalType, "{http://qifstandards.org/xsd/qif3}FileInternalType");
model!(FolderAssemblyType, "{http://qifstandards.org/xsd/qif3}FolderAssemblyType");
model!(FolderPartAssemblyBaseType, "{http://qifstandards.org/xsd/qif3}FolderPartAssemblyBaseType");
model!(FolderPartType, "{http://qifstandards.org/xsd/qif3}FolderPartType");
model!(FoldersAssemblyType, "{http://qifstandards.org/xsd/qif3}FoldersAssemblyType");
model!(FoldersPartType, "{http://qifstandards.org/xsd/qif3}FoldersPartType");
simple!(GDTEnumType, "{http://qifstandards.org/xsd/qif3}GDTEnumType");
model!(LayerSetType, "{http://qifstandards.org/xsd/qif3}LayerSetType");
model!(LayerType, "{http://qifstandards.org/xsd/qif3}LayerType");
model!(NoteFlagSetType, "{http://qifstandards.org/xsd/qif3}NoteFlagSetType");
model!(NoteFlagType, "{http://qifstandards.org/xsd/qif3}NoteFlagType");
simple!(NoteFormEnumType, "{http://qifstandards.org/xsd/qif3}NoteFormEnumType");
model!(NoteSetType, "{http://qifstandards.org/xsd/qif3}NoteSetType");
model!(NoteType, "{http://qifstandards.org/xsd/qif3}NoteType");
model!(PartAssemblyBaseType, "{http://qifstandards.org/xsd/qif3}PartAssemblyBaseType");
model!(PartAssemblyHeaderType, "{http://qifstandards.org/xsd/qif3}PartAssemblyHeaderType");
model!(PartFamilyType, "{http://qifstandards.org/xsd/qif3}PartFamilyType");
model!(PartNoteSetType, "{http://qifstandards.org/xsd/qif3}PartNoteSetType");
model!(PartNoteType, "{http://qifstandards.org/xsd/qif3}PartNoteType");
model!(PartSetType, "{http://qifstandards.org/xsd/qif3}PartSetType");
model!(PartType, "{http://qifstandards.org/xsd/qif3}PartType");
model!(PhysicalModelType, "{http://qifstandards.org/xsd/qif3}PhysicalModelType");
model!(PrintedDrawingType, "{http://qifstandards.org/xsd/qif3}PrintedDrawingType");
model!(ProductHeaderType, "{http://qifstandards.org/xsd/qif3}ProductHeaderType");
model!(ProductType, "{http://qifstandards.org/xsd/qif3}ProductType");
simple!(TopologyEnumType, "{http://qifstandards.org/xsd/qif3}TopologyEnumType");
model!(ValidationPartAssemblyInstanceType, "{http://qifstandards.org/xsd/qif3}ValidationPartAssemblyInstanceType");
model!(ValidationPartAssemblyInstancesType, "{http://qifstandards.org/xsd/qif3}ValidationPartAssemblyInstancesType");
model!(ValidationPartAssemblyType, "{http://qifstandards.org/xsd/qif3}ValidationPartAssemblyType");
