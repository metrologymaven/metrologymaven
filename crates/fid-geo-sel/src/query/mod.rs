//! Semantic selection query language v1: closed JSON AST grammar, bounded iterative parser,
//! canonical form and SHA-256 digest (spec node `GEO.SEL.QUERY.GRAMMAR`); evaluation of point and
//! triangle predicates (`GEO.SEL.QUERY.EVAL`, module [`eval`]); CAD face predicates and tangent
//! growth (`GEO.SEL.QUERY.CAD`, module [`cad`]).

pub mod ast;
pub mod cad;
pub mod canon;
pub mod eval;
pub mod near;
pub mod parse;

pub use ast::{
    format_entity_id, parse_entity_id, AttrChannel, Expr, NearRef, Predicate, QueryDigest, QueryError, SelectionQuery,
    TopologyId, MAX_AST_NODES, MAX_IDS_PER_LIST, MAX_QUERY_BYTES, MAX_QUERY_DEPTH, MAX_TOPOLOGY_ID_BYTES,
    QUERY_VERSION,
};
pub use cad::{
    CadEvaluatorImpl, CadMembership, CadSetupError, Member, Unresolved, ANGLE_FLOOR_RAD, MAX_TANGENT_NESTING,
    TANGENT_SAMPLES,
};
pub use canon::{
    canonicalize, canonicalize_expr, digest_canonical_bytes, format_jcs_number, parse_and_canonicalize, query_digest,
    to_canonical_bytes, to_opaque_query,
};
pub use eval::{evaluate, evaluate_selection, CadEvaluator, CadPred, EvalContext, EvalError, NearEvaluator, NearPred};
pub use near::{ElementResolver, NearEvaluatorImpl, ResolvedTarget};
pub use parse::{parse_opaque_query, parse_query};
