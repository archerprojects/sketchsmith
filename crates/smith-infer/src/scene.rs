//! SketchSmith — snapping and picking index | v1.1.0 | Tuesday 15 December 2026
//!
//! A [`SceneIndex`] is what picking and inference search in the open
//! context: its own geometry, and the geometry of the groups and components
//! shown in it, from a [`ScenePlan`]. Each definition's faces and edges are
//! indexed once ([`FaceBvh`], [`SegmentBvh`]) in its own coordinates; each
//! copy is a placement whose box sits in an index of its own. A query finds
//! the copies its ray could touch, carries the ray into each one's
//! coordinates, searches that definition's index, and carries what it
//! finds back. Memory and building time follow the distinct geometry, not
//! the number of copies.
//!
//! A hit or edge found in a copy names the copy ([`RayHit::copy`]); the copy
//! names the group it belongs to in the open context
//! ([`SceneIndex::resolve`]), or none for geometry outside the group being
//! edited, which can be snapped to but not picked.

use smith_geom::curve::Curve;
use smith_geom::{DMat3, DMat4, DVec3};
use smith_model::{
    EdgeId, Entities, FaceId, Guide, GuideId, InstanceId, Pickable, ScenePlan, VertexId,
};
use smith_ops::modify::LinesOf;

use crate::bvh::{FaceBvh, SegmentBvh};
use crate::pick::RayHit;

/// One definition's (or level's) geometry, indexed in its own coordinates.
#[derive(Debug, Clone, Default)]
struct Source {
    entities: Entities,
    faces: FaceBvh,
    edges: SegmentBvh<EdgeId>,
}

impl Source {
    fn new(entities: Entities) -> Self {
        Self {
            faces: FaceBvh::build(&entities),
            edges: SegmentBvh::edges(&entities),
            entities,
        }
    }
}

/// One copy of a source.
#[derive(Debug, Clone, Copy)]
struct Copy {
    source: u32,
    /// Source coordinates to the context's.
    m: DMat4,
    /// The context's coordinates to the source's.
    inv: DMat4,
    /// Normals into the context's coordinates (inverse transpose).
    normals: DMat3,
    /// How much the copy's transform can shrink a length, at most: a
    /// distance in the context divided by this or less is the distance in
    /// the source.
    shrink: f64,
    owner: Option<InstanceId>,
}

/// The open context's geometry and its groups', for picking and inference
/// (see the module documentation).
#[derive(Debug, Clone, Default)]
pub struct SceneIndex {
    own: Source,
    /// Vertices picked in Vertices mode: the context's own, all of them.
    vertices: SegmentBvh<VertexId>,
    sources: Vec<Source>,
    copies: Vec<Copy>,
    /// Each copy's box in the context's coordinates.
    boxes: SegmentBvh<u32>,
    /// Guides from groups and from outside an open group, moved into place.
    guides: Vec<Guide>,
    incomplete: bool,
}

/// Where a query found something: the context's own geometry, or a copy.
pub type Copied = Option<u32>;

impl SceneIndex {
    /// The index of `plan`; `all` is the context itself (every vertex,
    /// hidden ones too, is picked from it).
    pub fn build(plan: ScenePlan, all: &Entities) -> Self {
        let sources: Vec<Source> = plan.sources.into_iter().map(Source::new).collect();
        let copies: Vec<Copy> = plan
            .placements
            .iter()
            .map(|p| {
                let m3 = DMat3::from_mat4(p.transform);
                Copy {
                    source: u32::try_from(p.source).unwrap_or(u32::MAX),
                    m: p.transform,
                    inv: p.transform.inverse(),
                    normals: m3.inverse().transpose(),
                    shrink: shrink(m3),
                    owner: p.owner,
                }
            })
            .collect();
        let boxes = SegmentBvh::boxes(copies.iter().enumerate().filter_map(|(i, c)| {
            let (lo, hi) = sources.get(c.source as usize)?.entities.bounds()?;
            let (mut a, mut b) = (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN));
            for k in 0..8 {
                let p = c.m.transform_point3(DVec3::new(
                    if k & 1 == 0 { lo.x } else { hi.x },
                    if k & 2 == 0 { lo.y } else { hi.y },
                    if k & 4 == 0 { lo.z } else { hi.z },
                ));
                a = a.min(p);
                b = b.max(p);
            }
            Some((a, b, u32::try_from(i).ok()?))
        }));
        Self {
            own: Source::new(plan.own),
            vertices: SegmentBvh::vertices(all),
            sources,
            copies,
            boxes,
            guides: plan.guides,
            incomplete: plan.incomplete,
        }
    }

    /// The index of `entities` alone, with no groups.
    pub fn plain(entities: &Entities) -> Self {
        Self {
            own: Source::new(entities.clone()),
            vertices: SegmentBvh::vertices(entities),
            ..Self::default()
        }
    }

    /// The context's own geometry that can be seen.
    pub fn own(&self) -> &Entities {
        &self.own.entities
    }

    /// The context's vertex index.
    pub fn vertices(&self) -> &SegmentBvh<VertexId> {
        &self.vertices
    }

    /// Whether some copies were left out (too many, or nested too deep).
    pub fn incomplete(&self) -> bool {
        self.incomplete
    }

    /// How many copies of groups are placed.
    pub fn copy_count(&self) -> usize {
        self.copies.len()
    }

    /// How many distinct definitions' geometry is indexed.
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    /// Faces indexed, counting each definition's once.
    pub fn indexed_triangles(&self) -> usize {
        self.own.faces.triangle_count()
            + self
                .sources
                .iter()
                .map(|s| s.faces.triangle_count())
                .sum::<usize>()
    }

    fn copy(&self, c: u32) -> Option<(&Copy, &Source)> {
        let copy = self.copies.get(c as usize)?;
        Some((copy, self.sources.get(copy.source as usize)?))
    }

    /// What picking names for `p` found in `copy`: `p` itself in the
    /// context's own geometry, else the group the copy belongs to, or
    /// `None` outside the group being edited.
    pub fn resolve(&self, copy: Copied, p: Pickable) -> Option<Pickable> {
        match copy {
            None => Some(p),
            Some(c) => self
                .copies
                .get(c as usize)
                .and_then(|x| x.owner)
                .map(Pickable::Instance),
        }
    }

    /// Whether `copy` is geometry outside the group being edited.
    pub fn is_outside(&self, copy: Copied) -> bool {
        copy.and_then(|c| self.copies.get(c as usize))
            .is_some_and(|x| x.owner.is_none())
    }

    /// The nearest face hit along the ray from `origin` along `dir`, in the
    /// context's own geometry or any copy.
    pub fn ray_cast(&self, origin: DVec3, dir: DVec3) -> Option<RayHit> {
        let mut best = self.own.faces.ray_cast(origin, dir);
        self.boxes.near_ray(
            origin,
            dir,
            f64::INFINITY,
            |_| 0.0,
            |_, _, c| {
                let Some((copy, source)) = self.copy(c) else {
                    return;
                };
                // The same ray in the copy's coordinates: its parameter t is
                // the same along both.
                let lo = copy.inv.transform_point3(origin);
                let ld = copy.inv.transform_vector3(dir);
                if let Some(h) = source.faces.ray_cast(lo, ld)
                    && best.is_none_or(|b| h.t < b.t)
                {
                    best = Some(RayHit {
                        t: h.t,
                        point: origin + dir * h.t,
                        face: h.face,
                        copy: Some(c),
                    });
                }
            },
        );
        best
    }

    /// The face `face` of `copy` (or of the context), in the context's
    /// coordinates: its unit normal.
    pub fn face_normal(&self, copy: Copied, face: FaceId) -> Option<DVec3> {
        match copy {
            None => self.own.entities.face(face).map(|f| f.plane().normal()),
            Some(c) => {
                let (copy, source) = self.copy(c)?;
                let n = source.entities.face(face)?.plane().normal();
                (copy.normals * n).try_normalize()
            }
        }
    }

    /// The area-weighted centre of face `face` of `copy` (or of the
    /// context), in the context's coordinates.
    pub fn face_centroid(&self, copy: Copied, face: FaceId) -> Option<DVec3> {
        match copy {
            None => crate::infer::face_centroid(&self.own.entities, face),
            Some(c) => {
                let (copy, source) = self.copy(c)?;
                let p = crate::infer::face_centroid(&source.entities, face)?;
                Some(copy.m.transform_point3(p))
            }
        }
    }

    /// Visits every edge, in the context and in copies, whose segment may
    /// come within `radius(t)` of the ray at depth `t` up to `far`, with
    /// its end points in the context's coordinates (see
    /// [`SegmentBvh::near_ray`]; `dir` is a unit vector).
    pub fn edges_near(
        &self,
        origin: DVec3,
        dir: DVec3,
        far: f64,
        radius: impl Fn(f64) -> f64,
        mut visit: impl FnMut(DVec3, DVec3, Copied, EdgeId),
    ) {
        self.own
            .edges
            .near_ray(origin, dir, far, &radius, |a, b, e| visit(a, b, None, e));
        self.copies_near(origin, dir, far, &radius, |c, copy, source| {
            let Some((lo, ld, len)) = local_ray(copy, origin, dir) else {
                return;
            };
            let k = copy.shrink.max(f64::MIN_POSITIVE);
            source.edges.near_ray(
                lo,
                ld,
                far * len,
                |t| radius(t / len) / k,
                |a, b, e| {
                    visit(
                        copy.m.transform_point3(a),
                        copy.m.transform_point3(b),
                        Some(c),
                        e,
                    );
                },
            );
        });
    }

    /// Visits each copy whose box may come within `radius(t)` of the ray.
    fn copies_near(
        &self,
        origin: DVec3,
        dir: DVec3,
        far: f64,
        radius: &impl Fn(f64) -> f64,
        mut visit: impl FnMut(u32, &Copy, &Source),
    ) {
        self.boxes.near_ray(origin, dir, far, radius, |_, _, c| {
            if let Some((copy, source)) = self.copy(c) {
                visit(c, copy, source);
            }
        });
    }

    /// The true curves (arcs and circles) of the context, and of copies
    /// whose box may come within `radius(t)` of the ray, in the context's
    /// coordinates, each with the entity a snap to it names.
    pub fn curves_near(
        &self,
        origin: DVec3,
        dir: DVec3,
        radius: impl Fn(f64) -> f64,
        mut visit: impl FnMut(&Curve, Option<Pickable>),
    ) {
        let own = &self.own.entities;
        for c in own.curve_ids() {
            if let Some(rec) = own.curve(c) {
                visit(rec.curve(), rec.edges().first().map(|e| Pickable::Edge(*e)));
            }
        }
        self.copies_near(origin, dir, f64::INFINITY, &radius, |_, copy, source| {
            let e = &source.entities;
            let names = copy.owner.map(Pickable::Instance);
            for id in e.curve_ids() {
                if let Some(curve) = e.curve(id).and_then(|r| r.curve().transformed(&copy.m)) {
                    visit(&curve, names);
                }
            }
        });
    }

    /// Every guide: the context's own, with its id, then those laid in from
    /// groups and from outside an open group, with none (there to see and
    /// snap to, not to erase).
    pub fn guides(&self) -> impl Iterator<Item = (Option<GuideId>, &Guide)> + '_ {
        self.own
            .entities
            .guides()
            .map(|(id, g)| (Some(id), g))
            .chain(self.guides.iter().map(|g| (None, g)))
    }
}

impl LinesOf for SceneIndex {
    /// The edges of every copy belonging to group `owner`, as end points in
    /// the context's coordinates.
    fn lines_of(&self, owner: InstanceId) -> Vec<[DVec3; 2]> {
        let mut out = Vec::new();
        for copy in self.copies.iter().filter(|c| c.owner == Some(owner)) {
            let Some(source) = self.sources.get(copy.source as usize) else {
                continue;
            };
            let e = &source.entities;
            out.extend(
                e.edge_ids()
                    .filter_map(|x| e.edge_points(x))
                    .map(|(a, b)| [copy.m.transform_point3(a), copy.m.transform_point3(b)]),
            );
        }
        out
    }
}

/// The ray from `origin` along unit `dir` in `copy`'s coordinates: its
/// origin, unit direction, and how much longer it is there (a depth `t` in
/// the context is `t * len` in the copy).
fn local_ray(copy: &Copy, origin: DVec3, dir: DVec3) -> Option<(DVec3, DVec3, f64)> {
    let l = copy.inv.transform_vector3(dir);
    let len = l.length();
    (len > 0.0 && len.is_finite()).then(|| (copy.inv.transform_point3(origin), l / len, len))
}

/// A factor `m` scales every length by at least: a bound on its smallest
/// singular value σ₃ = |det| / (σ₁σ₂), with σ₁σ₂ ≤ (σ₁² + σ₂²) / 2, at most
/// half the sum of its squared entries.
fn shrink(m: DMat3) -> f64 {
    let sq = m.x_axis.length_squared() + m.y_axis.length_squared() + m.z_axis.length_squared();
    (2.0 * m.determinant().abs() / sq.max(f64::MIN_POSITIVE)).max(0.0)
}

#[cfg(test)]
mod tests {
    use smith_geom::{DMat4, DVec2};
    use smith_model::{DefinitionId, DefinitionKind, Document};

    use super::*;
    use crate::infer::{DrawingAxes, Kind, Lock, Query, SnapFilter, infer};
    use crate::select::pick_click_in;

    fn v(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    /// Looking straight down: 10 px per mm.
    fn top(p: DVec3) -> Option<DVec2> {
        Some(DVec2::new(p.x * 10.0, -p.y * 10.0))
    }

    /// A 10 mm square face in a new group's definition.
    fn square_group(doc: &mut Document) -> DefinitionId {
        let def = doc.create_definition("Square", DefinitionKind::Group);
        doc.context_entities_mut(Some(def))
            .unwrap()
            .add_polyline(
                &[
                    v(0.0, 0.0, 0.0),
                    v(10.0, 0.0, 0.0),
                    v(10.0, 10.0, 0.0),
                    v(0.0, 10.0, 0.0),
                ],
                true,
            )
            .unwrap();
        def
    }

    fn snap_at(scene: &SceneIndex, x: f64, y: f64) -> crate::infer::Inference {
        let (filter, axes) = (SnapFilter::default(), DrawingAxes::default());
        infer(&Query {
            scene,
            origin: v(x, y, 100.0),
            dir: -DVec3::Z,
            cursor: DVec2::new(x * 10.0, -y * 10.0),
            to_screen: &top,
            last: None,
            axes: &axes,
            reference_edge: None,
            tracked: &[],
            tangent: None,
            lock: Lock::None,
            filter: &filter,
            only: None,
            fallback: DVec3::ZERO,
            box_centres: &[],
            guides: true,
        })
    }

    fn px(_: f64) -> f64 {
        0.1
    }

    #[test]
    fn a_snap_onto_a_turned_scaled_mirrored_copy_lands_in_place() {
        let mut doc = Document::new();
        let def = square_group(&mut doc);
        // Turned a quarter, stretched 2× along its x, mirrored in its y,
        // moved 100 mm along x.
        let m = DMat4::from_translation(v(100.0, 0.0, 0.0))
            * DMat4::from_rotation_z(std::f64::consts::FRAC_PI_2)
            * DMat4::from_scale(v(2.0, -1.0, 1.0));
        let i = doc.add_instance(None, def, m, "").unwrap();
        let scene = SceneIndex::build(doc.scene_plan(None).unwrap(), doc.root());
        // The square's corner (10, 10) lands at (110, 20).
        let corner = m.transform_point3(v(10.0, 10.0, 0.0));
        assert!((corner - v(110.0, 20.0, 0.0)).length() < 1e-9);
        let r = snap_at(&scene, corner.x + 0.05, corner.y - 0.05);
        assert_eq!(r.kind, Kind::Endpoint);
        assert!((r.point - corner).length() < 1e-9);
        assert_eq!(r.entity, Some(Pickable::Instance(i)));
        // On the face: the group, with the face's normal carried through
        // the mirror (still along ±Z).
        let r = snap_at(&scene, 105.0, 5.0);
        assert_eq!(r.entity, Some(Pickable::Instance(i)));
        assert!(r.normal.is_some_and(|n| (n.z.abs() - 1.0).abs() < 1e-9));
        // And a click there picks the group.
        assert_eq!(
            pick_click_in(&scene, v(105.0, 5.0, 50.0), -DVec3::Z, px),
            Some(Pickable::Instance(i))
        );
        // Past the copy's end, nothing.
        assert_eq!(
            pick_click_in(&scene, v(115.0, 5.0, 50.0), -DVec3::Z, px),
            None
        );
    }

    #[test]
    fn a_pick_twenty_groups_deep_names_the_top_group() {
        let mut doc = Document::new();
        let deepest = square_group(&mut doc);
        let mut inner = deepest;
        for k in 0..20 {
            let outer = doc.create_definition(format!("L{k}"), DefinitionKind::Group);
            doc.add_instance(
                Some(outer),
                inner,
                DMat4::from_translation(v(1.0, 0.0, 0.0)),
                "",
            )
            .unwrap();
            inner = outer;
        }
        let top_group = doc.add_instance(None, inner, DMat4::IDENTITY, "").unwrap();
        let scene = SceneIndex::build(doc.scene_plan(None).unwrap(), doc.root());
        // Twenty steps of 1 mm: the square spans x 20..30.
        assert_eq!(
            pick_click_in(&scene, v(25.0, 5.0, 50.0), -DVec3::Z, px),
            Some(Pickable::Instance(top_group))
        );
        assert_eq!(
            pick_click_in(&scene, v(5.0, 5.0, 50.0), -DVec3::Z, px),
            None
        );
    }

    #[test]
    fn outside_an_open_group_is_snapped_to_but_never_picked() {
        let mut doc = Document::new();
        let def = square_group(&mut doc);
        // A square in the root too, at x 50..60.
        doc.root_mut()
            .add_polyline(
                &[
                    v(50.0, 0.0, 0.0),
                    v(60.0, 0.0, 0.0),
                    v(60.0, 10.0, 0.0),
                    v(50.0, 10.0, 0.0),
                ],
                true,
            )
            .unwrap();
        let i = doc.add_instance(None, def, DMat4::IDENTITY, "").unwrap();
        let plan = doc.scene_plan_in(&[i]).unwrap();
        let inside = doc.context(Some(def)).unwrap();
        let scene = SceneIndex::build(plan, inside);
        let r = snap_at(&scene, 60.05, 9.95);
        assert_eq!(r.kind, Kind::Endpoint);
        assert!((r.point - v(60.0, 10.0, 0.0)).length() < 1e-9);
        assert_eq!(r.entity, None);
        assert_eq!(
            pick_click_in(&scene, v(55.0, 5.0, 50.0), -DVec3::Z, px),
            None
        );
        // The open group's own face is picked as itself.
        assert!(matches!(
            pick_click_in(&scene, v(5.0, 5.0, 50.0), -DVec3::Z, px),
            Some(Pickable::Face(_))
        ));
    }

    #[test]
    fn many_copies_index_one_definition_once() {
        let mut doc = Document::new();
        let def = square_group(&mut doc);
        let ids: Vec<InstanceId> = (0..500)
            .map(|k| {
                let t = DMat4::from_translation(v(20.0 * f64::from(k), 0.0, 0.0));
                doc.add_instance(None, def, t, "").unwrap()
            })
            .collect();
        let scene = SceneIndex::build(doc.scene_plan(None).unwrap(), doc.root());
        assert_eq!(scene.copy_count(), 500);
        assert_eq!(scene.source_count(), 1);
        assert_eq!(scene.indexed_triangles(), 2);
        // The 300th copy, at x 6000..6010, is found and named.
        assert_eq!(
            pick_click_in(&scene, v(6005.0, 5.0, 50.0), -DVec3::Z, px),
            Some(Pickable::Instance(ids[300]))
        );
        assert_eq!(scene.lines_of(ids[300]).len(), 4);
    }
}
