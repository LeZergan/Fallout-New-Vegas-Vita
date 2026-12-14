// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether two cooks stop the player and bullets with the same surfaces:
//! `same_collision <cooked dir A> <cooked dir B>` compares every collision file's triangles,
//! one by one, and names the files that differ.
use nvv_cooked::{collision::CollisionFile, worldpak};
use std::path::{Path, PathBuf};

fn main() {
    let a: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    // The names come from A, whose files lie loose.
    let mut files = Vec::new();
    let mut todo = vec![a[0].join("collision"), a[0].join("interiors")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { todo.push(p) } else if p.extension().is_some_and(|x| x == "nvx") { files.push(p) }
        }
    }
    let read = |dir: &Path, p: &Path| worldpak::read(dir, p).and_then(|b| CollisionFile::from_bytes(&b).ok());
    let (mut same, mut triangles, mut bad) = (0, 0, 0);
    for p in &files {
        let q = a[1].join(p.strip_prefix(&a[0]).unwrap());
        let (x, y) = (read(&a[0], p), read(&a[1], &q));
        match (&x, &y) {
            (Some(x), Some(y)) if x.origin == y.origin && x.see_through == y.see_through && x.triangles == y.triangles => {
                same += 1;
                triangles += x.triangles.len();
            }
            _ => {
                bad += 1;
                println!("{}: {:?} triangles, then {:?}", p.display(), x.map(|x| x.triangles.len()), y.map(|y| y.triangles.len()));
            }
        }
    }
    println!("{} files: {same} the same ({triangles} triangles), {bad} not", files.len());
    std::process::exit((bad > 0) as i32);
}
