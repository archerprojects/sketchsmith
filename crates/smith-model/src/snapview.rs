//! SketchSmith — snapping scene | v1.1.0 | Tuesday 15 December 2026
//!
//! A [`ScenePlan`] is what the cursor sees in one context, set out so each
//! group's geometry is held once however many copies of it are placed: the
//! context's own geometry, the geometry of each group and component that
//! shows in it (one entry per definition), and a list of placements, each a
//! definition's geometry at a transform. Picking and inference search each
//! definition's geometry in its own coordinates and carry the results into
//! place, so a model of many copies costs no more than its distinct parts.
//!
//! Each placement records the group (the top-level instance in this
//! context) it came from, for picking and snapping the group whole.
//!
//! While a group is open for editing ([`Document::scene_plan_in`]), the
//! levels outside it — the rest of the model and the levels between — are
//! placed too, carried into the open group's coordinates with no owner: there
//! to be snapped to, never picked.
//!
//! The context's own guides come with the plan; guides inside groups, and
//! outside the group being edited, are laid in moved into place, there to
//! see and snap to but not to erase.
//!
//! What cannot be seen is left out: hidden faces, faces and edges on layers
//! switched off, hidden edges, and groups that are hidden or on layers
//! switched off. An edge that still bounds a face that is shown stays, since
//! the face's outline needs it. Nesting is followed 64 levels deep, and at
//! most [`MAX_PLACEMENTS`] copies are placed; past that the plan says it is
//! incomplete.

use std::collections::BTreeMap;

use smallvec::SmallVec;
use smith_geom::DMat4;

use crate::document::Document;
use crate::entities::{Edge, Entities, Vertex};
use crate::guides::Guide;
use crate::ids::{DefinitionId, EdgeId, FaceId, InstanceId};

/// The most copies a plan places: far beyond any real model's, and a file
/// of copies of copies stops here instead of running away with memory.
pub const MAX_PLACEMENTS: usize = 1_000_000;

/// A context's geometry and its groups', each held once (see the module
/// documentation).
#[derive(Debug, Clone, Default)]
pub struct ScenePlan {
    /// The open context's own geometry that can be seen, under its own keys.
    pub own: Entities,
    /// The geometry that can be seen of each definition placed (and of each
    /// level outside an open group), in its own coordinates.
    pub sources: Vec<Entities>,
    /// The copies.
    pub placements: Vec<Placement>,
    /// Guides from groups and from outside the group being edited, moved
    /// into place.
    pub guides: Vec<Guide>,
    /// More than [`MAX_PLACEMENTS`] copies, or nesting deeper than 64
    /// levels: some copies were left out.
    pub incomplete: bool,
}

/// One copy of a source's geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Index into [`ScenePlan::sources`].
    pub source: usize,
    /// Source coordinates to the context's.
    pub transform: DMat4,
    /// The group in the context it belongs to; `None` for geometry outside
    /// the group being edited.
    pub owner: Option<InstanceId>,
}

/// Builds a plan.
struct Planner<'d> {
    doc: &'d Document,
    plan: ScenePlan,
    /// Source index of each context already set out.
    index: BTreeMap<Option<DefinitionId>, usize>,
}

impl Planner<'_> {
    /// The source for context `ctx`, set out once.
    fn source(&mut self, ctx: Option<DefinitionId>) -> Option<usize> {
        if let Some(i) = self.index.get(&ctx) {
            return Some(*i);
        }
        let mut e = self.doc.context(ctx)?.clone();
        strip_unseen(&mut e, &|l| self.doc.layer_visible(l));
        self.plan.sources.push(e);
        let i = self.plan.sources.len() - 1;
        self.index.insert(ctx, i);
        Some(i)
    }

    /// Places context `ctx` at `m` for `owner`, then the groups in it (all
    /// but `skip`) at `depth` + 1.
    fn place(
        &mut self,
        ctx: Option<DefinitionId>,
        m: DMat4,
        owner: Option<InstanceId>,
        depth: u32,
        skip: Option<InstanceId>,
    ) {
        if self.plan.placements.len() >= MAX_PLACEMENTS {
            self.plan.incomplete = true;
            return;
        }
        let Some(source) = self.source(ctx) else {
            return;
        };
        self.plan.placements.push(Placement {
            source,
            transform: m,
            owner,
        });
        let guides: Vec<Guide> = self.plan.sources[source]
            .guides
            .iter()
            .map(|(_, g)| g.transformed(&m))
            .collect();
        self.plan.guides.extend(guides);
        self.nested(ctx, m, owner, depth, skip);
    }

    /// Places the groups shown in context `ctx` (all but `skip`).
    fn nested(
        &mut self,
        ctx: Option<DefinitionId>,
        m: DMat4,
        owner: Option<InstanceId>,
        depth: u32,
        skip: Option<InstanceId>,
    ) {
        let Some(e) = self.doc.context(ctx) else {
            return;
        };
        let nested: Vec<_> = e
            .instances
            .iter()
            .filter(|(k, i)| Some(*k) != skip && !i.hidden && self.doc.layer_visible(i.layer))
            .map(|(_, i)| (i.definition, m * i.transform))
            .collect();
        if nested.is_empty() {
            return;
        }
        if depth >= 64 {
            self.plan.incomplete = true;
            return;
        }
        for (d, t) in nested {
            self.place(Some(d), t, owner, depth + 1, None);
        }
    }
}

impl Document {
    /// The snapping plan of context `ctx` (`None` = the root); `None` when
    /// the context does not exist.
    pub fn scene_plan(&self, ctx: Option<DefinitionId>) -> Option<ScenePlan> {
        let mut own = self.context(ctx)?.clone();
        strip_unseen(&mut own, &|l| self.layer_visible(l));
        let mut p = Planner {
            doc: self,
            plan: ScenePlan {
                own,
                ..ScenePlan::default()
            },
            index: BTreeMap::new(),
        };
        let tops: Vec<_> = self
            .context(ctx)?
            .instances
            .iter()
            .filter(|(_, i)| !i.hidden && self.layer_visible(i.layer))
            .map(|(id, i)| (id, i.definition, i.transform))
            .collect();
        for (id, d, t) in tops {
            p.place(Some(d), t, Some(id), 0, None);
        }
        Some(p.plan)
    }

    /// The snapping plan of the group at the end of `path` (instances from
    /// the root down, the last one open for editing), with every level
    /// outside it placed as outside geometry, in its coordinates. An empty
    /// path is the root's plan.
    pub fn scene_plan_in(&self, path: &[InstanceId]) -> Option<ScenePlan> {
        // The contexts along the path, and each level's placement in world.
        let mut ctxs: Vec<Option<DefinitionId>> = vec![None];
        let mut placed: Vec<DMat4> = vec![DMat4::IDENTITY];
        for id in path {
            let here = *ctxs.last()?;
            let inst = self.context(here)?.instance(*id)?;
            ctxs.push(Some(inst.definition));
            placed.push(*placed.last()? * inst.transform);
        }
        let inner = *ctxs.last()?;
        let plan = self.scene_plan(inner)?;
        let to_inner = placed.last()?.inverse();
        let mut p = Planner {
            doc: self,
            index: BTreeMap::new(),
            plan,
        };
        // Each level above the open group: its own geometry, and its groups
        // other than the one on the path.
        for (level, id) in path.iter().enumerate() {
            p.place(ctxs[level], to_inner * placed[level], None, 0, Some(*id));
        }
        Some(p.plan)
    }
}

/// Removes from `e`, without the sticky rules, the faces that cannot be
/// seen (hidden, or on a layer `shows` rejects), then the edges that cannot
/// be seen and bound no face left.
fn strip_unseen(e: &mut Entities, shows: &dyn Fn(Option<crate::ids::LayerId>) -> bool) {
    let faces: Vec<FaceId> = e
        .faces
        .iter()
        .filter(|(_, f)| f.attributes.hidden || !shows(f.attributes.layer))
        .map(|(k, _)| k)
        .collect();
    for f in faces {
        if let Some(face) = e.faces.remove(f) {
            for u in face.outer.iter().chain(face.inner.iter().flatten()) {
                if let Some(edge) = e.edges.get(u.edge) {
                    let list: SmallVec<[FaceId; 2]> =
                        edge.faces().iter().copied().filter(|x| *x != f).collect();
                    let rebuilt = Edge::from_parts(edge.vertices(), list, edge.curve, edge.flags);
                    e.edges[u.edge] = rebuilt;
                }
            }
        }
    }
    let edges: Vec<EdgeId> = e
        .edges
        .iter()
        .filter(|(_, x)| (x.flags.hidden || !shows(x.flags.layer)) && x.faces().is_empty())
        .map(|(k, _)| k)
        .collect();
    for k in edges {
        let Some(edge) = e.edges.remove(k) else {
            continue;
        };
        if let Some(c) = edge.curve
            && let Some(rec) = e.curves.get_mut(c)
        {
            rec.edges.retain(|x| *x != k);
        }
        for v in edge.vertices() {
            if let Some(vert) = e.vertices.get(v) {
                let list: SmallVec<[EdgeId; 4]> =
                    vert.edges().iter().copied().filter(|x| *x != k).collect();
                e.vertices[v] = Vertex::from_parts(vert.position(), list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use smith_geom::DVec3;

    use super::*;
    use crate::document::DefinitionKind;
    use crate::selection::Pickable;

    /// The world points of every edge in `plan`'s copies owned by `owner`.
    fn lines(plan: &ScenePlan, owner: Option<InstanceId>) -> Vec<[DVec3; 2]> {
        plan.placements
            .iter()
            .filter(|p| p.owner == owner)
            .flat_map(|p| {
                let e = &plan.sources[p.source];
                e.edge_ids()
                    .filter_map(|x| e.edge_points(x))
                    .map(|(a, b)| {
                        [
                            p.transform.transform_point3(a),
                            p.transform.transform_point3(b),
                        ]
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn a_group_is_placed_once_per_copy_and_held_once() {
        let mut doc = Document::new();
        let def = doc.create_definition("Box", DefinitionKind::Group);
        doc.context_entities_mut(Some(def))
            .unwrap()
            .add_polyline(
                &[
                    DVec3::ZERO,
                    DVec3::new(10.0, 0.0, 0.0),
                    DVec3::new(10.0, 10.0, 0.0),
                    DVec3::new(0.0, 10.0, 0.0),
                ],
                true,
            )
            .unwrap();
        doc.root_mut()
            .add_line(DVec3::new(-5.0, 0.0, 0.0), DVec3::new(-5.0, 5.0, 0.0))
            .unwrap();
        let loose = doc.root().edge_ids().next().unwrap();
        let i = doc
            .add_instance(None, def, DMat4::from_translation(DVec3::Z * 3.0), "")
            .unwrap();
        let j = doc
            .add_instance(None, def, DMat4::from_translation(DVec3::Z * 9.0), "")
            .unwrap();
        let plan = doc.scene_plan(None).unwrap();
        // Loose geometry keeps its key.
        assert!(plan.own.edge(loose).is_some());
        assert_eq!(plan.own.edge_count(), 1);
        // One source for both copies.
        assert_eq!(plan.sources.len(), 1);
        assert_eq!(plan.placements.len(), 2);
        let mine = lines(&plan, Some(i));
        assert_eq!(mine.len(), 4);
        assert!(
            mine.iter()
                .flatten()
                .any(|p| p.distance(DVec3::new(10.0, 10.0, 3.0)) < 1e-12)
        );
        assert!(
            lines(&plan, Some(j))
                .iter()
                .flatten()
                .all(|p| (p.z - 9.0).abs() < 1e-12)
        );
        assert!(!plan.incomplete);
        let _ = Pickable::Edge(loose);
    }

    #[test]
    fn inside_a_group_the_outside_is_placed_with_no_owner() {
        let mut doc = Document::new();
        let def = doc.create_definition("G", DefinitionKind::Group);
        doc.context_entities_mut(Some(def))
            .unwrap()
            .add_line(DVec3::ZERO, DVec3::new(1.0, 0.0, 0.0))
            .unwrap();
        // A loose line in the root, and the group placed 10 mm up.
        doc.root_mut()
            .add_line(DVec3::new(0.0, 5.0, 0.0), DVec3::new(4.0, 5.0, 0.0))
            .unwrap();
        let i = doc
            .add_instance(None, def, DMat4::from_translation(DVec3::Z * 10.0), "")
            .unwrap();
        let plan = doc.scene_plan_in(&[i]).unwrap();
        // The group's own line, plus the root's line carried into the
        // group's coordinates (10 mm down), not the group again.
        assert_eq!(plan.own.edge_count(), 1);
        let outside = lines(&plan, None);
        assert_eq!(outside.len(), 1);
        assert!((outside[0][0].z + 10.0).abs() < 1e-12);
    }

    #[test]
    fn what_is_hidden_is_not_seen() {
        let mut doc = Document::new();
        let off = doc.add_layer("Off", [0, 0, 0]);
        let r = doc.root_mut();
        r.add_polyline(
            &[
                DVec3::ZERO,
                DVec3::new(5.0, 0.0, 0.0),
                DVec3::new(5.0, 5.0, 0.0),
                DVec3::new(0.0, 5.0, 0.0),
            ],
            true,
        )
        .unwrap();
        let stray = r
            .add_line(DVec3::new(10.0, 0.0, 0.0), DVec3::new(10.0, 5.0, 0.0))
            .unwrap()[0];
        let f = r.face_ids().next().unwrap();
        r.set_face_hidden(f, true).unwrap();
        r.set_layer(&[Pickable::Edge(stray)], Some(off)).unwrap();
        let mut l = doc.layer(off).unwrap().clone();
        l.visible = false;
        doc.set_layer(off, l).unwrap();
        let plan = doc.scene_plan(None).unwrap();
        // The hidden face is gone; its four (visible) edges stay; the stray
        // edge on the switched-off layer is gone.
        assert_eq!(plan.own.face_count(), 0);
        assert_eq!(plan.own.edge_count(), 4);
        assert!(plan.own.edge(stray).is_none());
    }

    #[test]
    fn copies_of_copies_share_their_sources_and_stop_at_the_limit() {
        // Each level holds two copies of the next: 2^21 copies at the bottom.
        let mut doc = Document::new();
        let defs: Vec<DefinitionId> = (0..21)
            .map(|i| doc.create_definition(format!("L{i}"), DefinitionKind::Group))
            .collect();
        doc.context_entities_mut(Some(defs[20]))
            .unwrap()
            .add_line(DVec3::ZERO, DVec3::X)
            .unwrap();
        for w in defs.windows(2) {
            for k in 0..2 {
                let t = DMat4::from_translation(DVec3::Y * f64::from(k));
                doc.add_instance(Some(w[0]), w[1], t, "").unwrap();
            }
        }
        doc.add_instance(None, defs[0], DMat4::IDENTITY, "")
            .unwrap();
        let plan = doc.scene_plan(None).unwrap();
        assert_eq!(plan.sources.len(), 21);
        assert!(plan.incomplete);
        assert_eq!(plan.placements.len(), MAX_PLACEMENTS);
    }
}
