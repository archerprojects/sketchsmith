//! SketchSmith — screen-space selection picking | v1.1.0 | Tuesday 15 December 2026
//!
//! Turns a click or a drag rectangle into the entities it selects.
//!
//! * **Click.** Edges win over faces, as in SketchUp: an edge within the pick
//!   radius of the cursor (6 px by default) and not hidden behind a
//!   face is chosen; otherwise the face under the cursor. With a select
//!   mode ([`pick_kind`]), only that kind is picked: a vertex within its
//!   pick radius (8 px), an edge, or the face under the cursor.
//! * **Window (drag left → right).** Only entities entirely inside the box.
//! * **Crossing (drag right → left).** Anything the box touches.
//!
//! Screen positions are in logical pixels with y down; the caller supplies a
//! projection function (world → screen, `None` if behind the camera).

use smith_geom::intersect::closest_points_segments;
use smith_geom::{DVec2, DVec3};
use smith_model::{EdgeId, Entities, Pickable, SelectKind, VertexId};

use crate::bvh::SegmentBvh;
use crate::scene::SceneIndex;

/// Default edge pick radius in logical pixels.
pub const EDGE_PICK_PX: f64 = 6.0;

/// Vertex pick radius in logical pixels.
pub const VERTEX_PICK_PX: f64 = 8.0;

/// Picks the item of `kind` under the cursor in `entities` alone: the
/// nearest vertex within [`VERTEX_PICK_PX`] not hidden behind a face, an
/// edge as [`pick_click`] chooses one, or the face under the cursor.
pub fn pick_kind(
    entities: &Entities,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
    kind: SelectKind,
) -> Option<Pickable> {
    pick_kind_in(&SceneIndex::plain(entities), origin, dir, px_at, kind)
}

/// [`pick_kind`] through a [`SceneIndex`]. Something found in a group's
/// copy is the group; outside the group being edited, nothing.
pub fn pick_kind_in(
    scene: &SceneIndex,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
    kind: SelectKind,
) -> Option<Pickable> {
    match kind {
        SelectKind::Vertices => pick_vertex_in(scene, origin, dir, px_at).map(Pickable::Vertex),
        SelectKind::Edges => match pick_click_in(scene, origin, dir, px_at) {
            Some(Pickable::Edge(e)) => Some(Pickable::Edge(e)),
            _ => None,
        },
        SelectKind::Faces => scene
            .ray_cast(origin, dir)
            .and_then(|h| scene.resolve(h.copy, Pickable::Face(h.face))),
    }
}

/// The vertex of `entities` nearest the cursor ray within
/// [`VERTEX_PICK_PX`], not hidden behind a face.
pub fn pick_vertex(
    entities: &Entities,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
) -> Option<VertexId> {
    pick_vertex_in(&SceneIndex::plain(entities), origin, dir, px_at)
}

/// [`pick_vertex`] through a [`SceneIndex`]: the open context's own
/// vertices, hidden behind any face, a group's too.
pub fn pick_vertex_in(
    scene: &SceneIndex,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
) -> Option<VertexId> {
    let vertices: &SegmentBvh<VertexId> = scene.vertices();
    let far = scene.ray_cast(origin, dir).map_or(1e12, |h| h.t);
    let mut best: Option<(f64, VertexId)> = None;
    let radius = |t: f64| VERTEX_PICK_PX * px_at(t);
    vertices.near_ray(origin, dir, far, radius, |p, _, v| {
        let t = (p - origin).dot(dir);
        if t <= 0.0 {
            return;
        }
        let off = (origin + dir * t).distance(p);
        let tolerance = VERTEX_PICK_PX * px_at(t);
        if off <= tolerance && t <= far + tolerance && best.is_none_or(|(bt, _)| t < bt) {
            best = Some((t, v));
        }
    });
    best.map(|(_, v)| v)
}

/// The vertices inside a drag rectangle with corners `a` and `b` (screen
/// px).
pub fn pick_rect_vertices(
    entities: &Entities,
    a: DVec2,
    b: DVec2,
    project: impl Fn(DVec3) -> Option<DVec2>,
) -> Vec<Pickable> {
    pick_shape_vertices(entities, &Shape::rect(a, b), project)
}

/// The vertices inside `shape`.
pub fn pick_shape_vertices(
    entities: &Entities,
    shape: &Shape,
    project: impl Fn(DVec3) -> Option<DVec2>,
) -> Vec<Pickable> {
    entities
        .vertex_ids()
        .filter(|v| {
            entities
                .vertex(*v)
                .and_then(|x| project(x.position()))
                .is_some_and(|p| shape.contains(p))
        })
        .map(Pickable::Vertex)
        .collect()
}

/// Picks the entity under the cursor in `entities` alone.
///
/// `origin`/`dir` is the cursor ray; `px_at(t)` is the world size of one
/// pixel at distance `t` along it.
pub fn pick_click(
    entities: &Entities,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
) -> Option<Pickable> {
    pick_click_in(&SceneIndex::plain(entities), origin, dir, px_at)
}

/// [`pick_click`] through a [`SceneIndex`]: the nearest edge or face, in
/// the open context or a group's copy. Something in a copy is the group;
/// outside the group being edited, nothing.
pub fn pick_click_in(
    scene: &SceneIndex,
    origin: DVec3,
    dir: DVec3,
    px_at: impl Fn(f64) -> f64,
) -> Option<Pickable> {
    let face_hit = scene.ray_cast(origin, dir);
    let far = face_hit.map_or(1e12, |h| h.t);
    let ray_end = origin + dir * 1e12;
    let mut best: Option<(f64, Option<u32>, EdgeId)> = None;
    let radius = |t: f64| EDGE_PICK_PX * px_at(t);
    scene.edges_near(origin, dir, far, radius, |a, b, copy, e| {
        let (s, _, on_ray, on_edge) = closest_points_segments(origin, ray_end, a, b);
        let t = s * 1e12;
        let tolerance = EDGE_PICK_PX * px_at(t);
        // Allow an edge lying on the hit face (same depth) but not behind it.
        if on_ray.distance(on_edge) <= tolerance
            && t <= far + tolerance
            && best.is_none_or(|(bt, _, _)| t < bt)
        {
            best = Some((t, copy, e));
        }
    });
    match best {
        Some((_, copy, e)) => scene.resolve(copy, Pickable::Edge(e)),
        None => face_hit.and_then(|h| scene.resolve(h.copy, Pickable::Face(h.face))),
    }
}

/// Entities selected by a drag rectangle with corners `a` and `b` (screen px).
/// `crossing` selects anything touched; otherwise only entities fully inside.
pub fn pick_rect(
    entities: &Entities,
    a: DVec2,
    b: DVec2,
    crossing: bool,
    project: impl Fn(DVec3) -> Option<DVec2>,
) -> Vec<Pickable> {
    pick_shape(entities, &Shape::rect(a, b), crossing, project)
}

/// A selection shape on screen (px, y down): a box, a lasso or a circle.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// An axis-aligned box.
    Rect {
        /// Its lower corner.
        min: DVec2,
        /// Its upper corner.
        max: DVec2,
    },
    /// A closed lasso; inside by the even-odd rule.
    Lasso(Vec<DVec2>),
    /// A circle.
    Circle {
        /// Its centre.
        centre: DVec2,
        /// Its radius.
        radius: f64,
    },
}

impl Shape {
    /// The box with corners `a` and `b`.
    pub fn rect(a: DVec2, b: DVec2) -> Self {
        Self::Rect {
            min: a.min(b),
            max: a.max(b),
        }
    }

    /// Whether `p` lies inside.
    pub fn contains(&self, p: DVec2) -> bool {
        match self {
            Self::Rect { min, max } => p.cmpge(*min).all() && p.cmple(*max).all(),
            Self::Lasso(poly) => poly.len() >= 3 && point_in_polygon(p, poly),
            Self::Circle { centre, radius } => p.distance(*centre) <= *radius,
        }
    }

    /// Whether segment `p–q` crosses the shape's outline.
    fn crosses(&self, p: DVec2, q: DVec2) -> bool {
        match self {
            Self::Rect { min, max } => segment_hits_rect(p, q, *min, *max),
            Self::Lasso(poly) => {
                let n = poly.len();
                n >= 2 && (0..n).any(|i| segments_cross(p, q, poly[i], poly[(i + 1) % n]))
            }
            Self::Circle { centre, radius } => segment_distance(*centre, p, q) <= *radius,
        }
    }

    /// A point of the shape, for telling whether it lies inside a face.
    fn sample(&self) -> Option<DVec2> {
        match self {
            Self::Rect { min, max } => Some((*min + *max) * 0.5),
            Self::Lasso(poly) => poly.first().copied(),
            Self::Circle { centre, .. } => Some(*centre),
        }
    }
}

/// Whether a lasso drawn through `points` (screen px, y down) runs
/// counterclockwise as seen on screen: then it takes what lies wholly
/// inside (a window); clockwise, what it touches (a crossing).
pub fn lasso_is_window(points: &[DVec2]) -> bool {
    let n = points.len();
    let twice_area: f64 = (0..n)
        .map(|i| points[i].perp_dot(points[(i + 1) % n]))
        .sum();
    // With y down, a turn counterclockwise on screen has a negative area.
    twice_area < 0.0
}

/// Entities `shape` selects: with `crossing`, anything it touches;
/// otherwise only what lies wholly inside.
pub fn pick_shape(
    entities: &Entities,
    shape: &Shape,
    crossing: bool,
    project: impl Fn(DVec3) -> Option<DVec2>,
) -> Vec<Pickable> {
    let inside = |p: Option<DVec2>| p.is_some_and(|p| shape.contains(p));
    let mut out = Vec::new();
    for e in entities.edge_ids() {
        let Some((p, q)) = entities.edge_points(e) else {
            continue;
        };
        let (sp, sq) = (project(p), project(q));
        let hit = if crossing {
            inside(sp)
                || inside(sq)
                || matches!((sp, sq), (Some(x), Some(y)) if shape.crosses(x, y))
        } else {
            inside(sp) && inside(sq)
        };
        if hit {
            out.push(Pickable::Edge(e));
        }
    }
    for f in entities.face_ids() {
        let Some(face) = entities.face(f) else {
            continue;
        };
        let pts: Vec<Option<DVec2>> = entities
            .loop_points(face.outer())
            .into_iter()
            .map(&project)
            .collect();
        let hit = if crossing {
            let n = pts.len();
            pts.iter().any(|p| inside(*p))
                || (0..n).any(|i| matches!((pts[i], pts[(i + 1) % n]), (Some(x), Some(y)) if shape.crosses(x, y)))
                || {
                    let poly: Option<Vec<DVec2>> = pts.iter().copied().collect();
                    poly.is_some_and(|poly| {
                        shape.sample().is_some_and(|c| point_in_polygon(c, &poly))
                    })
                }
        } else {
            pts.iter().all(|p| inside(*p))
        };
        if hit {
            out.push(Pickable::Face(f));
        }
    }
    out
}

/// The distance from `c` to segment `p–q`.
fn segment_distance(c: DVec2, p: DVec2, q: DVec2) -> f64 {
    let d = q - p;
    let len2 = d.length_squared();
    let t = if len2 > 0.0 {
        ((c - p).dot(d) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    c.distance(p + d * t)
}

/// Whether segment `p–q` crosses any side of the axis-aligned rectangle.
fn segment_hits_rect(p: DVec2, q: DVec2, min: DVec2, max: DVec2) -> bool {
    let corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];
    (0..4).any(|i| segments_cross(p, q, corners[i], corners[(i + 1) % 4]))
}

fn segments_cross(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let o = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let (d1, d2, d3, d4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    (d1 * d2 <= 0.0) && (d3 * d4 <= 0.0) && !(d1 == 0.0 && d2 == 0.0)
}

fn point_in_polygon(q: DVec2, poly: &[DVec2]) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a.y > q.y) != (b.y > q.y) && q.x < a.x + (q.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    /// Top-down orthographic projection: 10 px per mm, y flipped.
    fn top(p: DVec3) -> Option<DVec2> {
        Some(DVec2::new(p.x * 10.0, -p.y * 10.0))
    }

    #[test]
    fn a_lasso_takes_by_its_direction_and_a_circle_what_it_touches() {
        let m = square();
        // Screen: the square spans x 0..100, y -100..0.
        let ccw_on_screen = vec![
            DVec2::new(-10.0, 10.0),
            DVec2::new(110.0, 10.0),
            DVec2::new(110.0, -110.0),
            DVec2::new(-10.0, -110.0),
        ];
        // Left, right along the bottom, then up: anticlockwise as seen.
        assert!(lasso_is_window(&ccw_on_screen));
        let mut cw = ccw_on_screen.clone();
        cw.reverse();
        assert!(!lasso_is_window(&cw));
        let around = Shape::Lasso(ccw_on_screen);
        let all = pick_shape(&m, &around, false, top);
        assert_eq!(
            all.iter()
                .filter(|p| matches!(p, Pickable::Edge(_)))
                .count(),
            4
        );
        assert_eq!(
            all.iter()
                .filter(|p| matches!(p, Pickable::Face(_)))
                .count(),
            1
        );
        // A small lasso over one corner: window takes nothing, crossing
        // the two edges at it and the face.
        let corner = Shape::Lasso(vec![
            DVec2::new(-5.0, 5.0),
            DVec2::new(5.0, 5.0),
            DVec2::new(5.0, -5.0),
            DVec2::new(-5.0, -5.0),
        ]);
        assert!(pick_shape(&m, &corner, false, top).is_empty());
        let touched = pick_shape(&m, &corner, true, top);
        assert_eq!(
            touched
                .iter()
                .filter(|p| matches!(p, Pickable::Edge(_)))
                .count(),
            2
        );
        assert!(touched.iter().any(|p| matches!(p, Pickable::Face(_))));
        assert_eq!(pick_shape_vertices(&m, &corner, top).len(), 1);
        // A circle in the face's middle touches the face only.
        let mid = Shape::Circle {
            centre: DVec2::new(50.0, -50.0),
            radius: 10.0,
        };
        let c = pick_shape(&m, &mid, true, top);
        assert_eq!(c.len(), 1);
        assert!(matches!(c[0], Pickable::Face(_)));
        // On an edge: the edge and the face.
        let edge = Shape::Circle {
            centre: DVec2::new(50.0, 3.0),
            radius: 5.0,
        };
        assert_eq!(pick_shape(&m, &edge, true, top).len(), 2);
    }

    fn square() -> Entities {
        let mut m = Entities::new();
        m.add_polyline(
            &[
                v(0.0, 0.0, 0.0),
                v(10.0, 0.0, 0.0),
                v(10.0, 10.0, 0.0),
                v(0.0, 10.0, 0.0),
            ],
            true,
        )
        .unwrap();
        m
    }

    #[test]
    fn click_prefers_edge_near_cursor_then_face() {
        let m = square();
        let px = |_t: f64| 0.1; // 0.1 mm per pixel
        // 0.3 mm (3 px) from the bottom edge: the edge.
        let near_edge = pick_click(&m, v(5.0, 0.3, 50.0), -DVec3::Z, px);
        assert!(matches!(near_edge, Some(Pickable::Edge(_))));
        // Middle of the face: the face.
        let mid = pick_click(&m, v(5.0, 5.0, 50.0), -DVec3::Z, px);
        assert!(matches!(mid, Some(Pickable::Face(_))));
        // Outside everything.
        assert_eq!(pick_click(&m, v(50.0, 50.0, 50.0), -DVec3::Z, px), None);
    }

    #[test]
    fn each_mode_picks_only_its_kind() {
        let m = square();
        let px = |_t: f64| 0.1;
        let corner = v(0.5, 0.3, 50.0);
        let pick = |at, kind| pick_kind(&m, at, -DVec3::Z, px, kind);
        // Near a corner: a vertex, an edge, or the face beneath.
        assert!(matches!(
            pick(corner, SelectKind::Vertices),
            Some(Pickable::Vertex(_))
        ));
        assert!(matches!(
            pick(corner, SelectKind::Edges),
            Some(Pickable::Edge(_))
        ));
        assert!(matches!(
            pick(corner, SelectKind::Faces),
            Some(Pickable::Face(_))
        ));
        // The middle of the face: no vertex or edge there.
        let mid = v(5.0, 5.0, 50.0);
        assert_eq!(pick(mid, SelectKind::Vertices), None);
        assert_eq!(pick(mid, SelectKind::Edges), None);
        let inside = pick_rect_vertices(&m, DVec2::new(-10.0, 10.0), DVec2::new(50.0, -110.0), top);
        assert_eq!(inside.len(), 2, "the two left corners");
    }

    #[test]
    fn edge_behind_a_face_is_not_picked() {
        let mut m = square();
        // A line 5 mm below the square, under the cursor.
        m.add_line(v(-5.0, 5.0, -5.0), v(15.0, 5.0, -5.0)).unwrap();
        let hit = pick_click(&m, v(5.0, 5.0, 50.0), -DVec3::Z, |_| 0.1);
        assert!(matches!(hit, Some(Pickable::Face(_))));
    }

    #[test]
    fn window_versus_crossing() {
        let m = square();
        // Box covering the left half only (screen coords).
        let a = DVec2::new(-10.0, 10.0);
        let b = DVec2::new(50.0, -110.0);
        let window = pick_rect(&m, a, b, false, top);
        assert_eq!(window.len(), 1, "only the left edge is fully inside");
        let crossing = pick_rect(&m, a, b, true, top);
        assert_eq!(
            crossing.len(),
            4,
            "left, top and bottom edges plus the face; the right edge is untouched"
        );
    }

    #[test]
    fn crossing_box_inside_a_face_selects_the_face() {
        let m = square();
        let crossing = pick_rect(
            &m,
            DVec2::new(40.0, -40.0),
            DVec2::new(60.0, -60.0),
            true,
            top,
        );
        assert_eq!(crossing.len(), 1);
        assert!(matches!(crossing[0], Pickable::Face(_)));
    }
}
