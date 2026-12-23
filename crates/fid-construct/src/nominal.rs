//! Nominal geometry as the input of a construction: a CAD body, one face or edge of it, or a mesh.
//! Shared by `KRN.CONS.DERIV.SPT` ([`crate::deriv_spt`]) and `KRN.CONS.DERIV.EDGE`
//! ([`crate::deriv_edge`]).
//!
//! The geometry is held by reference count, so a construction can be run again on the same body
//! without a copy. Its wire form is the digest of the body or mesh and, where one is named, the ID of
//! the face or edge: the geometry itself is content addressed and is not repeated.
use std::fmt::{self, Write as _};
use std::sync::Arc;

use fid_geo_cad::{body_digest, Body, TopologyId};
use fid_geo_types::{digest::digest_mesh, Mesh};
use fid_types::{CommandId, Determinism, Digest};

use crate::compound::{bad, Geometry};
use crate::contract::{CommandRow, ConstructAlgorithmId, ConstructError, ElementGeom, Field, QuantityKind, ValueType};
use crate::{deriv_edge as edge, deriv_spt as spt};

/// Asked again and again during a construction whether to give up.
#[derive(Clone)]
pub(crate) struct Stop(pub(crate) Arc<dyn Fn() -> bool + Send + Sync>);

impl fmt::Debug for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stop")
    }
}

/// Whether to go on: [`ConstructError::Cancelled`] if `stop` says to give up.
pub(crate) fn go_on(stop: Option<&Stop>) -> Result<(), ConstructError> {
    match stop {
        Some(Stop(stop)) if stop() => Err(ConstructError::Cancelled),
        _ => Ok(()),
    }
}

/// The nominal side of a derived element.
#[derive(Debug, Clone, PartialEq)]
pub enum Nominal {
    /// Every face of a body.
    Body(Arc<Body>),
    /// One face of a body.
    Face {
        /// The body.
        body: Arc<Body>,
        /// Its face.
        face: TopologyId,
    },
    /// One edge of a body.
    Edge {
        /// The body.
        body: Arc<Body>,
        /// Its edge.
        edge: TopologyId,
    },
    /// A triangle mesh.
    Mesh(Arc<Mesh>),
}

impl Nominal {
    /// What this is, in a word.
    pub fn what(&self) -> &'static str {
        match self {
            Nominal::Body(_) => "body",
            Nominal::Face { .. } => "face",
            Nominal::Edge { .. } => "edge",
            Nominal::Mesh(_) => "mesh",
        }
    }

    /// The content digest of the body or the mesh.
    pub fn digest(&self) -> Digest {
        match self {
            Nominal::Body(body) | Nominal::Face { body, .. } | Nominal::Edge { body, .. } => body_digest(body),
            Nominal::Mesh(mesh) => digest_mesh(mesh).to_digest(),
        }
    }

    /// This as an input of a construction.
    pub fn input(self) -> ElementGeom<'static> {
        Geometry::Nominal(self).input()
    }

    /// The nominal of an input, if it is one.
    pub(crate) fn of<'a>(geom: &'a ElementGeom<'_>) -> Option<&'a Nominal> {
        match geom {
            ElementGeom::Compound(g) => match g.as_ref() {
                Geometry::Nominal(n) => Some(n),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn encode(&self, out: &mut String) {
        let _ = write!(out, "{}:{}:", self.what(), self.digest());
        match self {
            Nominal::Face { face: id, .. } | Nominal::Edge { edge: id, .. } => topology_id(out, id),
            Nominal::Body(_) | Nominal::Mesh(_) => {}
        }
    }
}

/// A topology ID with its kind and length, so that no two IDs and no ID and what follows it read alike.
pub(crate) fn topology_id(out: &mut String, id: &TopologyId) {
    match id {
        TopologyId::Imported(label) => {
            let _ = write!(out, "i{}:{};", label.as_str().len(), label.as_str());
        }
        TopologyId::Derived(bytes) => {
            out.push('d');
            for b in bytes {
                let _ = write!(out, "{b:02x}");
            }
            out.push(';');
        }
    }
}

/// The data rows of the two commands: `construct.sample_surface_points@1` and
/// `construct.extract_edge@1`.
pub fn command_rows() -> Result<Vec<CommandRow>, ConstructError> {
    let field = |k, v, q, required| Field::new(k, v, q, required);
    let row = |name: &str, algorithms: &[&str], fields: &[Field]| {
        let cmd = CommandId::parse(name).map_err(|_| bad("command"))?;
        let ids = algorithms.iter().map(|a| ConstructAlgorithmId::parse(a)).collect::<Result<Vec<_>, _>>()?;
        let result = [field("result", ValueType::String, None, true)];
        CommandRow::new(cmd, &ids, Determinism::D0, fields, &result).map_err(|_| bad("row"))
    };
    let nominal = field("nominal", ValueType::ElementRef, None, true);
    let length = Some(QuantityKind::Length);
    Ok(vec![
        row(
            "construct.sample_surface_points@1",
            &[spt::MESH, spt::PROJECT, spt::UV],
            &[
                nominal,
                field("topo_tol", ValueType::Number, length, false),
                field("max_distance", ValueType::Number, length, false),
            ],
        )?,
        row(
            "construct.extract_edge@1",
            &[edge::BREP_EDGE, edge::FACE_LOOPS, edge::MESH_EDGES],
            &[
                nominal,
                field("chord_tol", ValueType::Number, length, false),
                field("dihedral_min", ValueType::Number, Some(QuantityKind::Angle), false),
            ],
        )?,
    ])
}
