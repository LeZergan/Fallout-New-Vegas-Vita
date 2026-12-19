//! Standalone physics room. No game files, profile or save access.
//! Run with cargo run -p nvv-ragdoll --example physics_room on PC.
use glam::{Mat4, Vec3};
use nvv_ragdoll::{loose::LooseWorld, RagdollDef, RagdollWorld, Request};
use std::{sync::Arc, time::Instant};

#[cfg(target_os = "vita")]
extern "C" {
    fn room_init() -> i32;
    fn room_draw(points: *const f32, frame: i32, status: i32, ms: f32);
}

fn main() {
    #[cfg(target_os = "vita")]
    if unsafe { room_init() } < 0 {
        return;
    }
    let floor = [
        [
            Vec3::new(-500., -500., 0.),
            Vec3::new(500., -500., 0.),
            Vec3::new(500., 500., 0.),
        ],
        [
            Vec3::new(-500., -500., 0.),
            Vec3::new(500., 500., 0.),
            Vec3::new(-500., 500., 0.),
        ],
    ];
    // Six linked boxes. Torso, head, arms and legs, in game units.
    let mut def = String::new();
    let mut bones = Vec::new();
    for (i, (x, z, w, h)) in [
        (0, 122, 12, 22),
        (0, 154, 9, 9),
        (-20, 122, 6, 20),
        (20, 122, 6, 20),
        (-7, 76, 6, 23),
        (7, 76, 6, 23),
    ]
    .into_iter()
    .enumerate()
    {
        def += &format!("body {i} 6 0.6 0.05 0.1 0.1 0 0 0 1 0 0 0 1 0 0 0 1\nshape box 0 0 0 1 0 0 0 1 0 0 0 1 {w} 6 {h}\n");
        bones.push(Mat4::from_translation(Vec3::new(
            x as f32 - 105.,
            0.,
            z as f32,
        )));
    }
    def += "joint 1 0 0 0 -10 0 0 22 ball\njoint 2 0 7 0 16 -13 0 16 ball\njoint 3 0 -7 0 16 13 0 16 ball\njoint 4 0 0 0 24 -7 0 -22 ball\njoint 5 0 0 0 24 7 0 -22 ball\n";
    let def = Arc::new(RagdollDef::parse(&def));
    let mut rag = RagdollWorld::new();
    let mut items = LooseWorld::new();
    items.set_ground(&floor, Vec3::ZERO);
    let mut ok = items.wake(
        8,
        Mat4::from_translation(Vec3::new(95., 0., 145.)),
        Vec3::ZERO,
        Vec3::splat(10.),
        2.,
    );
    ok &= rag.spawn_hit(1, &def, &bones, Vec3::ZERO, &floor, Some(0), Vec3::X * 90.) == 6;
    let mut points = [0f32; 14];
    let mut worst = 0f32;
    let mut stopped = [0; 2];
    let mut published = 0;
    for frame in 1..=180 {
        let start = Instant::now();
        // Force a missed worker dispatch every second frame.
        if frame % 2 == 0 {
            rag.run_all(
                vec![Request::Contact {
                    id: 1,
                    at: Vec3::new(-65., 0., 8.),
                    vel: Vec3::X * 8.,
                    radius: 50.,
                }],
                1. / 15.,
            );
            rag.publish(|_, pose| {
                published += 1;
                ok &= pose.len() == 6;
                for (i, m) in pose {
                    ok &= m.is_finite();
                    points[i * 2] = m.w_axis.x;
                    points[i * 2 + 1] = m.w_axis.z;
                }
            });
            if rag.moving() == 0 && stopped[0] == 0 {
                stopped[0] = frame;
            }
        }
        let (rest, _) = items.step(1. / 30.);
        if let Some(p) = items.pose(8) {
            points[12] = p.w_axis.x;
            points[13] = p.w_axis.z;
        }
        if rest.contains(&8) {
            stopped[1] = frame;
            items.remove(8);
        }
        worst = worst.max(start.elapsed().as_secs_f32() * 1000.);
        if frame == 12 {
            ok &= (70.0..106.0).contains(&points[13]) && points[1] < 83.;
        }
        if frame == 180 {
            ok &= stopped[0] > 12
                && stopped[0] <= 144
                && stopped[1] > 12
                && items.is_empty()
                && published == stopped[0] / 2
                && (7.0..13.0).contains(&points[13])
                && points[..12]
                    .chunks_exact(2)
                    .all(|p| (-3.0..60.0).contains(&p[1]));
        }
        #[cfg(target_os = "vita")]
        unsafe {
            room_draw(
                points.as_ptr(),
                frame,
                if frame < 180 {
                    0
                } else if ok {
                    1
                } else {
                    -1
                },
                worst,
            );
        }
    }
    let report=format!("pass={ok} rag_stop_frame={} box_stop_frame={} published={published} peak_ms={worst:.2} points={points:?}\n",stopped[0],stopped[1]);
    #[cfg(target_os = "vita")]
    {
        let _ = std::fs::write("ux0:data/nvv-physics-room.txt", report);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    #[cfg(not(target_os = "vita"))]
    {
        println!("{report}");
        assert!(ok);
    }
}
