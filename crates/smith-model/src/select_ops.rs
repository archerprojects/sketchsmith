//! SketchSmith — selection operations | v1.1.0 | Tuesday 15 December 2026
//!
//! The Select group's operations on a selection, as Blender 4.0.2's (UI
//! standard §3.5), each giving the items the new selection holds in a
//! select mode ([`SelectKind`]); the canvas applies them:
//!
//! * [`Entities::inverted`] — Invert: every shown item of the mode not
//!   selected (and what those complete);
//! * [`Entities::grown`] — Grow: one ring of neighbours more. Vertices:
//!   the selected vertices and those one edge away. Edges: every edge with
//!   a selected vertex. Faces: every face with a selected vertex (Blender's
//!   face step);
//! * [`Entities::shrunk`] — Shrink: one ring less. Vertices: those whose
//!   neighbours are all selected. Edges: those whose ends have all their
//!   edges selected. Faces: those whose corners have all their faces
//!   selected. A vertex on an open border (an edge with fewer than two
//!   faces) counts as the selection's edge too, so a whole open sheet
//!   loses its outer ring, as in Blender;
//! * [`Entities::edge_loop`] — Loop Select: from an edge, through each
//!   vertex where four edges meet the edge sharing no face with the one
//!   come from; along an open border, the border's next edge; along loose
//!   edges, through vertices where two meet. Faces mode takes the ring of
//!   faces (Blender's face loop, [`Entities::edge_ring`]);
//! * [`Entities::edge_ring`] — Ring Select: from an edge, across each face
//!   of four sides (no holes) to the opposite edge, both ways round.
//!
//! Hidden edges and faces are never taken.

use std::collections::{BTreeSet, VecDeque};

use crate::entities::Entities;
use crate::ids::{EdgeId, FaceId, VertexId};
use crate::selection::{Pickable, SelectKind};

impl Entities {
    /// Whether edge `e` is shown (not hidden by the user).
    fn edge_shown(&self, e: EdgeId) -> bool {
        self.edges.get(e).is_some_and(|x| !x.flags.hidden)
    }

    /// Whether face `f` is shown.
    fn face_shown(&self, f: FaceId) -> bool {
        self.faces.get(f).is_some_and(|x| !x.attributes.hidden)
    }

    /// The vertices `items` cover: picked vertices and those of picked edges
    /// and faces.
    fn covered_vertices(&self, items: &[Pickable]) -> BTreeSet<VertexId> {
        let mut out = BTreeSet::new();
        for p in items {
            match p {
                Pickable::Vertex(v) if self.vertices.contains_key(*v) => {
                    out.insert(*v);
                }
                Pickable::Edge(e) => {
                    if let Some(x) = self.edges.get(*e) {
                        out.extend(x.vertices());
                    }
                }
                Pickable::Face(f) => {
                    if let Some(x) = self.faces.get(*f) {
                        out.extend(x.loops().flat_map(|l| self.loop_vertices(l)));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The faces using vertex `v`.
    fn faces_of_vertex(&self, v: VertexId) -> BTreeSet<FaceId> {
        self.vertices
            .get(v)
            .map(|x| {
                x.edges()
                    .iter()
                    .filter_map(|e| self.edges.get(*e))
                    .flat_map(|e| e.faces().iter().copied())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The items of `kind` in `items` (vertices, edges or faces).
    fn of_kind(items: &[Pickable], kind: SelectKind) -> BTreeSet<Pickable> {
        items
            .iter()
            .copied()
            .filter(|p| {
                matches!(
                    (kind, p),
                    (SelectKind::Vertices, Pickable::Vertex(_))
                        | (SelectKind::Edges, Pickable::Edge(_))
                        | (SelectKind::Faces, Pickable::Face(_))
                )
            })
            .collect()
    }

    /// Invert: every shown item of `kind` that `selected` does not hold,
    /// with what those complete (groups are left as they are).
    pub fn inverted(&self, selected: &[Pickable], kind: SelectKind) -> Vec<Pickable> {
        let have = Self::of_kind(selected, kind);
        let picks: Vec<Pickable> = match kind {
            SelectKind::Vertices => self
                .vertices
                .iter()
                .filter(|(_, x)| x.edges().iter().any(|e| self.edge_shown(*e)))
                .map(|(k, _)| Pickable::Vertex(k))
                .filter(|p| !have.contains(p))
                .collect(),
            SelectKind::Edges => self
                .edges
                .keys()
                .filter(|e| self.edge_shown(*e))
                .map(Pickable::Edge)
                .filter(|p| !have.contains(p))
                .collect(),
            SelectKind::Faces => self
                .faces
                .keys()
                .filter(|f| self.face_shown(*f))
                .map(Pickable::Face)
                .filter(|p| !have.contains(p))
                .collect(),
        };
        self.completed(&picks, kind)
    }

    /// Grow: `selected` with one ring of neighbours more (see the module
    /// documentation).
    pub fn grown(&self, selected: &[Pickable], kind: SelectKind) -> Vec<Pickable> {
        let v = self.covered_vertices(selected);
        let picks: Vec<Pickable> = match kind {
            SelectKind::Vertices => {
                let mut out = v.clone();
                for x in &v {
                    for e in self.vertices[*x].edges() {
                        if self.edge_shown(*e) {
                            out.insert(self.edges[*e].other(*x));
                        }
                    }
                }
                out.into_iter().map(Pickable::Vertex).collect()
            }
            SelectKind::Edges => self
                .edges
                .iter()
                .filter(|(k, e)| self.edge_shown(*k) && e.vertices().iter().any(|x| v.contains(x)))
                .map(|(k, _)| Pickable::Edge(k))
                .collect(),
            SelectKind::Faces => {
                let mut out: BTreeSet<FaceId> = BTreeSet::new();
                for x in &v {
                    out.extend(
                        self.faces_of_vertex(*x)
                            .into_iter()
                            .filter(|f| self.face_shown(*f)),
                    );
                }
                out.into_iter().map(Pickable::Face).collect()
            }
        };
        self.completed(&picks, kind)
    }

    /// Whether vertex `v` lies on an open border: one of its shown edges
    /// has fewer than two faces.
    fn on_border(&self, v: VertexId) -> bool {
        self.vertices[v]
            .edges()
            .iter()
            .filter(|e| self.edge_shown(**e))
            .any(|e| self.edges[*e].faces().len() < 2)
    }

    /// Shrink: `selected` with its outer ring taken off (see the module
    /// documentation).
    pub fn shrunk(&self, selected: &[Pickable], kind: SelectKind) -> Vec<Pickable> {
        let have = Self::of_kind(selected, kind);
        let picks: Vec<Pickable> = match kind {
            SelectKind::Vertices => {
                let v: BTreeSet<VertexId> = have
                    .iter()
                    .filter_map(|p| match p {
                        Pickable::Vertex(v) => Some(*v),
                        _ => None,
                    })
                    .collect();
                v.iter()
                    .copied()
                    .filter(|x| {
                        !self.on_border(*x)
                            && self.vertices[*x]
                                .edges()
                                .iter()
                                .filter(|e| self.edge_shown(**e))
                                .all(|e| v.contains(&self.edges[*e].other(*x)))
                    })
                    .map(Pickable::Vertex)
                    .collect()
            }
            SelectKind::Edges => {
                let e: BTreeSet<EdgeId> = have
                    .iter()
                    .filter_map(|p| match p {
                        Pickable::Edge(e) => Some(*e),
                        _ => None,
                    })
                    .collect();
                let inner = |x: VertexId| {
                    !self.on_border(x)
                        && self.vertices[x]
                            .edges()
                            .iter()
                            .filter(|k| self.edge_shown(**k))
                            .all(|k| e.contains(k))
                };
                e.iter()
                    .copied()
                    .filter(|k| self.edges[*k].vertices().iter().all(|x| inner(*x)))
                    .map(Pickable::Edge)
                    .collect()
            }
            SelectKind::Faces => {
                let f: BTreeSet<FaceId> = have
                    .iter()
                    .filter_map(|p| match p {
                        Pickable::Face(f) => Some(*f),
                        _ => None,
                    })
                    .collect();
                let inner = |x: VertexId| {
                    !self.on_border(x)
                        && self
                            .faces_of_vertex(x)
                            .iter()
                            .filter(|k| self.face_shown(**k))
                            .all(|k| f.contains(k))
                };
                f.iter()
                    .copied()
                    .filter(|k| {
                        self.faces[*k]
                            .loops()
                            .all(|l| self.loop_vertices(l).iter().all(|x| inner(*x)))
                    })
                    .map(Pickable::Face)
                    .collect()
            }
        };
        self.completed(&picks, kind)
    }

    /// The edge that carries an edge loop on from `cur` through vertex `v`,
    /// if there is exactly one.
    fn loop_next(&self, cur: EdgeId, v: VertexId) -> Option<EdgeId> {
        let edges: Vec<EdgeId> = self.vertices[v]
            .edges()
            .iter()
            .copied()
            .filter(|e| self.edge_shown(*e))
            .collect();
        let cur_faces: BTreeSet<FaceId> = self.edges[cur].faces().iter().copied().collect();
        match self.edges[cur].faces().len() {
            // Loose edges: through a vertex where two meet.
            0 => match edges.as_slice() {
                [a, b] => Some(if *a == cur { *b } else { *a }),
                _ => None,
            },
            // An open border: the border's next edge.
            1 => {
                let border: Vec<EdgeId> = edges
                    .iter()
                    .copied()
                    .filter(|e| *e != cur && self.edges[*e].faces().len() == 1)
                    .collect();
                match border.as_slice() {
                    [b] => Some(*b),
                    _ => None,
                }
            }
            // Through a vertex where four edges meet: the edge sharing no
            // face with the one come from.
            _ => {
                if edges.len() != 4 {
                    return None;
                }
                let across: Vec<EdgeId> = edges
                    .iter()
                    .copied()
                    .filter(|e| {
                        *e != cur
                            && self.edges[*e]
                                .faces()
                                .iter()
                                .all(|f| !cur_faces.contains(f))
                    })
                    .collect();
                match across.as_slice() {
                    [a] => Some(*a),
                    _ => None,
                }
            }
        }
    }

    /// Loop Select: the edge loop through `start` (see the module
    /// documentation), in order.
    pub fn edge_loop(&self, start: EdgeId) -> Vec<EdgeId> {
        if !self.edge_shown(start) {
            return Vec::new();
        }
        let mut seen: BTreeSet<EdgeId> = BTreeSet::from([start]);
        let mut out: VecDeque<EdgeId> = VecDeque::from([start]);
        for (end, front) in [(1usize, false), (0usize, true)] {
            let mut cur = start;
            let mut v = self.edges[start].vertices()[end];
            while let Some(next) = self.loop_next(cur, v) {
                if !seen.insert(next) {
                    break;
                }
                if front {
                    out.push_front(next);
                } else {
                    out.push_back(next);
                }
                v = self.edges[next].other(v);
                cur = next;
            }
        }
        out.into_iter().collect()
    }

    /// The four-sided face (no holes) of `e` other than `from`, if any.
    fn quad_across(&self, e: EdgeId, from: Option<FaceId>) -> Option<FaceId> {
        self.edges[e].faces().iter().copied().find(|f| {
            Some(*f) != from
                && self.face_shown(*f)
                && self.faces[*f].inner().is_empty()
                && self.faces[*f].outer().len() == 4
        })
    }

    /// Ring Select: the edge ring through `start` and the four-sided faces
    /// it crosses (Blender's face loop), both ways round.
    pub fn edge_ring(&self, start: EdgeId) -> (Vec<EdgeId>, Vec<FaceId>) {
        if !self.edge_shown(start) {
            return (Vec::new(), Vec::new());
        }
        let mut edges: BTreeSet<EdgeId> = BTreeSet::from([start]);
        let mut faces: BTreeSet<FaceId> = BTreeSet::new();
        let first: Vec<FaceId> = self.edges[start].faces().to_vec();
        for f0 in first {
            let mut cur = start;
            let mut face = Some(f0).filter(|f| {
                self.quad_across(cur, None) == Some(*f) || {
                    self.faces
                        .get(*f)
                        .is_some_and(|x| x.inner().is_empty() && x.outer().len() == 4)
                        && self.face_shown(*f)
                }
            });
            while let Some(f) = face {
                if !faces.insert(f) {
                    break;
                }
                let [a, b] = self.edges[cur].vertices();
                let Some(opposite) = self.faces[f].outer().iter().map(|u| u.edge).find(|e| {
                    *e != cur && {
                        let [c, d] = self.edges[*e].vertices();
                        c != a && c != b && d != a && d != b
                    }
                }) else {
                    break;
                };
                edges.insert(opposite);
                face = self.quad_across(opposite, Some(f));
                cur = opposite;
            }
        }
        (edges.into_iter().collect(), faces.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smith_geom::DVec3;

    /// A 3 × 3 grid of 10 mm squares on the ground.
    fn grid() -> Entities {
        let mut e = Entities::new();
        for i in 0..=3 {
            let t = f64::from(i) * 10.0;
            e.add_line(DVec3::new(t, 0.0, 0.0), DVec3::new(t, 30.0, 0.0))
                .unwrap();
            e.add_line(DVec3::new(0.0, t, 0.0), DVec3::new(30.0, t, 0.0))
                .unwrap();
        }
        e
    }

    fn edge_at(e: &Entities, a: DVec3, b: DVec3) -> EdgeId {
        let (va, vb) = (e.find_vertex(a).unwrap(), e.find_vertex(b).unwrap());
        e.edge_between(va, vb).unwrap()
    }

    fn face_at(e: &Entities, x: f64, y: f64) -> FaceId {
        e.face_ids()
            .find(|f| {
                let pts = e.loop_points(e.face(*f).unwrap().outer());
                let c = pts.iter().fold(DVec3::ZERO, |s, p| s + *p) / pts.len() as f64;
                (c.x - x).abs() < 1e-6 && (c.y - y).abs() < 1e-6
            })
            .unwrap()
    }

    #[test]
    fn grow_and_shrink_by_a_ring() {
        let e = grid();
        assert_eq!(e.face_count(), 9);
        let centre = face_at(&e, 15.0, 15.0);
        let grown = e.grown(&[Pickable::Face(centre)], SelectKind::Faces);
        let faces = |v: &[Pickable]| v.iter().filter(|p| matches!(p, Pickable::Face(_))).count();
        assert_eq!(faces(&grown), 9);
        let shrunk = e.shrunk(&grown, SelectKind::Faces);
        assert_eq!(faces(&shrunk), 1);
        assert!(shrunk.contains(&Pickable::Face(centre)));
        // Vertices: one vertex grows to itself and its four neighbours.
        let v = e.find_vertex(DVec3::new(10.0, 10.0, 0.0)).unwrap();
        let g = e.grown(&[Pickable::Vertex(v)], SelectKind::Vertices);
        assert_eq!(
            g.iter()
                .filter(|p| matches!(p, Pickable::Vertex(_)))
                .count(),
            5
        );
    }

    #[test]
    fn invert_takes_the_rest() {
        let e = grid();
        let centre = face_at(&e, 15.0, 15.0);
        let inv = e.inverted(&[Pickable::Face(centre)], SelectKind::Faces);
        let faces: Vec<_> = inv
            .iter()
            .filter(|p| matches!(p, Pickable::Face(_)))
            .collect();
        assert_eq!(faces.len(), 8);
        assert!(!inv.contains(&Pickable::Face(centre)));
    }

    #[test]
    fn a_loop_runs_across_the_grid_and_a_ring_round_it() {
        let e = grid();
        // The middle horizontal line, y = 10, from its second piece.
        let start = edge_at(&e, DVec3::new(10.0, 10.0, 0.0), DVec3::new(20.0, 10.0, 0.0));
        let l = e.edge_loop(start);
        assert_eq!(l.len(), 3, "{l:?}");
        // On the border: round the whole outline.
        let border = edge_at(&e, DVec3::new(10.0, 0.0, 0.0), DVec3::new(20.0, 0.0, 0.0));
        assert_eq!(e.edge_loop(border).len(), 12);
        // A ring from a vertical piece in the middle row: the four
        // vertical pieces across the row, and its three faces.
        let rung = edge_at(&e, DVec3::new(10.0, 10.0, 0.0), DVec3::new(10.0, 20.0, 0.0));
        let (edges, faces) = e.edge_ring(rung);
        assert_eq!(edges.len(), 4, "{edges:?}");
        assert_eq!(faces.len(), 3);
    }
}
