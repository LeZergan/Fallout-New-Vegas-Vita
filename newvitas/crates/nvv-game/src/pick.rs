//! The activation pick: what the crosshair can use, as the original's.

use glam::Vec3;

/// The activation pick, as the original's crosshair: a sphere of `fActivatePickSphereRadius`
/// 16 swept from the eye along the view, `iActivatePickLength` 150 long [observed: NVForever
/// physics.md, read from the running original].
pub const PICK_REACH: f32 = 150.0;
pub const PICK_RADIUS: f32 = 16.0;

/// Whether the activation pick (from `eye` along `dir`, `reach` long, [`PICK_RADIUS`] wide)
/// comes within `radius` of the segment `a`-`b` (a standing capsule; a point when `a` is
/// `b`), and if so how far along the view it passes closest to it (the nearer of two
/// things picked is the one in front).
pub fn capsule(eye: Vec3, dir: Vec3, a: Vec3, b: Vec3, radius: f32, reach: f32) -> Option<f32> {
    // The closest points of the two segments [the standard segment-segment closest point].
    let d1 = dir * reach;
    let d2 = b - a;
    let r = eye - a;
    let (aa, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (s, t) = if e <= 1e-6 {
        ((-d1.dot(r) / aa).clamp(0.0, 1.0), 0.0)
    } else {
        let c = d1.dot(r);
        let bb = d1.dot(d2);
        let denom = aa * e - bb * bb;
        let mut s = if denom > 1e-6 { ((bb * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
        let mut t = (bb * s + f) / e;
        if t < 0.0 {
            t = 0.0;
            s = (-c / aa).clamp(0.0, 1.0);
        } else if t > 1.0 {
            t = 1.0;
            s = ((bb - c) / aa).clamp(0.0, 1.0);
        }
        (s, t)
    };
    let gap = (eye + d1 * s - (a + d2 * t)).length();
    (gap <= radius + PICK_RADIUS).then_some(s * reach)
}

/// How wide a body lies about each of its bones, for one whose standing ball is `ball` wide.
pub fn body_radius(ball: f32) -> f32 {
    (ball * 0.25).clamp(22.0, 45.0)
}

/// The pick on a body lying with its bones at `bones` (each `radius` wide): how far along the
/// view it is touched first. The original's sphere sweeps against the ragdoll itself.
pub fn body(eye: Vec3, dir: Vec3, bones: impl IntoIterator<Item = Vec3>, radius: f32) -> Option<f32> {
    bones.into_iter().filter_map(|b| capsule(eye, dir, b, b, radius, PICK_REACH)).min_by(f32::total_cmp)
}

/// A thing the pick can touch: its box in the world, from its base's bounds (OBND) and where
/// it is placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub centre: Vec3,
    /// The box's axes (unit) and half its size along each.
    pub axes: [Vec3; 3],
    pub half: Vec3,
}

impl Shape {
    /// The box of `bounds` (min x, y, z, max x, y, z) placed at `pos` with `rot` and `scale`.
    /// None for a base without bounds.
    pub fn placed(pos: [f32; 3], rot: [f32; 3], scale: f32, bounds: [i16; 6]) -> Option<Shape> {
        let (lo, hi) = (Vec3::new(bounds[0].into(), bounds[1].into(), bounds[2].into()), Vec3::new(bounds[3].into(), bounds[4].into(), bounds[5].into()));
        if (hi - lo).max_element() < 1.0 {
            return None;
        }
        let r = crate::loose::rotation(rot);
        Some(Shape {
            centre: Vec3::from(pos) + r * ((lo + hi) * 0.5 * scale),
            axes: [r.x_axis, r.y_axis, r.z_axis],
            // A flat thing (a poster, a bear trap) keeps a little depth.
            half: ((hi - lo) * 0.5 * scale).max(Vec3::splat(1.0)),
        })
    }

    /// An upright box `half` wide each way and `tall` high on `feet`.
    pub fn upright(feet: Vec3, half: f32, tall: f32) -> Shape {
        Shape { centre: feet + Vec3::Z * tall * 0.5, axes: [Vec3::X, Vec3::Y, Vec3::Z], half: Vec3::new(half, half, tall * 0.5) }
    }

    /// A piece of furniture's box without its sitter: OBND holds the marker's figure too
    /// (Stool01L is 125 high), some 45 above what the crosshair can touch.
    pub fn seat(mut self) -> Shape {
        let cut = 45.0f32.min(self.half.z);
        self.half.z -= cut * 0.5;
        self.centre -= self.axes[2] * (cut * 0.5);
        self
    }

    fn local(&self, p: Vec3) -> Vec3 {
        let d = p - self.centre;
        Vec3::new(d.dot(self.axes[0]), d.dot(self.axes[1]), d.dot(self.axes[2]))
    }

    /// Whether `p` is in the box grown by `grow`.
    pub fn holds(&self, p: Vec3, grow: f32) -> bool {
        self.local(p).abs().cmple(self.half + Vec3::splat(grow)).all()
    }

    /// The point of the box closest to `p`.
    pub fn closest(&self, p: Vec3) -> Vec3 {
        let l = self.local(p).clamp(-self.half, self.half);
        self.centre + self.axes[0] * l.x + self.axes[1] * l.y + self.axes[2] * l.z
    }

    /// How far along the ray it enters the box (0 from inside it).
    pub fn entry(&self, eye: Vec3, dir: Vec3) -> Option<f32> {
        let o = self.local(eye);
        let d = Vec3::new(dir.dot(self.axes[0]), dir.dot(self.axes[1]), dir.dot(self.axes[2]));
        let (mut lo, mut hi) = (0.0f32, f32::INFINITY);
        for i in 0..3 {
            if d[i].abs() < 1e-6 {
                if o[i].abs() > self.half[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((-self.half[i] - o[i]) / d[i], (self.half[i] - o[i]) / d[i]);
            lo = lo.max(a.min(b));
            hi = hi.min(a.max(b));
        }
        (lo <= hi).then_some(lo)
    }
}

/// How far behind the first surface the view meets a thing's box may begin and still be what
/// was hit: a thing's collision reaches a little over its bounds.
pub const SURFACE_SLACK: f32 = 8.0;

/// What the crosshair is on, as the original picks it (ViewCaster::FindActivateREFR @fnv
/// 0x00631d60, viewcaster_o2_variant_od_oy_noo2_variant.cpp): first whatever the view ray
/// itself meets nearest, a wall as well as a thing; when that is nothing to use, the thing in
/// the 16 unit sphere swept along the view that lies least aside of it, unless something
/// stands between (`clear` of a point: nothing between it and the eye).
///
/// `wall` is how far the ray goes before the first collision surface of any kind (which is
/// the thing's own when it has collision). The original knows whose surface that is; here it
/// is the smallest box the surface lies in.
pub fn choose<K: Copy>(eye: Vec3, dir: Vec3, wall: Option<f32>, things: &[(K, Shape)], clear: &mut dyn FnMut(Vec3) -> bool) -> Option<K> {
    if let Some(at) = wall.filter(|&w| w <= PICK_REACH).map(|w| eye + dir * w) {
        let size = |s: &Shape| s.half.x * s.half.y * s.half.z;
        let hit = things.iter().filter(|(_, s)| s.holds(at, SURFACE_SLACK)).min_by(|a, b| size(&a.1).total_cmp(&size(&b.1)));
        if let Some((k, _)) = hit {
            return Some(*k);
        }
    }
    beside(eye, dir, PICK_REACH, PICK_RADIUS, things.iter().copied(), clear).map(|n| n.0)
}

/// Where the ray from `eye` along `dir`, `reach` long, passes `s` closest: how far aside of it, how far along the
/// ray, and the point of the box there.
pub fn aside(s: &Shape, eye: Vec3, dir: Vec3, reach: f32) -> (f32, f32, Vec3) {
    if let Some(t) = s.entry(eye, dir) {
        // (Entered beyond the reach: no nearer than its near side.)
        return if t <= reach { (0.0, t, eye + dir * t) } else { (t - reach, reach, eye + dir * t) };
    }
    // Closest points of the ray and the box, found by going from one to the other.
    let mut t = (s.centre - eye).dot(dir).clamp(0.0, reach);
    let mut p = s.closest(eye + dir * t);
    for _ in 0..12 {
        t = (p - eye).dot(dir).clamp(0.0, reach);
        p = s.closest(eye + dir * t);
    }
    ((p - (eye + dir * t)).length(), t, p)
}

/// Of `things`, the one that lies least aside of the view within `radius` of it and `reach`, unless something
/// stands between it and the eye (`clear` of its point): the thing, how far along the view, its point.
pub fn beside<K: Copy>(eye: Vec3, dir: Vec3, reach: f32, radius: f32, things: impl IntoIterator<Item = (K, Shape)>, clear: &mut dyn FnMut(Vec3) -> bool) -> Option<(K, f32, Vec3)> {
    let mut near: Vec<(K, f32, f32, Vec3)> = things
        .into_iter()
        .filter(|(_, s)| (s.centre - eye).cross(dir).length() <= radius + s.half.length())
        .filter_map(|(k, s)| {
            let (off, t, p) = aside(&s, eye, dir, reach);
            (off == 0.0 || t > 0.0 && off <= radius).then_some((k, off, t, p))
        })
        .collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)));
    near.into_iter().find(|n| clear(n.3)).map(|n| (n.0, n.2, n.3))
}

/// Where the original's pick finds nothing at all: a little farther and wider, for what is small and picked up,
/// picked or opened (a flower, a cap, a drawer). A stick does not point as a mouse does, and what lies on the
/// ground is 117 units under the eye, of the 150 the pick reaches (the user, 2026-12-28: "hard to find their
/// pickup hitbox"). [design]
pub const HELP_REACH: f32 = 190.0;
pub const HELP_RADIUS: f32 = 34.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// Doc Mitchell's couch, its back to the player: the crosshair on its end, not its middle.
    #[test]
    fn a_couch_is_picked_by_its_shape_not_its_middle() {
        let couch = Shape::placed([0.0, 0.0, 0.0], [0.0; 3], 1.0, [-90, -35, 0, 90, 35, 70]).unwrap();
        let eye = Vec3::new(70.0, -100.0, 112.0);
        let dir = (Vec3::new(70.0, -20.0, 60.0) - eye).normalize();
        let on = couch.entry(eye, dir).unwrap();
        assert_eq!(choose(eye, dir, Some(on + 5.0), &[(1, couch)], &mut |_| false), Some(1));
        // The narrow post it was before misses it.
        assert!(capsule(eye, dir, Vec3::ZERO, Vec3::Z * 90.0, 40.0, PICK_REACH).is_none());
        // Turned a quarter, that spot is empty.
        let turned = Shape::placed([0.0; 3], [0.0, 0.0, std::f32::consts::FRAC_PI_2], 1.0, [-90, -35, 0, 90, 35, 70]).unwrap();
        assert_eq!(choose(eye, Vec3::new(1.0, 1.0, 0.0).normalize(), None, &[(1, turned)], &mut |_| true), None);
    }

    /// Prospector Saloon, run 19: the view passes over a stool; nothing is picked.
    #[test]
    fn a_stool_below_the_view_is_not_picked_by_its_sitters_room() {
        let stool = Shape::placed([90.0, 0.0, 24.0], [0.0; 3], 1.0, [-25, -53, -24, 38, 55, 101]).unwrap();
        let eye = Vec3::new(0.0, 0.0, 117.0);
        let dir = Vec3::new(1.0, 0.0, -0.05).normalize();
        assert_eq!(choose(eye, dir, None, &[(1, stool)], &mut |_| true), Some(1));
        assert_eq!(choose(eye, dir, None, &[(1, stool.seat())], &mut |_| true), None);
        let down = (Vec3::new(90.0, 0.0, 50.0) - eye).normalize();
        assert_eq!(choose(eye, down, None, &[(1, stool.seat())], &mut |_| true), Some(1));
    }

    /// A flower at the feet, looked at past its side: out of the original's pick, within the wider one.
    #[test]
    fn what_lies_a_little_aside_is_found_when_nothing_else_is() {
        let eye = Vec3::new(0.0, 0.0, 117.0);
        let flower = Shape::upright(Vec3::new(110.0, 0.0, 0.0), 8.0, 20.0);
        let dir = (Vec3::new(110.0, 36.0, 10.0) - eye).normalize();
        assert_eq!(choose(eye, dir, None, &[(1, flower)], &mut |_| true), None);
        assert_eq!(beside(eye, dir, HELP_REACH, HELP_RADIUS, [(1, flower)], &mut |_| true).map(|n| n.0), Some(1));
        // Behind something it is not; and of two the one less aside.
        assert!(beside(eye, dir, HELP_REACH, HELP_RADIUS, [(1, flower)], &mut |_| false).is_none());
        let nearer = Shape::upright(Vec3::new(110.0, 30.0, 0.0), 4.0, 20.0);
        assert_eq!(beside(eye, dir, HELP_REACH, HELP_RADIUS, [(1, flower), (2, nearer)], &mut |_| true).map(|n| n.0), Some(2));
        // Behind the back nothing is.
        assert!(beside(eye, -dir, HELP_REACH, HELP_RADIUS, [(1, flower)], &mut |_| true).is_none());
    }

    #[test]
    fn a_wall_hides_what_is_behind_it() {
        let safe = Shape::upright(Vec3::new(100.0, 0.0, 0.0), 20.0, 130.0);
        let eye = Vec3::new(0.0, 0.0, 112.0);
        assert_eq!(choose(eye, Vec3::X, Some(80.0), &[(1, safe)], &mut |_| true), Some(1));
        assert_eq!(choose(eye, Vec3::X, Some(40.0), &[(1, safe)], &mut |_| false), None);
    }

    #[test]
    fn the_surface_met_says_which_of_two_boxes() {
        // A terminal on a desk whose box reaches in front of it.
        let desk = Shape::upright(Vec3::new(100.0, 0.0, 0.0), 40.0, 120.0);
        let terminal = Shape::upright(Vec3::new(110.0, 0.0, 90.0), 12.0, 30.0);
        let eye = Vec3::new(0.0, 0.0, 112.0);
        assert_eq!(choose(eye, Vec3::X, Some(99.0), &[(1, desk), (2, terminal)], &mut |_| true), Some(2));
    }

    #[test]
    fn beside_the_view_the_least_aside_in_the_open_is_picked() {
        let eye = Vec3::new(0.0, 0.0, 112.0);
        let (a, b) = (Shape::upright(Vec3::new(80.0, 20.0, 100.0), 5.0, 20.0), Shape::upright(Vec3::new(120.0, -12.0, 100.0), 5.0, 20.0));
        assert_eq!(choose(eye, Vec3::X, None, &[(1, a), (2, b)], &mut |_| true), Some(2));
        assert_eq!(choose(eye, Vec3::X, None, &[(1, a), (2, b)], &mut |p| p.y > 0.0), Some(1));
        let aside = Shape::upright(Vec3::new(80.0, 40.0, 100.0), 5.0, 20.0);
        assert_eq!(choose(eye, Vec3::X, None, &[(1, aside)], &mut |_| true), None);
    }

    #[test]
    fn a_person_ahead_is_picked_and_one_aside_or_far_is_not() {
        let eye = Vec3::new(0.0, 0.0, 112.0);
        let dir = Vec3::X;
        let (a, b) = (Vec3::new(100.0, 0.0, 10.0), Vec3::new(100.0, 0.0, 118.0));
        let t = capsule(eye, dir, a, b, 20.0, PICK_REACH).expect("ahead");
        assert!((t - 100.0).abs() < 1.0, "closest at its axis, {t}");
        // Two metres to the side: not picked.
        assert!(capsule(eye, dir, a + Vec3::Y * 200.0, b + Vec3::Y * 200.0, 20.0, PICK_REACH).is_none());
        // Behind the player: not picked.
        assert!(capsule(eye, dir, a - Vec3::X * 200.0, b - Vec3::X * 200.0, 20.0, PICK_REACH).is_none());
        // Ahead but beyond the reach (its front 250 away): not picked.
        assert!(capsule(eye, dir, a + Vec3::X * 170.0, b + Vec3::X * 170.0, 20.0, PICK_REACH).is_none());
    }

    #[test]
    fn looking_down_at_a_point_on_the_floor() {
        let eye = Vec3::new(0.0, 0.0, 112.0);
        let to = Vec3::new(80.0, 0.0, 0.0) - eye;
        let p = Vec3::new(80.0, 0.0, 0.0);
        assert!(capsule(eye, to.normalize(), p, p, 30.0, PICK_REACH).is_some());
        assert!(capsule(eye, Vec3::X, p, p, 30.0, PICK_REACH).is_none(), "looking level over it");
    }

    #[test]
    fn a_body_is_found_where_it_lies() {
        // Dead on the floor two steps ahead, slid a little from where it stood.
        let eye = Vec3::new(0.0, 0.0, 118.0);
        let lying: Vec<Vec3> = (0..8).map(|k| Vec3::new(k as f32 * 18.0 - 63.0, 95.0, 8.0)).collect();
        let r = body_radius(85.0);
        for x in [-55.0f32, 0.0, 55.0] {
            let at = (Vec3::new(x, 95.0, 8.0) - eye).normalize();
            assert!(body(eye, at, lying.iter().copied(), r).is_some(), "{x}");
        }
        // Looking ahead over it finds nothing.
        assert!(body(eye, Vec3::Y, lying.iter().copied(), r).is_none());
    }
}
