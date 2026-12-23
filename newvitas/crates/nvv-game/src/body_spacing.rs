//! Horizontal clearance for combat movement, independent of the skeleton's shot targets.

use glam::{Vec2, Vec3};

#[derive(Clone, Copy)]
pub struct Body {
    pub id: u32,
    pub feet: Vec3,
    pub radius: f32,
    /// A long body lies along its back: its middle line reaches this far either way from
    /// `feet` (zero: it stands, a circle seen from above).
    pub along: Vec2,
    pub height: f32,
    pub movable: bool,
}

/// The body an actor's skeleton bound (half sizes to the side, forward, up) gives it: its
/// radius, and how far its middle line reaches to the side and forward. Longer than high, it is
/// a capsule lying along its longer side, as thick as the lesser of the other two, with a
/// thicker one at each end when the greater is much more; else one that stands
/// (bhkCharacterController::InitShapes @fnv 0x00c72410, blk_00c60000_od_o2_nood_variant.cpp;
/// [design] the thicker ends' radius is used all along). A radscorpion's is 250 long and 80
/// wide: as the circle of 64 it was, its claws and tail stood inside others and the camera.
pub fn shape([x, y, z]: [f32; 3]) -> (f32, Vec2) {
    if x <= z && y <= z {
        return ((x + y) * 0.5, Vec2::ZERO);
    }
    let (long, other) = if x > y { (x, y) } else { (y, x) };
    let (thin, thick) = (other.min(z), other.max(z));
    let radius = if thick * 0.75 > thin { thin.max(thick - thin - 1.0) } else { thin };
    let half = (long - radius).max(0.0);
    (radius, if x > y { Vec2::new(half, 0.0) } else { Vec2::new(0.0, half) })
}

/// The points nearest each other of two lines, given by their middles and half ways.
fn nearest(a: Vec2, along_a: Vec2, b: Vec2, along_b: Vec2) -> (Vec2, Vec2) {
    let (aa, bb, ab) = (along_a.length_squared(), along_b.length_squared(), along_a.dot(along_b));
    let d = a - b;
    let mut best = (a, b);
    let mut least = f32::MAX;
    let mut look = |s: f32, t: f32| {
        let (p, q) = (a + along_a * s, b + along_b * t);
        if p.distance_squared(q) < least {
            least = p.distance_squared(q);
            best = (p, q);
        }
    };
    // Where the lines cross, else an end of one against the other.
    let det = aa * bb - ab * ab;
    if det > 1e-3 * aa * bb && det > 0.0 {
        let s = (ab * d.dot(along_b) - bb * d.dot(along_a)) / det;
        let t = (aa * d.dot(along_b) - ab * d.dot(along_a)) / det;
        if s.abs() <= 1.0 && t.abs() <= 1.0 {
            look(s, t);
        }
    }
    for e in [-1.0, 0.0, 1.0] {
        look(e, if bb > 0.0 { ((d + along_a * e).dot(along_b) / bb).clamp(-1.0, 1.0) } else { 0.0 });
        look(if aa > 0.0 { ((along_b * e - d).dot(along_a) / aa).clamp(-1.0, 1.0) } else { 0.0 }, e);
    }
    best
}

impl Body {
    fn neighbour(self, other: Body, extra: f32) -> Option<(Vec2, f32)> {
        if self.id == other.id || (self.feet.z - other.feet.z).abs() >= (self.height.min(other.height) * 0.75).clamp(30.0, 90.0) {
            return None;
        }
        let reach = self.radius + other.radius;
        let far = reach + extra + self.along.length() + other.along.length();
        let between = (self.feet - other.feet).truncate();
        if between.length_squared() > far * far {
            return None;
        }
        let (p, q) = if self.along == Vec2::ZERO && other.along == Vec2::ZERO {
            (self.feet.truncate(), other.feet.truncate())
        } else {
            nearest(self.feet.truncate(), self.along, other.feet.truncate(), other.along)
        };
        let offset = p - q;
        if offset.length_squared() > (reach + extra).powi(2) {
            return None;
        }
        let distance = offset.length();
        let normal = if distance > 1e-3 {
            offset / distance
        } else if between.length_squared() > 1.0 {
            // Their middle lines cross: apart the way their middles lie.
            between.normalize()
        } else {
            // A spawn or old save can put two actors on exactly the same point.
            let angle = ((self.id ^ other.id) % 360) as f32 * std::f32::consts::TAU / 360.0;
            let direction = Vec2::from_angle(angle);
            if self.id < other.id { direction } else { -direction }
        };
        Some((normal, distance - reach))
    }
}

/// Those who stand or lie inside one another: whom, and how deep (for test scripts).
pub fn overlaps(bodies: &[Option<Body>]) -> Vec<(u32, u32, f32)> {
    let all: Vec<Body> = bodies.iter().flatten().copied().collect();
    let mut out = Vec::new();
    for (n, a) in all.iter().enumerate() {
        for b in &all[n + 1..] {
            if let Some((_, gap)) = a.neighbour(*b, 0.0).filter(|(_, gap)| *gap < 0.0) {
                out.push((a.id, b.id, -gap));
            }
        }
    }
    out
}

/// Limit a step towards an occupied spot, retaining the component along its edge.
pub fn clip(body: Body, mut step: Vec2, bodies: &[Option<Body>]) -> Vec2 {
    let extra = step.length();
    for _ in 0..2 {
        let mut changed = false;
        for &other in bodies.iter().flatten() {
            let Some((normal, gap)) = body.neighbour(other, extra) else { continue };
            let into = -step.dot(normal) - gap.max(0.0);
            if into > 0.0 {
                step += normal * into;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    step
}

/// Recover overlaps smoothly, with the whole correction on the moving actor if its
/// neighbour is the player or an actor outside this fight.
pub fn correction(body: Body, bodies: &[Option<Body>], dt: f32) -> Vec2 {
    let mut step = Vec2::ZERO;
    for &other in bodies.iter().flatten() {
        if let Some((normal, gap)) = body.neighbour(other, 0.0) {
            let share = if other.movable { 0.5 } else { 1.0 };
            step -= normal * gap * share;
        }
    }
    step.clamp_length_max(80.0 * dt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(id: u32, feet: Vec3, radius: f32) -> Body {
        Body { id, feet, radius, along: Vec2::ZERO, height: 128.0, movable: true }
    }

    #[test]
    fn pursuit_slides_along_a_body_and_respects_both_radii() {
        let pursuer = body(1, Vec3::ZERO, 20.0);
        let creature = body(2, Vec3::X * 53.0, 30.0);
        let step = clip(pursuer, Vec2::new(12.0, 7.0), &[Some(creature)]);
        assert!((step - Vec2::new(3.0, 7.0)).length() < 0.001);
    }

    #[test]
    fn long_bodies_take_the_room_they_need() {
        // A person stands, a radscorpion and a dog lie along their backs (their own bounds).
        let (r, along) = shape([23.1, 17.6, 66.2]);
        assert!((r - 20.35).abs() < 0.01 && along == Vec2::ZERO);
        let (r, along) = shape([70.6, 125.8, 30.2]);
        assert!((r - 39.4).abs() < 0.01 && (along - Vec2::new(0.0, 86.4)).length() < 0.01);
        assert!((shape([29.6, 62.8, 35.5]).0 - 29.6).abs() < 0.01);
        // Head on it stops with its claws at the player, not with its middle there.
        let mut scorpion = Body { along, ..body(1, Vec3::ZERO, r) };
        let player = body(2, Vec3::Y * 160.0, 20.0);
        let step = clip(scorpion, Vec2::Y * 40.0, &[Some(player)]);
        assert!((step.y - 14.2).abs() < 0.01);
        // Beside one another two stand 79 apart, end to end 252.
        let beside = Body { id: 3, feet: Vec3::X * 78.8, ..scorpion };
        assert!(scorpion.neighbour(beside, 1.0).unwrap().1.abs() < 0.01);
        let behind = Body { id: 3, feet: Vec3::Y * 251.6, ..scorpion };
        assert!(scorpion.neighbour(behind, 1.0).unwrap().1.abs() < 0.01);
        // Lying across one another they part.
        scorpion.along = Vec2::X * 86.4;
        let across = Body { id: 3, feet: Vec3::new(10.0, 20.0, 0.0), along: Vec2::Y * 86.4, ..scorpion };
        let (way, gap) = scorpion.neighbour(across, 0.0).unwrap();
        assert!(gap < -78.0 && way.dot(Vec2::new(-10.0, -20.0)) > 0.0);
    }

    #[test]
    fn actors_on_another_floor_do_not_interfere() {
        let ground = body(1, Vec3::ZERO, 24.0);
        let upstairs = body(2, Vec3::Z * 110.0, 24.0);
        assert_eq!(clip(ground, Vec2::X * 12.0, &[Some(upstairs)]), Vec2::X * 12.0);
        assert_eq!(correction(ground, &[Some(upstairs)], 0.033), Vec2::ZERO);
    }

    #[test]
    fn overlapping_actors_separate_at_a_bounded_speed() {
        let a = body(1, Vec3::ZERO, 22.0);
        let b = body(2, Vec3::ZERO, 22.0);
        let bodies = [Some(a), Some(b)];
        let ma = correction(a, &bodies, 0.05);
        let mb = correction(b, &bodies, 0.05);
        assert!((ma.length() - 4.0).abs() < 0.001);
        assert!((ma + mb).length() < 0.001);
    }
}
