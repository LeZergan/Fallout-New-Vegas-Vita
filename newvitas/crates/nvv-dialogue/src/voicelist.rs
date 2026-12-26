//! The voice files of the load order's lines: what `nvv-voices` packs and `nvv-lips` reads the lips of.

use std::collections::HashSet;

/// A cooked voice's name: the FNV-1a hash of its lower-case archive path.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

pub struct Voice {
    pub key: u64,
    pub path: String,
    /// The plugin (lower case) its line is from.
    pub plugin: String,
}

/// Every voice file there is for the lines of the plugins `only` names (all without it), each once, by line.
pub fn voices(lo: &fnv_esm::LoadOrder, vfs: &fnv_vfs::Vfs, only: Option<&[String]>) -> Vec<Voice> {
    let index = fnv_voice::index::VoiceIndex::build(lo);
    let mut infos: Vec<u32> = index.lines.keys().copied().collect();
    infos.sort_unstable();
    let found = nvv_cook::shared::each(&infos, |&info| {
        let mut out = Vec::new();
        let Some(plugin) = index.plugin_of(info).map(str::to_ascii_lowercase) else { return out };
        if only.is_some_and(|o| !o.contains(&plugin)) {
            return out;
        }
        for r in 0..index.lines[&info].responses.len() {
            for &vt in index.voice_types.keys() {
                if let Some(path) = index.paths(info, r, vt).into_iter().find(|p| vfs.exists(p)) {
                    out.push(Voice { key: hash(&path.to_lowercase()), path, plugin: plugin.clone() });
                }
            }
        }
        out
    });
    let mut seen = HashSet::new();
    found.into_iter().flatten().filter(|v| seen.insert(v.key)).collect()
}
