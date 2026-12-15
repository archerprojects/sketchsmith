//! SketchSmith — vertex groups | v1.1.0 | Tuesday 15 December 2026
//!
//! Blender's vertex groups: named groups of vertices, each vertex in a
//! group at a weight from 0 to 1, a vertex in as many groups as wanted.
//! Each context (the model root, each group or component's definition)
//! holds its own list, as Blender keeps one per object; a component's
//! copies share their definition's. The list is an arena of
//! [`VertexGroup`]s in the order they were made; each [`Vertex`] holds its
//! own `(group, weight)` pairs, so undo, redo and shared copies carry the
//! weights with the geometry.
//!
//! The actions follow Blender's, on "the selected vertices": the vertices
//! selected and those of the selected edges and faces
//! ([`Entities::selected_vertices`]):
//!
//! * [`Entities::add_vertex_group`] — a new group, named as Blender names
//!   them ("Group", "Group.001" and on, [`Entities::next_vertex_group_name`]);
//! * [`Entities::remove_vertex_group`], [`Entities::rename_vertex_group`];
//! * [`Entities::assign_to_vertex_group`] — vertices join a group at a
//!   weight (one already in it takes the new weight);
//! * [`Entities::remove_from_vertex_groups`] — vertices leave groups;
//! * [`Entities::vertex_group_select`] — what Select adds in a select mode:
//!   the vertices in the groups and what they complete, as a box would;
//!   [`Entities::vertex_group_deselect`] — what Deselect takes away: every
//!   vertex, edge and face with any vertex in them.
//!
//! **The list** has an order (▲ ▼, Sort by Name) and each group a lock
//! (Blender's `lock_weight`); the app refuses Assign, Remove, Clear Active
//! Group and Remove from All Groups while the active group is locked
//! ([`VERTEX_GROUP_LOCKED`]). The specials menu's actions are here too:
//! Copy, Mirror (across this context's X = 0), Clear, Remove from All,
//! Delete All (Unlocked), Lock All, Unlock All, Lock Invert All.
//!
//! **Edits keep weights.** A moved vertex keeps its weights. A new point on
//! an edge takes its ends' weights blended by where it lies
//! (`Entities::split_edge`). When an edit is committed, every other new
//! vertex whose weights nothing set ([`Entities::interpolate_new_weights`])
//! takes, if it lies on a face the edit changed or removed, the weights of
//! that face's corners as they were, blended by mean value coordinates (as
//! Blender interpolates); otherwise, if a face uses it, the average of the
//! vertices its edges join, a group counted 0 where a vertex is not in it.
//! Either way a blended weight of 0 leaves it out of the group, as Blender 4.0.2's subdivide does. Only
//! groups that were there before the edit are blended. Points merged into
//! one keep the larger weight in each group. Copies, Make Group, Explode
//! and imports set their vertices' weights themselves
//! ([`Entities::set_named_weights`], [`Entities::merge_named_weights`]),
//! matching groups by name in the context they land in.

use std::collections::{BTreeSet, HashMap};

use smallvec::SmallVec;
use smith_geom::tolerance::TOL_MERGE;
use smith_geom::{DVec2, DVec3};

use crate::entities::{Entities, Vertex};
use crate::ids::{FaceId, VertexGroupId, VertexId};
use crate::selection::{Pickable, SelectKind, Selection};

/// A vertex group: its name. Membership and weights are on the vertices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexGroup {
    pub(crate) name: String,
    /// Its weights are locked (Blender's `lock_weight`): Assign, Remove,
    /// Clear Active Group and Remove from All Groups are refused while it
    /// is the active group.
    pub(crate) locked: bool,
    /// Its place in the list (lowest first); ▲ ▼ and Sort by Name change it.
    pub(crate) order: i64,
}

impl VertexGroup {
    /// The group's name, unique in its context.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether its weights are locked.
    pub fn locked(&self) -> bool {
        self.locked
    }
}

/// What a locked active group refuses (Blender's message, in the suite's
/// capitals).
pub const VERTEX_GROUP_LOCKED: &str = "The Active Vertex Group Is Locked";

/// A vertex's weights.
pub(crate) type Weights = SmallVec<[(VertexGroupId, f32); 2]>;

/// The weighted sum of several vertices' weights: `sources` are each
/// vertex's weights and its share. A group is in the result when any
/// source with a share is in it; a source not in it counts 0.
pub(crate) fn blend(sources: &[(&[(VertexGroupId, f32)], f64)]) -> Weights {
    let mut sums: Vec<(VertexGroupId, f64)> = Vec::new();
    for (weights, share) in sources {
        if share.abs() <= 1e-12 {
            continue;
        }
        for (g, w) in weights.iter() {
            match sums.iter_mut().find(|(x, _)| x == g) {
                Some((_, s)) => *s += f64::from(*w) * share,
                None => sums.push((*g, f64::from(*w) * share)),
            }
        }
    }
    sums.sort_by_key(|(g, _)| *g);
    // A blended weight of 0 leaves the point out of the group, as Blender
    // 4.0.2's subdivide does.
    sums.into_iter()
        .map(|(g, s)| (g, (s as f32).clamp(0.0, 1.0)))
        .filter(|(_, w)| *w > 0.0)
        .collect()
}

/// Mean value coordinates of `p` in the polygon `corners` (both in one
/// plane's coordinates): each corner's share, summing to 1. A point on a
/// corner takes it whole; a point on a side, the side's two ends.
fn mean_value(p: DVec2, corners: &[DVec2]) -> Vec<f64> {
    let n = corners.len();
    let mut out = vec![0.0; n];
    let d: Vec<DVec2> = corners.iter().map(|c| *c - p).collect();
    let r: Vec<f64> = d.iter().map(|v| v.length()).collect();
    for i in 0..n {
        if r[i] <= TOL_MERGE {
            out[i] = 1.0;
            return out;
        }
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let side = corners[j] - corners[i];
        let len2 = side.length_squared();
        if len2 > 0.0 {
            let t = (p - corners[i]).dot(side) / len2;
            if (0.0..=1.0).contains(&t) && (corners[i] + side * t).distance(p) <= TOL_MERGE {
                out[i] = 1.0 - t;
                out[j] = t;
                return out;
            }
        }
    }
    // tan(α/2) for the angle at p between corner i and corner i + 1.
    let half_tan: Vec<f64> = (0..n)
        .map(|i| {
            let j = (i + 1) % n;
            let cross = d[i].perp_dot(d[j]);
            let dot = d[i].dot(d[j]);
            cross / (r[i] * r[j] + dot)
        })
        .collect();
    let mut total = 0.0;
    for i in 0..n {
        let prev = (i + n - 1) % n;
        out[i] = (half_tan[prev] + half_tan[i]) / r[i];
        total += out[i];
    }
    if total.abs() > 1e-300 {
        for w in &mut out {
            *w /= total;
        }
    }
    out
}

impl Entities {
    // ----- queries ---------------------------------------------------------

    /// The vertex groups, in list order.
    pub fn vertex_group_ids(&self) -> impl Iterator<Item = VertexGroupId> + '_ {
        let mut ids: Vec<(i64, VertexGroupId)> = self
            .vertex_groups
            .iter()
            .map(|(k, g)| (g.order, k))
            .collect();
        ids.sort_unstable();
        ids.into_iter().map(|(_, k)| k)
    }

    /// The place after the last group in the list.
    fn next_vertex_group_order(&self) -> i64 {
        self.vertex_groups
            .iter()
            .map(|(_, g)| g.order)
            .max()
            .map_or(0, |o| o + 1)
    }

    /// A new group named `name` (already unique) at the end of the list.
    fn insert_vertex_group(&mut self, name: String, locked: bool) -> VertexGroupId {
        let order = self.next_vertex_group_order();
        self.vertex_groups.insert(VertexGroup {
            name,
            locked,
            order,
        })
    }

    /// A vertex group by key.
    pub fn vertex_group(&self, g: VertexGroupId) -> Option<&VertexGroup> {
        self.vertex_groups.get(g)
    }

    /// Number of vertex groups.
    pub fn vertex_group_count(&self) -> usize {
        self.vertex_groups.len()
    }

    /// The vertex group named `name`.
    pub fn vertex_group_by_name(&self, name: &str) -> Option<VertexGroupId> {
        self.vertex_groups
            .iter()
            .find(|(_, g)| g.name == name)
            .map(|(k, _)| k)
    }

    /// How many vertices are in group `g`.
    pub fn vertex_group_size(&self, g: VertexGroupId) -> usize {
        self.vertices
            .iter()
            .filter(|(_, v)| v.weight(g).is_some())
            .count()
    }

    /// Whether any vertex group has any vertex in it.
    pub fn has_weights(&self) -> bool {
        !self.vertex_groups.is_empty() && self.vertices.iter().any(|(_, v)| !v.weights.is_empty())
    }

    /// A vertex's weights by group name, in group order.
    pub fn named_weights(&self, v: VertexId) -> Vec<(String, f32)> {
        self.vertices
            .get(v)
            .map(|x| {
                x.weights
                    .iter()
                    .filter_map(|(g, w)| self.vertex_groups.get(*g).map(|x| (x.name.clone(), *w)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A name for a new group: "Group", then "Group.001" and on, the first
    /// not taken (Blender's naming).
    pub fn next_vertex_group_name(&self) -> String {
        self.unique_vertex_group_name("Group", None)
    }

    /// `name` if no other group has it, else `name.001` and on.
    fn unique_vertex_group_name(&self, name: &str, except: Option<VertexGroupId>) -> String {
        let taken = |n: &str| {
            self.vertex_groups
                .iter()
                .any(|(k, g)| Some(k) != except && g.name == n)
        };
        if !taken(name) {
            return name.to_owned();
        }
        // "Group.001" taken: number on from the stem.
        let stem = match name.rsplit_once('.') {
            Some((s, n)) if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) => s,
            _ => name,
        };
        (1..)
            .map(|n| format!("{stem}.{n:03}"))
            .find(|n| !taken(n))
            .unwrap_or_default()
    }

    /// The vertices `selection` covers: the vertices selected and those of
    /// the selected edges and faces, in key order.
    pub fn selected_vertices(&self, selection: &Selection) -> Vec<VertexId> {
        let mut out: BTreeSet<VertexId> = selection
            .vertices()
            .filter(|v| self.vertices.contains_key(*v))
            .collect();
        for e in selection.edges() {
            if let Some(edge) = self.edges.get(e) {
                out.extend(edge.vertices());
            }
        }
        for f in selection.faces() {
            if let Some(face) = self.faces.get(f) {
                out.extend(face.loops().flat_map(|l| self.loop_vertices(l)));
            }
        }
        out.into_iter().collect()
    }

    /// What Select adds in `kind` mode for the groups `picked`: the
    /// vertices in any of them, and the edges and faces they complete,
    /// as a box picking those vertices would.
    pub fn vertex_group_select(&self, picked: &[VertexGroupId], kind: SelectKind) -> Vec<Pickable> {
        let members: Vec<Pickable> = self
            .vertices
            .iter()
            .filter(|(_, v)| picked.iter().any(|g| v.weight(*g).is_some()))
            .map(|(k, _)| Pickable::Vertex(k))
            .collect();
        if members.is_empty() {
            return Vec::new();
        }
        self.converted(&members, kind)
    }

    /// What Deselect takes away for the groups `picked`: the vertices in
    /// any of them, and every edge and face with any such vertex.
    pub fn vertex_group_deselect(&self, picked: &[VertexGroupId]) -> Vec<Pickable> {
        let members: BTreeSet<VertexId> = self
            .vertices
            .iter()
            .filter(|(_, v)| picked.iter().any(|g| v.weight(*g).is_some()))
            .map(|(k, _)| k)
            .collect();
        if members.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Pickable> = members.iter().map(|v| Pickable::Vertex(*v)).collect();
        out.extend(
            self.edges
                .iter()
                .filter(|(_, e)| e.vertices().iter().any(|v| members.contains(v)))
                .map(|(k, _)| Pickable::Edge(k)),
        );
        out.extend(
            self.faces
                .iter()
                .filter(|(_, f)| {
                    f.loops()
                        .any(|l| self.loop_vertices(l).iter().any(|v| members.contains(v)))
                })
                .map(|(k, _)| Pickable::Face(k)),
        );
        out
    }

    // ----- actions -----------------------------------------------------------

    /// Adds a group called `name` (made unique: "name.001" and on) at the
    /// end of the list.
    pub fn add_vertex_group(&mut self, name: &str) -> VertexGroupId {
        let name = self.unique_vertex_group_name(name.trim(), None);
        self.insert_vertex_group(name, false)
    }

    /// Renames group `g` (made unique among the others). An empty name
    /// changes nothing.
    pub fn rename_vertex_group(&mut self, g: VertexGroupId, name: &str) {
        let name = name.trim();
        if name.is_empty() || self.vertex_groups.get(g).is_none_or(|x| x.name == name) {
            return;
        }
        let name = self.unique_vertex_group_name(name, Some(g));
        if let Some(group) = self.vertex_groups.get_mut(g) {
            group.name = name;
        }
    }

    /// Removes group `g` and every vertex's weight in it.
    pub fn remove_vertex_group(&mut self, g: VertexGroupId) {
        if self.vertex_groups.get(g).is_none() {
            return;
        }
        let members: Vec<VertexId> = self
            .vertices
            .iter()
            .filter(|(_, v)| v.weight(g).is_some())
            .map(|(k, _)| k)
            .collect();
        for v in members {
            self.vertices[v].weights.retain(|(x, _)| *x != g);
        }
        self.vertex_groups.remove(g);
    }

    /// `vertices` join group `g` at `weight` (clamped to 0–1); one already
    /// in it takes the new weight.
    pub fn assign_to_vertex_group(&mut self, g: VertexGroupId, vertices: &[VertexId], weight: f32) {
        if self.vertex_groups.get(g).is_none() {
            return;
        }
        let w = if weight.is_finite() {
            weight.clamp(0.0, 1.0)
        } else {
            1.0
        };
        for v in vertices {
            if self
                .vertices
                .get(*v)
                .is_some_and(|x| x.weight(g) != Some(w))
            {
                set_weight(&mut self.vertices[*v], g, Some(w));
            }
        }
    }

    /// `vertices` leave the groups `groups`.
    pub fn remove_from_vertex_groups(&mut self, groups: &[VertexGroupId], vertices: &[VertexId]) {
        for v in vertices {
            if self
                .vertices
                .get(*v)
                .is_some_and(|x| x.weights.iter().any(|(g, _)| groups.contains(g)))
            {
                self.vertices[*v]
                    .weights
                    .retain(|(g, _)| !groups.contains(g));
            }
        }
    }

    /// The group named `name`, made at the end of the list if missing.
    fn vertex_group_named(&mut self, name: &str) -> VertexGroupId {
        match self.vertex_group_by_name(name) {
            Some(g) => g,
            None => self.insert_vertex_group(name.to_owned(), false),
        }
    }

    /// Sets vertex `v`'s weights to `weights` (by group name, groups made
    /// where missing), replacing any it had. The vertex counts as settled:
    /// the commit leaves its weights alone.
    pub fn set_named_weights(&mut self, v: VertexId, weights: &[(String, f32)]) {
        if self.vertices.get(v).is_none() {
            return;
        }
        let mut new: Weights = weights
            .iter()
            .filter(|(n, _)| !n.is_empty())
            .map(|(n, w)| (self.vertex_group_named(n), w.clamp(0.0, 1.0)))
            .collect();
        new.sort_by_key(|(g, _)| *g);
        new.dedup_by_key(|(g, _)| *g);
        if self.vertices[v].weights != new {
            self.vertices[v].weights = new;
        }
        self.settled.insert(v);
    }

    /// Adds `weights` (by group name, groups made where missing) to vertex
    /// `v`, keeping the larger weight in a group it is already in. The
    /// vertex counts as settled.
    pub fn merge_named_weights(&mut self, v: VertexId, weights: &[(String, f32)]) {
        if self.vertices.get(v).is_none() {
            return;
        }
        for (n, w) in weights {
            if n.is_empty() {
                continue;
            }
            let g = self.vertex_group_named(n);
            let w = w.clamp(0.0, 1.0);
            if self.vertices[v].weight(g).is_none_or(|old| old < w) {
                set_weight(&mut self.vertices[v], g, Some(w));
            }
        }
        self.settled.insert(v);
    }

    /// Merges vertex `from`'s weights into `into` (the larger in each
    /// group), for points merged into one.
    pub(crate) fn merge_weights_of(&mut self, from: VertexId, into: VertexId) {
        let Some(weights) = self.vertices.get(from).map(|x| x.weights.clone()) else {
            return;
        };
        if self.vertices.get(into).is_none() {
            return;
        }
        for (g, w) in weights {
            if self.vertices[into].weight(g).is_none_or(|old| old < w) {
                set_weight(&mut self.vertices[into], g, Some(w));
            }
        }
        self.settled.insert(into);
    }

    // ----- the list and the specials menu ------------------------------------

    /// Locks or unlocks group `g`'s weights.
    pub fn set_vertex_group_locked(&mut self, g: VertexGroupId, locked: bool) {
        if self
            .vertex_groups
            .get(g)
            .is_some_and(|x| x.locked != locked)
            && let Some(x) = self.vertex_groups.get_mut(g)
        {
            x.locked = locked;
        }
    }

    /// Lock All, Unlock All (`Some(true)`, `Some(false)`) or Lock Invert
    /// All (`None`).
    pub fn lock_vertex_groups(&mut self, to: Option<bool>) {
        let ids: Vec<VertexGroupId> = self.vertex_groups.keys().collect();
        for g in ids {
            let now = self.vertex_groups.get(g).is_some_and(|x| x.locked);
            self.set_vertex_group_locked(g, to.unwrap_or(!now));
        }
    }

    /// ▲ ▼: moves group `g` one place up (`up`) or down the list.
    pub fn move_vertex_group(&mut self, g: VertexGroupId, up: bool) {
        let ids: Vec<VertexGroupId> = self.vertex_group_ids().collect();
        let Some(i) = ids.iter().position(|x| *x == g) else {
            return;
        };
        let j = if up {
            i.checked_sub(1)
        } else {
            Some(i + 1).filter(|j| *j < ids.len())
        };
        let Some(j) = j else { return };
        // Number the list afresh with the two swapped.
        let mut ids = ids;
        ids.swap(i, j);
        self.renumber_vertex_groups(&ids);
    }

    /// Sort by Name: the list in name order (A to Z, by Unicode code point).
    pub fn sort_vertex_groups_by_name(&mut self) {
        let mut ids: Vec<(String, VertexGroupId)> = self
            .vertex_group_ids()
            .filter_map(|g| self.vertex_groups.get(g).map(|x| (x.name.clone(), g)))
            .collect();
        ids.sort();
        let ids: Vec<VertexGroupId> = ids.into_iter().map(|(_, g)| g).collect();
        self.renumber_vertex_groups(&ids);
    }

    /// Gives each group its place in `ids`, changing only those that move.
    fn renumber_vertex_groups(&mut self, ids: &[VertexGroupId]) {
        for (i, g) in ids.iter().enumerate() {
            let i = i as i64;
            if self.vertex_groups.get(*g).is_some_and(|x| x.order != i)
                && let Some(x) = self.vertex_groups.get_mut(*g)
            {
                x.order = i;
            }
        }
    }

    /// Copy Vertex Group: a copy of `g`, named `<name>_copy` (then
    /// `_copy.001` and on), with its weights and its lock, at the end of
    /// the list.
    pub fn copy_vertex_group(&mut self, g: VertexGroupId) -> Option<VertexGroupId> {
        let source = self.vertex_groups.get(g)?.clone();
        let name = self.unique_vertex_group_name(&format!("{}_copy", source.name), None);
        let copy = self.insert_vertex_group(name, source.locked);
        let members: Vec<(VertexId, f32)> = self
            .vertices
            .iter()
            .filter_map(|(v, x)| x.weight(g).map(|w| (v, w)))
            .collect();
        for (v, w) in members {
            set_weight(&mut self.vertices[v], copy, Some(w));
        }
        Some(copy)
    }

    /// Mirror Vertex Group: group `g`'s weights swapped between each
    /// vertex and its mirror across this context's X = 0 plane (within the
    /// merge tolerance); a vertex with no mirror keeps its own.
    pub fn mirror_vertex_group(&mut self, g: VertexGroupId) {
        if self.vertex_groups.get(g).is_none() {
            return;
        }
        let points: Vec<(VertexId, DVec3, Option<f32>)> = self
            .vertices
            .iter()
            .map(|(v, x)| (v, x.position(), x.weight(g)))
            .collect();
        let mut new: Vec<(VertexId, Option<f32>)> = Vec::new();
        for (v, p, _) in &points {
            let m = DVec3::new(-p.x, p.y, p.z);
            if let Some(twin) = self.find_vertex(m)
                && twin != *v
            {
                let w = points.iter().find(|(x, _, _)| *x == twin).and_then(|t| t.2);
                new.push((*v, w));
            }
        }
        for (v, w) in new {
            if self.vertices[v].weight(g) != w {
                set_weight(&mut self.vertices[v], g, w);
            }
        }
    }

    /// Clear Active Group: every vertex out of group `g`.
    pub fn clear_vertex_group(&mut self, g: VertexGroupId) {
        let members: Vec<VertexId> = self
            .vertices
            .iter()
            .filter(|(_, x)| x.weight(g).is_some())
            .map(|(v, _)| v)
            .collect();
        for v in members {
            set_weight(&mut self.vertices[v], g, None);
        }
    }

    /// Remove from All Groups: `vertices` out of every group, locked ones
    /// too (as Blender 4.0.2 does).
    pub fn remove_from_all_vertex_groups(&mut self, vertices: &[VertexId]) {
        for v in vertices {
            if self.vertices.get(*v).is_some_and(|x| !x.weights.is_empty()) {
                self.vertices[*v].weights.clear();
            }
        }
    }

    /// Delete All Unlocked Groups (`unlocked_only`) or Delete All Groups.
    pub fn remove_all_vertex_groups(&mut self, unlocked_only: bool) {
        let ids: Vec<VertexGroupId> = self
            .vertex_groups
            .iter()
            .filter(|(_, x)| !(unlocked_only && x.locked))
            .map(|(k, _)| k)
            .collect();
        for g in ids {
            self.remove_vertex_group(g);
        }
    }

    // ----- weights for new vertices -----------------------------------------

    /// Gives each new vertex of the open journal whose weights nothing set
    /// the weights blended from what was there (see the module
    /// documentation). Run at commit, before the journal is taken.
    pub(crate) fn interpolate_new_weights(&mut self) {
        if self.vertex_groups.is_empty() || !self.vertices.journal_open() {
            self.settled.clear();
            return;
        }
        // Groups made in this edit are never blended.
        let old_groups: BTreeSet<VertexGroupId> = self
            .vertex_groups
            .keys()
            .filter(|g| !self.vertex_groups.journal_inserted(*g))
            .collect();
        let mut pending: Vec<VertexId> = self
            .vertices
            .journal_keys()
            .into_iter()
            .filter(|v| {
                self.vertices.journal_inserted(*v)
                    && !self.settled.contains(v)
                    && self.vertices.get(*v).is_some_and(|x| x.weights.is_empty())
            })
            .collect();
        self.settled.clear();
        if pending.is_empty() || old_groups.is_empty() {
            return;
        }
        let keep_old = |w: Weights| -> Weights {
            w.into_iter()
                .filter(|(g, _)| old_groups.contains(g))
                .collect()
        };

        // 1. On a face the edit changed or removed: that face's corners,
        //    as they were.
        let faces: Vec<FaceId> = self.faces.journal_keys();
        let mut set: HashMap<VertexId, Weights> = HashMap::new();
        for v in &pending {
            let p = self.vertices[*v].position();
            for f in &faces {
                let Some(face) = self.faces.journal_before(*f) else {
                    continue;
                };
                let plane = *face.plane();
                if plane.signed_distance(p).abs() > TOL_MERGE * 10.0 {
                    continue;
                }
                let Some(corners) = self.before_loop(face.outer()) else {
                    continue;
                };
                let local: Vec<DVec2> = corners.iter().map(|(q, _)| plane.to_local(*q)).collect();
                let q = plane.to_local(p);
                let on_outline = local.iter().enumerate().any(|(i, a)| {
                    let b = local[(i + 1) % local.len()];
                    let t = (q - *a).dot(b - *a) / (b - *a).length_squared().max(1e-300);
                    (0.0..=1.0).contains(&t) && (*a + (b - *a) * t).distance(q) <= TOL_MERGE
                });
                if !on_outline && !crate::entities::point_in_polygon(q, &local) {
                    continue;
                }
                let in_hole = face.inner().iter().any(|h| {
                    self.before_loop(h).is_some_and(|pts| {
                        let hl: Vec<DVec2> = pts.iter().map(|(x, _)| plane.to_local(*x)).collect();
                        crate::entities::point_in_polygon(q, &hl)
                    })
                });
                if in_hole {
                    continue;
                }
                let shares = mean_value(q, &local);
                let sources: Vec<(&[(VertexGroupId, f32)], f64)> = corners
                    .iter()
                    .zip(&shares)
                    .map(|((_, w), s)| (&w[..], *s))
                    .collect();
                set.insert(*v, keep_old(blend(&sources)));
                break;
            }
        }
        for (v, w) in &set {
            if !w.is_empty() {
                self.vertices[*v].weights = w.clone();
            }
        }
        pending.retain(|v| !set.contains_key(v));

        // 2. Used by a face: the average of the vertices its edges join,
        //    as far as they are known (old vertices, or new ones already
        //    given weights), repeated while that reaches further.
        pending.retain(|v| {
            self.vertices[*v]
                .edges()
                .iter()
                .any(|e| !self.edges[*e].faces().is_empty())
        });
        let mut known: BTreeSet<VertexId> = set.keys().copied().collect();
        let pending_set: BTreeSet<VertexId> = pending.iter().copied().collect();
        loop {
            let mut progress = Vec::new();
            for v in &pending {
                let neighbours: Vec<VertexId> = self.vertices[*v]
                    .edges()
                    .iter()
                    .map(|e| self.edges[*e].other(*v))
                    .filter(|n| !pending_set.contains(n) || known.contains(n))
                    .collect();
                if neighbours.is_empty() {
                    continue;
                }
                let share = 1.0 / neighbours.len() as f64;
                let lists: Vec<Weights> = neighbours
                    .iter()
                    .map(|n| self.vertices[*n].weights.clone())
                    .collect();
                let sources: Vec<(&[(VertexGroupId, f32)], f64)> =
                    lists.iter().map(|w| (&w[..], share)).collect();
                progress.push((*v, keep_old(blend(&sources))));
            }
            if progress.is_empty() {
                break;
            }
            for (v, w) in progress {
                if !w.is_empty() {
                    self.vertices[v].weights = w;
                }
                known.insert(v);
                pending.retain(|x| *x != v);
            }
        }
    }

    /// A loop's corners as they were before the open edit: positions and
    /// weights. `None` when a piece of it cannot be found.
    fn before_loop(&self, l: &[crate::entities::EdgeUse]) -> Option<Vec<(DVec3, Weights)>> {
        l.iter()
            .map(|u| {
                let edge = self.edges.before(u.edge)?;
                let [a, b] = edge.vertices();
                let v = if u.reversed { b } else { a };
                let vertex: &Vertex = self.vertices.before(v)?;
                Some((vertex.position(), vertex.weights.clone()))
            })
            .collect()
    }
}

/// Sets (or with `None` clears) vertex `x`'s weight in group `g`.
fn set_weight(x: &mut Vertex, g: VertexGroupId, w: Option<f32>) {
    match (x.weights.iter().position(|(k, _)| *k == g), w) {
        (Some(i), Some(w)) => x.weights[i].1 = w,
        (Some(i), None) => {
            x.weights.remove(i);
        }
        (None, Some(w)) => {
            let at = x.weights.partition_point(|(k, _)| *k < g);
            x.weights.insert(at, (g, w));
        }
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smith_geom::DVec3;

    fn square(e: &mut Entities, size: f64) {
        let p = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(size, 0.0, 0.0),
            DVec3::new(size, size, 0.0),
            DVec3::new(0.0, size, 0.0),
        ];
        for i in 0..4 {
            e.add_line(p[i], p[(i + 1) % 4]).unwrap();
        }
    }

    #[test]
    fn names_follow_blender() {
        let mut e = Entities::new();
        assert_eq!(e.next_vertex_group_name(), "Group");
        e.add_vertex_group("Group");
        assert_eq!(e.next_vertex_group_name(), "Group.001");
        let b = e.add_vertex_group("Group");
        assert_eq!(e.vertex_group(b).unwrap().name(), "Group.001");
        let c = e.add_vertex_group("Seat");
        e.rename_vertex_group(c, "Group.001");
        assert_eq!(e.vertex_group(c).unwrap().name(), "Group.002");
        e.rename_vertex_group(c, "  ");
        assert_eq!(e.vertex_group(c).unwrap().name(), "Group.002");
    }

    #[test]
    fn assign_remove_and_delete() {
        let mut e = Entities::new();
        square(&mut e, 10.0);
        let vs: Vec<VertexId> = e.vertex_ids().collect();
        let g = e.add_vertex_group("Top");
        let h = e.add_vertex_group("Side");
        e.assign_to_vertex_group(g, &vs[..2], 0.25);
        e.assign_to_vertex_group(h, &vs[1..3], 2.0);
        assert_eq!(e.vertex(vs[0]).unwrap().weight(g), Some(0.25));
        assert_eq!(e.vertex(vs[1]).unwrap().weights().len(), 2);
        assert_eq!(e.vertex(vs[2]).unwrap().weight(h), Some(1.0));
        assert_eq!(e.vertex_group_size(g), 2);
        e.assign_to_vertex_group(g, &vs[..1], 0.5);
        assert_eq!(e.vertex(vs[0]).unwrap().weight(g), Some(0.5));
        e.remove_from_vertex_groups(&[g], &vs);
        assert_eq!(e.vertex_group_size(g), 0);
        e.remove_vertex_group(h);
        assert!(e.vertex(vs[1]).unwrap().weights().is_empty());
        assert_eq!(e.vertex_group_count(), 1);
    }

    #[test]
    fn select_and_deselect_follow_the_box_rules() {
        let mut e = Entities::new();
        square(&mut e, 10.0);
        let f = e.face_ids().next().unwrap();
        let vs: Vec<VertexId> = e.vertex_ids().collect();
        let g = e.add_vertex_group("All");
        e.assign_to_vertex_group(g, &vs, 1.0);
        let picked = e.vertex_group_select(&[g], SelectKind::Faces);
        assert!(picked.contains(&Pickable::Face(f)));
        let h = e.add_vertex_group("One");
        e.assign_to_vertex_group(h, &vs[..1], 1.0);
        assert!(
            !e.vertex_group_select(&[h], SelectKind::Faces)
                .contains(&Pickable::Face(f))
        );
        let gone = e.vertex_group_deselect(&[h]);
        assert!(gone.contains(&Pickable::Face(f)));
        assert_eq!(
            gone.iter()
                .filter(|p| matches!(p, Pickable::Edge(_)))
                .count(),
            2
        );
    }

    #[test]
    fn a_split_blends_its_ends() {
        let mut e = Entities::new();
        e.add_line(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0)).unwrap();
        let g = e.add_vertex_group("G");
        let a = e.find_vertex(DVec3::ZERO).unwrap();
        e.assign_to_vertex_group(g, &[a], 1.0);
        let edge = e.edge_ids().next().unwrap();
        let m = e.split_edge(edge, DVec3::new(2.5, 0.0, 0.0));
        let w = e.vertex(m).unwrap().weight(g).unwrap();
        assert!((w - 0.75).abs() < 1e-6, "{w}");
    }

    fn doc_with_square() -> (crate::Document, VertexGroupId) {
        let mut doc = crate::Document::new();
        let g = doc
            .transaction("Square", |d| {
                square(d.root_mut(), 10.0);
                let e = d.root_mut();
                let g = e.add_vertex_group("G");
                let vs: Vec<VertexId> = e.vertex_ids().collect();
                // Corners at (0,0) and (10,0) weigh 1; the others 0.
                for v in vs {
                    let p = e.vertex(v).unwrap().position();
                    let w = if p.y == 0.0 { 1.0 } else { 0.0 };
                    e.assign_to_vertex_group(g, &[v], w);
                }
                Ok(g)
            })
            .unwrap();
        (doc, g)
    }

    #[test]
    fn a_point_drawn_inside_a_face_takes_its_corners_blend() {
        let (mut doc, g) = doc_with_square();
        doc.transaction("Inner", |d| {
            let e = d.root_mut();
            let p = [
                DVec3::new(2.0, 2.5, 0.0),
                DVec3::new(8.0, 2.5, 0.0),
                DVec3::new(8.0, 7.5, 0.0),
                DVec3::new(2.0, 7.5, 0.0),
            ];
            for i in 0..4 {
                e.add_line(p[i], p[(i + 1) % 4])?;
            }
            Ok(())
        })
        .unwrap();
        let e = doc.root();
        let low = e.find_vertex(DVec3::new(2.0, 2.5, 0.0)).unwrap();
        let high = e.find_vertex(DVec3::new(8.0, 7.5, 0.0)).unwrap();
        let wl = e.vertex(low).unwrap().weight(g).unwrap();
        let wh = e.vertex(high).unwrap().weight(g).unwrap();
        // A linear field 1 - y/10 is reproduced exactly.
        assert!((wl - 0.75).abs() < 1e-5, "{wl}");
        assert!((wh - 0.25).abs() < 1e-5, "{wh}");
        // Undo takes the new points and their weights away; redo brings them.
        doc.undo();
        assert!(doc.root().find_vertex(DVec3::new(2.0, 2.5, 0.0)).is_none());
        doc.redo();
        let e = doc.root();
        let low = e.find_vertex(DVec3::new(2.0, 2.5, 0.0)).unwrap();
        assert!((e.vertex(low).unwrap().weight(g).unwrap() - 0.75).abs() < 1e-5);
    }

    #[test]
    fn a_loose_line_gets_no_weights() {
        let (mut doc, g) = doc_with_square();
        doc.transaction("Up", |d| {
            d.root_mut()
                .add_line(DVec3::ZERO, DVec3::new(0.0, 0.0, 10.0))?;
            Ok(())
        })
        .unwrap();
        let e = doc.root();
        let top = e.find_vertex(DVec3::new(0.0, 0.0, 10.0)).unwrap();
        assert_eq!(e.vertex(top).unwrap().weight(g), None);
    }

    #[test]
    fn weights_survive_undo_and_keep_a_recipe() {
        let mut doc = crate::Document::new();
        let def = doc
            .transaction("Box", |d| {
                let def = d.create_definition("Box", crate::DefinitionKind::Group);
                square(d.definition_entities_mut(def).unwrap(), 5.0);
                d.set_definition_shape(
                    def,
                    Some(crate::ShapeSpec::Box {
                        width: 5.0,
                        depth: 5.0,
                        height: 5.0,
                    }),
                )?;
                Ok(def)
            })
            .unwrap();
        doc.transaction("Assign", |d| {
            let e = d.definition_entities_mut(def).unwrap();
            let g = e.add_vertex_group("Top");
            let vs: Vec<VertexId> = e.vertex_ids().collect();
            e.assign_to_vertex_group(g, &vs, 0.5);
            Ok(())
        })
        .unwrap();
        // Weighting is not a hand edit: the recipe stays.
        assert!(doc.definition(def).unwrap().shape.is_some());
        let e = doc.definition_entities(def).unwrap();
        assert_eq!(e.vertex_group_count(), 1);
        doc.undo();
        let e = doc.definition_entities(def).unwrap();
        assert_eq!(e.vertex_group_count(), 0);
        assert!(
            e.vertex_ids()
                .all(|v| e.vertex(v).unwrap().weights().is_empty())
        );
    }

    #[test]
    fn merged_points_keep_the_larger_weight() {
        let mut e = Entities::new();
        e.add_line(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0)).unwrap();
        e.add_line(DVec3::new(0.0, 5.0, 0.0), DVec3::new(10.0, 5.0, 0.0))
            .unwrap();
        let g = e.add_vertex_group("G");
        let a = e.find_vertex(DVec3::ZERO).unwrap();
        let b = e.find_vertex(DVec3::new(0.0, 5.0, 0.0)).unwrap();
        e.assign_to_vertex_group(g, &[a], 0.2);
        e.assign_to_vertex_group(g, &[b], 0.9);
        e.merge_vertices(&[(a, b)]).unwrap();
        let kept = e
            .vertex_ids()
            .find(|v| e.vertex(*v).unwrap().weight(g).is_some_and(|w| w > 0.5))
            .unwrap();
        assert_eq!(e.vertex(kept).unwrap().weight(g), Some(0.9));
    }

    #[test]
    fn a_placed_copy_matches_groups_by_name() {
        let mut src = Entities::new();
        square(&mut src, 4.0);
        let g = src.add_vertex_group("Seat");
        let vs: Vec<VertexId> = src.vertex_ids().collect();
        src.assign_to_vertex_group(g, &vs, 0.4);
        let mut dst = Entities::new();
        let mine = dst.add_vertex_group("Seat");
        dst.place_copy(&src, &smith_geom::DMat4::from_translation(DVec3::X * 20.0));
        assert_eq!(dst.vertex_group_count(), 1);
        assert_eq!(dst.vertex_group_size(mine), 4);
    }

    #[test]
    fn the_list_moves_sorts_copies_and_locks() {
        let mut e = Entities::new();
        square(&mut e, 10.0);
        let b = e.add_vertex_group("Bravo");
        let a = e.add_vertex_group("Alpha");
        let c = e.add_vertex_group("Charlie");
        assert_eq!(e.vertex_group_ids().collect::<Vec<_>>(), [b, a, c]);
        e.move_vertex_group(c, true);
        assert_eq!(e.vertex_group_ids().collect::<Vec<_>>(), [b, c, a]);
        e.move_vertex_group(b, true); // already first: stays
        e.move_vertex_group(a, false); // already last: stays
        assert_eq!(e.vertex_group_ids().collect::<Vec<_>>(), [b, c, a]);
        e.sort_vertex_groups_by_name();
        assert_eq!(e.vertex_group_ids().collect::<Vec<_>>(), [a, b, c]);
        // Copy: "_copy", then "_copy.001", weights and lock kept, at the end.
        let vs: Vec<VertexId> = e.vertex_ids().collect();
        e.assign_to_vertex_group(a, &vs[..2], 0.5);
        e.set_vertex_group_locked(a, true);
        let k = e.copy_vertex_group(a).unwrap();
        let k2 = e.copy_vertex_group(a).unwrap();
        assert_eq!(e.vertex_group(k).unwrap().name(), "Alpha_copy");
        assert_eq!(e.vertex_group(k2).unwrap().name(), "Alpha_copy.001");
        assert!(e.vertex_group(k).unwrap().locked());
        assert_eq!(e.vertex_group_size(k), 2);
        assert_eq!(e.vertex_group_ids().last(), Some(k2));
        // Lock All, Lock Invert All, Unlock All.
        e.lock_vertex_groups(Some(true));
        assert!(
            e.vertex_group_ids()
                .all(|g| e.vertex_group(g).unwrap().locked())
        );
        e.set_vertex_group_locked(b, false);
        e.lock_vertex_groups(None);
        assert!(e.vertex_group(b).unwrap().locked() && !e.vertex_group(a).unwrap().locked());
        e.lock_vertex_groups(Some(false));
        assert!(
            e.vertex_group_ids()
                .all(|g| !e.vertex_group(g).unwrap().locked())
        );
    }

    #[test]
    fn clear_remove_all_and_delete() {
        let mut e = Entities::new();
        square(&mut e, 10.0);
        let vs: Vec<VertexId> = e.vertex_ids().collect();
        let a = e.add_vertex_group("A");
        let b = e.add_vertex_group("B");
        e.assign_to_vertex_group(a, &vs, 1.0);
        e.assign_to_vertex_group(b, &vs, 1.0);
        e.set_vertex_group_locked(b, true);
        e.clear_vertex_group(a);
        assert_eq!(e.vertex_group_size(a), 0);
        e.assign_to_vertex_group(a, &vs, 1.0);
        // Out of every group, locked ones too.
        e.remove_from_all_vertex_groups(&vs[..1]);
        assert!(e.vertex(vs[0]).unwrap().weights().is_empty());
        assert_eq!(e.vertex_group_size(b), 3);
        e.remove_all_vertex_groups(true);
        assert_eq!(e.vertex_group_ids().collect::<Vec<_>>(), [b]);
        e.remove_all_vertex_groups(false);
        assert_eq!(e.vertex_group_count(), 0);
    }

    #[test]
    fn mirror_swaps_weights_across_x() {
        let mut e = Entities::new();
        e.add_line(DVec3::new(-5.0, 0.0, 0.0), DVec3::new(5.0, 0.0, 0.0))
            .unwrap();
        e.add_line(DVec3::new(5.0, 0.0, 0.0), DVec3::new(9.0, 3.0, 0.0))
            .unwrap();
        let g = e.add_vertex_group("Side");
        let left = e.find_vertex(DVec3::new(-5.0, 0.0, 0.0)).unwrap();
        let right = e.find_vertex(DVec3::new(5.0, 0.0, 0.0)).unwrap();
        let lone = e.find_vertex(DVec3::new(9.0, 3.0, 0.0)).unwrap();
        e.assign_to_vertex_group(g, &[left], 0.8);
        e.assign_to_vertex_group(g, &[lone], 0.3);
        e.mirror_vertex_group(g);
        assert_eq!(e.vertex(left).unwrap().weight(g), None);
        assert_eq!(e.vertex(right).unwrap().weight(g), Some(0.8));
        // No mirror: kept.
        assert_eq!(e.vertex(lone).unwrap().weight(g), Some(0.3));
    }

    #[test]
    fn a_blended_zero_leaves_the_point_out() {
        let mut e = Entities::new();
        e.add_line(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0)).unwrap();
        let g = e.add_vertex_group("G");
        let vs: Vec<VertexId> = e.vertex_ids().collect();
        e.assign_to_vertex_group(g, &vs, 0.0);
        let edge = e.edge_ids().next().unwrap();
        let m = e.split_edge(edge, DVec3::new(5.0, 0.0, 0.0));
        assert_eq!(e.vertex(m).unwrap().weight(g), None);
    }

    #[test]
    fn mean_value_coordinates_reproduce_a_corner_and_the_centre() {
        let sq = [
            DVec2::new(0.0, 0.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(1.0, 1.0),
            DVec2::new(0.0, 1.0),
        ];
        let c = mean_value(DVec2::new(0.5, 0.5), &sq);
        for s in &c {
            assert!((s - 0.25).abs() < 1e-9);
        }
        let k = mean_value(DVec2::new(1.0, 0.0), &sq);
        assert_eq!(k, vec![0.0, 1.0, 0.0, 0.0]);
        let side = mean_value(DVec2::new(0.25, 0.0), &sq);
        assert!((side[0] - 0.75).abs() < 1e-9 && (side[1] - 0.25).abs() < 1e-9);
        // Reproduces a linear function inside.
        let p = DVec2::new(0.3, 0.6);
        let s = mean_value(p, &sq);
        let x: f64 = s.iter().zip(&sq).map(|(w, c)| w * c.x).sum();
        assert!((x - 0.3).abs() < 1e-9);
    }
}
