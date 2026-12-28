//! Quest routes played in the running game (dev scripts: `route <name>`): the actions of one of
//! NVForever's walkthroughs (`crates/fnv-game/walkthrough/<name>.actions.json`, put on the card as
//! `route/<name>.json`), its conversations held in the conversation's own menu by button presses
//! ([`fnv_game::runner::apply_now`]: "a caller with its own frames carries those out itself").
//! Every labelled observation goes to the log as JSON, beside the headless run's.

use crate::{config, info, warn, world::World};
use fnv_game::runner::{applies_now, apply_now, choice_index, quest_field, resolve, Action, Applier, Input};
use fnv_sim::FormId;
use serde_json::{json, Value};

const CROSS: u32 = 0x4000;
/// The message box's menu code.
const MESSAGE: u16 = 1001;

pub struct Route {
    name: String,
    given: Vec<Value>,
    actions: std::collections::VecDeque<Action>,
    all: usize,
    applier: Applier,
    /// Seconds the action under way has run; since the last press; whether it has begun.
    t: f32,
    beat: f32,
    begun: bool,
    /// Boxes answered by the action under way.
    boxes: u32,
    /// The game's count of boxes answered as this action answered its own.
    answered: u32,
    /// Talks left because they were not the one waited for.
    left: u32,
    /// What the action under way names, once found: `scripted:` and `placed:` go through every
    /// placed thing, too much for each frame.
    at: Option<FormId>,
    failed: usize,
    /// Whether the player is known to travel alone ([`Route::alone`]).
    alone: bool,
    /// The game's time against the clock's while it only waits.
    pub pace: f32,
}

impl Route {
    pub fn read(name: &str) -> Option<Route> {
        let text = std::fs::read(format!("{}/route/{name}.json", config::DATA_DIR)).ok()?;
        let input: Input = match serde_json::from_slice(&text) {
            Ok(i) => i,
            Err(e) => {
                warn!("Route {name}: {e}");
                return None;
            }
        };
        // The game as the route finds it: the entries' own JSON, for the running game.
        let given = serde_json::from_slice::<Value>(&text).ok().and_then(|v| v.get("given")?.as_array().cloned()).unwrap_or_default();
        let given = given.into_iter().filter(|g| g.get("kind").and_then(Value::as_str) != Some("menu")).collect();
        let all = input.actions.len();
        info!("Route {name}: {all} actions");
        Some(Route { name: name.into(), given, actions: input.actions.into(), all, applier: Applier::default(), t: 0.0, beat: 0.0, begun: false, boxes: 0, answered: 0, left: 0, at: None, failed: 0, alone: false, pace: 1.0 })
    }

    fn press(&mut self) -> u32 {
        // Down for one frame in three: a line said is passed over as it comes up.
        if self.beat > 0.09 {
            self.beat = 0.0;
        }
        if self.beat == 0.0 { CROSS } else { 0 }
    }

    /// Whether the route itself answers a conversation next, before it goes anywhere.
    fn talk_ahead(&self, w: &mut World) -> bool {
        // A move under way is not one ahead: it found itself, and the talk the next step was for
        // was ended with a goodbye (Marcus, device run r12q1).
        let under_way = usize::from(matches!(self.actions.front(), Some(Action::MovePlayer { .. })));
        let next = self.actions.iter().skip(under_way).find(|a| matches!(a, Action::Choose { .. } | Action::WaitTalk { .. } | Action::Talk { .. } | Action::EndTalk {} | Action::MovePlayer { .. }));
        // Come up by themselves whom the route speaks to next: the same talk. About a subject of
        // the route's (Arcade's request, which he makes himself): when it has what is chosen next.
        if let Some(Action::Talk { actor, topic, .. }) = next {
            let with = w.dev_talker();
            if with.is_none() || with != w.dev_game(|g| resolve(g, actor)).and_then(Result::ok).map(|r| r.0) {
                return false;
            }
            let then = self.actions.iter().skip_while(|a| !matches!(a, Action::Talk { .. })).find(|a| matches!(a, Action::Choose { .. } | Action::WaitTalk { .. } | Action::EndTalk {}));
            return match (topic, then) {
                (Some(_), Some(Action::Choose { topic, prompt, index, .. })) => w.dev_list() == Some(0) || w.dev_game(|g| choice_index(g, topic, prompt, index)).is_some_and(|k| k.is_ok()),
                _ => true,
            };
        }
        matches!(next, Some(Action::Choose { .. } | Action::WaitTalk { .. } | Action::EndTalk {}))
    }

    /// Whether the next step answers what is asked.
    fn chooses_next(&self) -> bool {
        matches!(self.actions.iter().skip(1).find(|a| !matches!(a, Action::Note { .. } | Action::GetQuest { .. })), Some(Action::Choose { .. }))
    }

    /// Whether the next step chooses what the open list does not have.
    fn not_offered(&self, w: &mut World) -> bool {
        let next = self.actions.iter().skip(1).find(|a| !matches!(a, Action::Note { .. } | Action::GetQuest { .. }));
        let Some(Action::Choose { topic, prompt, index, .. }) = next else { return false };
        w.dev_game(|g| choice_index(g, topic, prompt, index)).is_some_and(|k| k.is_err())
    }

    /// What the action under way names, looked for once.
    fn find(&mut self, w: &mut World, name: &str) -> Result<FormId, String> {
        if let Some(r) = self.at {
            return Ok(r);
        }
        let r = w.dev_game(|g| resolve(g, name)).unwrap_or_else(|| Err("the game is not running".into()))?;
        self.at = Some(r);
        Ok(r)
    }

    /// A route is written for a new game, the player alone in it. Routes are played one after
    /// another in one game, and whom the last one hired takes the one place there is for a
    /// person or for an animal or robot: Cass, Veronica and Raul all refused with Boone about
    /// (`bHumanoidInParty`, device run r17q3). The game's own quest that sends every companion
    /// home does it (FalloutNV.esm QUST 0x0017BA12, SCPT 0x0017B777). Its buttons are given
    /// while it is at it; None: the player is alone.
    fn dismiss(&mut self, w: &mut World, dt: f32) -> Option<u32> {
        let first = !std::mem::replace(&mut self.begun, true);
        self.t += dt;
        self.beat += dt;
        let party = ["var.bPlayerHasFollower", "var.nCurrentFollowers", "var.bHumanoidInParty", "var.bCritterInParty"];
        let some = w.dev_game(|g| party.iter().any(|f| quest_field(g, "VNPCFollowers", f).is_ok_and(|v| v.as_f64().is_some_and(|n| n != 0.0)))).unwrap_or(false);
        if first {
            if !some {
                return None;
            }
            info!("Route {}: the last one's companions are sent home first", self.name);
            // A talk left open holds the game, that quest with it.
            w.dev_game(|g| g.end_dialogue());
            w.dev_run("StartQuest P04CompanionFireQuest");
        }
        // Its boxes say who went, and which perk with them.
        if w.dev_menu() == Some(MESSAGE) {
            return Some(self.press());
        }
        if some && self.t < 20.0 {
            return Some(0);
        }
        if some {
            self.fail("companions of the last route are still in the party".into());
        }
        // The second box comes up a moment after the first is answered.
        (!some && self.t < 1.5).then_some(0)
    }

    /// The line a step says for its speaker: whether it is being said now, and whether it has
    /// been said (a Say Once line).
    fn said(&mut self, w: &mut World, info: &str) -> (bool, bool) {
        w.dev_game(|g| resolve(g, info).map_or((false, false), |i| (g.speech.iter().any(|s| s.info == i), g.said_once(i)))).unwrap_or_default()
    }

    /// Whether the conversation running is with that actor.
    fn talks_already(&mut self, w: &mut World, actor: &str) -> bool {
        let Some(with) = w.dev_talker() else { return false };
        self.find(w, actor).is_ok_and(|r| r.0 == with)
    }

    fn fail(&mut self, why: String) {
        self.failed += 1;
        warn!("Route {} FAIL {}/{}: {why}", self.name, self.all - self.actions.len(), self.all);
    }

    fn told(&self, label: &Option<String>, seen: Value) {
        if let Some(l) = label {
            info!("Route {} {}/{} {l}: {seen}", self.name, self.all - self.actions.len(), self.all);
        }
    }

    /// One frame: the buttons held. None: the route is over.
    pub fn step(&mut self, w: &mut World, dt: f32) -> Option<u32> {
        let paced = std::mem::replace(&mut self.pace, 1.0);
        if !w.playing() || w.dev_wheel() {
            return Some(0);
        }
        if !self.alone {
            if let Some(held) = self.dismiss(w, dt) {
                return Some(held);
            }
            self.alone = true;
            (self.t, self.beat, self.begun, self.boxes, self.at) = (0.0, 1.0, false, 0, None);
        }
        if !self.given.is_empty() {
            let given = std::mem::take(&mut self.given);
            let bad = w.dev_game(|g| fnv_game::runner::apply_given_entries(g, &given));
            info!("Route {}: {} given states set, {:?} refused", self.name, given.len(), bad.unwrap_or_default());
            return Some(0);
        }
        let Some(action) = self.actions.front().cloned() else {
            info!("Route {}: over, {} failed", self.name, self.failed);
            return None;
        };
        // Seconds of the game's to pass go by as fast as it is run, and no frame gives the scripts
        // more than `MAX_FRAME`: counted in full, 40 s were some 20 of theirs, and the rockets of
        // REPCONN had not flown when the player was taken away (device run r17q2).
        // None pass under a box.
        self.t += match action {
            Action::AdvanceSeconds { .. } if w.dev_menu() == Some(MESSAGE) && self.begun => 0.0,
            Action::AdvanceSeconds { .. } => (dt * paced).min(crate::gamequestevents::MAX_FRAME),
            _ => dt,
        };
        self.beat += dt;
        let first = !std::mem::replace(&mut self.begun, true);
        let mut held = 0;
        // Somebody came up to talk whom the route does not wait for: answered as a player in a
        // hurry would. Left open, it held every quest after it (the dam's ranger, 2026-12-26).
        if matches!(action, Action::WaitFrames { .. } | Action::AdvanceSeconds { .. } | Action::WaitQuest { .. } | Action::MovePlayer { .. } | Action::TriggerEnter { .. } | Action::CallUntil { .. })
            && !self.talk_ahead(w)
        {
            if let Some(n) = w.dev_list() {
                if n > 0 {
                    w.dev_pick(n - 1);
                }
                self.begun = !first;
                return Some(self.press());
            }
        }
        // A box that came up on the way (a reputation's, as a new land opened) holds the world, its
        // triggers with it: OK, as a player's.
        if !first && matches!(action, Action::MovePlayer { .. } | Action::TriggerEnter { .. }) && w.dev_menu() == Some(MESSAGE) {
            let next = self.actions.iter().skip(1).find(|a| !matches!(a, Action::Note { .. } | Action::GetQuest { .. } | Action::WaitFrames { .. } | Action::AdvanceSeconds { .. }));
            let own = matches!(next, Some(&Action::PressButton { button }) if self.has_button(w, button));
            if !own && self.t < 20.0 {
                self.t = self.t.min(0.7);
                return Some(self.press());
            }
        }
        if self.act(w, action, first, &mut held) {
            self.actions.pop_front();
            (self.t, self.beat, self.begun, self.boxes, self.at) = (0.0, 1.0, false, 0, None);
        }
        Some(held)
    }

    /// Whether the box shown has a button of that number.
    fn has_button(&self, w: &mut World, button: i32) -> bool {
        w.dev_game(|g| g.front_box_state().is_some_and(|b| usize::try_from(button).is_ok_and(|k| k < b.buttons))).unwrap_or(true)
    }

    /// True when the action is done with.
    fn act(&mut self, w: &mut World, action: Action, first: bool, held: &mut u32) -> bool {
        let t = self.t;
        match action {
            Action::Note { .. } => true,
            Action::MovePlayer { to } => {
                if first {
                    match w.dev_game(|g| resolve(g, &to)) {
                        Some(Ok(r)) => w.dev_near(r.0, 110.0, 0.0),
                        e => self.fail(format!("move_player {to}: {e:?}")),
                    }
                }
                // Its people and its boxes are about a moment after the place is.
                t > 0.7
            }
            // Walked into: its own shape does the rest.
            Action::TriggerEnter { trigger, actor, event, .. }
                if actor.as_deref().is_none_or(|a| a.eq_ignore_ascii_case("player")) && event.as_deref().is_none_or(|e| e != "leave") =>
            {
                if first {
                    match self.find(w, &trigger) {
                        // In it since they came here (a script's ride ends in it, the last step was
                        // in it): it has had them, and put into it once more nobody walks in. Whoever
                        // the last step put beside them walks in within the moment below (Ted
                        // Gunderson, whose own way in sends him to his father).
                        Ok(r) if w.dev_inside(r.0) => info!("Route {}: trigger {trigger} has the player already", self.name),
                        Ok(r) => w.dev_near(r.0, 0.0, 0.0),
                        Err(e) => {
                            self.fail(format!("trigger_enter {trigger}: {e}"));
                            return true;
                        }
                    }
                }
                // Until its shape has the player: a place just loaded has its boxes a while later.
                let Ok(r) = self.find(w, &trigger) else { return true };
                // One a script took the player into already (the slide show's) has had them, and is off.
                if t > 0.7 && w.dev_game(|g| g.world.is_enabled(r).is_ok_and(|on| !on)) == Some(true) {
                    info!("Route {}: trigger {trigger} is off already", self.name);
                    return true;
                }
                if t > 5.0 && !w.dev_inside(r.0) {
                    self.fail(format!("trigger_enter {trigger}: the player stands in it and it does not have them"));
                    return true;
                }
                t > 0.7 && w.dev_inside(r.0)
            }
            // Somebody else's walk into it, or the player's way out: told to its script, as the headless run does.
            Action::TriggerEnter { trigger, actor, event, .. } => {
                let code = match event.as_deref() {
                    Some("inside") => fnv_game::game::event::ON_TRIGGER,
                    Some("leave") => fnv_game::game::event::ON_TRIGGER_LEAVE,
                    _ => fnv_game::game::event::ON_TRIGGER_ENTER,
                };
                let told = w.dev_game(|g| {
                    let t = resolve(g, &trigger)?;
                    let a = actor.as_ref().map_or(Ok(fnv_sim::FormId::PLAYER_REF), |a| resolve(g, a))?;
                    Ok::<bool, String>(g.ref_event(t, code, Some(fnv_script::vm::Value::Ref(a.0)), Some(a)))
                });
                if !matches!(told, Some(Ok(true))) {
                    self.fail(format!("trigger_enter {trigger} by {actor:?} {event:?}: {told:?}"));
                }
                true
            }
            Action::CallUntil { line, max_frames, label } => {
                let call = Action::Call { line: line.clone(), label: Some(label.clone()) };
                let now = w.dev_game(|g| apply_now(g, &mut self.applier, &call));
                self.pace = 6.0;
                match now {
                    Some(Ok(o)) if json!(o).to_string().contains("\"value\":0.0") && t < (max_frames as f32 / 30.0).min(240.0) => return false,
                    Some(Ok(o)) if !json!(o).to_string().contains("\"value\":0.0") => self.told(&Some(label), json!(o)),
                    e => self.fail(format!("call_until {line}: {:?}", e.map(|r| r.map(|o| json!(o))))),
                }
                true
            }
            Action::Talk { actor, topic: None, label } => {
                let who = match self.find(w, &actor) {
                    Ok(r) => r.0,
                    Err(e) => {
                        self.fail(format!("talk {actor}: {e}"));
                        return true;
                    }
                };
                if first && w.dev_talker() == Some(who) {
                    // About something else (Cass, about letters the route spoke of with her
                    // itself; device run r20q3): said goodbye to, and spoken to.
                    let on = w.dev_list();
                    if on == Some(0) && t < 25.0 && self.chooses_next() {
                        *held = self.press();
                        self.begun = false;
                        return false;
                    }
                    if on.is_some_and(|n| n > 0) && self.left < 10 && self.not_offered(w) {
                        info!("Route {}: {actor} came up about something else, left", self.name);
                        w.dev_game(|g| g.end_dialogue());
                        self.left += 1;
                        self.begun = false;
                        return false;
                    }
                    self.told(&label, json!("came up to talk"));
                    return true;
                }
                // Heard out first, as a player waits for it.
                if first && t < 25.0 && w.dev_busy(who) {
                    self.begun = false;
                    return false;
                }
                if first && w.dev_list().is_some() {
                    self.fail(format!("talk {actor}: another conversation was still open"));
                    w.dev_game(|g| g.end_dialogue());
                    self.begun = false;
                    return false;
                }
                if first {
                    // Refused: once more each second, as a player presses again.
                    if self.boxes > 0 && self.beat < 1.0 {
                        self.begun = false;
                        return false;
                    }
                    match w.dev_route_talk(who) {
                        Ok(how) => {
                            self.told(&label, json!(how));
                            // Their words begin a frame later.
                            self.t = 0.0;
                            return false;
                        }
                        Err(e) if t < 25.0 => {
                            if self.boxes == 0 {
                                info!("Route {}: talk {actor}: {e}; tried again", self.name);
                            }
                            (self.boxes, self.beat, self.begun) = (1, 0.0, false);
                            return false;
                        }
                        Err(e) => {
                            self.fail(format!("talk {actor}: {e}"));
                            return true;
                        }
                    }
                }
                // A greeting is heard to its end, where its script is run (Joana's last words end
                // her quest; device run r24q2).
                t > 0.1 && (w.dev_talker() == Some(who) || !w.dev_busy(who) || self.late(t, 60.0, "talk: its words"))
            }
            Action::Choose { topic, prompt, index, label, .. } => {
                match w.dev_list() {
                    None if t < 6.0 => return false,
                    None => {
                        self.fail(format!("choose {topic:?} {prompt:?}: no conversation"));
                        return true;
                    }
                    Some(0) => *held = self.press(),
                    Some(_) => match w.dev_game(|g| choice_index(g, &topic, &prompt, &index)) {
                        Some(Ok(k)) => {
                            // The list is up a moment before it is answered.
                            if self.boxes == 0 {
                                (self.boxes, self.t, self.beat) = (1, 0.0, 1.0);
                            } else if self.t > 0.07 {
                                w.dev_pick(k);
                                *held = CROSS;
                                self.told(&label, json!(k));
                                return true;
                            }
                        }
                        e => {
                            self.fail(format!("choose {topic:?} {prompt:?}: {e:?}"));
                            return true;
                        }
                    },
                }
                self.late(t, 90.0, "choose")
            }
            Action::WaitTalk { start, label, .. } => {
                let on = w.dev_list();
                if start && self.boxes == 0 {
                    if on.is_some() {
                        (self.boxes, self.t) = (1, 0.0);
                    }
                    return self.late(t, 40.0, "wait_talk start");
                }
                match on {
                    Some(0) => *held = self.press(),
                    // Not the talk waited for: somebody's own greeting as the player came near (Captain
                    // Graham's, before the briefing his quest's timer starts). A player says goodbye.
                    Some(_) if start && t > 0.1 && self.left < 10 && self.not_offered(w) => {
                        info!("Route {}: another talk was open, left", self.name);
                        w.dev_game(|g| g.end_dialogue());
                        self.left += 1;
                        (self.boxes, self.t) = (0, 0.0);
                        return false;
                    }
                    _ if t > 0.1 => {
                        self.told(&label, json!(if on.is_some() { "choosing" } else { "ended" }));
                        return true;
                    }
                    _ => {}
                }
                self.late(t, 120.0, "wait_talk")
            }
            Action::EndTalk {} => {
                w.dev_game(|g| g.end_dialogue());
                true
            }
            Action::DismissMessageBoxes { max, wait_frames, .. } => {
                if w.dev_menu() == Some(MESSAGE) {
                    *held = self.press();
                    if *held != 0 && self.beat == 0.0 {
                        self.boxes += 1;
                    }
                    return self.late(t, 30.0, "dismiss_message_boxes");
                }
                self.boxes >= max || t > (wait_frames as f32 / 30.0).min(4.0)
            }
            Action::PressButton { button } => {
                // The box answered by the game's own hand: the button, a frame, the box closed.
                // One a console shows as its use is over is waited for.
                if self.boxes == 0 {
                    if w.dev_menu() != Some(MESSAGE) && t < 3.0 {
                        return false;
                    }
                    // Another box before it, without that many buttons (a reputation's "OK").
                    if w.dev_menu() == Some(MESSAGE) && t < 20.0 && !self.has_button(w, button) {
                        *held = self.press();
                        return false;
                    }
                    // As a player's: the button chosen, CROSS on it.
                    if t > 0.07 && self.beat > 0.07 && w.dev_answer(usize::try_from(button).unwrap_or(0)) {
                        (self.boxes, self.t) = (1, 0.0);
                        self.answered = w.dev_boxes_answered();
                        *held = CROSS;
                        return false;
                    }
                    return self.late(t, 25.0, &format!("press_button {button}"));
                }
                // Its script may show the next one at once (ED-E's repair).
                t > 0.07 && w.dev_boxes_answered() != self.answered || self.late(t, 5.0, "press_button: the box stays")
            }
            Action::WaitFrames { frames } => t >= frames as f32 / 30.0,
            Action::AdvanceSeconds { seconds } => {
                if w.dev_menu() == Some(MESSAGE) {
                    // The box the route answers next is its own to answer.
                    let next = self.actions.iter().skip(1).find(|a| !matches!(a, Action::Note { .. } | Action::GetQuest { .. } | Action::WaitFrames { .. }));
                    if let Some(&Action::PressButton { button }) = next {
                        if self.has_button(w, button) {
                            return true;
                        }
                    }
                    *held = self.press();
                    // No time passes under it: one that comes again at each answer ends the wait.
                    self.boxes += u32::from(*held != 0);
                    if self.boxes > 40 {
                        self.fail("advance_seconds: the box stays".into());
                        return true;
                    }
                }
                // As fast as the scripts can go at 30 frames a second (`MAX_FRAME`): any faster, the
                // people alone would be ahead of them.
                self.pace = if seconds > 1.0 { 3.0 } else { 1.0 };
                t >= seconds as f32
            }
            Action::GetQuest { quest, fields, label } => {
                let seen = w.dev_game(|g| {
                    fields.iter().map(|f| (f.clone(), quest_field(g, &quest, f).unwrap_or_else(|e| json!({ "error": e })))).collect::<serde_json::Map<_, _>>()
                });
                let label = label.or_else(|| Some(quest.clone()));
                self.told(&label, json!(seen));
                true
            }
            Action::WaitQuest { quest, field, value, max_frames, label, .. } => {
                let now = w.dev_game(|g| quest_field(g, &quest, &field));
                let there = matches!(&now, Some(Ok(v)) if *v == value || (v.as_f64().is_some() && v.as_f64() == value.as_f64()) || v.as_bool().map(|b| b as i32 as f64) == value.as_f64());
                // A slide show runs at its own pace: hurried, its slides are gone before their words.
                self.pace = if w.dev_slides() { 1.0 } else { 6.0 };
                if there || t > (max_frames as f32 / 30.0).min(500.0) {
                    if !there {
                        self.fail(format!("wait_quest {quest} {field} {value}: {now:?}"));
                    }
                    self.told(&Some(label), json!(there));
                    return true;
                }
                false
            }
            // The package itself has brought them to the player already (Victor at the Lucky 38's
            // elevator, device run r17m1): the step is done, and `wait_talk` hears them out. The
            // talks with a topic of their own are such packages' too (Oliver's, Lanius's).
            Action::DialoguePackage { actor, label, .. } | Action::Talk { actor, label, .. } if self.talks_already(w, &actor) => {
                self.told(&label, json!("came up to talk"));
                true
            }
            // A line the headless run says in its speaker's stead: in the game their own package
            // may have them say it (Cass at each caravan, VCassCaravanDialoguePackage). It is
            // heard out, its end script with it, and not said over them. Cut short it has done
            // nothing, its conditions still pass, and it is said for them after all.
            Action::SayInfo { ref info, speaker: _, force: false } => {
                let (now, before) = self.said(w, info);
                if now {
                    return self.late(t, 60.0, "say_info: their own line");
                }
                match w.dev_game(|g| apply_now(g, &mut self.applier, &action)) {
                    Some(Ok(_)) => {}
                    Some(Err(e)) if before => info!("Route {}: {info} said by themselves already ({e})", self.name),
                    e => self.fail(format!("say_info {info}: {:?}", e.map(|r| r.err()))),
                }
                true
            }
            // The Pip-Boy, raised and put away as the player does it.
            Action::Menu { menu: Some(fnv_game::game::menus::INVENTORY) } => {
                w.dev_pipboy(true);
                true
            }
            // The container's window is the port's own, over the game's menu (a suitcase left
            // open held every talk after it; device run r26q7).
            Action::CloseMenus {} => {
                w.dev_close_window();
                match w.dev_game(|g| apply_now(g, &mut self.applier, &action)) {
                    Some(Ok(_)) => {}
                    e => self.fail(format!("close_menus: {:?}", e.map(|r| r.err()))),
                }
                true
            }
            Action::Menu { menu: None } => {
                w.dev_pipboy(false);
                true
            }
            a if applies_now(&a) => {
                let label = fnv_game::runner::label_of(&a);
                let words = format!("{a:?}");
                match w.dev_game(|g| apply_now(g, &mut self.applier, &a)) {
                    Some(Ok(o)) => self.told(&label, json!(o)),
                    e => self.fail(format!("{}: {:?}", &words[..words.len().min(120)], e.map(|r| r.err()))),
                }
                true
            }
            a => {
                let words = format!("{a:?}");
                info!("Route {}: not done here: {}", self.name, words.chars().take(100).collect::<String>());
                true
            }
        }
    }

    fn late(&mut self, t: f32, most: f32, what: &str) -> bool {
        if t > most {
            self.fail(format!("{what}: nothing after {most:.0} s"));
        }
        t > most
    }
}
