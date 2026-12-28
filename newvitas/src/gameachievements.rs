use nvv_game::achievements::{self, Catalog, Profile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread::JoinHandle;

pub struct UnlockNotice {
    pub id: i32,
    pub text: String,
}

pub struct Achievements {
    catalog: Catalog,
    profile: Profile,
    path: Option<PathBuf>,
    seen: usize,
    retry_after_us: u64,
    /// The profile as it is being written.
    writing: Option<JoinHandle<std::io::Result<Profile>>>,
}

impl Default for Achievements {
    fn default() -> Self {
        Self { catalog: Catalog::new(), profile: Profile::default(), path: None, seen: 0,
               retry_after_us: 0, writing: None }
    }
}

/// The catalogue's language and the words before the name. A Russian copy's are Russian whatever
/// the console speaks, as the rest of its texts; else the console's language, where the copy's
/// fonts have its letters. Asked for as it is shown: the names are loaded on the game layer's
/// thread, which may be before the copy's code page is known.
fn language() -> (&'static str, &'static str) {
    if nvv_cooked::text::cyrillic() {
        return ("russian", "Достижение получено");
    }
    match console_language() {
        2 => ("french", "Succès déverrouillé"),
        3 => ("spanish", "Logro desbloqueado"),
        4 => ("german", "Erfolg freigeschaltet"),
        5 => ("italian", "Obiettivo sbloccato"),
        16 if nvv_cooked::text::single_byte('ę').is_some() => ("polish", "Osiągnięcie odblokowane"),
        _ => ("english", "Achievement unlocked"),
    }
}

/// The console's language, asked for once, as the names are loaded: the system's service is
/// started and ended for it, 40 to 280 ms, and it was asked at each award, in the frame where a
/// quest ends (the end of the battle at Hoover Dam, the Vita, 2026-12-28).
fn console_language() -> i32 {
    static LANGUAGE: OnceLock<i32> = OnceLock::new();
    *LANGUAGE.get_or_init(crate::sys::system_language)
}

impl Achievements {
    pub fn load() -> Self {
        console_language();
        let catalog_path = Path::new(crate::config::cooked_dir()).join(achievements::CATALOG_FILE);
        let catalog = nvv_cooked::files::read(&catalog_path)
            .and_then(|bytes| Ok(serde_json::from_slice::<Catalog>(&bytes)?))
            .or_else(|error| {
                // Optional private compatibility build for older cooked data.
                // Keep the award profile independent of the display strings.
                if error.kind() != std::io::ErrorKind::NotFound { return Err(error); }
                let Some(names) = option_env!("NVV_BASE_ACHIEVEMENTS") else { return Err(error) };
                let names = serde_json::from_str::<Catalog>(names)?;
                crate::info!("Achievement catalog: {} bundled names", names.len());
                Ok(names)
            })
            .unwrap_or_else(|error| {
                crate::warn!("Achievement catalog {}: {error}", catalog_path.display());
                Catalog::new()
            });
        let path = Path::new(crate::config::DATA_DIR).join(achievements::EARNED_FILE);
        match Profile::load(&path) {
            Ok(profile) => {
                for id in profile.unlocked() {
                    crate::trophies::award(id);
                }
                Self { catalog, profile, path: Some(path), ..Self::default() }
            }
            Err(error) => {
                crate::warn!("Achievement profile {}: {error}", path.display());
                Self { catalog, ..Self::default() }
            }
        }
    }

    pub fn collect(&mut self, earned: &BTreeSet<i32>, announce: bool, notices: &mut Vec<UnlockNotice>) {
        if earned.len() != self.seen {
            self.seen = earned.len();
            let (language, unlocked) = language();
            for id in self.profile.merge(earned) {
                crate::trophies::award(id);
                let key = format!("A{id:02}");
                let title = achievements::name(&self.catalog, id, language).unwrap_or(&key);
                crate::info!("Achievement {key}: {title}");
                if announce {
                    notices.push(UnlockNotice { id, text: format!("{unlocked}: {title}") });
                }
            }
        }
        self.write();
    }

    /// The new awards to the card, on a thread of its own: 23 ms of the frame before, and more
    /// while the card is busy.
    fn write(&mut self) {
        let now = crate::now_us();
        if self.writing.as_ref().is_some_and(JoinHandle::is_finished) {
            let written = self.writing.take().map(JoinHandle::join);
            match written {
                Some(Ok(Ok(written))) => self.profile.written(&written),
                Some(Ok(Err(error))) => {
                    crate::warn!("Achievement profile write: {error}");
                    self.retry_after_us = now + 5_000_000;
                }
                _ => self.retry_after_us = now + 5_000_000,
            }
        }
        let Some(path) = self.path.as_ref().filter(|_| self.profile.changed() && self.writing.is_none() && now >= self.retry_after_us) else { return };
        let (mut profile, path) = (self.profile.clone(), path.clone());
        let spawned = std::thread::Builder::new().name("nv_awards".into()).stack_size(128 * 1024).spawn(move || {
            crate::cpu::background();
            profile.save(&path)?;
            Ok(profile)
        });
        match spawned {
            Ok(thread) => self.writing = Some(thread),
            Err(error) => {
                crate::warn!("Achievement profile: no thread to write it ({error})");
                self.retry_after_us = now + 5_000_000;
            }
        }
    }
}
