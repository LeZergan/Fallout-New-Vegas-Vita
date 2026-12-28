//! nvv-cook: bakes a block of exterior cells for the Vita.
//!
//! Usage: nvv-cook <Data dir> <nif schema dir> <out dir> [--world HEX] [--center X,Y] [--radius N]
//!                 [--skip-mips N] [--lod] [--sky] [--water] [--interiors N] <plugin>...
//! Defaults: WastelandNV (000DA726), Goodsprings (-18,0), radius 2, skip 2 mips.
//! Output: <out>/cells/*.nvc and <out>/tex/*.dds; copy the folder to ux0:data/fnv.

use nvv_cook::{Cooker, Vfs};
use std::time::Instant;

pub fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = nvv_cooked::tool_args();
    let mut opt = |name: &str| -> Option<String> {
        let i = args.iter().position(|a| a == name)?;
        let v = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
        v
    };
    let world = opt("--world").and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(0x000D_A726);
    let center = opt("--center")
        .and_then(|s| {
            let v: Vec<i32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 2).then(|| (v[0], v[1]))
        })
        .unwrap_or((-18, 0));
    let radius: i32 = opt("--radius").and_then(|s| s.parse().ok()).unwrap_or(2);
    let cells_opt = opt("--cells");
    let skip_mips: u32 = opt("--skip-mips").and_then(|s| s.parse().ok()).unwrap_or(0);
    let lod = args.iter().position(|a| a == "--lod").map(|i| args.remove(i)).is_some();
    // --all: every exterior cell of the worldspace's grid (-64..63), instead of a block.
    let all = args.iter().position(|a| a == "--all").map(|i| args.remove(i)).is_some();
    let places = args.iter().position(|a| a == "--places").map(|i| args.remove(i)).is_some();
    let map = args.iter().position(|a| a == "--map").map(|i| args.remove(i)).is_some();
    let ui = args.iter().position(|a| a == "--ui").map(|i| args.remove(i)).is_some();
    // --sounds: the player's sounds (nvv_cook::PLAYER_SOUNDS).
    let sounds = args.iter().position(|a| a == "--sounds").map(|i| args.remove(i)).is_some();
    // --collision: collision files for the cells cooked here and for the cooked interiors.
    let collision = args.iter().position(|a| a == "--collision").map(|i| args.remove(i)).is_some();
    let only_collision = args.iter().position(|a| a == "--only-collision").map(|i| args.remove(i)).is_some();
    let sky = args.iter().position(|a| a == "--sky").map(|i| args.remove(i)).is_some();
    let water = args.iter().position(|a| a == "--water").map(|i| args.remove(i)).is_some();
    // --worlds: the worldspaces the Mojave's doors lead to (Freeside, The Strip, ...): their
    // cells and collision, and `worlds.txt`.
    let other_worlds = args.iter().position(|a| a == "--worlds").map(|i| args.remove(i)).is_some();
    // --worlds-meta: only `worlds.txt` and their map markers (the cells are cooked).
    let worlds_meta = args.iter().position(|a| a == "--worlds-meta").map(|i| args.remove(i)).is_some();
    let other_worlds = other_worlds || worlds_meta;
    // --dlc: with --worlds, the add-ons' worldspaces too (their cells not cooked yet).
    let dlc = args.iter().position(|a| a == "--dlc").map(|i| args.remove(i)).is_some();
    // --toggled: cook again the exterior cells of every cooked worldspace that hold a
    // reference following an enable parent (now drawn as a loose object, out of the bake).
    let toggled = args.iter().position(|a| a == "--toggled").map(|i| args.remove(i)).is_some();
    // --animated: cook again the exterior cells and interiors that hold a reference moving in
    // place (`actors/objects.txt`, `nvv-actors --objects`: now drawn on its own).
    let animated = args.iter().position(|a| a == "--animated").map(|i| args.remove(i)).is_some();
    // --swapped: cook again the cells and interiors that hold an object whose record gives its
    // model other textures (`Cooker::swaps_of`), for a cook made before those were read.
    let swapped = args.iter().position(|a| a == "--swapped").map(|i| args.remove(i)).is_some();
    // --multiplied: likewise those with a model that darkens the picture (`Alpha::Multiply`,
    // the soft shadows round counters and lamps), for a cook that had them as blended.
    let multiplied = args.iter().position(|a| a == "--multiplied").map(|i| args.remove(i)).is_some();
    // --cards: likewise those with a glow card (`nvv_mesh::cards`) or a view-angle falloff
    // (`nvv_cooked::falloff`), for a cook from before those.
    let cards = args.iter().position(|a| a == "--cards").map(|i| args.remove(i)).is_some();
    // --imposters: what the regions show from far off (`nvv_cooked::imposters`), and the cells and
    // interiors that had it or an editor's figure in them cooked again, for a cook from before that.
    let imposters = args.iter().position(|a| a == "--imposters").map(|i| args.remove(i)).is_some();
    // --pools: the placed waters (`water/placed.txt`), and the cells and interiors that hold
    // one cooked again without their bare squares.
    let pools = args.iter().position(|a| a == "--pools").map(|i| args.remove(i)).is_some();
    // --templates: the interiors whose lighting template changes the light baked into them, and
    // interiors.txt's line of each; `--also <cell hex>`: that one too.
    let templates = args.iter().position(|a| a == "--templates").map(|i| args.remove(i)).is_some();
    let mut also = Vec::new();
    while let Some(i) = args.iter().position(|a| a == "--also") {
        args.remove(i);
        also.push(u32::from_str_radix(&args.remove(i), 16).expect("--also <cell hex>"));
    }
    // --switched: the interiors with a lamp scripts turn on or off, or one that is out because
    // of its enable parent, baked again without it, for a cook from before `lamp_switch`.
    let switched = args.iter().position(|a| a == "--switched").map(|i| args.remove(i)).is_some();
    // --lights: the interiors' lamps for the detection light (`interiors/lights.txt`).
    let lamps = args.iter().position(|a| a == "--lights").map(|i| args.remove(i)).is_some();
    // --survey: only the lists of the worldspaces and interiors to cook (`Cooker::survey`).
    // --distant: the distant looks of the other worldspaces (the Strip from its gate, Freeside,
    // Boulder City), for a cook that had the Mojave's alone.
    let distant = args.iter().position(|a| a == "--distant").map(|i| args.remove(i)).is_some();
    // --placed-water: `water/placed.txt` alone (the cells leave placed water out by themselves).
    let placed_water = args.iter().position(|a| a == "--placed-water").map(|i| args.remove(i)).is_some();
    // --pictures: cooking mods, the pictures they change of those the plain game's cook has.
    let pictures = args.iter().position(|a| a == "--pictures").map(|i| args.remove(i)).is_some();
    // --fine: the larger levels of the packed textures (`nvv_cook::fine`), after `nvv-texpak`.
    let fine = args.iter().position(|a| a == "--fine").map(|i| args.remove(i)).is_some();
    // --close: people's first larger level, which every cook has.
    let close = args.iter().position(|a| a == "--close").map(|i| args.remove(i)).is_some();
    // --newer-textures: those of an older cooker's pack this one makes otherwise (`nvv_cook::newer`), before `nvv-texpak`.
    let newer = args.iter().position(|a| a == "--newer-textures").map(|i| args.remove(i)).is_some();
    // --seams: the strips over the landscape's hard edges (`world/seams.bin`) alone.
    let seams = args.iter().position(|a| a == "--seams").map(|i| args.remove(i)).is_some();
    let survey = args.iter().position(|a| a == "--survey").map(|i| args.remove(i)).is_some();
    let interiors: Option<usize> = opt_interiors(&mut args);
    if args.len() < 4 {
        eprintln!("usage: nvv-cook <Data dir> <nif schema dir> <out dir> [--world HEX] [--center X,Y] [--radius N] [--skip-mips N] <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let out = std::path::PathBuf::from(&args[2]);
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();

    let t = Instant::now();
    if newer {
        let made = nvv_cook::newer::remake(&Vfs::open(&data, &plugins), &out).unwrap_or_else(|e| {
            eprintln!("nvv-cook --newer-textures: {e}");
            std::process::exit(1);
        });
        println!("newer textures: {} with a relief, {} cut-outs, {} made otherwise and left, in {:.1} s", made.relief, made.thinner, made.other, t.elapsed().as_secs_f32());
        return;
    }
    if fine || close {
        let made = nvv_cook::fine::cook(&Vfs::open(&data, &plugins), &out, close).unwrap_or_else(|e| {
            eprintln!("nvv-cook {}: {e}", if close { "--close" } else { "--fine" });
            std::process::exit(1);
        });
        let mib = |b: u64| b as f64 / 1048576.0;
        println!(
            "finer textures: {} of people ({:.1} MiB), {} of the world ({:.1} MiB), {} not like the pack's, {} parts ({} written), in {:.1} s",
            made.people, mib(made.people_bytes), made.world, mib(made.world_bytes), made.other, made.made.parts, made.made.written, t.elapsed().as_secs_f32()
        );
        return;
    }
    let store = nvv_esm::Store::open_files(&|name| fnv_vfs::layers::file(&data, name), &plugins, 256 << 20, nvv_esm::DEFAULT_READ_CHUNK).expect("record store");
    let schema = fnv_nif::schema::Schema::load_dir(&schema_dir).expect("nif schema");
    let vfs = Vfs::open(&data, &plugins);
    let mut cooker = Cooker::new(&store, vfs, schema, out.clone(), skip_mips);
    cooker.prepare_dirs().expect("output folders");

    if survey {
        let (worlds, rooms) = cooker.survey(world, dlc, interiors.unwrap_or(usize::MAX)).expect("survey");
        println!("survey: {worlds} worldspaces besides the Mojave and {rooms} interiors to cook, in {:.1} s", t.elapsed().as_secs_f32());
        return;
    }

    if seams {
        let (n, bytes) = cooker.cook_seams(world).expect("cook the ground's edges");
        println!("ground edges: strips in {n} cells, {:.1} MiB, in {:.1} s", bytes as f32 / 1048576.0, t.elapsed().as_secs_f32());
        cooker.write_wanted().expect("wanted.txt");
        return;
    }

    if pictures || placed_water {
        if pictures {
            let (n, glows) = cooker.cook_pictures().expect("cook the pictures");
            println!("pictures: {n} of the game's made again, {glows} glows, in {:.1} s", t.elapsed().as_secs_f32());
        }
        if placed_water {
            let (_, n) = cooker.cook_pools().expect("cook the placed waters");
            println!("placed water: {n} volumes, in {:.1} s", t.elapsed().as_secs_f32());
        }
        cooker.write_wanted().expect("wanted.txt");
        return;
    }

    let (center, radius) = if all { ((0, 0), 64) } else { (center, radius) };
    // --cells "x,y;x,y;...": those cells only (the ones a change touches).
    let list: Option<Vec<(i32, i32)>> = cells_opt.as_ref().map(|t| {
        t.split(';').filter_map(|c| {
            let v: Vec<i32> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 2).then(|| (v[0], v[1]))
        }).collect()
    });
    let grid: Vec<(i32, i32)> = match &list {
        Some(l) => l.clone(),
        None => (-radius..=radius).flat_map(|dy| (-radius..=radius).map(move |dx| (center.0 + dx, center.1 + dy))).collect(),
    };
    cooker
        .fan_out(&grid, |c, &(x, y)| {
            let Some(cell) = c.store.exterior_cell(world, x, y) else { return Ok(()) };
            let scene = c.store.load_scene_cell(cell)?;
            if !only_collision {
                c.cook_cell(world, &scene)?;
            }
            if collision || only_collision {
                c.cook_collision_cell(world, &scene)?;
            }
            Ok(())
        })
        .expect("cook cells");
    let cells_done = cooker.stats.clone();
    if lod {
        // The game's level-4 distant LOD over WastelandNV's whole grid (cells -64..63).
        let t = Instant::now();
        let all: Vec<(i32, i32)> = (-64..64).step_by(4).flat_map(|y| (-64..64).step_by(4).map(move |x| (x, y))).collect();
        let made = cooker.fan_out(&all, |c, &(x, y)| c.cook_lod_square(world, "wastelandnv", x, y)).expect("cook LOD squares");
        let squares = made.iter().filter(|m| **m).count();
        let before = cooker.stats.clone();
        let step = nvv_cooked::HORIZON_CELLS as usize;
        let all: Vec<(i32, i32)> = (-64..64).step_by(step).flat_map(|y| (-64..64).step_by(step).map(move |x| (x, y))).collect();
        let made = cooker.fan_out(&all, |c, &(x, y)| c.cook_horizon_block(world, "wastelandnv", x, y)).expect("cook the horizon");
        let s = &cooker.stats;
        println!(
            "horizon: {} blocks -> {} batches, {} triangles, {} vertices, {:.1} MiB",
            made.iter().filter(|m| **m).count(),
            s.batches - before.batches,
            s.triangles - before.triangles,
            s.vertices - before.vertices,
            (s.cell_bytes - before.cell_bytes) as f32 / 1048576.0
        );
        println!(
            "LOD: {squares} squares in {:.1} s -> {} batches, {} triangles, {:.1} MiB",
            t.elapsed().as_secs_f32(),
            s.batches - cells_done.batches,
            s.triangles - cells_done.triangles,
            (s.cell_bytes - cells_done.cell_bytes) as f32 / 1048576.0
        );
    }
    if sky {
        let t = Instant::now();
        let st = cooker.cook_sky(world).expect("cook sky");
        println!(
            "sky: {} weathers, {} adapters, {} cloud textures, dome + clouds {} batches / {} triangles in {:.0} ms",
            st.weathers,
            st.adapters,
            st.cloud_textures,
            st.mesh_batches,
            st.mesh_triangles,
            t.elapsed().as_secs_f32() * 1000.0
        );
    }
    if collision || only_collision {
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        cooker.fan_out(&ids, |c, &id| c.cook_collision_interior(id)).expect("cook interior collision");
        if only_collision {
            // The other worldspaces' cooked cells too (Freeside, the Strip...).
            let others: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).filter(|w| *w != world).collect();
            let cells = cooked_cells(&cooker, &out, &others);
            cooker
                .fan_out(&cells, |c, &(w, (x, y))| {
                    let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(()) };
                    let scene = c.store.load_scene_cell(cell)?;
                    c.cook_collision_cell(w, &scene)
                })
                .expect("cook the other worlds' collision");
        }
        let c = &cooker.collision_stats;
        println!(
            "collision: {} files, {} triangles, {:.1} MiB, {} models with collision, in {:.1} s",
            c.files,
            c.triangles,
            c.bytes as f32 / 1048576.0,
            c.models_with_collision,
            t.elapsed().as_secs_f32()
        );
    }
    if ui {
        // The game's own font list: `sFontFile_<n>` in Fallout_default.ini next to Data.
        let ini = std::fs::read(data.join("..").join("Fallout_default.ini")).unwrap_or_default();
        // A translated copy's comments are in its own code page, not UTF-8.
        let ini = String::from_utf8_lossy(&ini);
        let fonts: Vec<(u32, String)> = ini
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once('=')?;
                let n: u32 = k.trim().strip_prefix("sFontFile_")?.parse().ok()?;
                Some((n, v.trim().to_string()))
            })
            .collect();
        let n = cooker.cook_ui(world, &fonts).expect("cook ui");
        println!("ui: {n} fonts, strings written");
    }
    if sounds {
        let n = cooker.cook_player_sounds().expect("cook sounds");
        println!("sounds: {n} of {} player sounds", nvv_cook::PLAYER_SOUNDS.len());
    }
    if map {
        match cooker.cook_map(world) {
            Ok(m) => println!("map: {m}"),
            Err(e) => eprintln!("map: {e}"),
        }
    }
    if places {
        let n = cooker.cook_places(world).expect("cook places");
        println!("places: {n} map markers");
        // Alone (a recook of the names): the other worldspaces' too, which `--worlds` writes.
        let others: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).filter(|w| *w != world).collect();
        if !other_worlds && !others.is_empty() {
            let n = cooker.cook_world_places(&others).expect("cook the other worlds' places");
            println!("places: {n} map markers in {} other worldspaces", others.len());
        }
    }
    if toggled {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let cells = cooked_cells(&cooker, &out, &worlds);
        let refs_of = cooker
            .fan_out(&cells, |c, &(w, (x, y))| {
                let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(0) };
                let scene = c.store.load_scene_cell(cell)?;
                let n = scene.placements.iter().filter(|p| !p.initially_disabled() && !p.primitive && c.is_toggled(p)).count();
                if n > 0 {
                    c.cook_cell(w, &scene)?;
                    c.cook_collision_cell(w, &scene)?;
                }
                Ok(n)
            })
            .expect("cook toggled cells");
        let (redone, refs) = (refs_of.iter().filter(|n| **n > 0).count(), refs_of.iter().sum::<usize>());
        println!("toggled: {redone} exterior cells cooked again without the {refs} references that follow an enable parent, in {:.1} s", t.elapsed().as_secs_f32());
    }
    if lamps {
        let n = cooker.cook_interior_lamps().expect("lamps");
        println!("lamps: {n} interior lights");
        println!("lamps: {} outdoors", cooker.cook_outdoor_lamps().expect("outdoor lamps"));
    }
    if pools {
        let t = Instant::now();
        let (_, n) = cooker.cook_pools().expect("cook the placed waters");
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let list = cooked_cells(&cooker, &out, &worlds);
        let cells = cooker
            .fan_out(&list, |c, &(w, (x, y))| {
                let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                let held = c.persistent_at(w, (x, y))?;
                if !scene.placements.iter().chain(&held).any(|p| c.is_pool(p.base)) {
                    return Ok(false);
                }
                c.cook_cell(w, &scene)?;
                Ok(true)
            })
            .expect("cook the cells with placed water");
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let rooms = cooker
            .fan_out(&ids, |c, &id| {
                let Some(cell) = c.store.cell(id) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                if !scene.placements.iter().any(|p| c.is_pool(p.base)) {
                    return Ok(false);
                }
                c.bake_interior(id, cell, &scene, &mut nvv_cook::InteriorStats::default())?;
                Ok(true)
            })
            .expect("cook the interiors with placed water");
        let done = |v: &[bool]| v.iter().filter(|r| **r).count();
        println!("placed water: {n} volumes; {} exterior cells and {} interiors cooked again, in {:.1} s", done(&cells), done(&rooms), t.elapsed().as_secs_f32());
    }
    if templates {
        let t = Instant::now();
        let list = out.join("interiors").join("interiors.txt");
        let mut data = nvv_cooked::interiors::InteriorData::read(&std::fs::read_to_string(&list).expect("interiors.txt")).expect("interiors.txt");
        let ids: Vec<u32> = data.interiors.iter().map(|i| i.cell).collect();
        let rooms = cooker
            .fan_out(&ids, |c, &id| {
                let Some(cell) = c.store.cell(id) else { return Ok(None) };
                let scene = c.store.load_scene_cell(cell)?;
                let (own, l) = (scene.info.lighting, c.room_light(cell, &scene)?);
                let baked = |l: Option<nvv_esm::typed::CellLighting>| l.map(|l| (l.ambient, l.directional, l.directional_rotation_xy, l.directional_rotation_z));
                if l == own && !also.contains(&id) {
                    return Ok(None);
                }
                // (Only the fog's: the room's line, not its geometry.)
                let light = baked(l) != baked(own) || also.contains(&id);
                let made = c.bake_interior(id, cell, &scene, &mut nvv_cook::InteriorStats::default())?;
                if !light {
                    std::fs::remove_file(c.out.join("interiors").join(nvv_cooked::interiors::file_name(id)))?;
                }
                Ok(Some((made, light)))
            })
            .expect("cook the interiors with a lighting template");
        let mut n = (0, 0);
        for (made, light) in rooms.into_iter().flatten() {
            n = (n.0 + light as usize, n.1 + 1);
            let at = data.interiors.iter().position(|i| i.cell == made.cell).expect("listed");
            data.interiors[at] = made;
        }
        nvv_cook::over::write_anew(&list, data.write().as_bytes()).expect("interiors.txt");
        println!("lighting templates: {} interiors cooked again, {} lines changed, in {:.1} s", n.0, n.1, t.elapsed().as_secs_f32());
    }
    if switched {
        let t = Instant::now();
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let rooms = cooker
            .fan_out(&ids, |c, &id| {
                let Some(cell) = c.store.cell(id) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                let changes = |p: &nvv_esm::typed::Placement| {
                    let (by_script, off) = c.lamp_switch(p, &scene.placements);
                    (by_script || off) != p.initially_disabled() && c.store.get(p.base).ok().flatten().and_then(|r| nvv_esm::typed::light(&r)).is_some_and(|l| l.shines())
                };
                if !scene.placements.iter().any(changes) {
                    return Ok(false);
                }
                c.bake_interior(id, cell, &scene, &mut nvv_cook::InteriorStats::default())?;
                Ok(true)
            })
            .expect("cook the interiors with switched lamps");
        println!("switched lamps: {} interiors cooked again, in {:.1} s", rooms.iter().filter(|r| **r).count(), t.elapsed().as_secs_f32());
    }
    if other_worlds && !worlds_meta {
        let (files, refs) = cooker.cook_imposters().expect("cook the imposters");
        println!("imposters: {refs} in {files} files");
    }
    let late = imposters && !nvv_cooked::files::exists(out.join(nvv_cooked::imposters::FILE));
    if imposters && !late {
        // The cells are without them: only their own files again.
        let (files, refs) = cooker.cook_imposters().expect("cook the imposters");
        cooker.write_wanted().expect("wanted.txt");
        println!("imposters: {refs} in {files} files; the cells were cooked without them");
        return;
    }
    if swapped || multiplied || cards || late {
        let holds = |c: &mut nvv_cook::Cooker, p: &nvv_esm::typed::Placement| swapped && !c.swaps_of(p.base).is_empty() || multiplied && c.multiplies(p.base) || cards && (c.has_cards(p.base) || c.falls_off(p.base)) || late && c.stands_wrong(p);
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let list = cooked_cells(&cooker, &out, &worlds);
        let cells = cooker
            .fan_out(&list, |c, &(w, (x, y))| {
                let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                let held = c.persistent_at(w, (x, y))?;
                if !scene.placements.iter().chain(&held).any(|p| holds(c, p)) {
                    return Ok(false);
                }
                c.cook_cell(w, &scene)?;
                if late {
                    c.cook_collision_cell(w, &scene)?;
                }
                Ok(true)
            })
            .expect("cook the cells that hold them");
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let rooms = cooker
            .fan_out(&ids, |c, &id| {
                let Some(cell) = c.store.cell(id) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                if !scene.placements.iter().any(|p| holds(c, p)) {
                    return Ok(false);
                }
                c.bake_interior(id, cell, &scene, &mut nvv_cook::InteriorStats::default())?;
                Ok(true)
            })
            .expect("cook the interiors that hold them");
        let done = |v: &[bool]| v.iter().filter(|r| **r).count();
        if late {
            // Last: its list says that all of this is done.
            let (files, refs) = cooker.cook_imposters().expect("cook the imposters");
            println!("imposters: {refs} in {files} files");
        }
        println!("{} exterior cells and {} interiors cooked again, in {:.1} s", done(&cells), done(&rooms), t.elapsed().as_secs_f32());
    }
    if animated {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let list = cooked_cells(&cooker, &out, &worlds);
        let redone = cooker
            .fan_out(&list, |c, &(w, (x, y))| {
                let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                let held = c.persistent_at(w, (x, y))?;
                let apart = |p: &nvv_esm::typed::Placement| c.animated.contains(&p.form_id) || (!p.initially_disabled() && !p.primitive && c.is_toggled(p));
                if !scene.placements.iter().any(apart) && !held.iter().any(apart) {
                    return Ok(false);
                }
                c.cook_cell(w, &scene)?;
                c.cook_collision_cell(w, &scene)?;
                Ok(true)
            })
            .expect("cook animated cells");
        let cells = redone.iter().filter(|r| **r).count();
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let redone = cooker
            .fan_out(&ids, |c, &id| {
                let Some(cell) = c.store.cell(id) else { return Ok(false) };
                let scene = c.store.load_scene_cell(cell)?;
                if !scene.placements.iter().any(|p| c.animated.contains(&p.form_id) || (!p.initially_disabled() && !p.primitive && c.is_toggled(p))) {
                    return Ok(false);
                }
                c.bake_interior(id, cell, &scene, &mut nvv_cook::InteriorStats::default())?;
                c.cook_collision_interior(id)?;
                Ok(true)
            })
            .expect("cook animated interiors");
        let rooms = redone.iter().filter(|r| **r).count();
        println!("animated: {} references moving in place; {cells} exterior cells and {rooms} interiors cooked again without them, in {:.1} s", cooker.animated.len(), t.elapsed().as_secs_f32());
    }
    if other_worlds {
        let t = Instant::now();
        let found = cooker.reachable_worlds(world, dlc).expect("worlds");
        let mut infos = vec![cooker.world_info(world)];
        for &w in &found {
            let info = cooker.world_info(w);
            let cells = if worlds_meta { Vec::new() } else { cooker.world_cells(w).expect("world cells") };
            let before = cooker.stats.clone();
            cooker
                .fan_out(&cells, |c, &(x, y)| {
                    // Cooked before: kept, unless everything is cooked (`--all`).
                    if !all && nvv_cooked::worldpak::size(&c.out, &nvv_cooked::cell_path(&c.out, nvv_cooked::EXTERIOR_DIR, w, (x, y))).is_some() {
                        return Ok(());
                    }
                    let Some(cell) = c.store.exterior_cell(w, x, y) else { return Ok(()) };
                    let scene = c.store.load_scene_cell(cell)?;
                    c.cook_cell(w, &scene)?;
                    c.cook_collision_cell(w, &scene)
                })
                .expect("cook world cells");
            println!(
                "world {w:08X} {} ({}): {} cells, {} batches, {:.1} MiB",
                info.edid,
                info.name,
                cells.len(),
                cooker.stats.batches - before.batches,
                (cooker.stats.cell_bytes - before.cell_bytes) as f32 / 1048576.0
            );
            infos.push(info);
        }
        nvv_cook::over::write_anew(&out.join(nvv_cooked::worlds::FILE), nvv_cooked::worlds::write(&infos).as_bytes()).expect("worlds.txt");
        let n = cooker.cook_world_places(&found).expect("world places");
        println!("map markers in those worldspaces: {n}");
        let mut climate_worlds = vec![world];
        climate_worlds.extend(&found);
        let n = cooker.cook_world_climates(&climate_worlds).expect("world climates");
        println!("worldspace climates: {n}");
        // Roots drawn on one picture are one map (Dead Money's seven worldspaces all show the
        // Villa's map): the first of them stands for the rest.
        let mut by_icon: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
        let mut canonical: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let mut all_roots: Vec<u32> = infos.iter().map(|i| i.root).collect();
        all_roots.sort_unstable();
        all_roots.dedup();
        for r in all_roots {
            let icon = cooker.world_icon(r).unwrap_or_else(|| format!("{r:08X}"));
            let c = *by_icon.entry(icon).or_insert(r);
            canonical.insert(r, c);
        }
        for i in infos.iter_mut() {
            i.root = canonical.get(&i.root).copied().unwrap_or(i.root);
        }
        nvv_cook::over::write_anew(&out.join(nvv_cooked::worlds::FILE), nvv_cooked::worlds::write(&infos).as_bytes()).expect("worlds.txt");
        // The other map roots' pictures (the add-ons' maps).
        let roots: std::collections::BTreeSet<u32> = infos.iter().map(|i| i.root).filter(|&r| r != world).collect();
        for r in roots {
            match cooker.cook_root_map(r) {
                Ok(l) => println!("map of {r:08X}: {l}"),
                Err(e) => println!("map of {r:08X}: none ({e})"),
            }
        }
        println!("worlds: {} besides the Mojave, in {:.1} s", found.len(), t.elapsed().as_secs_f32());
    }
    if distant || (lod && other_worlds && !worlds_meta) {
        let mut list = String::new();
        for w in nvv_cooked::worlds::load(&out).iter().filter(|w| w.id != world) {
            let t = Instant::now();
            let squares = cooker.lod_squares(&w.edid);
            let Some(&(x, y)) = squares.first() else { continue };
            let before = cooker.stats.clone();
            let made = cooker.fan_out(&squares, |c, &(x, y)| c.cook_lod_square(w.id, &w.edid.to_ascii_lowercase(), x, y)).expect("cook a worldspace's LOD squares");
            // Past the squares round the player lies the horizon, where the game has land for
            // it: its blocks are counted from cell 0, as the Mojave's.
            let step = nvv_cooked::HORIZON_CELLS;
            let mut far = 0;
            if (x.rem_euclid(nvv_cooked::LOD_CELLS), y.rem_euclid(nvv_cooked::LOD_CELLS)) == (0, 0) {
                let blocks: std::collections::BTreeSet<(i32, i32)> = squares.iter().map(|s| (s.0.div_euclid(step) * step, s.1.div_euclid(step) * step)).collect();
                let blocks: Vec<(i32, i32)> = blocks.into_iter().collect();
                far = cooker.fan_out(&blocks, |c, &(x, y)| c.cook_horizon_block(w.id, &w.edid.to_ascii_lowercase(), x, y)).expect("cook a worldspace's horizon").iter().filter(|m| **m).count();
            }
            list += &format!("W{:08X} {x} {y}\n", w.id);
            let s = &cooker.stats;
            println!(
                "distant {:08X} {}: {} squares and {far} horizon blocks, {} batches, {} triangles, {:.1} MiB in {:.1} s",
                w.id,
                w.edid,
                made.iter().filter(|m| **m).count(),
                s.batches - before.batches,
                s.triangles - before.triangles,
                (s.cell_bytes - before.cell_bytes) as f32 / 1048576.0,
                t.elapsed().as_secs_f32()
            );
        }
        std::fs::write(out.join(nvv_cooked::worlds::DISTANT_FILE), list).expect("distant_worlds.txt");
    }
    if let Some(limit) = interiors {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let st = cooker.cook_interiors(&worlds, limit).expect("cook interiors");
        println!(
            "interiors: {} cells ({:.1} MiB, {} instances out of range, {} lights baked), {} doors, in {:.1} s",
            st.interiors,
            st.bytes as f32 / 1048576.0,
            st.out_of_range,
            st.lights,
            st.doors,
            t.elapsed().as_secs_f32()
        );
    }
    if water {
        let t = Instant::now();
        let st = cooker.cook_water(world).expect("cook water");
        println!(
            "water: {} cells with water, {} above their land written, {} types, in {:.1} s",
            st.cells_with_water,
            st.cells_written,
            st.types,
            t.elapsed().as_secs_f32()
        );
    }
    if all && interiors.is_some() {
        cooker.write_lying().expect("lying.txt");
    }
    if !cooker.stats.markers_skipped.is_empty() {
        println!("editor markers left out: {:?}", cooker.stats.markers_skipped);
    }
    cooker.write_wanted().expect("wanted.txt");
    let s = &cooker.stats;
    println!("{} grass plants", s.grass);
    println!(
        "cooked {} cells in {:.1} s: {} instances of {} models ({} failed, {} SpeedTree skipped, {} trees as billboards, {} out of range) -> {} batches, {} vertices, {} triangles, {:.1} MiB of cells",
        s.cells,
        t.elapsed().as_secs_f32(),
        s.instances,
        s.models,
        s.models_failed,
        s.speedtrees_skipped,
        s.tree_billboards,
        s.out_of_range_instances,
        s.batches,
        s.vertices,
        s.triangles,
        s.cell_bytes as f32 / 1048576.0
    );
    println!(
        "  from afar {} / {} / {} triangles; left out {} empty or repeated, {} under the ground, {} clear; {} alpha-tested ones are solid",
        s.far_triangles[0], s.far_triangles[1], s.far_triangles[2], s.empty_triangles, s.buried_triangles, s.clear_triangles, s.solid_triangles
    );
    println!(
        "textures: {} cooked ({} missing), {:.1} MiB -> {:.1} MiB before packing | output {}",
        s.textures,
        s.textures_missing,
        s.texture_bytes_in as f32 / 1048576.0,
        s.texture_bytes_out as f32 / 1048576.0,
        out.display()
    );
}

/// `--interiors N`: cook up to N interiors reached through doors from the cooked cells.
fn opt_interiors(args: &mut Vec<String>) -> Option<usize> {
    let i = args.iter().position(|a| a == "--interiors")?;
    let n = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(60);
    args.drain(i..(i + 2).min(args.len()));
    Some(n)
}

/// The exterior cells of `worlds` worth cooking whose files are there.
fn cooked_cells(cooker: &Cooker, out: &std::path::Path, worlds: &[u32]) -> Vec<(u32, (i32, i32))> {
    let mut list = Vec::new();
    for &w in worlds {
        for g in cooker.world_cells(w).expect("world cells") {
            if nvv_cooked::worldpak::size(out, &nvv_cooked::cell_path(out, nvv_cooked::EXTERIOR_DIR, w, g)).is_some() {
                list.push((w, g));
            }
        }
    }
    list
}
