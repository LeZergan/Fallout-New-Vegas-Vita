use nvv_game::achievements::{self, Catalog, Profile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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
}

impl Default for Achievements {
    fn default() -> Self {
        Self { catalog: Catalog::new(), profile: Profile::default(), path: None, seen: 0,
               retry_after_us: 0 }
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
    match crate::sys::system_language() {
        2 => ("french", "Succès déverrouillé"),
        3 => ("spanish", "Logro desbloqueado"),
        4 => ("german", "Erfolg freigeschaltet"),
        5 => ("italian", "Obiettivo sbloccato"),
        16 if nvv_cooked::text::single_byte('ę').is_some() => ("polish", "Osiągnięcie odblokowane"),
        _ => ("english", "Achievement unlocked"),
    }
}

impl Achievements {
    pub fn load() -> Self {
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
        let path = Path::new(crate::config::DATA_DIR).join(achievements::CATALOG_FILE);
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
        if let Some(path) = &self.path {
            let now = crate::now_us();
            if now >= self.retry_after_us {
                if let Err(error) = self.profile.save(path) {
                    crate::warn!("Achievement profile write: {error}");
                    self.retry_after_us = now + 5_000_000;
                }
            }
        }
    }
}
