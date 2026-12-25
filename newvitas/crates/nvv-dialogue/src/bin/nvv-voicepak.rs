//! nvv-voicepak: packs loose voice files (`cooked/voice/xx/<hash>.ogg`) into the voice pack, with those already in
//! it (`voicepack.rs`; `nvv-voices` does the same with the game's own). `--times` writes only `voices.times`, for a
//! pack made before it: without it the game opens and reads a part on the frame for every line said (6-7 ms,
//! Vita3K 2026-12-23).
//! Usage: nvv-voicepak [--keep-loose | --times] <cooked dir>

use std::path::Path;

#[path = "../voicepack.rs"]
mod voicepack;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep_loose = args.iter().any(|a| a == "--keep-loose");
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-voicepak [--keep-loose] <cooked dir>");
        std::process::exit(2);
    };
    let t = std::time::Instant::now();
    let voice = Path::new(dir).join("voice");
    if args.iter().any(|a| a == "--times") {
        match voicepack::write_times(&voice) {
            Ok((n, with)) => println!("voices.times: {with} of {n} lines with a length, in {:.1} s", t.elapsed().as_secs_f32()),
            Err(e) => {
                eprintln!("voices.times: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    match voicepack::pack_voices(&voice, !keep_loose, Vec::new(), &|_| None) {
        Ok(s) => println!(
            "voices: {} files, {:.1} MiB in {} parts of up to 32 MiB, index {:.0} KiB ({} loose cleaned), in {:.1} s",
            s.count,
            s.total_bytes as f64 / 1048576.0,
            s.parts,
            s.idx_bytes as f64 / 1024.0,
            s.cleaned,
            t.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("nvv-voicepak: {e}");
            std::process::exit(1);
        }
    }
}
