//! The view-angle falloffs of the baked world's blended shapes: light cones, the glows that
//! fill a room, mist. A shape's opacity goes from one value to another between two angles
//! off its normal (`BSShaderNoLighting` @fnv 0x00bc9a50 gives the four values, the game's
//! NOLIGHT006.vso does the arithmetic). The placed models use only the 37 listed here
//! (`nvv-cook/examples/falloffs.rs`), so a batch keeps its place in the list, in the
//! `alpha_ref` that blended batches have no other use for.

/// First and last angle in degrees, the opacity at each.
const LIST: [[f32; 4]; 37] = [
    [85.0, 90.0, 1.0, 0.0],
    [80.0, 90.0, 1.0, 0.0],
    [75.0, 90.0, 1.0, 0.0],
    [75.0, 88.0, 1.0, 0.0],
    [75.0, 85.0, 1.0, 0.0],
    [65.0, 90.0, 1.0, 0.0],
    [65.0, 88.0, 1.0, 0.0],
    [65.0, 85.0, 1.0, 0.0],
    [65.0, 80.0, 1.0, 0.0],
    [60.0, 80.0, 1.0, 0.0],
    [60.0, 75.0, 1.0, 0.0],
    [55.0, 72.0, 1.0, 0.0],
    [50.0, 90.0, 1.0, 0.0],
    [50.0, 85.0, 1.0, 0.0],
    [45.0, 90.0, 1.0, 0.0],
    [45.0, 85.0, 1.0, 0.0],
    [45.0, 80.0, 1.0, 0.0],
    [45.0, 75.0, 1.0, 0.0],
    [45.0, 0.0, 1.0, 0.0],
    [35.0, 85.0, 1.0, 0.0],
    [35.0, 80.0, 1.0, 0.0],
    [35.0, 65.0, 1.0, 0.0],
    [35.0, 65.0, 1.0, 0.6],
    [30.0, 70.0, 1.0, 0.0],
    [25.0, 65.0, 1.0, 0.0],
    [20.0, 80.0, 1.0, 0.0],
    [20.0, 60.0, 1.0, 0.0],
    [15.0, 75.0, 1.0, 0.0],
    [10.0, 80.0, 1.0, 0.0],
    [0.0, 90.0, 0.2, 0.0],
    [0.0, 90.0, 1.0, 0.0],
    [0.0, 85.0, 1.0, 0.0],
    [0.0, 75.0, 1.0, 0.0],
    [0.0, 70.0, 0.1, 1.0],
    [0.0, 60.0, 1.0, 0.0],
    [0.0, 35.0, 0.45, 0.0],
    [0.0, 22.5, 0.0, 1.0],
];

/// The mark of a model's falloff (the cosines of its two angles, its two opacities); `None`
/// for one the list does not have.
pub fn mark(f: [f32; 4]) -> Option<u8> {
    (1..=LIST.len() as u8).find(|&m| of(m).is_some_and(|k| k.iter().zip(f).all(|(a, b)| (a - b).abs() < 1e-3)))
}

/// What a blended batch's mark stands for; `None` for 0, no falloff.
pub fn of(mark: u8) -> Option<[f32; 4]> {
    let [a, b, from, to] = *LIST.get((mark as usize).checked_sub(1)?)?;
    Some([a.to_radians().cos(), b.to_radians().cos(), from, to])
}

/// The opacity of a surface whose normal is `cos` off the eye, as the vertex shader has it.
pub fn opacity([first, last, from, to]: [f32; 4], cos: f32) -> f32 {
    let t = ((cos.abs() - first) / (last - first)).clamp(0.0, 1.0);
    from + (to - from) * t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_values_find_their_mark_and_come_back() {
        // As the files have them: effects\ambient\fxlightbeambrtw02.nif, a fade in, one of two ends.
        for f in [[0.9848077, 0.17364822, 1.0, 0.0], [1.0, 0.9238795, 0.0, 1.0], [0.81915206, 0.42261824, 1.0, 0.6]] {
            let back = of(mark(f).unwrap()).unwrap();
            assert!(back.iter().zip(f).all(|(a, b)| (a - b).abs() < 1e-3), "{f:?} {back:?}");
        }
        assert_eq!((mark([0.5, 0.1, 1.0, 0.0]), of(0), of(200)), (None, None, None));
        let marks: std::collections::HashSet<_> = (1..=LIST.len() as u8).map(|m| mark(of(m).unwrap())).collect();
        assert_eq!(marks.len(), LIST.len(), "no two alike");
    }

    #[test]
    fn a_light_cone_is_full_from_the_front_and_gone_from_its_side() {
        let f = of(mark([0.9848077, 0.17364822, 1.0, 0.0]).unwrap()).unwrap();
        assert_eq!((opacity(f, 1.0), opacity(f, -1.0), opacity(f, 0.1)), (1.0, 1.0, 0.0));
        assert!((opacity(f, (0.9848 + 0.1736) / 2.0) - 0.5).abs() < 1e-3);
    }
}
