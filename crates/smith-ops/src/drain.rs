//! SketchSmith — Drain Hole | v1.1.0 | Tuesday 15 December 2026
//!
//! **Drain Hole** ([`drain_hole`]) cuts a round hole through the wall of a
//! part drawn as a shell, from a clicked face into the cavity behind it, as
//! one step:
//!
//! 1. A circle of the given diameter is drawn on the clicked face, about the
//!    clicked point. It must lie wholly inside the face.
//! 2. The wall behind it is found by casting a ray from the centre straight
//!    back through the face (against its normal). The first face hit is the
//!    cavity wall.
//! 3. The cavity check: from a point just past the cavity wall, rays are cast
//!    in fourteen directions (the six axes and the eight diagonals, each
//!    turned slightly so none runs along an edge). Every one must hit a face
//!    from its front, a wall facing back into the space. A ray that escapes,
//!    or meets a face from behind, means the space is open or solid:
//!    refused, "No Cavity Behind This Face".
//! 4. Every point of the circle is carried straight back onto the cavity
//!    wall; each must land on that wall first, inside it. The matching
//!    outline is drawn there (a circle again when the wall is parallel to the
//!    face).
//! 5. Side lines join each point of the circle to its match, making the
//!    hole's sides, and the two discs are removed.
//!
//! Faces must face outward (Orient Faces) for the check to read them. Only
//! the active context's faces count: a closed group is opened first.

use smith_geom::DVec3;
use smith_geom::curve::{Circle, Curve, CurveFrame};
use smith_geom::tolerance::TOL_MERGE;
use smith_model::{Entities, FaceId, ModelError};

/// The refusal when there is no closed space behind the face.
pub const NO_CAVITY: &str = "No Cavity Behind This Face";

/// A drain hole, fully specified.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrainHole {
    /// The face clicked.
    pub face: FaceId,
    /// The hole's centre, on that face.
    pub centre: DVec3,
    /// Diameter, mm.
    pub diameter: f64,
    /// Segments round the hole.
    pub segments: u32,
}

/// Where a hole goes: the circle on the face and its match on the cavity wall.
#[derive(Debug, Clone, PartialEq)]
pub struct HolePlan {
    /// The circle's frame on the clicked face (normal: the face's).
    pub frame: CurveFrame,
    /// The circle's points on the clicked face.
    pub outer: Vec<DVec3>,
    /// Their matches on the cavity wall, in the same order.
    pub inner: Vec<DVec3>,
    /// The cavity wall.
    pub wall: FaceId,
    /// The wall is parallel to the face, so its outline is a circle too.
    pub parallel: bool,
}

fn refuse(text: &str) -> ModelError {
    ModelError::Refused(text.to_owned())
}

/// Möller–Trumbore: the ray parameter of a hit in front of the origin.
fn ray_triangle(origin: DVec3, dir: DVec3, [a, b, c]: [DVec3; 3]) -> Option<f64> {
    let e1 = b - a;
    let e2 = c - a;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() <= f64::EPSILON * e1.length() * e2.length() {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > TOL_MERGE).then_some(t)
}

/// The nearest face along a ray (unit `dir`), leaving out `skip`.
fn cast(
    entities: &Entities,
    origin: DVec3,
    dir: DVec3,
    skip: Option<FaceId>,
) -> Option<(f64, FaceId)> {
    let mut best: Option<(f64, FaceId)> = None;
    for f in entities.face_ids().filter(|f| Some(*f) != skip) {
        for tri in entities.face_triangles(f) {
            if let Some(t) = ray_triangle(origin, dir, tri)
                && best.is_none_or(|(b, _)| t < b)
            {
                best = Some((t, f));
            }
        }
    }
    best
}

/// The distance from `p` to the segment `a`–`b`.
fn segment_distance(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Whether `p`, on face `f`'s plane, lies on the face (not in a hole).
fn on_face(entities: &Entities, f: FaceId, p: DVec3, n: DVec3) -> bool {
    entities.face_triangles(f).iter().any(|&[a, b, c]| {
        let inside = |x: DVec3, y: DVec3| (y - x).cross(p - x).dot(n) >= -TOL_MERGE * TOL_MERGE;
        let wound = (b - a).cross(c - a).dot(n) >= 0.0;
        if wound {
            inside(a, b) && inside(b, c) && inside(c, a)
        } else {
            inside(a, c) && inside(c, b) && inside(b, a)
        }
    })
}

/// The closest any of face `f`'s loop edges comes to `p`.
fn edge_clearance(entities: &Entities, f: FaceId, p: DVec3) -> f64 {
    let Some(face) = entities.face(f) else {
        return 0.0;
    };
    face.loops()
        .flat_map(|l| {
            let pts = entities.loop_points(l);
            let n = pts.len();
            (0..n)
                .map(|i| segment_distance(p, pts[i], pts[(i + 1) % n]))
                .collect::<Vec<_>>()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Fourteen directions, each turned slightly off the axes and diagonals.
fn probe_directions() -> Vec<DVec3> {
    let turn = DVec3::new(0.0123, 0.0271, 0.0389);
    let mut dirs = Vec::with_capacity(14);
    for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
        dirs.push(axis);
        dirs.push(-axis);
    }
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                dirs.push(DVec3::new(x, y, z));
            }
        }
    }
    dirs.into_iter().map(|d| (d + turn).normalize()).collect()
}

/// Whether `p` lies in a closed space: every probe hits a face from its front.
fn enclosed(entities: &Entities, p: DVec3) -> bool {
    probe_directions().into_iter().all(|d| {
        let mut best: Option<(f64, FaceId)> = None;
        for f in entities.face_ids() {
            for tri in entities.face_triangles(f) {
                if let Some(t) = ray_triangle(p, d, tri)
                    && best.is_none_or(|(b, _)| t < b)
                {
                    best = Some((t, f));
                }
            }
        }
        best.and_then(|(_, f)| entities.face(f))
            .is_some_and(|face| face.plane().normal().dot(d) < 0.0)
    })
}

/// Works out where `hole` goes, or why it cannot.
///
/// # Errors
/// [`ModelError::NoSuchEntity`]; [`ModelError::NonFinite`];
/// [`ModelError::Refused`] when the hole does not fit the face or the cavity
/// wall, or when there is no cavity behind the face ([`NO_CAVITY`]).
pub fn plan(entities: &Entities, hole: &DrainHole) -> Result<HolePlan, ModelError> {
    if !hole.diameter.is_finite() || !hole.centre.is_finite() {
        return Err(ModelError::NonFinite);
    }
    let radius = hole.diameter / 2.0;
    if radius <= TOL_MERGE {
        return Err(refuse("The Diameter Is Too Small"));
    }
    if hole.segments < 3 {
        return Err(refuse("A Hole Needs at Least 3 Segments"));
    }
    let face = entities.face(hole.face).ok_or(ModelError::NoSuchEntity)?;
    let n = face.plane().normal();
    let anchor = entities
        .loop_points(face.outer())
        .first()
        .copied()
        .ok_or(ModelError::NoSuchEntity)?;
    let centre = hole.centre - n * n.dot(hole.centre - anchor);
    if !on_face(entities, hole.face, centre, n)
        || edge_clearance(entities, hole.face, centre) <= radius + TOL_MERGE
    {
        return Err(refuse("The Hole Does Not Fit This Face"));
    }

    let back = -n;
    let (depth, wall) =
        cast(entities, centre, back, Some(hole.face)).ok_or_else(|| refuse(NO_CAVITY))?;
    let wall_face = entities.face(wall).ok_or(ModelError::NoSuchEntity)?;
    let m = wall_face.plane().normal();
    // The wall must face into the space behind it, and that space be closed.
    if m.dot(back) <= 0.0 || !enclosed(entities, centre + back * (depth + 10.0 * TOL_MERGE)) {
        return Err(refuse(NO_CAVITY));
    }

    let x_axis = n.any_orthonormal_vector();
    let frame = CurveFrame::new(centre, x_axis, n)?;
    let step = std::f64::consts::TAU / f64::from(hole.segments);
    let outer: Vec<DVec3> = (0..hole.segments)
        .map(|i| frame.point_at(radius, step * f64::from(i)))
        .collect();
    let mut inner = Vec::with_capacity(outer.len());
    for p in &outer {
        match cast(entities, *p, back, Some(hole.face)) {
            Some((t, f)) if f == wall => inner.push(*p + back * t),
            _ => return Err(refuse("The Hole Does Not Fit the Cavity Wall")),
        }
    }
    let wall_centre = centre + back * depth;
    let reach = inner
        .iter()
        .map(|q| q.distance(wall_centre))
        .fold(0.0, f64::max);
    if edge_clearance(entities, wall, wall_centre) <= reach + TOL_MERGE {
        return Err(refuse("The Hole Does Not Fit the Cavity Wall"));
    }
    Ok(HolePlan {
        frame,
        outer,
        inner,
        wall,
        parallel: m.dot(n).abs() >= 1.0 - 1e-9,
    })
}

/// The face whose outer loop is exactly the points `ring` (in any order).
fn disc(entities: &Entities, ring: &[DVec3]) -> Option<FaceId> {
    entities.face_ids().find(|f| {
        entities.face(*f).is_some_and(|face| {
            face.inner().is_empty() && {
                let pts = entities.loop_points(face.outer());
                pts.len() == ring.len()
                    && pts
                        .iter()
                        .all(|p| ring.iter().any(|q| q.distance(*p) <= TOL_MERGE))
            }
        })
    })
}

/// Cuts the drain hole. The caller wraps it in a transaction (one undo step).
///
/// # Errors
/// As [`plan`]; errors from drawing.
pub fn drain_hole(entities: &mut Entities, hole: &DrainHole) -> Result<(), ModelError> {
    let plan = plan(entities, hole)?;
    let radius = hole.diameter / 2.0;
    entities.add_curve(
        Curve::Circle(Circle::new(plan.frame, radius)?),
        hole.segments,
    )?;
    if plan.parallel {
        let depth = plan.inner[0].distance(plan.outer[0]);
        let frame = CurveFrame::new(
            plan.frame.center() - plan.frame.normal() * depth,
            plan.frame.x_axis(),
            plan.frame.normal(),
        )?;
        entities.add_curve(Curve::Circle(Circle::new(frame, radius)?), hole.segments)?;
    } else {
        entities.add_polyline(&plan.inner, true)?;
    }
    for (a, b) in plan.outer.iter().zip(&plan.inner) {
        entities.add_line(*a, *b)?;
    }
    for ring in [&plan.outer, &plan.inner] {
        if let Some(f) = disc(entities, ring) {
            entities.erase_face(f)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use smith_model::{FaceAttributes, ImportCounts};

    /// The six faces of a box from `lo` to `hi`, facing out (or in).
    fn cube(m: &mut Entities, lo: DVec3, hi: DVec3, outward: bool) {
        let c = |x: bool, y: bool, z: bool| {
            DVec3::new(
                if x { hi.x } else { lo.x },
                if y { hi.y } else { lo.y },
                if z { hi.z } else { lo.z },
            )
        };
        let quads = [
            [
                c(false, false, true),
                c(true, false, true),
                c(true, true, true),
                c(false, true, true),
            ],
            [
                c(false, false, false),
                c(false, true, false),
                c(true, true, false),
                c(true, false, false),
            ],
            [
                c(true, false, false),
                c(true, true, false),
                c(true, true, true),
                c(true, false, true),
            ],
            [
                c(false, false, false),
                c(false, false, true),
                c(false, true, true),
                c(false, true, false),
            ],
            [
                c(false, true, false),
                c(false, true, true),
                c(true, true, true),
                c(true, true, false),
            ],
            [
                c(false, false, false),
                c(true, false, false),
                c(true, false, true),
                c(false, false, true),
            ],
        ];
        let mut counts = ImportCounts::default();
        for mut q in quads {
            if !outward {
                q.reverse();
            }
            m.add_polygon(&q, &FaceAttributes::default(), &mut counts);
        }
    }

    fn face_at(m: &Entities, p: DVec3, n: DVec3) -> FaceId {
        m.face_ids()
            .find(|f| {
                let face = m.face(*f).unwrap();
                face.plane().normal().dot(n) > 0.999 && on_face(m, *f, p, n)
            })
            .expect("a face there")
    }

    fn shell() -> Entities {
        let mut m = Entities::default();
        cube(&mut m, DVec3::ZERO, DVec3::splat(20.0), true);
        cube(&mut m, DVec3::splat(2.0), DVec3::splat(18.0), false);
        m
    }

    fn hole(m: &Entities, diameter: f64) -> DrainHole {
        let centre = DVec3::new(10.0, 10.0, 20.0);
        DrainHole {
            face: face_at(m, centre, DVec3::Z),
            centre,
            diameter,
            segments: 24,
        }
    }

    #[test]
    fn a_hole_cuts_through_the_wall_into_the_cavity() {
        let mut m = shell();
        let faces_before = m.face_ids().count();
        let h = hole(&m, 3.0);
        drain_hole(&mut m, &h).unwrap();
        // 24 sides added; both discs gone (the top and the cavity's top
        // each become a ring).
        assert_eq!(m.face_ids().count(), faces_before + 24);
        assert!(disc(&m, &plan_points(1.5, 20.0)).is_none());
        assert!(disc(&m, &plan_points(1.5, 18.0)).is_none());
        // A ray down the middle passes through both walls into the cavity.
        assert!(
            cast(&m, DVec3::new(10.0, 10.0, 25.0), -DVec3::Z, None).is_some_and(|(t, _)| t > 7.0)
        );
        // Every edge has two faces: still closed.
        for e in m.edge_ids() {
            assert_eq!(m.edge(e).unwrap().faces().len(), 2, "edge {e:?}");
        }
    }

    fn plan_points(r: f64, z: f64) -> Vec<DVec3> {
        let frame = CurveFrame::new(
            DVec3::new(10.0, 10.0, z),
            DVec3::Z.any_orthonormal_vector(),
            DVec3::Z,
        )
        .unwrap();
        let step = std::f64::consts::TAU / 24.0;
        (0..24)
            .map(|i| frame.point_at(r, step * f64::from(i)))
            .collect()
    }

    #[test]
    fn a_solid_block_has_no_cavity() {
        let mut m = Entities::default();
        cube(&mut m, DVec3::ZERO, DVec3::splat(20.0), true);
        let h = hole(&m, 3.0);
        assert_eq!(drain_hole(&mut m, &h), Err(refuse(NO_CAVITY)));
    }

    #[test]
    fn a_lone_face_has_no_cavity() {
        let mut m = Entities::default();
        let mut counts = ImportCounts::default();
        m.add_polygon(
            &[
                DVec3::new(0.0, 0.0, 20.0),
                DVec3::new(20.0, 0.0, 20.0),
                DVec3::new(20.0, 20.0, 20.0),
                DVec3::new(0.0, 20.0, 20.0),
            ],
            &FaceAttributes::default(),
            &mut counts,
        );
        let h = hole(&m, 3.0);
        assert_eq!(plan(&m, &h), Err(refuse(NO_CAVITY)));
    }

    #[test]
    fn a_hole_wider_than_the_face_or_the_cavity_is_refused() {
        let m = shell();
        assert_eq!(
            plan(&m, &hole(&m, 25.0)),
            Err(refuse("The Hole Does Not Fit This Face"))
        );
        assert_eq!(
            plan(&m, &hole(&m, 17.0)),
            Err(refuse("The Hole Does Not Fit the Cavity Wall"))
        );
    }
}
