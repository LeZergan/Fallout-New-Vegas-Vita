//! External emittance: a placed reference can name what its glow takes its colour from
//! (REFR XEMI), a light or a region. Shapes with the shader flag for it (bit 29) then shine
//! in that light's colour times its brightness, or in the sunlight of the region's weather
//! at the hour: the window rays of a house are warm by day and gone by night, the beam of a
//! porch lamp the other way round [NVForever world.md section 8 "External emittance",
//! `engine/nvforever/src/emittance.rs`; documented: GECK "Emittance", nif.xml].
//!
//! `sky/emittance.txt` lists the game's sources, one a line; a batch names its source by the
//! line's number from 1 ([`crate::Batch::emit`], 0: none).

use crate::sky::{SkyData, SUNLIGHT};

pub const FILE: &str = "sky/emittance.txt";

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A light's colour (display values) times its fade.
    Light([f32; 3]),
    /// The weathers a region lists, its likeliest first.
    Region(Vec<u32>),
}

impl Source {
    /// A region's weathers with their chances, in record order.
    pub fn region(listed: &[(u32, u32)]) -> Option<Source> {
        // The first of the highest chance [NVForever `region_emittance`].
        let best = listed.iter().rev().max_by_key(|w| w.1)?.0;
        Some(Source::Region(std::iter::once(best).chain(listed.iter().map(|w| w.0).filter(|w| *w != best)).collect()))
    }

    /// Its colour now. `now`: the weather on screen; a region that does not list it shows
    /// its likeliest. White where the weather is unknown.
    fn color(&self, sky: &SkyData, hour: f32, now: Option<u32>) -> [f32; 3] {
        match self {
            Source::Light(c) => *c,
            Source::Region(w) => {
                let shown = now.filter(|n| w.contains(n)).or(w.first().copied());
                shown.and_then(|id| sky.index_of(id)).map_or([1.0; 3], |i| sky.weathers[i].color(sky, SUNLIGHT, hour))
            }
        }
    }
}

pub fn write(sources: &[Source]) -> String {
    let mut t = String::new();
    for s in sources {
        match s {
            Source::Light(c) => t.push_str(&format!("light {} {} {}\n", c[0], c[1], c[2])),
            Source::Region(w) => t.push_str(&format!("region {}\n", w.iter().map(|w| format!("{w:08X}")).collect::<Vec<_>>().join(" "))),
        }
    }
    t
}

pub fn read(text: &str) -> Vec<Source> {
    let source = |l: &str| {
        let mut f = l.split_whitespace();
        match f.next()? {
            "light" => {
                let c: Vec<f32> = f.filter_map(|x| x.parse().ok()).collect();
                Some(Source::Light(c.try_into().ok()?))
            }
            "region" => Some(Source::Region(f.filter_map(|x| u32::from_str_radix(x, 16).ok()).collect())),
            _ => None,
        }
    };
    // A line that cannot be read keeps its number.
    text.lines().map(|l| source(l).unwrap_or(Source::Light([1.0; 3]))).collect()
}

/// The sources with their colours at the moment.
#[derive(Default)]
pub struct Emittance {
    sources: Vec<Source>,
    colors: Vec<[f32; 3]>,
    at: Option<(f32, Option<u32>, Option<(u32, f32)>)>,
}

impl Emittance {
    pub fn new(sources: Vec<Source>) -> Emittance {
        Emittance { colors: vec![[1.0; 3]; sources.len()], sources, at: None }
    }

    /// The colours at `hour` under the weather `now`, while it takes over from `was` (how
    /// far, 0 to 1). Worked out anew once the hour has moved by a minute and a half.
    pub fn update(&mut self, sky: &SkyData, hour: f32, now: Option<u32>, was: Option<(u32, f32)>) {
        if self.at.is_some_and(|a| (a.0 - hour).abs() < 0.025 && a.1 == now && a.2.map(|w| w.0) == was.map(|w| w.0) && a.2.map_or(0.0, |w| (w.1 - was.map_or(0.0, |x| x.1)).abs()) < 0.02) {
            return;
        }
        self.at = Some((hour, now, was));
        for (c, s) in self.colors.iter_mut().zip(&self.sources) {
            *c = s.color(sky, hour, now);
            if let Some((was, k)) = was {
                let old = s.color(sky, hour, Some(was));
                *c = std::array::from_fn(|i| old[i] + (c[i] - old[i]) * k.clamp(0.0, 1.0));
            }
        }
    }

    /// The colour of source `emit`; None for none (0).
    pub fn color(&self, emit: u16) -> Option<[f32; 3]> {
        self.colors.get((emit as usize).checked_sub(1)?).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sky::{SkyWeather, COLOR_TYPES, TIMES};

    fn sky() -> SkyData {
        let weather = |id: u32, day: [u8; 3], night: [u8; 3]| {
            let mut colors = [[[0u8; 3]; TIMES]; COLOR_TYPES];
            colors[SUNLIGHT] = [night; TIMES];
            colors[SUNLIGHT][crate::sky::DAY] = day;
            SkyWeather { name: format!("{id}"), id, transition: 0.0, night_only: false, colors, six_times: false, cloud_textures: Default::default(), cloud_colors: Default::default(), grades: Default::default(), fog: [0.0; 4], fog_power: [0.0; 2], cloud_speeds: [0; 4], glare: 0 }
        };
        SkyData { sunrise: (6.0, 7.0), sunset: (18.0, 19.0), weathers: vec![weather(1, [255; 3], [0; 3]), weather(2, [0; 3], [255, 0, 0])], ..Default::default() }
    }

    #[test]
    fn a_region_shines_like_its_weather_at_the_hour() {
        let s = sky();
        let mut e = Emittance::new(read(&write(&[Source::region(&[(1, 20), (2, 70), (3, 70)]).unwrap(), Source::Light([0.5, 1.0, 4.0])])));
        e.update(&s, 12.0, None, None);
        // Its likeliest weather (the first of equals) is dark by day, red at night.
        assert_eq!(e.color(1), Some([0.0; 3]));
        assert_eq!((e.color(0), e.color(2), e.color(3)), (None, Some([0.5, 1.0, 4.0]), None));
        e.update(&s, 1.0, None, None);
        assert_eq!(e.color(1), Some([1.0, 0.0, 0.0]));
        // The weather on screen, once the region lists it; halfway from one to the other.
        e.update(&s, 12.0, Some(1), None);
        assert_eq!(e.color(1), Some([1.0; 3]));
        e.update(&s, 12.0, Some(1), Some((2, 0.5)));
        assert_eq!(e.color(1), Some([0.5; 3]));
    }
}
