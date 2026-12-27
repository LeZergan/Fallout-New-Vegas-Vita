// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Players cook once and keep it: whatever a release has written, every later version reads.
//! `released/<n>/` holds one small sample (of nothing from the game) of every binary file as release `n`
//! wrote it, and the test here reads each with the readers of now and wants what they read of a sample
//! written now.
//!
//! When it fails, the reader has lost a layout that players have: teach it the old one again beside
//! the new (another magic or version, as `CollisionFile::from_bytes` has them), never ask for
//! another cook. A new or changed layout adds a folder: `RELEASES` one more, then
//! `cargo test -p nvv-cooked -- --ignored write_the_samples`. Never change a folder that is there, nor what a
//! sample says: something new in a file is left at its default in these, and gets a sample of its own.
//! (`game.snap` and the navmeshes, whose types are the engine's, are looked after in `nvv-gamedata`. The
//! lists are texts: a reader leaves out a line it does not know, and a word more at a line's end does no harm.)

use crate::actors::{ActorBatch, AnimFile, ModelFile, PartsFile, Pose, SkeletonBone, SkeletonFile};
use crate::{blastfx, codec, collision::CollisionFile, datapack, face::MorphSet, fine, gputex, lips, nav, texpak, voice_times, water::DepthMap, AlphaKind, Batch, CookedCell, Tier};
use std::path::{Path, PathBuf};

const RELEASES: u32 = 1;

fn pose(k: f32) -> Pose {
    Pose { t: [k, 0.5, 112.75], q: [0.5, 0.5, 0.5, 0.5], s: 1.0 }
}

fn noise(n: usize) -> Vec<u8> {
    let mut x = 1u32;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

fn dds() -> Vec<u8> {
    let mut b = vec![0u8; 128];
    b[..4].copy_from_slice(b"DDS ");
    for (i, v) in [(12usize, 16u32), (16, 16), (28, 5)] {
        b[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }
    b[84..88].copy_from_slice(b"DXT5");
    b.extend(noise((16 + 4 + 1 + 1 + 1) * 16));
    b
}

fn model() -> ModelFile {
    let mut v = Vec::new();
    for k in 0..3 {
        crate::actors::pack_vertex(&mut v, [k as f32, 2.0, 3.0], [0.0, 0.0, 1.0], [0.5, 0.25], [255, 128, 64, 32], [1, 0, 0, 0], [0.75, 0.25, 0.0, 0.0]);
    }
    ModelFile {
        palette: vec![0, 1],
        textures: vec!["a.dds".into(), "b.dds".into()],
        batches: vec![ActorBatch { texture: 1, alpha: 1, alpha_ref: 128, vertices: v, indices: vec![0, 1, 2, 2, 1, 0] }],
        min: [0.0; 3],
        max: [2.0, 2.0, 3.0],
        ..Default::default()
    }
}

fn cell() -> CookedCell {
    let mut v = Vec::new();
    for z in 0..4 {
        crate::pack_vertex(&mut v, [1.0, -2.5, 300.0 + z as f32], [0.0, 0.0, -1.0], [0.25, 4.0], 0, [1, 2, 3, 4]);
    }
    let batch = |tier| Batch {
        texture: 0,
        alpha: AlphaKind::Test,
        alpha_ref: 128,
        tier,
        cell: 7,
        two_sided: true,
        unlit: true,
        lies: 0,
        emit: 300,
        uv_exp: 2,
        center: [1.0, 2.0, 3.0],
        radius: 9.0,
        page: 0,
        lods: Default::default(),
    };
    let mut cell = CookedCell {
        world: 0xDA726,
        grid: (-18, 0),
        origin: [-73728.0, 0.0, 8000.0],
        textures: vec!["abc.dds".into()],
        heights: Some((0..crate::LAND_VERTS).map(|h| (h % 9) as f32 * 1.5).collect()),
        ..Default::default()
    };
    cell.add_batches([(batch(Tier::Small), v.clone(), [vec![0, 1, 2, 1, 2, 3], vec![], vec![0, 1, 3], vec![]]), (batch(Tier::Large), v, [vec![2, 1, 3], vec![], vec![], vec![]])]);
    cell
}

fn face() -> Vec<u8> {
    let mut w = b"NVF1".to_vec();
    w.extend(3u16.to_le_bytes());
    w.push(1);
    w.push(44);
    w.extend((1.0f32 / 16384.0).to_le_bytes());
    for n in [1u16, 2] {
        w.extend(n.to_le_bytes());
    }
    for d in [16384i16, 0, -8192] {
        w.extend(d.to_le_bytes());
    }
    w
}

/// A file of effects (JSON of our own types: a new field in one of them needs `#[serde(default)]`).
fn effects() -> Vec<Vec<blastfx::Emitter>> {
    let shape = blastfx::Shape { corners: vec![([1.0, 2.0, 3.0], [0.5, 1.0], [1.0; 4]); 3], poses: vec![[0.5; 12]], faces: Some([0.0, 0.0, 1.0]), up: None };
    let frame = blastfx::Frame { rate: 30.0, offset: [0.0, 1.0, 2.0], axis: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], speed: 90.0, radius: 4.0, life: 0.5, declination: 0.25, planar_angle: 3.0 };
    vec![vec![blastfx::Emitter {
        texture: "a.dds".into(),
        blend: [6, 1],
        max: 40,
        shape: 1,
        volume: [1.0, 2.0, 3.0],
        points: vec![[4.0, 5.0, 6.0]],
        variation: [0.5; 5],
        spin: [0.25; 4],
        spin_random_sign: true,
        gravity: [0.0, 0.0, -90.0],
        drag: 0.5,
        grow_fade: [0.25, 0.5, 1.0],
        color: vec![[1.0, 0.5, 0.25, 1.0]],
        uv: vec![[0.0, 0.0, 0.5, 0.5]],
        frames: vec![frame],
        lit: true,
        upright: true,
        mesh: Some(shape),
    }]]
}

/// Two files that name each other's key only by their order.
fn few() -> Vec<(u64, Vec<u8>)> {
    vec![(texpak::key_of("00000000000000aa.dds").unwrap(), gputex::prepare(&dds()).into_owned()), (texpak::key_of("00000000000000bb.dds").unwrap(), codec::pack(&[7; 900]))]
}

fn put(dir: &Path, file: &str, bytes: &[u8]) {
    let to = dir.join(file);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, bytes).unwrap();
}

type Write = fn(&Path);
type Read = fn(&Path) -> Option<String>;

/// Each kind of file: its sample written into a folder, and what the readers read there.
fn samples() -> Vec<(&'static str, Write, Read)> {
    fn one(d: &Path) -> Option<Vec<u8>> {
        std::fs::read(d.join("f")).ok()
    }
    vec![
        (
            "explosion-fx",
            |d| blastfx::Catalog { explosions: [(7, Some(0)), (8, None)].into(), models: effects(), ..Default::default() }.write(std::fs::File::create(d.join("f")).unwrap()).unwrap(),
            |d| Some(format!("{:?}", blastfx::Catalog::read(one(d)?.as_slice()).ok()?)),
        ),
        (
            "impact-fx",
            |d| {
                let sets = [(3, [("Stone".to_string(), blastfx::Burst { model: 0, way: 2 })].into())].into();
                blastfx::ImpactCatalog { weapons: [(7, 3)].into(), sets, models: effects(), textures: vec![("a.dds".into(), 0, 99)], ..Default::default() }.write(std::fs::File::create(d.join("f")).unwrap()).unwrap();
            },
            |d| Some(format!("{:?}", blastfx::ImpactCatalog::read(one(d)?.as_slice()).ok()?)),
        ),
        (
            "placed-fx",
            |d| {
                let place = blastfx::PlacedSystems { form: 9, place: 0xDA726, interior: false, at: [1.0, 2.0, 3.0], axis: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], scale: 1.5, model: 0, off: true, follows: Some((8, true)) };
                let card = blastfx::Card { at: [0.0; 3], size: [8.0, 16.0], uv: [0.0, 0.0, 1.0, 1.0], texture: "b.dds".into(), blend: [6, 7], color: [1.0, 0.5, 0.25, 1.0], lit: false };
                blastfx::PlacedCatalog { models: effects(), places: vec![place.clone()], cards: vec![vec![card]], card_places: vec![place], ..Default::default() }.write(std::fs::File::create(d.join("f")).unwrap()).unwrap();
            },
            |d| Some(format!("{:?}", blastfx::PlacedCatalog::read(one(d)?.as_slice()).ok()?)),
        ),
        ("skeleton", |d| put(d, "f", &SkeletonFile { bones: vec![SkeletonBone { name: "Bip01".into(), parent: None, bind: Pose::IDENTITY }, SkeletonBone { name: "Bip01 Head".into(), parent: Some(0), bind: pose(0.0) }] }.to_packed()), |d| Some(format!("{:?}", SkeletonFile::from_bytes(&one(d)?).ok()?))),
        ("model", |d| put(d, "f", &model().to_packed()), |d| Some(format!("{:?}", ModelFile::from_bytes(&one(d)?).ok()?))),
        ("model-levels", |d| put(d, "f", &ModelFile { levels: vec![[vec![0, 1, 2], Vec::new(), vec![2, 1, 0]]], ..model() }.to_packed()), |d| Some(format!("{:?}", ModelFile::from_bytes(&one(d)?).ok()?))),
        ("parts", |d| put(d, "f", &PartsFile::default().to_packed()), |d| Some(format!("{:?}", PartsFile::from_bytes(&one(d)?).ok()?))),
        ("clip", |d| put(d, "f", &AnimFile { fps: 15.0, bones: vec![1], frames: vec![vec![Pose::IDENTITY], vec![pose(2.0)]].into() }.to_packed()), |d| Some(format!("{:?}", AnimFile::from_bytes(&one(d)?).ok()?))),
        ("cell", |d| put(d, "f", &cell().to_packed().unwrap()), |d| Some(format!("{:?}", CookedCell::from_bytes(&one(d)?).ok()?))),
        (
            "collision",
            |d| {
                let t = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
                let c = CollisionFile { origin: [1.0, 2.0, 3.0], triangles: vec![t, t], see_through: 1, materials: Vec::new() };
                put(d, "plain", &c.to_packed());
                put(d, "f", &CollisionFile { materials: vec![9, 5], ..c }.to_packed());
            },
            |d| Some(format!("{:?} {:?}", CollisionFile::from_bytes(&std::fs::read(d.join("plain")).ok()?).ok()?, CollisionFile::from_bytes(&one(d)?).ok()?)),
        ),
        ("nav", |d| put(d, "f", &nav::NavFile { vertices: vec![[0.0, 0.0, 1.0], [100.0, 0.0, 2.0], [0.0, 100.0, 3.0]], tris: vec![nav::NavTri { id: 7, v: [0, 1, 2], next: [nav::NONE, 9, nav::NONE], flags: 0x40 }] }.to_packed()), |d| Some(format!("{:?}", nav::NavFile::from_bytes(&one(d)?).ok()?))),
        ("face", |d| put(d, "f", &face()), |d| Some(format!("{:?}", MorphSet::from_bytes(&one(d)?)?))),
        ("water-depth", |d| put(d, "f", &DepthMap { tiles: noise(DepthMap::TILE * DepthMap::TILE) }.write()), |d| Some(format!("{:?}", DepthMap::read(&one(d)?)?.tiles))),
        (
            "texture",
            |d| put(d, "f", &gputex::prepare(&dds())),
            |d| {
                let b = crate::unpack(&one(d)?).ok()?.into_owned();
                let t = gputex::GpuTexture::parse(&b)?;
                Some(format!("{} {} {} {} {:?}", t.dxt, t.width, t.height, t.levels, t.rows()))
            },
        ),
        ("packed", |d| put(d, "f", &codec::pack(&(0..4000u32).flat_map(|i| (i / 7).to_le_bytes()).collect::<Vec<_>>())), |d| Some(format!("{:?}", crate::unpack(&one(d)?).ok()?))),
        ("packed-zlib", |d| put(d, "f", &crate::pack(&[5; 3000])), |d| Some(format!("{:?}", crate::unpack(&one(d)?).ok()?))),
        ("larger-level", |d| put(d, "f", &fine::entry(1, 1, 32, 32, 77, &noise(8 * 8 * 8))), |d| Some(format!("{:?}", crate::unpack(&one(d)?).ok()?))),
        (
            "texpak",
            |d| {
                texpak::write_new(d, "t", &mut few().into_iter()).unwrap();
            },
            |d| {
                let p = texpak::Pack::open_stem(d, "t", false)?;
                Some(format!("{} {:?} {:?}", p.len(), p.read("00000000000000aa.dds")?, p.read("00000000000000bb.dds")?))
            },
        ),
        (
            "data",
            |d| {
                let from = d.join("from");
                for (f, b) in [("actors/walk.txt", b"0007F8C0 a.nvk\n0007F8C1 b.nvk\n".to_vec()), ("sound/1.ogg", noise(99)), ("ui/fonts/a.tex", vec![3; 5000])] {
                    put(&from, f, &b);
                }
                datapack::write(&from, d, false).unwrap().unwrap();
                std::fs::remove_dir_all(from).unwrap();
            },
            |d| {
                let p = datapack::DataPack::open(d)?;
                p.files().into_iter().map(|(n, e)| Some(format!("{n} {:?}\n", p.read(e).ok()?))).collect()
            },
        ),
        (
            "lips",
            |d| {
                let mut x = [0f32; lips::CHANNELS];
                x[2] = 0.5;
                lips::write_pack(d, vec![(0x1122, lips::LipAnim::encode(-3, &[x, [0.0; lips::CHANNELS]])), (0x99, lips::LipAnim::encode(0, &[x]))]).unwrap();
            },
            |d| {
                let p = lips::LipPack::open(d)?;
                Some(format!("{} {:?} {:?}", p.len(), p.read(0x1122)?, p.read(0x99)?))
            },
        ),
        (
            "voice-times",
            |d| {
                // (The voices' index has the layout of the lips'.)
                lips::write_pack(&d.join("w"), vec![(0x1122, noise(40)), (0x99, noise(50))]).unwrap();
                let index = std::fs::read(std::fs::read_dir(d.join("w/lips")).unwrap().flatten().find(|e| e.path().extension().is_some_and(|x| x == "idx")).unwrap().path()).unwrap();
                std::fs::remove_dir_all(d.join("w")).unwrap();
                put(d, "voices.times", &voice_times::encode(&index, &[1.5f64.to_bits(), 2.25f64.to_bits()]).unwrap());
                put(d, "voices.idx", &index);
            },
            |d| {
                let p = voice_times::Prepared::open(d)?;
                Some(format!("{:?} {:?}", p.find(0x1122)?, p.find(0x99)?))
            },
        ),
    ]
}

fn fresh(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvv_released_{what}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn kept(release: u32) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("released").join(release.to_string())
}

#[test]
fn every_released_file_still_reads() {
    let mut lost = Vec::new();
    for (name, write, read) in samples() {
        let now = fresh(name);
        write(&now);
        let want = read(&now).unwrap_or_else(|| panic!("{name}: its own sample does not read"));
        for release in 1..=RELEASES {
            let there = kept(release).join(name);
            // (A layout may be younger than a release.)
            if there.is_dir() && read(&there).as_ref() != Some(&want) {
                lost.push(format!("{name} of release {release}"));
            }
        }
        assert!((1..=RELEASES).any(|r| kept(r).join(name).is_dir()), "{name}: no release has a sample of it");
        std::fs::remove_dir_all(now).unwrap();
    }
    assert!(lost.is_empty(), "players have files that no longer read: {}", lost.join(", "));
}

/// Writes the samples of release [`RELEASES`], those that are not there.
#[test]
#[ignore]
fn write_the_samples() {
    for (name, write, _) in samples() {
        let to = kept(RELEASES).join(name);
        if !to.exists() {
            std::fs::create_dir_all(&to).unwrap();
            write(&to);
        }
    }
}
