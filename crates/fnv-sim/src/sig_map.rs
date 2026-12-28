//! What kind of record every form is ([`SigMap`]).
//!
//! Some 300,000 forms, of about a hundred kinds. In a hash table of id and signature they took 4.5 MiB, half of it
//! empty, and the forms and the game's data hold one each: 9 MiB on a machine with 288 [design: for newvitas, whose
//! heap ran out after 38 minutes of places]. Read from a snapshot they lie in order, five bytes each, and the two are
//! one when they say the same. In a snapshot they are as a `HashMap<FormId, [u8; 4]>`.

use crate::form::{FormId, FormMap};
use fnv_snap::shape::{Shape, Shapes};
use fnv_snap::{Error, Reader, Snap};
use std::sync::{Arc, Mutex, Weak};

type Sig = [u8; 4];
/// So many forms to a step of [`Packed::steps`].
const STEP: usize = 256;

#[derive(PartialEq, Default, Debug)]
struct Packed {
    /// In order, each once.
    ids: Box<[FormId]>,
    /// Each one's kind, a place in `names`.
    kinds: Box<[u8]>,
    names: Vec<Sig>,
    /// Every [`STEP`]th of `ids`: these are looked through first, all of them near each other.
    steps: Box<[FormId]>,
}

impl Packed {
    /// None when there are more kinds than a byte tells apart.
    fn of(mut all: Vec<(FormId, Sig)>) -> Option<Packed> {
        // A repeated form keeps its last kind, as inserting did (the sort keeps their order).
        all.sort_by_key(|a| a.0);
        all.reverse();
        all.dedup_by_key(|a| a.0);
        all.reverse();
        let mut names: Vec<Sig> = Vec::new();
        let mut kinds = Vec::with_capacity(all.len());
        for (_, sig) in &all {
            let k = names.iter().position(|n| n == sig).unwrap_or_else(|| {
                names.push(*sig);
                names.len() - 1
            });
            kinds.push(u8::try_from(k).ok()?);
        }
        let ids: Box<[FormId]> = all.iter().map(|a| a.0).collect();
        let steps = ids.iter().step_by(STEP).copied().collect();
        Some(Packed { ids, kinds: kinds.into(), names, steps })
    }

    fn get(&self, id: &FormId) -> Option<&Sig> {
        let from = self.steps.partition_point(|s| s <= id).checked_sub(1)? * STEP;
        let step = &self.ids[from..self.ids.len().min(from + STEP)];
        let at = from + step.binary_search(id).ok()?;
        Some(&self.names[self.kinds[at] as usize])
    }
}

/// Every form's record signature.
#[derive(Clone, Default, Debug)]
pub struct SigMap {
    packed: Arc<Packed>,
    /// Those told one by one: a load order being read, a test's. They go before `packed`.
    told: FormMap<Sig>,
}

impl SigMap {
    pub fn get(&self, id: &FormId) -> Option<&Sig> {
        if !self.told.is_empty() {
            if let Some(s) = self.told.get(id) {
                return Some(s);
            }
        }
        self.packed.get(id)
    }

    pub fn contains_key(&self, id: &FormId) -> bool {
        self.get(id).is_some()
    }

    pub fn insert(&mut self, id: FormId, sig: Sig) {
        self.told.insert(id, sig);
    }

    pub fn reserve(&mut self, more: usize) {
        self.told.reserve(more);
    }

    /// All of them, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&FormId, &Sig)> {
        let p = &*self.packed;
        let packed = p.ids.iter().zip(p.kinds.iter()).map(|(id, &k)| (id, &p.names[k as usize]));
        self.told.iter().chain(packed.filter(|(id, _)| !self.told.contains_key(id)))
    }

    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn is_empty(&self) -> bool {
        self.told.is_empty() && self.packed.ids.is_empty()
    }
}

/// The last read: a second that says the same is the same.
static LAST: Mutex<Weak<Packed>> = Mutex::new(Weak::new());

impl Snap for SigMap {
    fn put(&self, w: &mut Vec<u8>) {
        self.iter().map(|(k, v)| (*k, *v)).collect::<FormMap<Sig>>().put(w)
    }

    fn get(r: &mut Reader) -> Result<Self, Error> {
        let all = Vec::<(FormId, Sig)>::get(r)?;
        let told = |all: Vec<(FormId, Sig)>| SigMap { packed: Arc::default(), told: all.into_iter().collect() };
        let kinds: std::collections::BTreeSet<Sig> = all.iter().map(|a| a.1).collect();
        if kinds.len() > 1 << 8 {
            return Ok(told(all));
        }
        let packed = Packed::of(all).unwrap_or_default();
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(same) = last.upgrade().filter(|l| **l == packed) {
            return Ok(SigMap { packed: same, told: FormMap::default() });
        }
        let packed = Arc::new(packed);
        *last = Arc::downgrade(&packed);
        Ok(SigMap { packed, told: FormMap::default() })
    }

    fn shape(s: &mut Shapes) -> Shape {
        s.pairs::<FormId, Sig>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn it_says_what_a_hash_table_of_them_did_and_two_alike_are_one() {
        const KINDS: [&Sig; 4] = [b"REFR", b"NPC_", b"WEAP", b"INFO"];
        // Gaps, several plugins, in no order.
        let table: HashMap<FormId, Sig> = (0..5000u32).map(|k| (FormId((k % 5) << 24 | (k * 37 % 90_000 + 3)), *KINDS[k as usize % 4])).collect();
        let bytes = fnv_snap::to_vec(&table);
        let read: SigMap = fnv_snap::from_slice(&bytes).unwrap();
        assert!(read.told.is_empty() && read.len() == table.len());
        for id in (0..90_100u32).flat_map(|k| (0..6).map(move |p| FormId(p << 24 | k))) {
            assert_eq!(read.get(&id), table.get(&id), "{id:?}");
        }
        assert_eq!(read.iter().map(|(k, v)| (*k, *v)).collect::<HashMap<_, _>>(), table);
        assert_eq!(fnv_snap::from_slice::<HashMap<FormId, Sig>>(&fnv_snap::to_vec(&read)).unwrap(), table, "written as the table is");
        let again: SigMap = fnv_snap::from_slice(&bytes).unwrap();
        assert!(Arc::ptr_eq(&read.packed, &again.packed), "one for both");
        // One told later goes before what was read, and is there once.
        let mut more = again.clone();
        let (known, new) = (*table.keys().next().unwrap(), FormId(0x0700_0001));
        more.insert(known, *b"CELL");
        more.insert(new, *b"DOOR");
        assert_eq!((more.get(&known), more.get(&new), more.len()), (Some(b"CELL"), Some(b"DOOR"), table.len() + 1));
        assert_eq!(again.get(&known), table.get(&known));
        let none = SigMap::default();
        assert!(none.is_empty() && none.get(&known).is_none() && none.iter().next().is_none());
        // A form said twice keeps the last.
        let twice: SigMap = fnv_snap::from_slice(&fnv_snap::to_vec(&vec![(known, *b"CELL"), (new, *b"DOOR"), (known, *b"MISC")])).unwrap();
        assert_eq!((twice.get(&known), twice.len()), (Some(b"MISC"), 2));
    }
}
