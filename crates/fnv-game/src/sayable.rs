//! The lines of a topic a speaker may say at all, kept for who it is
//! [engineering choice: a pack of New Vegas's scorpions noticing the player asked every line
//! of a Detection topic each, though none is written for them, and held the frame 50-90 ms
//! on a PlayStation Vita (New Vitas, 2026-12-22)].
//!
//! Most lines name who says them: GetIsID and GetIsVoiceType on the subject, in the line's
//! conditions or its quest's. For one base form with one voice type those answer the same
//! each time, so a line they refuse is left out once and for all. What is left is asked as
//! before, in the same order and in the same Random pools, and GetRandomPercent draws the
//! same numbers: a line whose conditions ask it before the refusal stays in. So do those
//! that ask for the actor's package first, which chooses one, with its own random
//! conditions, for an actor that has none yet.

use crate::cond::{Condition, Operand, RunOn};
use crate::dialogue::{group_end, GET_RANDOM_PERCENT};
use crate::dialogue_edits::DialogueView;
use crate::game::Game;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;
use std::collections::HashMap;
use std::sync::Arc;

/// GetIsID's and GetIsVoiceType's function indices.
const GET_IS_ID: u16 = 0x48;
const GET_IS_VOICE_TYPE: u16 = 0x1AB;

/// Conditions that may draw a random number: GetRandomPercent, and
/// GetCurrentAIPackage, GetCurrentAIProcedure and GetIsCurrentPackage.
const DRAWS: [u16; 4] = [GET_RANDOM_PERCENT, 0x6E, 0x8F, 0xA1];

/// Lines kept over all the speakers and topics (8 bytes each); past it all are let go.
const KEPT_LINES: usize = 24_000;

/// Lines in the order they are tried, with the group each is taken with
/// ([`group_end`]).
#[derive(Debug, Default)]
pub(crate) struct Sayable {
    pub lines: Vec<FormId>,
    /// Per line, where its group ends in `lines`.
    ends: Vec<u32>,
    /// The form lists of voice types asked: a list a script changed answers otherwise.
    lists: Vec<FormId>,
}

impl Sayable {
    /// `lines` as they are.
    pub fn of(dv: &DialogueView, lines: Vec<FormId>) -> Sayable {
        let mut ends = Vec::with_capacity(lines.len());
        while ends.len() < lines.len() {
            let end = group_end(dv, &lines, ends.len());
            ends.resize(end, end as u32);
        }
        Sayable { lines, ends, lists: Vec::new() }
    }

    /// The end of the group the line at `at`, its first, is in.
    pub fn group_end(&self, at: usize) -> usize {
        self.ends[at] as usize
    }
}

/// What [`Game::sayable`] keeps, by the topic and by the speaker's base form and voice type.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    by_speaker: HashMap<(FormId, Option<FormId>, Option<FormId>), Arc<Sayable>>,
    lines: usize,
}

impl Game<'_> {
    /// The lines of `topic` in the order they are tried ([`crate::data::GameData::lines_tried`])
    /// without those `speaker` can never say.
    pub(crate) fn sayable(&mut self, speaker: FormId, topic: FormId) -> Arc<Sayable> {
        // A line a script changed for the session: all are asked.
        if !self.dialogue_edits.is_empty() {
            return Arc::new(Sayable::of(&self.dialogue_view(), self.data.lines_tried(topic)));
        }
        let base = crate::functions::base_of(self, speaker);
        let voice = self.voice_type_of(speaker);
        let key = (topic, base, voice);
        let edited = |s: &Sayable| s.lists.iter().any(|l| self.list_edits.contains_key(l) || self.form_lists.contains_key(l));
        if let Some(s) = self.sayable_kept.by_speaker.get(&key).filter(|s| !edited(s)) {
            return Arc::clone(s);
        }
        let all = Sayable::of(&self.dialogue_view(), self.data.lines_tried(topic));
        let mut out = Sayable::default();
        let mut quests: HashMap<FormId, (bool, bool)> = HashMap::new();
        let mut at = 0;
        while at < all.lines.len() {
            let end = all.group_end(at);
            for &line in &all.lines[at..end] {
                let Some(def) = self.data.infos.get(&line) else { continue };
                // The quest's conditions are asked before the line's.
                let (quest_refuses, quest_draws) = def.quest.map_or((false, false), |q| {
                    *quests.entry(q).or_insert_with(|| {
                        let conds = self.data.quests.get(&q).map_or(&[][..], |d| &d.conditions);
                        (self.never_pass(conds, speaker, base, voice, &mut out.lists), conds.iter().any(|c| DRAWS.contains(&c.function)))
                    })
                });
                if quest_refuses || (!quest_draws && self.never_pass(&def.conditions, speaker, base, voice, &mut out.lists)) {
                    continue;
                }
                out.lines.push(line);
            }
            out.ends.resize(out.lines.len(), out.lines.len() as u32);
            at = end;
        }
        out.lists.sort_unstable();
        out.lists.dedup();
        let kept = !edited(&out);
        let out = Arc::new(out);
        if kept {
            if self.sayable_kept.lines + out.lines.len() > KEPT_LINES {
                self.sayable_kept = Kept::default();
            }
            self.sayable_kept.lines += out.lines.len();
            self.sayable_kept.by_speaker.insert(key, Arc::clone(&out));
        }
        out
    }

    /// Whether a condition list fails for `speaker` whatever else is so, before it asks for
    /// a random number: a condition, or a whole OR group, of who speaks fails.
    fn never_pass(&self, conds: &[Condition], speaker: FormId, base: Option<FormId>, voice: Option<FormId>, lists: &mut Vec<FormId>) -> bool {
        let mut open = false;
        for (i, c) in conds.iter().enumerate() {
            if DRAWS.contains(&c.function) {
                return false;
            }
            open = open || self.who_test(c, speaker, base, voice, lists).unwrap_or(true);
            if !c.or || i + 1 == conds.len() {
                if !open {
                    return true;
                }
                open = false;
            }
        }
        false
    }

    /// A condition on who `speaker` is, answered as `functions::refs::get_is_id` and
    /// `functions::actor::get_is_voice_type` do. None for any other, and for a GetIsID of a
    /// placed reference, which is not the base form's to answer.
    fn who_test(&self, c: &Condition, speaker: FormId, base: Option<FormId>, voice: Option<FormId>, lists: &mut Vec<FormId>) -> Option<bool> {
        if !matches!(c.run_on, RunOn::Subject) {
            return None;
        }
        let Operand::Value(rhs) = c.rhs else { return None };
        let Some(ArgValue::Value(Value::Ref(id))) = c.params.first() else { return None };
        let id = FormId(*id);
        let is = match c.function {
            // A null form parameter reads 0 (`Game::condition_value`).
            GET_IS_ID | GET_IS_VOICE_TYPE if id.0 == 0 => false,
            GET_IS_ID if id == speaker || self.world.placed.get(id).is_some() => return None,
            GET_IS_ID => base == Some(id),
            GET_IS_VOICE_TYPE => {
                let Some(voice) = voice else { return Some(c.cmp.test(0.0, rhs)) };
                voice == id || {
                    lists.push(id);
                    crate::functions::refs::list_members_contains(self, id, voice)
                }
            }
            _ => return None,
        };
        Some(c.cmp.test(f64::from(u8::from(is)), rhs))
    }
}
