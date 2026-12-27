//! Eye adaptation: a dark view is shown brighter, as by the original's HDR pass (Eye Adapt Speed
//! and Target LUM of the image space). Its rule is NVForever's, fitted to 31 of the original's
//! frames (`nvforever/src/eye_adapt.rs`, spec-notes/world.md §6 "Eye adaptation"): a picture whose
//! mean log2 luminance lies under a reference is lifted by 0.85 EV for each EV it lies under it,
//! 5 EV at most; brighter ones are left alone.
//!
//! The Vita has no HDR picture to measure: the last frame's finished one is shrunk to 32 x 18
//! texels every few frames, read a little later (nobody waits for the GPU), and its grade taken
//! off again. What the interface covered of it is left out: the black behind a talk's choices made
//! the world behind it brighter (the Vita, 2026-12-27). The lift goes into the next frames' grade (`Eye::expose`), so it costs no pass.

use nvv_render::{glass::Covered, RenderTarget, Renderer};

const ACROSS: usize = 32;
const DOWN: usize = 18;
/// Rows at the picture's foot that are not measured: the HUD's bars lie there.
const FOOT: usize = 3;
/// Fewer texels than these left beside the interface say nothing of the place.
const LEAST: usize = ACROSS * DOWN / 8;
/// A measurement begins this many frames after the last one, and is read this many after it began.
const EVERY: u32 = 8;
const LATER: u32 = 4;

/// NVForever's `REFERENCE_EV` (at a Target LUM of 1.4), `LIFT_SLOPE`, `MAX_LIFT`, `SKY_WEIGHT` and
/// `ADAPT_SPEED` (EV a second).
const REFERENCE_EV: f32 = -6.8;
const SLOPE: f32 = 0.85;
const MAX_LIFT: f32 = 5.0;
const SKY_WEIGHT: f32 = 1.0 / 16.0;
const SPEED: f32 = 3.0;
/// Target LUM: the Mojave's image space has 1.4, the rooms' lie from 0.5 to 1.2, 1.0 the most of
/// them (IMGS DNAM; not in the cooked data).
pub const OUTDOORS_LUM: f32 = 1.4;
pub const ROOM_LUM: f32 = 1.0;

/// How far a picture of mean log2 luminance `mean` is lifted, EV.
fn lift(mean: f32, target_lum: f32) -> f32 {
    (SLOPE * (REFERENCE_EV + (target_lum / 1.4).log2() - mean)).clamp(0.0, MAX_LIFT)
}

/// The mean log2 luminance of a finished picture (RGBA rows from its foot up) before `grade`, which
/// it was shown through; `weight` of each texel. `None` where too little of it counts. The darkest tenth is left out, as NVForever does.
fn mean_ev(pixels: &[[u8; 4]], grade: &[f32; 12], weight: &[f32]) -> Option<f32> {
    const LUM: [f32; 3] = [0.299, 0.587, 0.114];
    // What the grade makes of a grey: its slope and its offset.
    let slope: f32 = (0..3).map(|r| LUM[r] * (grade[r * 3] + grade[r * 3 + 1] + grade[r * 3 + 2])).sum();
    let offset: f32 = (0..3).map(|r| LUM[r] * grade[9 + r]).sum();
    if slope < 1e-3 {
        return None;
    }
    let mut of: Vec<(f32, f32)> = Vec::with_capacity(ACROSS * DOWN);
    for (p, &w) in pixels.iter().zip(weight) {
        if w <= 0.0 {
            continue;
        }
        let shown = (0..3).map(|k| LUM[k] * f32::from(p[k])).sum::<f32>() / 255.0;
        // One the grade made black was no brighter than what it takes away: half of that.
        let own = if shown < 0.002 { (0.001 - offset).max(0.001) / slope * 0.5 } else { (shown - offset) / slope };
        // (The display's values are linear light to the power of 1 / 2.2.)
        of.push((own.clamp(0.002, 1.0).log2() * 2.2, w));
    }
    if of.len() < LEAST {
        return None;
    }
    of.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let all: f32 = of.iter().map(|p| p.1).sum();
    let mut skip = all * 0.1;
    let (mut sum, mut n) = (0.0, 0.0);
    for (ev, w) in of {
        let left = (w - skip).max(0.0);
        skip = (skip - w).max(0.0);
        (sum, n) = (sum + ev * left, n + left);
    }
    (n > 0.0).then(|| sum / n)
}

/// How much each texel counts: the sky a sixteenth of the world, the HUD's rows and what else the
/// interface lay `over` not at all. `pitch` of the view (up is more), `half` of its height as an
/// angle.
fn weights(outdoors: bool, pitch: f32, half: f32, over: &Covered) -> Vec<f32> {
    let row = |y: usize| {
        let up = ((y as f32 + 0.5) / DOWN as f32 * 2.0 - 1.0) * half.tan();
        match y {
            _ if y < FOOT => 0.0,
            _ if outdoors && pitch + up.atan() > 0.05 => SKY_WEIGHT,
            _ => 1.0,
        }
    };
    let (w, h) = (960.0 / ACROSS as f32, 544.0 / DOWN as f32);
    // (The picture's rows go from its foot up, the interface's from the top down.)
    let hidden = |x: usize, y: usize| over.any(x as f32 * w, 544.0 - (y + 1) as f32 * h, (x + 1) as f32 * w, 544.0 - y as f32 * h);
    (0..ACROSS * DOWN).map(|i| if hidden(i % ACROSS, i / ACROSS) { 0.0 } else { row(i / ACROSS) }).collect()
}

pub struct Eye {
    small: Option<RenderTarget>,
    /// Frames since the last measurement began.
    since: u32,
    /// What the picture being measured was shown through, its texels' weights and its Target LUM.
    under: Option<([f32; 12], Vec<f32>, f32)>,
    /// The lift aimed at and the one in use, EV.
    aim: f32,
    now: f32,
    /// The lift the log told of last.
    told: f32,
    /// The last frame's whole grade: `None` when it showed no world as it is played.
    shown: Option<[f32; 12]>,
}

/// The view of the frame to come.
pub struct View {
    pub outdoors: bool,
    pub pitch: f32,
    pub half: f32,
    /// Where the interface lay in the last frame.
    pub over: Covered,
}

impl Eye {
    pub fn new() -> Eye {
        Eye { small: None, since: 0, under: None, aim: 0.0, now: 0.0, told: 0.0, shown: None }
    }

    /// Before anything of a frame is drawn.
    pub fn before(&mut self, r: &mut Renderer, view: &View, dt: f32) {
        let shown = self.shown.take();
        self.since += 1;
        if self.since == LATER {
            if let Some((grade, weight, target)) = self.under.take() {
                let seen = self.read(r);
                if let Some(mean) = seen.as_ref().and_then(|p| mean_ev(p, &grade, &weight)) {
                    self.aim = lift(mean, target);
                    if (self.aim - self.told).abs() > 0.7 {
                        self.told = self.aim;
                        let row = |y: usize| seen.iter().flat_map(|p| &p[y * ACROSS..][..ACROSS]).map(|p| u32::from(p[1])).sum::<u32>() / ACROSS as u32;
                        crate::info!("Eye adaptation: a mean of {mean:.1} EV, lifted by {:.1} (rows from the foot {} {} {})", self.aim, row(4), row(9), row(16));
                    }
                }
            }
        }
        if self.since >= EVERY {
            if let Some(grade) = shown {
                self.since = 0;
                if self.copy(r) {
                    self.under = Some((grade, weights(view.outdoors, view.pitch, view.half, &view.over), if view.outdoors { OUTDOORS_LUM } else { ROOM_LUM }));
                }
            }
        }
        self.now += (self.aim - self.now).clamp(-SPEED * dt, SPEED * dt);
    }

    /// Lifts what `grade` is given: the light before the grade.
    pub fn expose(&self, grade: &mut [f32; 12]) {
        if self.now > 0.01 {
            let k = (self.now / 2.2).exp2();
            grade[..9].iter_mut().for_each(|v| *v *= k);
        }
    }

    /// This frame shows the world alone (no menu, no fade over it), through `grade`.
    pub fn plain(&mut self, grade: &[f32; 12]) {
        self.shown = Some(*grade);
    }

    /// The last frame's picture, small.
    fn copy(&mut self, r: &mut Renderer) -> bool {
        if !cfg!(target_os = "vita") {
            return false;
        }
        if self.small.is_none() {
            match RenderTarget::new(&r.gl, ACROSS as i32, DOWN as i32) {
                Ok(t) => self.small = Some(t),
                Err(e) => {
                    crate::warn!("Eye adaptation: {e}");
                    // Not asked for again every frame.
                    self.since = 0;
                    return false;
                }
            }
        }
        if let Some(t) = &self.small {
            t.copy_shown(&r.gl);
            r.stats.draws += 1;
        }
        true
    }

    /// The small picture's texels, from where the GPU left them.
    fn read(&self, r: &Renderer) -> Option<Vec<[u8; 4]>> {
        let t = self.small.as_ref()?;
        #[cfg(target_os = "vita")]
        unsafe {
            let at = t.data(&r.gl)? as *const u32;
            return Some((0..ACROSS * DOWN).map(|i| at.add(i).read_volatile().to_le_bytes()).collect());
        }
        #[cfg(not(target_os = "vita"))]
        {
            let _ = (t, r);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

    fn grey(v: u8) -> Vec<[u8; 4]> {
        vec![[v, v, v, 255]; ACROSS * DOWN]
    }

    #[test]
    fn a_dark_picture_is_lifted_and_a_bright_one_is_not() {
        let w = weights(false, 0.0, 0.5, &Covered::default());
        let k = |v: u8, lum: f32| (lift(mean_ev(&grey(v), &PLAIN, &w).unwrap(), lum) / 2.2).exp2();
        assert_eq!(k(60, ROOM_LUM), 1.0);
        assert_eq!(k(31, OUTDOORS_LUM), 1.0);
        // Vault 22's light on its walls: some twice as bright.
        assert!((1.8..2.4).contains(&k(11, ROOM_LUM)), "{}", k(11, ROOM_LUM));
        // Never brighter than a place that needs no lift, and no more than 5 EV.
        for v in 1..=30u8 {
            assert!(f32::from(v) * k(v, OUTDOORS_LUM) <= 31.0 && k(v, OUTDOORS_LUM) <= (5.0f32 / 2.2).exp2() + 1e-3);
        }
    }

    /// The original's own places against the rule's numbers (world.md §6): Jacobstown lodge, the
    /// dam's lower level.
    #[test]
    fn it_is_the_rule_fitted_to_the_originals_frames() {
        assert!((lift(-9.6, 1.4) - 2.38).abs() < 0.01);
        assert_eq!(lift(-6.0, 1.4), 0.0);
        assert_eq!(lift(-20.0, 1.4), 5.0);
        assert!(lift(-9.6, 1.0) < lift(-9.6, 1.4));
    }

    /// What it lifts it measures again: the lift found is the same with the lift in the picture.
    #[test]
    fn it_does_not_feed_itself() {
        let w = weights(false, 0.0, 0.5, &Covered::default());
        for (slope, off) in [(1.0, 0.0), (1.55, -0.06), (1.2, -0.03)] {
            for own in [0.01f32, 0.03, 0.06, 0.1, 0.3] {
                let mut now = 0.0f32;
                let mut last = f32::MAX;
                for _ in 0..60 {
                    let k = (now / 2.2).exp2() * slope;
                    let g = [k, 0.0, 0.0, 0.0, k, 0.0, 0.0, 0.0, k, off, off, off];
                    let y = ((own * k + off).clamp(0.0, 1.0) * 255.0).round() as u8;
                    let aim = lift(mean_ev(&grey(y), &g, &w).unwrap(), 1.0);
                    last = aim - now;
                    now += last.clamp(-0.4, 0.4);
                }
                let want = lift(own.log2() * 2.2, 1.0);
                assert!((now - want).abs() < 0.35, "{slope} {own}: {now}, not {want}");
                assert!(last.abs() < 0.35, "{slope} {own}: {last} at the end");
            }
        }
    }

    #[test]
    fn the_sky_counts_little_and_the_hud_nothing() {
        let w = weights(true, 0.0, 0.5, &Covered::default());
        assert_eq!([0, 2, 5, 17].map(|y| w[y * ACROSS]), [0.0, 0.0, 1.0, SKY_WEIGHT]);
        assert!(weights(false, 1.0, 0.5, &Covered::default())[3 * ACROSS..].iter().all(|w| *w == 1.0));
        // A black night sky over lit ground: not lifted.
        let mut p = grey(45);
        p[ACROSS * 10..].fill([3, 3, 5, 255]);
        assert_eq!(lift(mean_ev(&p, &PLAIN, &w).unwrap(), OUTDOORS_LUM), 0.0);
        p[..ACROSS * FOOT].fill([255; 4]);
        assert_eq!(lift(mean_ev(&p, &PLAIN, &w).unwrap(), OUTDOORS_LUM), 0.0);
    }

    /// The Securitron vault, 2026-12-27: a talk's choices, black behind them, over a bright wall.
    #[test]
    fn the_black_behind_a_talks_choices_brightens_nothing() {
        let (x0, y0, x1, y1) = (170.0, 250.0, 790.0, 535.0);
        let mut over = Covered::default();
        over.add(x0, y0, x1, y1);
        let mut p = grey(36);
        for (i, t) in p.iter_mut().enumerate() {
            let (x, y) = ((i % ACROSS) as f32 * 30.0, 544.0 - (i / ACROSS + 1) as f32 * 544.0 / 18.0);
            if x + 30.0 > x0 && x < x1 && y + 544.0 / 18.0 > y0 && y < y1 {
                *t = [0, 0, 0, 255];
            }
        }
        let with = |o: &Covered| lift(mean_ev(&p, &PLAIN, &weights(false, 0.0, 0.5, o)).unwrap(), ROOM_LUM);
        assert!(with(&Covered::default()) > 0.5, "{}", with(&Covered::default()));
        assert_eq!(with(&over), 0.0);
        // Under an interface nearly everywhere nothing is measured.
        for y in 0..5 {
            over.add(0.0, y as f32 * 100.0, 960.0, y as f32 * 100.0 + 100.0);
        }
        assert_eq!(mean_ev(&p, &PLAIN, &weights(false, 0.0, 0.5, &over)), None);
    }
}
