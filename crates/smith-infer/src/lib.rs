//! # smith-infer
//!
//! SketchSmith — inference engine | v1.1.0 | Tuesday 15 December 2026
//!
//! Owns inference candidates and priorities, from-point tracking, Shift and
//! arrow-key locks, the picking structures, and the measurement-box parser and
//! formatter.
//!
//! Ray picking ([`pick`]), the face BVH ([`bvh`]), the index of a
//! context and its groups' copies ([`scene`]), selection picking
//! ([`select`]), the inference engine ([`infer`]), and the typed-value grammar
//! and unit formatting ([`units`]).

pub mod bvh;
pub mod infer;
pub mod pick;
pub mod scene;
pub mod select;
pub mod units;
