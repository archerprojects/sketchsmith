//! SketchSmith — Drain Hole tool | v1.1.0 | Tuesday 15 December 2026
//!
//! Click a face of a part drawn as a shell: a round hole of the Diameter
//! (default 3 mm) is cut through the wall into the cavity behind it, as one
//! undo step ([`smith_ops::drain`]). Where there is no closed space behind
//! the face, the tool refuses: "No Cavity Behind This Face". While the
//! cursor is over a face the hole is previewed there, in red when it cannot
//! be cut.
//!
//! Typed input: a length sets the Diameter, `Ns` the segment count (default
//! 24). Just after a hole, either redefines it.

use smith_geom::DVec3;
use smith_geom::curve::DEFAULT_CIRCLE_SEGMENTS;
use smith_infer::infer::Inference;
use smith_infer::units::TypedValue;
use smith_model::{FaceId, Pickable};
use smith_ops::drain::{DrainHole, plan};
use smith_ops::draw::DrawOp;

use crate::{Ctx, Field, Input, Outcome, Preview, Tool, as_count, open_outline};

/// The Diameter a new hole starts with, mm.
pub const DEFAULT_DIAMETER: f64 = 3.0;

/// The Drain Hole tool.
#[derive(Debug)]
pub struct DrainHoleTool {
    diameter: f64,
    segments: u32,
    /// The face and point under the cursor.
    hover: Option<(FaceId, DVec3)>,
    /// The hole under the cursor cannot be cut.
    bad: bool,
    done: Option<DrainHole>,
    /// The Operation Inputs shows `done` (until accepted).
    shown: bool,
}

impl Default for DrainHoleTool {
    fn default() -> Self {
        Self {
            diameter: DEFAULT_DIAMETER,
            segments: DEFAULT_CIRCLE_SEGMENTS,
            hover: None,
            bad: false,
            done: None,
            shown: false,
        }
    }
}

fn face_under(inf: &Inference) -> Option<(FaceId, DVec3)> {
    match inf.entity {
        Some(Pickable::Face(f)) => Some((f, inf.point)),
        _ => None,
    }
}

impl DrainHoleTool {
    fn hole(&self, face: FaceId, centre: DVec3) -> DrainHole {
        DrainHole {
            face,
            centre,
            diameter: self.diameter,
            segments: self.segments,
        }
    }

    fn shown_done(&self) -> Option<DrainHole> {
        self.done.filter(|_| self.shown)
    }

    /// Redefines the last hole with the current Diameter and segments.
    fn redefine(&mut self) -> Outcome {
        match self.shown_done() {
            Some(d) => {
                let hole = self.hole(d.face, d.centre);
                self.done = Some(hole);
                Outcome::Redefine(DrawOp::DrainHole(hole))
            }
            None => Outcome::Nothing,
        }
    }
}

impl Tool for DrainHoleTool {
    fn name(&self) -> &'static str {
        "Drain Hole"
    }

    fn handle(&mut self, input: Input, ctx: &Ctx<'_>) -> Outcome {
        match input {
            Input::Hover(inf) => {
                self.hover = face_under(&inf);
                self.bad = self
                    .hover
                    .is_some_and(|(f, p)| plan(ctx.entities, &self.hole(f, p)).is_err());
                Outcome::Nothing
            }
            Input::Click(inf) => {
                let Some((face, centre)) = face_under(&inf) else {
                    return Outcome::Message("Click a face.".into());
                };
                let hole = self.hole(face, centre);
                match plan(ctx.entities, &hole) {
                    Ok(_) => {
                        self.done = Some(hole);
                        self.shown = true;
                        Outcome::Commit(DrawOp::DrainHole(hole))
                    }
                    Err(e) => Outcome::Message(format!("{e}.")),
                }
            }
            Input::Typed(TypedValue::Length(d)) => {
                if d <= 0.0 || !d.is_finite() {
                    return Outcome::Message("The diameter must be more than 0.".into());
                }
                self.diameter = d;
                self.redefine()
            }
            Input::Typed(TypedValue::Segments(n)) => {
                if n < 3 {
                    return Outcome::Message("A hole needs at least 3 segments.".into());
                }
                self.segments = n;
                self.redefine()
            }
            Input::Typed(_) => Outcome::Message(
                "Drain Hole takes a diameter or a segment count (e.g. 24s).".into(),
            ),
            Input::Toggle | Input::Finish => Outcome::Nothing,
        }
    }

    fn cancel(&mut self) -> bool {
        false
    }

    fn last_point(&self) -> Option<DVec3> {
        None
    }

    fn warns(&self) -> bool {
        self.bad
    }

    fn preview(&self, ctx: &Ctx<'_>) -> Preview {
        let mut p = Preview::default();
        let Some((face, centre)) = self.hover else {
            return p;
        };
        let Some(f) = ctx.entities.face(face) else {
            return p;
        };
        let n = f.plane().normal();
        let x = n.any_orthonormal_vector();
        let y = n.cross(x);
        let r = self.diameter / 2.0;
        let step = std::f64::consts::TAU / f64::from(self.segments);
        let pts: Vec<DVec3> = (0..=self.segments)
            .map(|i| {
                let a = step * f64::from(i);
                centre + (x * a.cos() + y * a.sin()) * r
            })
            .collect();
        p.lines = open_outline(&pts);
        p
    }

    fn status(&self) -> String {
        format!(
            "Drain Hole: click a face of a shell · Diameter {} mm, {} segments (type e.g. 5 or 32s)",
            self.diameter, self.segments
        )
    }

    fn fields(&self) -> Vec<Field> {
        vec![
            Field::length("Diameter", Some(self.diameter), false, true),
            Field::count("Segments", self.segments, true),
        ]
    }

    fn edit(&mut self, index: usize, value: f64, ctx: &Ctx<'_>) -> Outcome {
        let typed = match index {
            0 => TypedValue::Length(value),
            _ => TypedValue::Segments(as_count(value)),
        };
        self.handle(Input::Typed(typed), ctx)
    }

    fn accept(&mut self) {
        self.shown = false;
    }

    fn reopen(&mut self) -> bool {
        self.shown = self.done.is_some();
        self.shown
    }

    fn forget(&mut self) {
        self.done = None;
        self.shown = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, ctx};
    use smith_infer::infer::DrawingAxes;
    use smith_model::{Entities, FaceAttributes, ImportCounts};

    /// A box from `lo` to `hi`: its top face, then the rest, facing out
    /// (or in).
    fn cube(m: &mut Entities, lo: f64, hi: f64, outward: bool) {
        let c = |x: bool, y: bool, z: bool| {
            DVec3::new(
                if x { hi } else { lo },
                if y { hi } else { lo },
                if z { hi } else { lo },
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

    fn on_top(m: &Entities) -> Inference {
        let p = DVec3::new(10.0, 10.0, 20.0);
        let top = m
            .face_ids()
            .find(|f| {
                let face = m.face(*f).unwrap();
                face.plane().normal().z > 0.999
                    && m.loop_points(face.outer()).iter().all(|q| q.z == 20.0)
            })
            .unwrap();
        Inference {
            entity: Some(Pickable::Face(top)),
            ..at(p)
        }
    }

    #[test]
    fn a_click_on_a_shell_cuts_a_3mm_hole_and_typing_redefines_it() {
        let mut m = Entities::default();
        cube(&mut m, 0.0, 20.0, true);
        cube(&mut m, 2.0, 18.0, false);
        let axes = DrawingAxes::default();
        let c = ctx(&m, &axes);
        let mut t = DrainHoleTool::default();
        let inf = on_top(&m);
        t.handle(Input::Hover(inf), &c);
        assert!(!t.warns());
        let Outcome::Commit(DrawOp::DrainHole(h)) = t.handle(Input::Click(inf), &c) else {
            panic!("a hole");
        };
        assert_eq!(h.diameter, DEFAULT_DIAMETER);
        assert_eq!(
            t.handle(Input::Typed(TypedValue::Length(5.0)), &c),
            Outcome::Redefine(DrawOp::DrainHole(DrainHole { diameter: 5.0, ..h }))
        );
    }

    #[test]
    fn a_solid_block_is_refused_and_warned() {
        let mut m = Entities::default();
        cube(&mut m, 0.0, 20.0, true);
        let axes = DrawingAxes::default();
        let c = ctx(&m, &axes);
        let mut t = DrainHoleTool::default();
        let inf = on_top(&m);
        t.handle(Input::Hover(inf), &c);
        assert!(t.warns());
        assert_eq!(
            t.handle(Input::Click(inf), &c),
            Outcome::Message("No Cavity Behind This Face.".into())
        );
        assert_eq!(
            t.handle(Input::Click(at(DVec3::ZERO)), &c),
            Outcome::Message("Click a face.".into())
        );
    }
}
