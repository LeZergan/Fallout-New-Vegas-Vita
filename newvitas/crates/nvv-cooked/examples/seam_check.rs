//! How many cells of a cooked folder take the strips of a `seams.bin` (`nvv_cooked::seams`), and one of them in full.
//! Usage: seam_check <cooked dir> <folder with world/seams.bin> <world hex> <x> <y>
use nvv_cooked::{seams, CookedCell, Tier};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (dir, from) = (std::path::Path::new(&a[0]), std::path::Path::new(&a[1]));
    let world = u32::from_str_radix(&a[2], 16).unwrap();
    let one = (a[3].parse::<i32>().unwrap(), a[4].parse::<i32>().unwrap());
    nvv_cooked::datapack::mount(dir);
    let (mut cells, mut took) = (0, 0);
    for x in one.0..=one.0 {
        for y in one.1..=one.1 {
            let p = nvv_cooked::cell_path(dir, nvv_cooked::EXTERIOR_DIR, world, (x, y));
            let Some(was) = nvv_cooked::worldpak::read(dir, &p).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
            let mut c = was.clone();
            seams::add(from, &mut c);
            cells += 1;
            took += (c.batches.len() > was.batches.len()) as i32;
            if (x, y) == one {
                println!("{:?} {:?}: {} batches, then {}", c.grid, c.origin, was.batches.len(), c.batches.len());
                for (i, b) in c.batches.iter().enumerate().filter(|(_, b)| matches!(b.tier, Tier::TerrainBase | Tier::TerrainLayer)) {
                    let v = &c.pages[b.page as usize];
                    let of = &v.indices[b.lods[0].first as usize..][..b.lods[0].count as usize];
                    // Where its triangles really lie, and where the clearest and the strongest vertex is.
                    let at = |i: u16| {
                        let v = &v.vertices[i as usize * nvv_cooked::VERTEX_BYTES..][..nvv_cooked::VERTEX_BYTES];
                        let p = |k: usize| i16::from_le_bytes([v[k * 2], v[k * 2 + 1]]) as f32 * nvv_cooked::POS_SCALE;
                        ([p(0), p(1), p(2)], v[nvv_cooked::VERTEX_BYTES - 1])
                    };
                    let (mut lo, mut hi, mut most, mut least) = ([f32::MAX; 2], [f32::MIN; 2], ([0.0; 3], 0u8), ([0.0; 3], 255u8));
                    for &i in of {
                        let (p, a) = at(i);
                        for k in 0..2 {
                            lo[k] = lo[k].min(p[k]);
                            hi[k] = hi[k].max(p[k]);
                        }
                        if a > most.1 {
                            most = (p, a);
                        }
                        if a < least.1 {
                            least = (p, a);
                        }
                    }
                    println!("{i} {} {:?} {} at {:?} r {:.0} indices {} from {lo:?} to {hi:?}, most {most:?}, least {least:?}", if i < was.batches.len() { "own  " } else { "strip" }, b.tier, c.textures[b.texture as usize], b.center, b.radius, b.lods[0].count);
                }
            }
        }
    }
    // How much ground the list of what lies on what lifts.
    let list = nvv_cooked::files::read_to_string(dir.join(nvv_cooked::lying::FILE)).unwrap_or_default();
    let (mut lifted, mut places) = (0, 0);
    for l in list.lines().filter(|l| l.starts_with(&format!("{world:08X}_"))) {
        let mut f = l.split(' ');
        let name = f.next().unwrap();
        let mut g = name.trim_end_matches(".nvc").split('_').skip(1).map(|v| v.parse::<i32>().unwrap());
        let p = nvv_cooked::cell_path(dir, nvv_cooked::EXTERIOR_DIR, world, (g.next().unwrap(), g.next().unwrap()));
        let Some(c) = nvv_cooked::worldpak::read(dir, &p).and_then(|b| CookedCell::from_bytes(&b).ok()) else { continue };
        if f.next().unwrap() != c.batches.len().to_string() {
            continue;
        }
        let n = f.filter(|e| c.batches[e.split(':').next().unwrap().parse::<usize>().unwrap()].tier == Tier::TerrainBase).count();
        lifted += n;
        places += (n > 0) as i32;
    }
    println!("the list lifts {lifted} pieces of ground in {places} cells");
    println!("{cells} cells, {took} with strips");
}
