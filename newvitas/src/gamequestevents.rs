//! The order in which Vita input and cell arrivals are handed to mission scripts.

use fnv_game::{game::menus, Game};
use fnv_sim::FormId;

pub struct MenuAnswer {
    menu: u16,
    front: Option<FormId>,
}

impl MenuAnswer {
    /// Expose the button while its menu is still visible to `MenuMode` and close it
    /// only after the rules tick, as NVForever's play loop does.
    pub fn queue(game: &mut Game, menu: u16, button: usize) -> Result<Self, String> {
        if game.menu != Some(menu) {
            return Err(format!("menu {menu} is no longer open"));
        }
        let front = (menu == menus::MESSAGE).then(|| game.boxes.first().copied()).flatten();
        if let Some(message) = game.message_box.as_mut().filter(|m| Some(m.message) == front && m.waiting()) {
            if button >= message.buttons.max(1) {
                return Err(format!("button {button} is outside the message box"));
            }
            message.can_press(button as i32)?;
            message.pressed = Some(button as i32);
        }
        Ok(Self { menu, front })
    }

    fn finish(self, game: &mut Game) {
        if game.menu == Some(self.menu) && (self.menu != menus::MESSAGE || game.boxes.first().copied() == self.front) {
            game.close_menu();
        }
    }
}

/// `seconds`: the frame's own time, as PlayerCharacter and the scripts are given the
/// frame's (NVForever nvf-play script.rs sets it before every tick); one thirtieth fixed ran
/// effects, needs, timers and speech slow whenever a frame took longer.
pub fn frame(game: &mut Game, tick: bool, loading: bool, seconds: f32, answer: &mut Option<MenuAnswer>) {
    if tick || answer.is_some() {
        if seconds > 0.0 {
            game.cfg.frame_seconds = f64::from(seconds.min(MAX_FRAME));
        }
        game.loading = loading;
        game.tick();
        game.loading = false;
        if let Some(answer) = answer.take() {
            answer.finish(game);
        }
    }
}

pub fn take_exit_game(game: &mut Game) -> bool {
    std::mem::take(&mut game.ui.exit_game) != 0
}

/// The longest frame counted, seconds: a load or a hitch does not run a timer out.
pub const MAX_FRAME: f32 = 0.1;

/// OnLoad runs synchronously. A script must see the new player pose and its own
/// changes to it must survive the return to the engine.
pub fn player_pose(game: &mut Game, pos: [f32; 3], heading: f32, cell: Option<FormId>, entered: bool) {
    if let Ok(player) = game.world.get(FormId::PLAYER_REF) {
        player.pos = pos;
        player.rot = [0.0, 0.0, heading];
        player.cell = cell;
    }
    if entered {
        game.player_entered(cell);
    }
}
