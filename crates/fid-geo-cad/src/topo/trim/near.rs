//! Which runs of a boundary a query has to look at, without asking every one of them.
//!
//! The runs are halved again and again across the longest side of what they cover. A part of them is
//! left out as a whole when the same test that leaves out one run ([`Run::beyond`],
//! [`RunBox::clear_of`]) holds for a ball, or a box, round all of the part. The runs that remain are
//! gone through in their own order, so a query gives the answer it gives without the tree.

use super::super::pcurve::dist3;
use super::{larger, Run, RunBox, DIM, RUN_REL};

/// Runs in a leaf. A boundary with no more has no tree.
const LEAF: usize = 4;

/// What a tree is made of.
pub(super) trait Bound: Copy {
    /// Where the item is, to divide the items by.
    fn at(&self) -> [f64; 3];
    /// A bound round all of `items`.
    fn round(items: &[Self]) -> Self;
    /// A bound that leaves nothing out.
    fn everything() -> Self;
}

impl Bound for Run {
    fn at(&self) -> [f64; 3] {
        self.centre
    }

    fn round(items: &[Run]) -> Run {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for r in items {
            for ((l, h), &c) in lo.iter_mut().zip(hi.iter_mut()).zip(&r.centre) {
                (*l, *h) = (-larger(-*l, -c), larger(*h, c));
            }
        }
        let mut out = Run { centre: [0.0; 3], reach: 0.0 };
        for ((c, &l), &h) in out.centre.iter_mut().zip(&lo).zip(&hi) {
            *c = 0.5 * l + 0.5 * h;
        }
        for r in items {
            // The rounding of the distance and of the sum is far below what is added.
            let far = dist3(r.centre, out.centre).map(|d| (d + r.reach) * (1.0 + RUN_REL)).filter(|x| x.is_finite());
            out.reach = larger(out.reach, far.unwrap_or(f64::INFINITY));
        }
        if out.centre.iter().all(|c| c.is_finite()) {
            out
        } else {
            Run::everything()
        }
    }

    fn everything() -> Run {
        Run { centre: [0.0; 3], reach: f64::INFINITY }
    }
}

impl Bound for RunBox {
    fn at(&self) -> [f64; 3] {
        [0.5 * self.lo[0] + 0.5 * self.hi[0], 0.5 * self.lo[1] + 0.5 * self.hi[1], 0.0]
    }

    fn round(items: &[RunBox]) -> RunBox {
        let mut out = RunBox { lo: [f64::INFINITY; DIM], hi: [f64::NEG_INFINITY; DIM], size: [0.0; DIM] };
        for b in items {
            for i in 0..DIM {
                out.lo[i] = -larger(-out.lo[i], -b.lo[i]);
                out.hi[i] = larger(out.hi[i], b.hi[i]);
                out.size[i] = larger(out.size[i], b.size[i]);
            }
        }
        out
    }

    fn everything() -> RunBox {
        RunBox { lo: [f64::NEG_INFINITY; DIM], hi: [f64::INFINITY; DIM], size: [0.0; DIM] }
    }
}

/// A part of the runs: `order[from..to]`, with the parts of it straight behind it in the list.
#[derive(Debug, Clone, PartialEq)]
struct Node<B> {
    bound: B,
    from: usize,
    to: usize,
    /// Where the list goes on when this part is left out.
    past: usize,
    leaf: bool,
}

/// The parts of the runs of one boundary, each before its own parts; empty for a few runs.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tree<B> {
    nodes: Vec<Node<B>>,
    order: Vec<usize>,
}

impl<B: Bound> Tree<B> {
    pub(super) fn of(items: &[B]) -> Tree<B> {
        let mut tree = Tree { nodes: Vec::new(), order: Vec::new() };
        if items.len() > LEAF {
            let mut order: Vec<usize> = (0..items.len()).collect();
            tree.part(items, &mut order, 0);
            tree.order = order;
        }
        tree
    }

    /// Adds the part `order`, which starts at place `from` of the whole. Halving ends after as many
    /// steps as the number of runs has binary digits.
    fn part(&mut self, items: &[B], order: &mut [usize], from: usize) {
        let own: Vec<B> = order.iter().filter_map(|&k| items.get(k)).copied().collect();
        let me = self.nodes.len();
        let leaf = order.len() <= LEAF;
        self.nodes.push(Node { bound: B::round(&own), from, to: from + order.len(), past: 0, leaf });
        if !leaf {
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for b in &own {
                for ((l, h), &c) in lo.iter_mut().zip(hi.iter_mut()).zip(&b.at()) {
                    (*l, *h) = (-larger(-*l, -c), larger(*h, c));
                }
            }
            let mut axis = 0;
            for i in 1..3 {
                if hi[i] - lo[i] > hi[axis] - lo[axis] {
                    axis = i;
                }
            }
            let key = |k: usize| items.get(k).map_or(0.0, |b| b.at()[axis]);
            let half = order.len() / 2;
            order.select_nth_unstable_by(half, |&a, &b| key(a).total_cmp(&key(b)).then(a.cmp(&b)));
            let (left, right) = order.split_at_mut(half);
            self.part(items, left, from);
            self.part(items, right, from + half);
        }
        let past = self.nodes.len();
        if let Some(n) = self.nodes.get_mut(me) {
            n.past = past;
        }
    }

    /// Those of the `n` runs that are not left out with a whole part, in their own order: `out` says
    /// whether nothing in a bound needs to be looked at.
    pub(super) fn left(&self, out: impl Fn(&B) -> bool, n: usize) -> impl Iterator<Item = usize> {
        let mut some = Vec::new();
        let mut at = 0;
        while let Some(part) = self.nodes.get(at) {
            if out(&part.bound) {
                at = part.past;
                continue;
            }
            if part.leaf {
                some.extend_from_slice(self.order.get(part.from..part.to).unwrap_or(&[]));
            }
            at += 1;
        }
        some.sort_unstable();
        (0..if self.nodes.is_empty() { n } else { 0 }).chain(some)
    }

    /// For tests: a tree that leaves nothing out.
    pub(super) fn open(&mut self) {
        for n in &mut self.nodes {
            n.bound = B::everything();
        }
    }
}
