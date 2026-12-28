// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The programs of this crate that the cooker runs, for the one that has them all.

#[path = "main.rs"]
pub mod dialogue;
#[path = "bin/nvv-cjkfont.rs"]
pub mod cjkfont;
#[path = "bin/nvv-gamesnap.rs"]
pub mod gamesnap;
#[path = "bin/nvv-hostility.rs"]
pub mod hostility;
#[path = "bin/nvv-lips.rs"]
pub mod lips;
#[path = "bin/nvv-loading.rs"]
pub mod loading;
#[path = "bin/nvv-navpieces.rs"]
pub mod navpieces;
#[path = "bin/nvv-radio.rs"]
pub mod radio;
#[path = "bin/nvv-voices.rs"]
pub mod voices;
