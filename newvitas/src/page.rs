//! A whole picture for the screen, drawn on the PC (`tools/notice_shaders.py`): what the game says when it cannot start
//! and nothing else can draw text.

/// The size it is drawn at.
const WIDTH: usize = 960;
const HEIGHT: usize = 544;

/// The colour of every point, from the 16 colours and the runs after them.
fn points(page: &[u8]) -> Vec<u8> {
    let (mut out, mut at) = (Vec::with_capacity(WIDTH * HEIGHT), 48);
    while let Some(&b) = page.get(at) {
        at += 1;
        let mut n = usize::from(b & 15);
        if n == 15 {
            let Some(l) = page.get(at..at + 2) else { break };
            n = usize::from(u16::from_le_bytes([l[0], l[1]]));
            at += 2;
        }
        out.resize((out.len() + n + 1).min(WIDTH * HEIGHT), b >> 4);
    }
    out.resize(WIDTH * HEIGHT, 0);
    out
}

/// Paints it over a picture of `w` x `h` points, `pitch` a row (red lowest, as the display has them).
pub fn paint(page: &[u8], onto: &mut [u32], pitch: usize, w: usize, h: usize) {
    if page.len() < 48 || pitch == 0 || w == 0 {
        return;
    }
    let colour = |c: u8| {
        let c = &page[usize::from(c) * 3..];
        u32::from_le_bytes([c[0], c[1], c[2], 255])
    };
    let from = points(page);
    for (y, row) in onto.chunks_mut(pitch).take(h).enumerate() {
        let line = &from[y * HEIGHT / h * WIDTH..][..WIDTH];
        for (x, p) in row.iter_mut().take(w).enumerate() {
            *p = colour(line[x * WIDTH / w]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_are_whole_and_fit_any_screen() {
        for page in [&include_bytes!("notice_data.page")[..], include_bytes!("notice_shaders.page"), include_bytes!("notice_wait.page")] {
            let runs: usize = {
                let (mut n, mut at) = (0, 48);
                while at < page.len() {
                    let short = usize::from(page[at] & 15);
                    n += 1 + if short == 15 { usize::from(u16::from_le_bytes([page[at + 1], page[at + 2]])) } else { short };
                    at += if short == 15 { 3 } else { 1 };
                }
                n
            };
            assert_eq!(runs, WIDTH * HEIGHT);
            for (pitch, w, h) in [(960, 960, 544), (768, 720, 408)] {
                let mut screen = vec![0; pitch * h];
                paint(page, &mut screen, pitch, w, h);
                let bright = screen.iter().filter(|p| *p & 0xFF > 200).count();
                assert!(bright > w * h / 200, "{bright} bright points");
                assert!(screen.iter().enumerate().all(|(i, p)| (*p != 0) == (i % pitch < w)));
            }
        }
    }
}
