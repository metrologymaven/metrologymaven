//! Jacobi Taubin smoothing, one-ring PCA spike projection, and connected debris removal.
use crate::{edit::*, MeshOpError, MeshOpOutput, VerifiedMeshView};
use fid_num::la::{sym_eig, Mat};

#[derive(Default, Debug)]
pub struct Report {
    pub max_displacement: f64,
    pub rms_displacement: f64,
    pub relocated: u64,
    pub components_removed: u64,
    pub triangles_removed: u64,
}

fn mean(pts: &[V], ns: &[usize]) -> V {
    let mut s = [0.0; 3];
    for &j in ns {
        let p = pts[j];
        s[0] += p[0];
        s[1] += p[1];
        s[2] += p[2];
    }
    scale(s, 1. / ns.len() as f64)
}
fn plane(pts: &[V], ns: &[usize], centre: V) -> Result<Option<V>> {
    let mut cov = [[0.; 3]; 3];
    for &i in ns {
        let d = sub(pts[i], centre);
        for j in 0..3 {
            for k in 0..3 {
                cov[j][k] += d[j] * d[k];
            }
        }
    }
    let eig = sym_eig(&Mat::from_rows(&cov).map_err(|_| BAD)?, 1e-12).map_err(|_| BAD)?;
    if eig.diag().rank < 2 {
        return Ok(None);
    }
    let v = eig.vectors();
    Ok(Some([v.get(0, 0).map_err(|_| BAD)?, v.get(1, 0).map_err(|_| BAD)?, v.get(2, 0).map_err(|_| BAD)?]))
}
fn bounded(start: V, trial: V, bound: f64) -> Result<V> {
    let d = sub(trial, start);
    let len = norm(d)?;
    if len <= bound {
        return Ok(trial);
    }
    let mut ratio = bound / len;
    for _ in 0..6 {
        let q = add(start, scale(d, ratio));
        if norm(sub(q, start))? <= bound {
            return Ok(q);
        }
        ratio *= 1. - 1e-10;
    }
    Ok(start)
}
pub fn run(input: VerifiedMeshView<'_>, params: &Params, mask: Option<&[bool]>) -> Result<(MeshOpOutput, Report)> {
    let mesh = input.mesh();
    let mut plan = Plan::new(mesh)?;
    let n = plan.vertices.len();
    let mut report = Report::default();
    let edges = edge_list(mesh);
    let selected = |i: usize| mask.is_none_or(|m| m.get(i) == Some(&true));
    let triangles = mesh.triangle_count() as usize;
    let expected = if matches!(params.action, Action::Noise { .. }) { triangles } else { n };
    if mask.is_some_and(|m| m.len() != expected) || mask.is_some() != params.selection.is_some() {
        return Err(STALE);
    }
    if let Action::Noise { min_triangles, min_area } = params.action {
        if min_triangles.is_none() && min_area.is_none()
            || min_area.is_some_and(|x| !positive(x))
            || min_triangles == Some(0)
        {
            return Err(BAD);
        }
        let mut neighbours = vec![Vec::new(); triangles];
        for run in edges.chunk_by(|a, b| a.0 == b.0) {
            for pair in run.windows(2) {
                neighbours[pair[0].1].push(pair[1].1);
                neighbours[pair[1].1].push(pair[0].1);
            }
        }
        let mut visited = vec![false; triangles];
        let mut stack = Vec::new();
        let mut component = Vec::new();
        for start in 0..triangles {
            if visited[start] {
                continue;
            }
            stack.clear();
            component.clear();
            stack.push(start);
            let mut total = 0.;
            while let Some(i) = stack.pop() {
                if visited[i] {
                    continue;
                }
                visited[i] = true;
                total += area(&plan.vertices, mesh.triangle(i as u64).ok_or(BAD)?)?;
                component.push(i);
                stack.extend(&neighbours[i]);
            }
            if !total.is_finite() {
                return Err(MeshOpError::NonFinite);
            }
            if component.iter().all(|&i| selected(i))
                && (min_triangles.is_some_and(|x| (component.len() as u64) < x) || min_area.is_some_and(|a| total < a))
            {
                report.components_removed += 1;
                plan.deleted.extend(component.iter().copied());
            }
        }
        report.triangles_removed = plan.deleted.len() as u64;
    } else {
        let mut boundary = vec![false; n];
        for run in edges.chunk_by(|a, b| a.0 == b.0) {
            if run.len() != 2 {
                let e = run[0].0;
                boundary[e[0] as usize] = true;
                boundary[e[1] as usize] = true;
            }
        }
        let ring = adjacency(n, mesh.triangles())?;
        let movable = |i: usize| selected(i) && !boundary[i] && ring.neighbors(i).len() >= 3;
        let original = plan.vertices.clone();
        match params.action {
            Action::Smooth { max_displacement, iterations, lambda, mu } => {
                if !positive(max_displacement)
                    || !(1..=100).contains(&iterations)
                    || !(0. < lambda && lambda <= 1. && (-1.0..0.).contains(&mu))
                {
                    return Err(BAD);
                }
                let movable_ids: Vec<usize> = (0..n).filter(|&i| movable(i)).collect();
                let mut cur = std::mem::take(&mut plan.vertices);
                let mut next = original.clone();
                for _ in 0..iterations {
                    for weight in [lambda, mu] {
                        for &i in &movable_ids {
                            let trial = add(cur[i], scale(sub(mean(&cur, ring.neighbors(i)), cur[i]), weight));
                            next[i] = bounded(original[i], trial, max_displacement)?;
                        }
                        std::mem::swap(&mut cur, &mut next);
                    }
                }
                plan.vertices = cur;
            }
            Action::Spikes { threshold } => {
                if !positive(threshold) {
                    return Err(BAD);
                }
                for i in 0..n {
                    if !movable(i) {
                        continue;
                    }
                    let ns = ring.neighbors(i);
                    let m = mean(&original, ns);
                    if let Some(v) = plane(&original, ns, m)? {
                        let d = dot(sub(original[i], m), v);
                        if d.abs() > threshold {
                            plan.vertices[i] = sub(original[i], scale(v, d));
                            plan.relocated.insert(i as u64);
                        }
                    }
                }
                report.relocated = plan.relocated.len() as u64;
            }
            _ => return Err(BAD),
        }
        let mut ss = 0.;
        for (&p, &q) in original.iter().zip(&plan.vertices) {
            let d = norm(sub(p, q))?;
            if d.total_cmp(&report.max_displacement).is_gt() {
                report.max_displacement = d;
            }
            ss += d * d;
        }
        let denom = if n > 1 { n } else { 1 };
        report.rms_displacement = fid_num::f::sqrt(ss / denom as f64).map_err(|_| BAD)?;
    }
    Ok((publish(input, params, &plan)?, report))
}
