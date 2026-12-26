//! What a snapshot's types looked like when it was written, so that a later program still reads it.
//!
//! The format itself ([`crate`]) is only the values in a row. [`write()`] puts the [`Shapes`] of the types before
//! them: every struct's fields and every enum's variants, by name. [`Values`] compares them with its own. The same:
//! the values are read straight, at no cost. Not the same: the old values are turned into the new types' on their
//! way in, a piece at a time ([`Turn`]):
//!
//! * a field is found by its name, wherever it stands now; one that is gone is passed over;
//! * a field that is new says with `#[snap(new)]` that data without it is good, and has its `Default`, or
//!   `#[snap(new = <expression>)]` that value. Without the attribute the older snapshot is refused;
//! * variants are found by name; one that is gone is an error only where a value has it;
//! * a number may have become wider, a value an `Option` of it, a type a wrapper of one field around it or back.
//!
//! What a type is called and which module it is in do not matter.

use crate::{get_len, get_u64, put_len, put_u64, Error, Reader, Snap};
use std::collections::HashMap;
use std::io::Read;

/// How a value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Unit,
    U8,
    I8,
    Bool,
    /// An unsigned number of any width over a byte.
    Uint,
    Int,
    Char,
    F32,
    F64,
    U128,
    Text,
    /// One of the table.
    Type(usize),
}

const PLAIN: [(Shape, &str); 11] = [
    (Shape::Unit, "unit"), (Shape::U8, "u8"), (Shape::I8, "i8"), (Shape::Bool, "bool"), (Shape::Uint, "uint"), (Shape::Int, "int"),
    (Shape::Char, "char"), (Shape::F32, "f32"), (Shape::F64, "f64"), (Shape::U128, "u128"), (Shape::Text, "text"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub shape: Shape,
    /// The value of a snapshot from before the field, as it is written. Only in the program's own shapes.
    pub new: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A length, then so many.
    Many(Shape),
    /// 0, or 1 and the value.
    Maybe(Shape),
    Array(usize, Shape),
    Tuple(Vec<Shape>),
    Struct(Vec<Field>),
    Enum(Vec<(String, Vec<Field>)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    pub name: String,
    pub kind: Kind,
}

/// The types reached from one, each once.
#[derive(Clone, Debug, Default)]
pub struct Shapes {
    pub types: Vec<Type>,
    known: HashMap<String, usize>,
}

impl Shapes {
    pub fn of<T: Snap>() -> (Shapes, Shape) {
        let mut s = Shapes::default();
        let root = T::shape(&mut s);
        (s, root)
    }

    /// `T`'s place in the table; `kind` says what it is the first time it is met.
    pub fn named<T>(&mut self, kind: impl FnOnce(&mut Shapes) -> Kind) -> Shape {
        self.add(std::any::type_name::<T>().replace(' ', ""), kind)
    }

    fn add(&mut self, name: String, kind: impl FnOnce(&mut Shapes) -> Kind) -> Shape {
        if let Some(&k) = self.known.get(&name) {
            return Shape::Type(k);
        }
        let k = self.types.len();
        self.known.insert(name.clone(), k);
        // (Its place is taken before its fields are looked at: they may hold it again.)
        self.types.push(Type { name, kind: Kind::Tuple(Vec::new()) });
        let kind = kind(self);
        self.types[k].kind = kind;
        Shape::Type(k)
    }

    pub fn many<T: Snap>(&mut self) -> Shape {
        let of = T::shape(self);
        self.add(format!("many {}", word(of)), |_| Kind::Many(of))
    }

    /// Many of a key and its value.
    pub fn pairs<K: Snap, V: Snap>(&mut self) -> Shape {
        self.many::<(K, V)>()
    }

    pub fn maybe<T: Snap>(&mut self) -> Shape {
        let of = T::shape(self);
        self.add(format!("maybe {}", word(of)), |_| Kind::Maybe(of))
    }

    pub fn array<T: Snap>(&mut self, n: usize) -> Shape {
        let of = T::shape(self);
        self.add(format!("array {n} {}", word(of)), |_| Kind::Array(n, of))
    }

    pub fn tuple(&mut self, of: Vec<Shape>) -> Shape {
        self.add(format!("tuple {}", of.iter().map(|s| word(*s)).collect::<Vec<_>>().join(" ")), |_| Kind::Tuple(of))
    }

    /// `Ok` or `Err`.
    pub fn either(&mut self, ok: Shape, err: Shape) -> Shape {
        let one = |name: &str, shape| (name.to_string(), vec![Field { name: "0".into(), shape, new: None }]);
        self.add(format!("Result<{},{}>", word(ok), word(err)), |_| Kind::Enum(vec![one("Ok", ok), one("Err", err)]))
    }

    /// As text, a type a line: what stands before the values, and what a release keeps of itself.
    pub fn text(&self, root: Shape) -> String {
        let fields = |f: &[Field]| f.iter().map(|f| format!(" {}:{}", f.name, word(f.shape))).collect::<String>();
        let mut out = format!("root {}\n", word(root));
        for t in &self.types {
            out += &match &t.kind {
                Kind::Many(_) | Kind::Maybe(_) | Kind::Array(..) | Kind::Tuple(_) => t.name.clone(),
                Kind::Struct(f) => format!("struct {}{}", t.name, fields(f)),
                Kind::Enum(v) => format!("enum {}{}", t.name, v.iter().map(|(n, f)| format!(" |{n}{}", fields(f))).collect::<String>()),
            };
            out.push('\n');
        }
        out
    }

    pub fn parse(text: &str) -> Result<(Shapes, Shape), Error> {
        let bad = |l: &str| Error::new(format!("its types do not read: {}", l.chars().take(80).collect::<String>()));
        let mut lines = text.lines();
        let first = lines.next().unwrap_or_default();
        let root = first.strip_prefix("root ").and_then(shape_of).ok_or_else(|| bad(first))?;
        let mut types = Vec::new();
        for l in lines {
            types.push(type_of(l).ok_or_else(|| bad(l))?);
        }
        let n = types.len();
        let there = |s: &Shape| !matches!(s, Shape::Type(k) if *k >= n);
        let whole = types.iter().all(|t: &Type| match &t.kind {
            Kind::Many(s) | Kind::Maybe(s) | Kind::Array(_, s) => there(s),
            Kind::Tuple(s) => s.iter().all(there),
            Kind::Struct(f) => f.iter().all(|f| there(&f.shape)),
            Kind::Enum(v) => v.iter().flat_map(|v| &v.1).all(|f| there(&f.shape)),
        });
        if !whole || !there(&root) {
            return Err(Error::new("its types name one that is not there"));
        }
        Ok((Shapes { types, known: HashMap::new() }, root))
    }
}

fn word(s: Shape) -> String {
    match s {
        Shape::Type(k) => k.to_string(),
        s => PLAIN.iter().find(|p| p.0 == s).map_or("?", |p| p.1).to_string(),
    }
}

fn shape_of(w: &str) -> Option<Shape> {
    PLAIN.iter().find(|p| p.1 == w).map(|p| p.0).or_else(|| w.parse().ok().map(Shape::Type))
}

fn type_of(l: &str) -> Option<Type> {
    let field = |w: &str| {
        let (name, s) = w.split_once(':')?;
        Some(Field { name: name.to_string(), shape: shape_of(s)?, new: None })
    };
    let (what, rest) = l.split_once(' ').unwrap_or((l, ""));
    let mut words = rest.split(' ').filter(|w| !w.is_empty());
    let kind = match what {
        "many" => Kind::Many(shape_of(rest)?),
        "maybe" => Kind::Maybe(shape_of(rest)?),
        "array" => Kind::Array(words.next()?.parse().ok()?, shape_of(words.next()?)?),
        "tuple" => Kind::Tuple(words.map(shape_of).collect::<Option<_>>()?),
        "struct" => {
            let name = words.next()?.to_string();
            return Some(Type { name, kind: Kind::Struct(words.map(field).collect::<Option<_>>()?) });
        }
        "enum" => {
            let name = words.next()?.to_string();
            let mut variants: Vec<(String, Vec<Field>)> = Vec::new();
            for w in words {
                match w.strip_prefix('|') {
                    Some(v) => variants.push((v.to_string(), Vec::new())),
                    None => variants.last_mut()?.1.push(field(w)?),
                }
            }
            return Some(Type { name, kind: Kind::Enum(variants) });
        }
        _ => return None,
    };
    Some(Type { name: l.to_string(), kind })
}

/// Fields of an old struct or variant, and where each goes.
#[derive(Debug)]
struct Fields {
    /// For each old field, in the order written: what to do with it, and whether it goes on (else it is passed over).
    old: Vec<(usize, bool)>,
    /// What is written, in the new order.
    new: Vec<Goes>,
    /// The old ones that go on do so in the order they come: nothing has to be held back.
    straight: bool,
}

#[derive(Debug)]
enum Goes {
    Old(usize),
    Bytes(Vec<u8>),
}

#[derive(Debug)]
enum Do {
    /// Bytes, as they are.
    Copy(usize),
    /// One varint, as it is.
    Number,
    Text,
    ByteToUint,
    ByteToInt,
    F32ToF64,
    /// `Some` around it.
    Some(usize),
    Many(usize),
    Maybe(usize),
    Array(usize, usize),
    Tuple(Vec<usize>),
    Struct(Fields),
    /// By old variant: its new number and its fields, or the name of one that is gone.
    Enum(String, Vec<Result<(usize, Fields), String>>),
}

/// How values of older types become those of newer ones.
#[derive(Debug)]
pub struct Turn {
    all: Vec<Do>,
    root: usize,
}

struct Plan<'a> {
    old: &'a Shapes,
    new: &'a Shapes,
    all: Vec<Do>,
    /// (Old, new; new None: passed over.)
    known: HashMap<(Shape, Option<Shape>), usize>,
}

impl Turn {
    /// From the values of `old` to those of `new`, or why that cannot be.
    pub fn new(old: (&Shapes, Shape), new: (&Shapes, Shape)) -> Result<Turn, Error> {
        let mut p = Plan { old: old.0, new: new.0, all: Vec::new(), known: HashMap::new() };
        let root = p.step(old.1, Some(new.1), "")?;
        Ok(Turn { all: p.all, root })
    }

    /// Whether `T` reads snapshots written with the types of `text`.
    pub fn to<T: Snap>(text: &str) -> Result<Turn, Error> {
        let (old, new) = (Shapes::parse(text)?, Shapes::of::<T>());
        Turn::new((&old.0, old.1), (&new.0, new.1))
    }

    /// One value, whole in memory.
    pub fn slice(&self, b: &[u8]) -> Result<Vec<u8>, Error> {
        let mut out = Out { w: Vec::with_capacity(b.len()), mute: 0, held: 0, to: None };
        let mut r = Reader::new(b);
        self.run(self.root, &mut r, &mut out)?;
        if r.pos != b.len() {
            return Err(Error::new(format!("{} bytes left over", b.len() - r.pos)));
        }
        Ok(out.w)
    }

    fn run(&self, k: usize, r: &mut Reader, w: &mut Out) -> Result<(), Error> {
        match &self.all[k] {
            Do::Copy(n) => w.put(r.take(*n)?),
            Do::Number => w.number(get_u64(r)?),
            Do::Text => {
                let mut n = get_len(r)?;
                w.number(n as u64);
                // (A long one in pieces: it need not be held whole.)
                while n > 0 {
                    let part = n.min(PIECE);
                    w.put(r.take(part)?);
                    w.send()?;
                    n -= part;
                }
            }
            Do::ByteToUint => {
                let v = r.byte()?;
                w.number(u64::from(v));
            }
            Do::ByteToInt => {
                let v = i64::from(r.byte()? as i8);
                w.number(((v << 1) ^ (v >> 63)) as u64);
            }
            Do::F32ToF64 => {
                let v = f32::get(r)?;
                w.put(&f64::from(v).to_le_bytes());
            }
            Do::Some(of) => {
                w.put(&[1]);
                self.run(*of, r, w)?;
            }
            Do::Many(of) => {
                let n = get_len(r)?;
                w.number(n as u64);
                if let Do::Copy(size) = &self.all[*of] {
                    // Bytes and the like: no step for each.
                    let mut left = n.checked_mul(*size).ok_or_else(|| Error::new("length too large"))?;
                    while left > 0 {
                        let part = left.min(PIECE);
                        w.put(r.take(part)?);
                        w.send()?;
                        left -= part;
                    }
                } else {
                    for _ in 0..n {
                        self.run(*of, r, w)?;
                        w.send()?;
                    }
                }
            }
            Do::Maybe(of) => {
                let there = r.byte()?;
                w.put(&[there]);
                if there != 0 {
                    self.run(*of, r, w)?;
                }
            }
            Do::Array(n, of) => {
                for _ in 0..*n {
                    self.run(*of, r, w)?;
                }
            }
            Do::Tuple(of) => {
                for of in of {
                    self.run(*of, r, w)?;
                }
            }
            Do::Struct(f) => self.fields(f, r, w)?,
            Do::Enum(name, variants) => {
                let v = get_len(r)?;
                match variants.get(v) {
                    Some(Ok((k, f))) => {
                        w.number(*k as u64);
                        self.fields(f, r, w)?;
                    }
                    Some(Err(gone)) => return Err(Error::new(format!("{name}: {gone} is gone"))),
                    _ => return Err(Error::new(format!("{name}: no variant {v}"))),
                }
            }
        }
        Ok(())
    }

    fn fields(&self, f: &Fields, r: &mut Reader, w: &mut Out) -> Result<(), Error> {
        let pass = |of: usize, r: &mut Reader, w: &mut Out| {
            w.mute += 1;
            let done = self.run(of, r, w);
            w.mute -= 1;
            done
        };
        if f.straight {
            let mut next = 0;
            for n in &f.new {
                match n {
                    Goes::Bytes(b) => w.put(b),
                    Goes::Old(k) => {
                        for (of, _) in &f.old[next..*k] {
                            pass(*of, r, w)?;
                        }
                        self.run(f.old[*k].0, r, w)?;
                        next = k + 1;
                    }
                }
            }
            for (of, _) in &f.old[next..] {
                pass(*of, r, w)?;
            }
            return Ok(());
        }
        // Their order changed: all of them first, then each in its new place.
        let start = w.w.len();
        w.held += 1;
        let mut at = Vec::with_capacity(f.old.len());
        for (of, wanted) in &f.old {
            let from = w.w.len();
            if *wanted { self.run(*of, r, w)? } else { pass(*of, r, w)? }
            at.push(from..w.w.len());
        }
        w.held -= 1;
        let was = w.w.split_off(start);
        for n in &f.new {
            match n {
                Goes::Bytes(b) => w.put(b),
                Goes::Old(k) => w.put(&was[at[*k].start - start..at[*k].end - start]),
            }
        }
        Ok(())
    }
}

impl Plan<'_> {
    fn step(&mut self, old: Shape, new: Option<Shape>, at: &str) -> Result<usize, Error> {
        if let Some(&k) = self.known.get(&(old, new)) {
            return Ok(k);
        }
        let k = self.all.len();
        self.known.insert((old, new), k);
        self.all.push(Do::Copy(0));
        self.all[k] = self.make(old, new, at)?;
        Ok(k)
    }

    fn make(&mut self, old: Shape, new: Option<Shape>, at: &str) -> Result<Do, Error> {
        let (olds, news) = (self.old, self.new);
        let kind = |s: Shape| if let Shape::Type(k) = s { Some(&olds.types[k].kind) } else { None };
        let new_kind = new.and_then(|s| if let Shape::Type(k) = s { Some(&news.types[k].kind) } else { None });
        let not = || Error::new(format!("{at}: was {}, is {}", olds.call(old), new.map_or(String::new(), |n| news.call(n))));
        let same = |a: &Kind, b: &Kind| std::mem::discriminant(a) == std::mem::discriminant(b);
        let passed = new.is_none();
        match (kind(old), new_kind) {
            (Some(a), b) if passed || b.is_some_and(|b| same(a, b)) => {
                let lone = match (a, b) {
                    // One wrapper of one field for another.
                    (Kind::Struct(f), Some(Kind::Struct(g))) => f.len() == 1 && g.len() == 1 && f[0].name == "0" && g[0].name == "0",
                    _ => false,
                };
                if lone {
                    let (Kind::Struct(f), Some(Kind::Struct(g))) = (a, b) else { unreachable!() };
                    let of = self.step(f[0].shape, Some(g[0].shape), at)?;
                    return Ok(Do::Tuple(vec![of]));
                }
                match (a, b) {
                    (Kind::Many(a), b) => {
                        let b = if let Some(Kind::Many(b)) = b { Some(*b) } else { None };
                        Ok(Do::Many(self.step(*a, b, at)?))
                    }
                    (Kind::Maybe(a), b) => {
                        let b = if let Some(Kind::Maybe(b)) = b { Some(*b) } else { None };
                        Ok(Do::Maybe(self.step(*a, b, at)?))
                    }
                    (Kind::Array(n, a), b) => {
                        let b = match b {
                            Some(Kind::Array(m, b)) if m == n => Some(*b),
                            None => None,
                            _ => return Err(not()),
                        };
                        Ok(Do::Array(*n, self.step(*a, b, at)?))
                    }
                    (Kind::Tuple(a), b) => {
                        let b = match b {
                            Some(Kind::Tuple(b)) if a.len() == b.len() => Some(b),
                            None => None,
                            _ => return Err(not()),
                        };
                        Ok(Do::Tuple(a.iter().enumerate().map(|(i, s)| self.step(*s, b.map(|b| b[i]), at)).collect::<Result<_, _>>()?))
                    }
                    (Kind::Struct(a), b) => {
                        let b = if let Some(Kind::Struct(b)) = b { Some(b.as_slice()) } else { None };
                        Ok(Do::Struct(self.fields(a, b, &olds.call(old))?))
                    }
                    (Kind::Enum(a), b) => {
                        let b = if let Some(Kind::Enum(b)) = b { Some(b) } else { None };
                        let name = olds.call(old);
                        let mut all = Vec::new();
                        for (i, (v, f)) in a.iter().enumerate() {
                            let to = match b {
                                None => Some((i, None)),
                                Some(b) => b.iter().position(|(n, _)| n == v).map(|k| (k, Some(b[k].1.as_slice()))),
                            };
                            all.push(match to {
                                Some((k, g)) => Ok((k, self.fields(f, g, &format!("{name}::{v}"))?)),
                                None => Err(v.clone()),
                            });
                        }
                        Ok(Do::Enum(name, all))
                    }
                }
            }
            // A value that may be missing now, or that is in a wrapper of one field now, or was.
            (_, Some(Kind::Maybe(b))) => Ok(Do::Some(self.step(old, Some(*b), at)?)),
            (_, Some(Kind::Struct(b))) if b.len() == 1 && b[0].name == "0" => Ok(Do::Tuple(vec![self.step(old, Some(b[0].shape), at)?])),
            (Some(Kind::Struct(a)), _) if a.len() == 1 && a[0].name == "0" => Ok(Do::Tuple(vec![self.step(a[0].shape, new, at)?])),
            (Some(_), _) | (_, Some(_)) => Err(not()),
            (None, None) => Ok(match (old, new.unwrap_or(old)) {
                (Shape::U8 | Shape::Bool, Shape::Uint) => Do::ByteToUint,
                (Shape::I8, Shape::Int) => Do::ByteToInt,
                (Shape::F32, Shape::F64) => Do::F32ToF64,
                (Shape::Bool, Shape::U8) => Do::Copy(1),
                (a, b) if a != b => return Err(not()),
                (Shape::Unit, _) => Do::Copy(0),
                (Shape::U8 | Shape::I8 | Shape::Bool, _) => Do::Copy(1),
                (Shape::F32, _) => Do::Copy(4),
                (Shape::F64, _) => Do::Copy(8),
                (Shape::U128, _) => Do::Copy(16),
                (Shape::Uint | Shape::Int | Shape::Char, _) => Do::Number,
                (Shape::Text, _) => Do::Text,
                (Shape::Type(_), _) => unreachable!("has a kind"),
            }),
        }
    }

    fn fields(&mut self, a: &[Field], b: Option<&[Field]>, name: &str) -> Result<Fields, Error> {
        let mut new = Vec::new();
        for g in b.into_iter().flatten() {
            new.push(match (a.iter().position(|f| f.name == g.name), &g.new) {
                (Some(k), _) => Goes::Old(k),
                (None, Some(b)) => Goes::Bytes(b.clone()),
                (None, None) => return Err(Error::new(format!("{name} has no {} (say what older data has there: #[snap(new)])", g.name))),
            });
        }
        let mut old = Vec::new();
        for f in a {
            let to = b.and_then(|b| b.iter().find(|g| g.name == f.name)).map(|g| g.shape);
            old.push((self.step(f.shape, to, &format!("{name}.{}", f.name))?, to.is_some()));
        }
        let order: Vec<usize> = new.iter().filter_map(|n| if let Goes::Old(k) = n { Some(*k) } else { None }).collect();
        Ok(Fields { old, new, straight: order.is_sorted() })
    }
}

impl Shapes {
    fn call(&self, s: Shape) -> String {
        match s {
            Shape::Type(k) => self.types[k].name.clone(),
            s => word(s),
        }
    }
}

/// How much is turned before it is handed on.
const PIECE: usize = 64 * 1024;

/// What was turned.
struct Out {
    w: Vec<u8>,
    /// Over 0: what is read is passed over.
    mute: u32,
    /// Over 0: what is here is moved about yet.
    held: u32,
    to: Option<std::sync::mpsc::SyncSender<Result<Vec<u8>, String>>>,
}

impl Out {
    fn put(&mut self, b: &[u8]) {
        if self.mute == 0 {
            self.w.extend_from_slice(b);
        }
    }

    fn number(&mut self, v: u64) {
        if self.mute == 0 {
            put_u64(&mut self.w, v);
        }
    }

    fn send(&mut self) -> Result<(), Error> {
        if self.w.len() < PIECE || self.held > 0 {
            return Ok(());
        }
        self.flush()
    }

    fn flush(&mut self) -> Result<(), Error> {
        let Some(to) = &self.to else { return Ok(()) };
        let piece = std::mem::replace(&mut self.w, Vec::with_capacity(PIECE + PIECE / 4));
        to.send(Ok(piece)).map_err(|_| Error::new("nobody reads it any more"))
    }
}

/// The pieces as they come, as one stream.
struct Pieces {
    from: std::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
    piece: Vec<u8>,
    at: usize,
}

impl Read for Pieces {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.piece.len() {
            match self.from.recv() {
                Ok(Ok(p)) => (self.piece, self.at) = (p, 0),
                Ok(Err(e)) => return Err(std::io::Error::other(e)),
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.piece.len() - self.at);
        out[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Before the values: this, the length of the shapes' text, the text.
const HEAD: &[u8; 8] = b"NVSNAP1\n";
/// No program's types take more to say.
const LARGEST_TEXT: usize = 4 << 20;

/// `v` with its types before it.
pub fn write<T: Snap>(v: &T) -> Vec<u8> {
    let (shapes, root) = Shapes::of::<T>();
    let text = shapes.text(root);
    let mut w = HEAD.to_vec();
    put_len(&mut w, text.len());
    w.extend_from_slice(text.as_bytes());
    v.put(&mut w);
    w
}

/// A snapshot whose types were looked at and whose values are still to be read.
pub struct Values<R> {
    src: std::io::Chain<std::io::Cursor<Vec<u8>>, R>,
    turn: Option<Turn>,
}

impl<R: Read + Send> Values<R> {
    /// Looks at the types of what [`write()`] wrote, by this program or another version of it, and whether they become
    /// `T`'s. `before`: the types of the snapshots from before they said so themselves.
    pub fn open<T: Snap>(mut src: R, before: &str) -> Result<Values<R>, Error> {
        let said = |e: std::io::Error| Error::new(e.to_string());
        let mut head = [0u8; HEAD.len()];
        let mut n = 0;
        while n < head.len() {
            match src.read(&mut head[n..]).map_err(said)? {
                0 => break,
                got => n += got,
            }
        }
        let own = Shapes::of::<T>();
        let mut first = Vec::new();
        let theirs = if &head[..n] == HEAD {
            let mut len = 0usize;
            for shift in (0..28).step_by(7) {
                let mut b = [0u8; 1];
                src.read_exact(&mut b).map_err(said)?;
                len |= ((b[0] & 0x7f) as usize) << shift;
                if b[0] & 0x80 == 0 {
                    break;
                }
            }
            if len > LARGEST_TEXT {
                return Err(Error::new("its types are too long"));
            }
            let mut text = vec![0u8; len];
            src.read_exact(&mut text).map_err(said)?;
            String::from_utf8(text).map_err(|_| Error::new("bad UTF-8"))?
        } else {
            first.extend_from_slice(&head[..n]);
            before.replace('\r', "")
        };
        let turn = if theirs == own.0.text(own.1) {
            None
        } else {
            let old = Shapes::parse(&theirs)?;
            Some(Turn::new((&old.0, old.1), (&own.0, own.1))?)
        };
        Ok(Values { src: std::io::Cursor::new(first).chain(src), turn })
    }

    /// Whether they are another version's.
    pub fn turned(&self) -> bool {
        self.turn.is_some()
    }

    /// The values: all of the stream, as the `T` it was opened for.
    pub fn read<T: Snap>(self) -> Result<T, Error> {
        let Values { src, turn } = self;
        let Some(turn) = turn else { return crate::from_reader(src) };
        // On a thread of its own: the values are made while the next are turned, and only a few pieces lie between.
        let (to, from) = std::sync::mpsc::sync_channel(4);
        std::thread::scope(|s| {
            let work = move || {
                let mut out = Out { w: Vec::with_capacity(PIECE + PIECE / 4), mute: 0, held: 0, to: Some(to) };
                let mut r = Reader::stream(src);
                let done = turn.run(turn.root, &mut r, &mut out).and_then(|()| if r.at_end() { out.flush() } else { Err(Error::new(format!("bytes left over after {}", r.read()))) });
                if let (Err(e), Some(to)) = (done, &out.to) {
                    let _ = to.send(Err(e.0));
                }
            };
            std::thread::Builder::new().name("nv_snap_turn".into()).stack_size(512 * 1024).spawn_scoped(s, work).map_err(|e| Error::new(e.to_string()))?;
            crate::from_reader(Pieces { from, piece: Vec::new(), at: 0 })
        })
    }
}

/// [`Values::open`] and [`Values::read`]; second: whether they had to be turned.
pub fn read<T: Snap>(src: impl Read + Send, before: &str) -> Result<(T, bool), Error> {
    let v = Values::open::<T>(src, before)?;
    let turned = v.turned();
    Ok((v.read()?, turned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    mod was {
        use super::*;
        #[derive(Snap, Debug, PartialEq, Clone)]
        pub struct Gun {
            pub name: String,
            pub gone: Vec<(u8, String)>,
            pub shots: u16,
            pub kind: Kind,
            pub weight: f32,
            pub flag: bool,
            pub inside: Option<Box<Gun>>,
        }
        #[derive(Snap, Debug, PartialEq, Clone)]
        pub enum Kind {
            Plain,
            Laser { heat: u8, colour: (u8, u8, u8) },
            Lost(u32),
            Thrown(i8, Vec<u8>),
        }
        pub type All = (BTreeMap<u32, Gun>, Vec<u32>);
    }

    mod now {
        use super::*;
        #[derive(Snap, Debug, PartialEq, Clone, Copy)]
        pub struct Id(pub u32);
        #[derive(Snap, Debug, PartialEq, Clone)]
        pub struct Weapon {
            pub kind: Sort,
            #[snap(new = 1.0)]
            pub scale: f32,
            pub name: String,
            #[snap(new)]
            pub mods: Vec<String>,
            pub shots: Option<u32>,
            pub weight: f64,
            pub flag: u32,
            pub inside: Option<Box<Weapon>>,
        }
        #[derive(Snap, Debug, PartialEq, Clone)]
        pub enum Sort {
            Thrown(i32, Vec<u8>),
            New,
            Laser { #[snap(new = 7)] power: u32, colour: (u8, u8, u8), heat: u8 },
            Plain,
        }
        pub type All = (BTreeMap<Id, Weapon>, Vec<Id>);
        impl PartialOrd for Id { fn partial_cmp(&self, o: &Id) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } }
        impl Eq for Id {}
        impl Ord for Id { fn cmp(&self, o: &Id) -> std::cmp::Ordering { self.0.cmp(&o.0) } }
    }

    fn gun(k: u32) -> was::Gun {
        let kind = match k % 3 {
            0 => was::Kind::Plain,
            1 => was::Kind::Laser { heat: k as u8, colour: (1, 2, 200) },
            _ => was::Kind::Thrown(-3, vec![7; 300]),
        };
        let inside = (k % 5 == 0).then(|| Box::new(gun(k + 1)));
        was::Gun { name: format!("gun {k}"), gone: vec![(9, "x".into()); k as usize % 4], shots: k as u16, kind, weight: 1.5, flag: k % 2 == 0, inside }
    }

    fn weapon(k: u32) -> now::Weapon {
        let kind = match k % 3 {
            0 => now::Sort::Plain,
            1 => now::Sort::Laser { power: 7, heat: k as u8, colour: (1, 2, 200) },
            _ => now::Sort::Thrown(-3, vec![7; 300]),
        };
        let inside = (k % 5 == 0).then(|| Box::new(weapon(k + 1)));
        now::Weapon { kind, scale: 1.0, name: format!("gun {k}"), mods: Vec::new(), shots: Some(k), weight: 1.5, flag: u32::from(k % 2 == 0), inside }
    }

    fn old(n: u32) -> was::All {
        ((0..n).map(|k| (k, gun(k))).collect(), (0..n).collect())
    }

    fn new(n: u32) -> now::All {
        ((0..n).map(|k| (now::Id(k), weapon(k))).collect(), (0..n).map(now::Id).collect())
    }

    /// A stream that hands out little at a time.
    struct Trickle<'a>(&'a [u8]);
    impl Read for Trickle<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = out.len().min(11).min(self.0.len());
            out[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_later_program_reads_an_earlier_ones_values() {
        let all = write(&old(3000));
        assert!(all.len() > 4 * PIECE);
        assert_eq!(read::<now::All>(&all[..], "").unwrap(), (new(3000), true));
        assert_eq!(read::<now::All>(Trickle(&write(&old(40))), "").unwrap(), (new(40), true));
        // Its own go straight in.
        assert_eq!(read::<was::All>(&all[..], "").unwrap(), (old(3000), false));
        assert_eq!(read::<now::All>(&write(&new(9))[..], "").unwrap(), (new(9), false));
    }

    #[test]
    fn values_that_do_not_say_their_types_are_read_by_those_kept_of_them() {
        let (shapes, root) = Shapes::of::<was::All>();
        let kept = shapes.text(root);
        let bare = crate::to_vec(&old(50));
        assert_eq!(read::<now::All>(&bare[..], &kept).unwrap(), (new(50), true));
        assert_eq!(read::<was::All>(&bare[..], &kept.replace('\n', "\r\n")).unwrap(), (old(50), false));
        assert_eq!(Turn::to::<now::All>(&kept).unwrap().slice(&bare).unwrap(), crate::to_vec(&new(50)));
        // Shorter than the mark of the others.
        assert_eq!(read::<u32>(&crate::to_vec(&5u32)[..], "root uint\n").unwrap(), (5, false));
    }

    #[test]
    fn what_cannot_be_read_is_said_and_never_guessed() {
        #[derive(Snap, Debug)]
        #[allow(dead_code)]
        struct A { x: u32 }
        #[derive(Snap, Debug)]
        #[allow(dead_code)]
        struct B { x: u32, y: f32 }
        #[derive(Snap, Debug)]
        #[allow(dead_code)]
        struct C { x: String }
        let a = write(&A { x: 3 });
        let e = read::<B>(&a[..], "").unwrap_err().0;
        assert!(e.contains("has no y"), "{e}");
        let e = read::<C>(&a[..], "").unwrap_err().0;
        assert!(e.contains(".x: was uint, is text"), "{e}");
        // A variant that is gone, where a value has it.
        let mut lost = old(4);
        lost.0.get_mut(&2).unwrap().kind = was::Kind::Lost(1);
        let e = read::<now::All>(&write(&lost)[..], "").unwrap_err().0;
        assert!(e.contains("Lost is gone"), "{e}");
        // Cut short, or with something after it: at every place an error, never a hang.
        let all = write(&old(12));
        for end in (0..all.len()).step_by(37) {
            assert!(read::<now::All>(&all[..end], "root uint\n").is_err(), "{end}");
        }
        let mut more = all.clone();
        more.push(0);
        assert!(read::<now::All>(&more[..], "").is_err());
        assert!(read::<now::All>(&b"NVSNAP1\n\xff\xff\xff\x7f"[..], "").is_err());
    }

    #[test]
    fn the_types_read_back_from_their_text() {
        let (shapes, root) = Shapes::of::<now::All>();
        let text = shapes.text(root);
        let (back, r) = Shapes::parse(&text).unwrap();
        assert_eq!((back.text(r), r), (text.clone(), root));
        assert!(Shapes::parse("root 3\nmany u8\n").is_err() && Shapes::parse("").is_err() && Shapes::parse("root 0\nwhat 1\n").is_err());
        // The same types give the same text in every program.
        assert_eq!(Shapes::of::<now::All>().0.text(root), text);
    }
}
