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
    by_topic: HashMap<FormId, Arc<TopicLines>>,
    nothing: Arc<Sayable>,
}

/// The lines of a topic by the first of its groups gone through ([`Game::sayable_step`]).
#[derive(Debug)]
pub(crate) struct Part {
    /// The topic, the speaker's base form and voice type, and the speaker.
    whose: ((FormId, Option<FormId>, Option<FormId>), FormId),
    at: usize,
    out: Sayable,
    quests: HashMap<FormId, (bool, bool)>,
}

/// All the lines of a topic, and for each the one base form its conditions let say it
/// (0: not one alone). Greeting somebody for the first time asked each of the thousands of
/// GREETING's lines who it is for, 50 ms of a PlayStation Vita's frame; the first list of
/// choices asked it of all 2281 top-level topics, 66 ms.
#[derive(Debug)]
struct TopicLines {
    all: Sayable,
    only: Vec<FormId>,
}

impl Game<'_> {
    /// The lines of `topic` in the order they are tried ([`crate::data::GameData::lines_tried`])
    /// without those `speaker` can never say.
    pub(crate) fn sayable(&mut self, speaker: FormId, topic: FormId) -> Arc<Sayable> {
        loop {
            if let Some(s) = self.sayable_step(speaker, topic, &mut None, &mut || true) {
                return s;
            }
        }
    }

    /// [`Game::sayable`] gone through while `more` says there is time, `part` what is done of it; None when lines
    /// are left. The first look at somebody asked all the greetings of the game who they are for at once: 25 ms of
    /// a frame of the Vita (the Strip, 2026-12-28).
    pub(crate) fn sayable_step(&mut self, speaker: FormId, topic: FormId, part: &mut Option<Part>, more: &mut dyn FnMut() -> bool) -> Option<Arc<Sayable>> {
        // A line a script changed for the session: all are asked.
        if !self.dialogue_edits.is_empty() {
            return Some(Arc::new(Sayable::of(&self.dialogue_view(), self.data.lines_tried(topic))));
        }
        let base = crate::functions::base_of(self, speaker);
        let kept = self.topic_lines(topic);
        // Every line another's: most topics are one person's.
        if kept.only.iter().all(|&one| one.0 != 0 && Some(one) != base && one != speaker) {
            return Some(Arc::clone(&self.sayable_kept.nothing));
        }
        let voice = self.voice_type_of(speaker);
        let key = (topic, base, voice);
        let edited = |g: &Self, s: &Sayable| s.lists.iter().any(|l| g.list_edits.contains_key(l) || g.form_lists.contains_key(l));
        if let Some(s) = self.sayable_kept.by_speaker.get(&key).filter(|s| !edited(self, s)) {
            return Some(Arc::clone(s));
        }
        let (all, only) = (&kept.all, &kept.only);
        let whose = (key, speaker);
        let begun = part.take().filter(|p| p.whose == whose && !edited(self, &p.out));
        let mut p = begun.unwrap_or_else(|| Part { whose, at: 0, out: Sayable::default(), quests: HashMap::new() });
        let mut groups = 0u32;
        while p.at < all.lines.len() {
            let end = all.group_end(p.at);
            for (&line, &one) in all.lines[p.at..end].iter().zip(&only[p.at..end]) {
                // Another's alone: `never_pass` would refuse it.
                if one.0 != 0 && Some(one) != base && one != speaker {
                    continue;
                }
                let Some(def) = self.data.infos.get(&line) else { continue };
                let lists = &mut p.out.lists;
                // The quest's conditions are asked before the line's.
                let (quest_refuses, quest_draws) = def.quest.map_or((false, false), |q| {
                    *p.quests.entry(q).or_insert_with(|| {
                        let conds = self.data.quests.get(&q).map_or(&[][..], |d| &d.conditions);
                        (self.never_pass(conds, speaker, base, voice, lists), conds.iter().any(|c| DRAWS.contains(&c.function)))
                    })
                });
                if quest_refuses || (!quest_draws && self.never_pass(&def.conditions, speaker, base, voice, lists)) {
                    continue;
                }
                p.out.lines.push(line);
            }
            p.out.ends.resize(p.out.lines.len(), p.out.lines.len() as u32);
            p.at = end;
            groups += 1;
            // (The clock is not asked for every line.)
            if groups % 8 == 0 && p.at < all.lines.len() && !more() {
                *part = Some(p);
                return None;
            }
        }
        let mut out = p.out;
        out.lists.sort_unstable();
        out.lists.dedup();
        let kept = !edited(self, &out);
        let out = Arc::new(out);
        if kept {
            if self.sayable_kept.lines + out.lines.len() > KEPT_LINES {
                self.sayable_kept.by_speaker.clear();
                self.sayable_kept.lines = 0;
            }
            self.sayable_kept.lines += out.lines.len();
            self.sayable_kept.by_speaker.insert(key, Arc::clone(&out));
        }
        Some(out)
    }

    /// Makes the [`TopicLines`] of every topic ahead of the first who speaks (while a
    /// game loads), and says how many.
    pub fn prepare_lines(&mut self) -> usize {
        if !self.dialogue_edits.is_empty() {
            return 0;
        }
        let data = self.data;
        for &t in data.topics.keys().chain(data.shared_lines.keys()) {
            self.topic_lines(t);
        }
        self.sayable_kept.by_topic.len()
    }

    fn topic_lines(&mut self, topic: FormId) -> Arc<TopicLines> {
        if let Some(t) = self.sayable_kept.by_topic.get(&topic) {
            return Arc::clone(t);
        }
        let mut all = Sayable::of(&self.dialogue_view(), self.data.lines_tried(topic));
        all.lines.shrink_to_fit();
        all.ends.shrink_to_fit();
        let mut quests: HashMap<FormId, (FormId, bool)> = HashMap::new();
        let only = all.lines.iter().map(|line| {
            let Some(def) = self.data.infos.get(line) else { return FormId(0) };
            let (one, draws) = def.quest.map_or((FormId(0), false), |q| {
                *quests.entry(q).or_insert_with(|| {
                    let conds = self.data.quests.get(&q).map_or(&[][..], |d| &d.conditions);
                    (self.only_speaker(conds), conds.iter().any(|c| DRAWS.contains(&c.function)))
                })
            });
            if one.0 != 0 || draws { one } else { self.only_speaker(&def.conditions) }
        }).collect();
        let t = Arc::new(TopicLines { all, only });
        self.sayable_kept.by_topic.insert(topic, Arc::clone(&t));
        t
    }

    /// The base form a condition list demands of who speaks before it asks for a random
    /// number: a GetIsID of the subject standing alone, as [`Self::who_test`] answers it.
    fn only_speaker(&self, conds: &[Condition]) -> FormId {
        let mut alone = true;
        for c in conds {
            if DRAWS.contains(&c.function) {
                break;
            }
            if alone && !c.or && c.function == GET_IS_ID && matches!(c.run_on, RunOn::Subject) {
                if let (Operand::Value(rhs), Some(ArgValue::Value(Value::Ref(id)))) = (&c.rhs, c.params.first()) {
                    let id = FormId(*id);
                    if id.0 != 0 && !c.cmp.test(0.0, *rhs) && self.world.placed.get(id).is_none() {
                        return id;
                    }
                }
            }
            alone = !c.or;
        }
        FormId(0)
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
