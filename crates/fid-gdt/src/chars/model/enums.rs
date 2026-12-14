//! Enumerations of the QIF 3.0 schema that the characteristic model uses. A test of `fid-qif-gen`
//! (`tests/gdt_char_model.rs`) compares every one with the pinned schema files.

qif_enum!(
    /// Material condition of a tolerance or material boundary of a datum reference.
    MaterialModifier = "MaterialModifierEnumType" {
        Regardless = "REGARDLESS",
        Least = "LEAST",
        Maximum = "MAXIMUM",
        LeastRpr = "LEAST_RPR",
        MaximumRpr = "MAXIMUM_RPR",
        None = "NONE",
    }
);

qif_enum!(
    /// Whether a tolerance zone is two- or three-dimensional.
    Dimensionality = "DimensionCountEnumType" {
        TwoDimensional = "TWODIMENSIONAL",
        ThreeDimensional = "THREEDIMENSIONAL",
    }
);

qif_enum!(
    /// Direction of a tolerance zone relative to the feature or coordinate system.
    ZoneOrientation = "ZoneOrientationEnumType" {
        Length = "LENGTH",
        Width = "WIDTH",
        Radial = "RADIAL",
        Angular = "ANGULAR",
    }
);

qif_enum!(
    /// A degree of freedom that a datum constrains.
    DegreeOfFreedom = "DegreeOfFreedomEnumType" {
        U = "U",
        V = "V",
        W = "W",
        X = "X",
        Y = "Y",
        Z = "Z",
    }
);

qif_enum!(
    /// A degree of freedom that a datum constrains, in ISO notation.
    IsoDegreeOfFreedom = "ISODegreeOfFreedomEnumType" {
        Rx = "Rx",
        Ry = "Ry",
        Rz = "Rz",
        Tx = "Tx",
        Ty = "Ty",
        Tz = "Tz",
    }
);

qif_enum!(
    /// The simpler geometry a datum is reduced to.
    ReducedDatum = "ReducedDatumEnumType" {
        Pt = "PT",
        Sl = "SL",
        Pl = "PL",
    }
);

qif_enum!(
    /// Which diameter of a thread is the datum.
    DiameterModifier = "DiameterModifierEnumType" {
        Pd = "PD",
        Md = "MD",
        Ld = "LD",
    }
);

qif_enum!(
    /// The cross section a datum or size applies to.
    SectionModifier = "SectionModifierEnumType" {
        Acs = "ACS",
        Als = "ALS",
        Scs = "SCS",
    }
);

qif_enum!(
    /// Rank of a datum in a tolerance frame.
    PrecedenceRank = "PrecedenceEnumType" {
        Primary = "PRIMARY",
        Secondary = "SECONDARY",
        Tertiary = "TERTIARY",
        Quaternary = "QUATERNARY",
        Quinary = "QUINARY",
        Senary = "SENARY",
    }
);

qif_enum!(
    /// Whether a datum is taken from the nominal or the measured feature.
    ReferencedComponent = "ReferencedComponentEnumType" {
        Nominal = "NOMINAL",
        Actual = "ACTUAL",
    }
);

qif_enum!(
    /// How a substitute feature is found.
    SubstituteAlgorithm = "SubstituteFeatureAlgorithmEnumType" {
        Bezier = "BEZIER",
        Bspline = "BSPLINE",
        Default = "DEFAULT",
        LeastSquares = "LEASTSQUARES",
        MaxInscribed = "MAXINSCRIBED",
        MaxInnerLocalSize = "MAXINNERLOCALSIZE",
        MaxOuterLocalSize = "MAXOUTERLOCALSIZE",
        MinCircumscribed = "MINCIRCUMSCRIBED",
        MinInnerLocalSize = "MININNERLOCALSIZE",
        MinOuterLocalSize = "MINOUTERLOCALSIZE",
        MinMax = "MINMAX",
        Nurbs = "NURBS",
        OneSided = "ONESIDED",
        Undefined = "UNDEFINED",
    }
);

qif_enum!(
    /// How a direction feature, collection plane or orientation plane lies to its datum.
    PlaneRelation = "ModifyingPlaneEnumType" {
        Parallel = "PARALLEL",
        Perpendicular = "PERPENDICULAR",
        Inclined = "INCLINED",
    }
);

qif_enum!(
    /// How an intersection plane lies to its datum.
    IntersectionRelation = "IntersectionPlaneEnumType" {
        Parallel = "PARALLEL",
        Perpendicular = "PERPENDICULAR",
        Including = "INCLUDING",
    }
);

qif_enum!(
    /// How the associated toleranced feature is found (ISO).
    TolerancedAssociation = "AssociatedTolerancedFeatureSpecificationElementEnumType" {
        C = "C",
        G = "G",
        N = "N",
        T = "T",
        X = "X",
    }
);

qif_enum!(
    /// How the reference feature is found (ISO).
    ReferenceAssociation = "ReferenceFeatureAssociationSpecificationElementEnumType" {
        C = "C",
        Ce = "CE",
        Ci = "CI",
        G = "G",
        Ge = "GE",
        Gi = "GI",
        N = "N",
        X = "X",
    }
);

qif_enum!(
    /// Which deviation from the reference feature is toleranced (ISO).
    ReferenceParameter = "ReferenceFeatureAssociationSpecificationParameterEnumType" {
        P = "P",
        V = "V",
        T = "T",
        Q = "Q",
    }
);

qif_enum!(
    /// Which surfaces a profile tolerance covers.
    ExtentValue = "ExtentEnumType" {
        AllOver = "ALL_OVER",
        AllAround = "ALL_AROUND",
        AllOverThisSide = "ALL_OVER_THIS_SIDE",
        AllAroundThisSide = "ALL_AROUND_THIS_SIDE",
        Undefined = "UNDEFINED",
    }
);

qif_enum!(
    /// Whether a group is evaluated together.
    SimultaneousRequirement = "SimultaneousRequirementEnumType" {
        SepReq = "SEP_REQ",
        SimReq = "SIM_REQ",
    }
);

qif_enum!(
    /// A lower segment of a composite tolerance.
    CompositeLevel = "CompositeSegmentLowerLevelEnumType" {
        Second = "SECOND",
        Third = "THIRD",
        Fourth = "FOURTH",
        Fifth = "FIFTH",
    }
);

qif_enum!(
    /// Basic, set or reference dimension.
    DimensionType = "DimensionModifierEnumType" {
        BasicOrTed = "BASIC_OR_TED",
        Set = "SET",
        ReferenceOrAuxiliary = "REFERENCE_OR_AUXILIARY",
    }
);

qif_enum!(
    /// How a size is found (ISO).
    DimensionDetermination = "DimensionDeterminationEnumType" {
        Lp = "LP",
        Ls = "LS",
        Gg = "GG",
        Gx = "GX",
        Gn = "GN",
        Gc = "GC",
        Cc = "CC",
        Ca = "CA",
        Cv = "CV",
    }
);

qif_enum!(
    /// Which size is compared with the tolerance (ISO).
    SignificantDimension = "SignificantDimensionEnumType" {
        Sx = "SX",
        Sn = "SN",
        Sa = "SA",
        Sm = "SM",
        Sd = "SD",
        Sr = "SR",
        Sq = "SQ",
    }
);

qif_enum!(
    /// Why a dimension has no tolerance.
    NonTolerance = "NonToleranceEnumType" {
        Measured = "MEASURED",
        Set = "SET",
    }
);

qif_enum!(
    /// Status a QIF measurement states. It is imported data, not a decision of this software.
    StatusValue = "CharacteristicStatusEnumType" {
        Pass = "PASS",
        Fail = "FAIL",
        Rework = "REWORK",
        SysError = "SYSERROR",
        Indeterminate = "INDETERMINATE",
        NotAnalyzed = "NOT_ANALYZED",
        BasicOrTed = "BASIC_OR_TED",
        Undefined = "UNDEFINED",
    }
);

qif_enum!(
    /// Whether a fit is that of a hole or of a shaft.
    FitZone = "LimitsAndFitsZoneVarianceType" {
        Hole = "HOLE",
        Shaft = "SHAFT",
    }
);

qif_enum!(
    /// The coordinate that a linear coordinate characteristic is about.
    LinearCoordinateDirection = "LinearCoordinateDirectionEnumType" {
        XAxis = "XAXIS",
        YAxis = "YAXIS",
        ZAxis = "ZAXIS",
        Radial = "RADIAL",
    }
);

qif_enum!(
    /// The coordinate that an angular coordinate characteristic is about.
    AngularCoordinateDirection = "AngularCoordinateDirectionEnumType" {
        Angular = "ANGULAR",
        Azimuth = "AZIMUTH",
        Polar = "POLAR",
    }
);

qif_enum!(
    /// Whether an angle between features is taken in a plane or in space.
    AngleAnalysisMode = "AngleBetweenAnalysisModeEnumType" {
        TwoDimensional = "TWODIMENSIONAL",
        ThreeDimensional = "THREEDIMENSIONAL",
    }
);

qif_enum!(
    /// Whether a distance is taken along a line, in a plane or in space.
    DistanceAnalysisMode = "DistanceBetweenAnalysisModeEnumType" {
        OneDimensional = "ONEDIMENSIONAL",
        TwoDimensional = "TWODIMENSIONAL",
        ThreeDimensional = "THREEDIMENSIONAL",
    }
);

/// The QIF type of an enumeration and a function that lists its values.
pub type EnumRow = (&'static str, fn() -> Vec<&'static str>);

/// Every enumeration here.
pub const QIF_ENUMS: &[EnumRow] = &[
    (LinearCoordinateDirection::QIF_TYPE, || LinearCoordinateDirection::ALL.iter().map(|v| v.as_str()).collect()),
    (AngularCoordinateDirection::QIF_TYPE, || AngularCoordinateDirection::ALL.iter().map(|v| v.as_str()).collect()),
    (AngleAnalysisMode::QIF_TYPE, || AngleAnalysisMode::ALL.iter().map(|v| v.as_str()).collect()),
    (DistanceAnalysisMode::QIF_TYPE, || DistanceAnalysisMode::ALL.iter().map(|v| v.as_str()).collect()),
    (FitZone::QIF_TYPE, || FitZone::ALL.iter().map(|v| v.as_str()).collect()),
    (MaterialModifier::QIF_TYPE, || MaterialModifier::ALL.iter().map(|v| v.as_str()).collect()),
    (Dimensionality::QIF_TYPE, || Dimensionality::ALL.iter().map(|v| v.as_str()).collect()),
    (ZoneOrientation::QIF_TYPE, || ZoneOrientation::ALL.iter().map(|v| v.as_str()).collect()),
    (DegreeOfFreedom::QIF_TYPE, || DegreeOfFreedom::ALL.iter().map(|v| v.as_str()).collect()),
    (IsoDegreeOfFreedom::QIF_TYPE, || IsoDegreeOfFreedom::ALL.iter().map(|v| v.as_str()).collect()),
    (ReducedDatum::QIF_TYPE, || ReducedDatum::ALL.iter().map(|v| v.as_str()).collect()),
    (DiameterModifier::QIF_TYPE, || DiameterModifier::ALL.iter().map(|v| v.as_str()).collect()),
    (SectionModifier::QIF_TYPE, || SectionModifier::ALL.iter().map(|v| v.as_str()).collect()),
    (PrecedenceRank::QIF_TYPE, || PrecedenceRank::ALL.iter().map(|v| v.as_str()).collect()),
    (ReferencedComponent::QIF_TYPE, || ReferencedComponent::ALL.iter().map(|v| v.as_str()).collect()),
    (SubstituteAlgorithm::QIF_TYPE, || SubstituteAlgorithm::ALL.iter().map(|v| v.as_str()).collect()),
    (PlaneRelation::QIF_TYPE, || PlaneRelation::ALL.iter().map(|v| v.as_str()).collect()),
    (IntersectionRelation::QIF_TYPE, || IntersectionRelation::ALL.iter().map(|v| v.as_str()).collect()),
    (TolerancedAssociation::QIF_TYPE, || TolerancedAssociation::ALL.iter().map(|v| v.as_str()).collect()),
    (ReferenceAssociation::QIF_TYPE, || ReferenceAssociation::ALL.iter().map(|v| v.as_str()).collect()),
    (ReferenceParameter::QIF_TYPE, || ReferenceParameter::ALL.iter().map(|v| v.as_str()).collect()),
    (ExtentValue::QIF_TYPE, || ExtentValue::ALL.iter().map(|v| v.as_str()).collect()),
    (SimultaneousRequirement::QIF_TYPE, || SimultaneousRequirement::ALL.iter().map(|v| v.as_str()).collect()),
    (CompositeLevel::QIF_TYPE, || CompositeLevel::ALL.iter().map(|v| v.as_str()).collect()),
    (DimensionType::QIF_TYPE, || DimensionType::ALL.iter().map(|v| v.as_str()).collect()),
    (DimensionDetermination::QIF_TYPE, || DimensionDetermination::ALL.iter().map(|v| v.as_str()).collect()),
    (SignificantDimension::QIF_TYPE, || SignificantDimension::ALL.iter().map(|v| v.as_str()).collect()),
    (NonTolerance::QIF_TYPE, || NonTolerance::ALL.iter().map(|v| v.as_str()).collect()),
    (StatusValue::QIF_TYPE, || StatusValue::ALL.iter().map(|v| v.as_str()).collect()),
];
