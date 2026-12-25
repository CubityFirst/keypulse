//! Counts by name packed into one run of bytes, which is how the days that are over are held: as maps
//! of strings, years of them took hundreds of megabytes.
//!
//! Each entry is a name and a value, in the order they're saved: alphabetically. A key's code is one
//! byte, any other name its length and text, and a count takes a byte for every 7 bits. Copying one
//! only copies a pointer. This is never written to a file: there they look as the maps do.

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use serde::de::{DeserializeSeed, Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::keyboard::{KEYS, OTHER};

/// A map from names to `V`: counts (`Packed<u64>`), or counts by another name (`Packed<Packed<u64>>`).
pub struct Packed<V>(Arc<[u8]>, PhantomData<V>);

/// What a [`Packed`] can hold.
pub trait Value: Sized {
    /// One read out of the bytes.
    type Read<'a>: Serialize;
    /// One that can still change.
    type Open: PartialEq;

    fn put(value: &Self::Open, to: &mut Vec<u8>);
    fn take<'a>(from: &mut &'a [u8]) -> Self::Read<'a>;
    fn open(value: Self::Read<'_>) -> Self::Open;
    /// Reads one from a file straight into the bytes.
    fn load<'de, D: Deserializer<'de>>(from: D, to: &mut Vec<u8>) -> Result<(), D::Error>;
}

impl Value for u64 {
    type Read<'a> = u64;
    type Open = u64;

    fn put(value: &u64, to: &mut Vec<u8>) {
        put_number(*value, to);
    }

    fn take(from: &mut &[u8]) -> u64 {
        take_number(from)
    }

    fn open(value: u64) -> u64 {
        value
    }

    fn load<'de, D: Deserializer<'de>>(from: D, to: &mut Vec<u8>) -> Result<(), D::Error> {
        u64::deserialize(from).map(|n| put_number(n, to))
    }
}

/// Inside another, its length comes first, so it can be skipped.
impl<V: Value> Value for Packed<V> {
    type Read<'a> = Entries<'a, V>;
    type Open = BTreeMap<String, V::Open>;

    fn put(value: &Self::Open, to: &mut Vec<u8>) {
        let start = to.len();
        put_entries::<V>(value, to);
        put_length(start, to);
    }

    fn take<'a>(from: &mut &'a [u8]) -> Entries<'a, V> {
        let len = take_number(from) as usize;
        Entries(take_bytes(len, from), PhantomData)
    }

    fn open(value: Entries<'_, V>) -> Self::Open {
        value.map(|(name, value)| (name.to_owned(), V::open(value))).collect()
    }

    fn load<'de, D: Deserializer<'de>>(from: D, to: &mut Vec<u8>) -> Result<(), D::Error> {
        let start = to.len();
        from.deserialize_map(LoadEntries::<V>(to, PhantomData))?;
        put_length(start, to);
        Ok(())
    }
}

impl<V: Value> Packed<V> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> Entries<'_, V> {
        Entries(&self.0, PhantomData)
    }

    pub fn get(&self, name: &str) -> Option<V::Read<'_>> {
        let mut rest = &self.0[..];
        while !rest.is_empty() {
            let (found, value) = (take_name(&mut rest) == name.as_bytes(), V::take(&mut rest));
            if found {
                return Some(value);
            }
        }
        None
    }

    /// Drops the names `keep` says no to.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let (mut kept, mut entries) = (Vec::new(), self.iter());
        let mut from = entries.0;
        while let Some((name, _)) = entries.next() {
            if keep(name) {
                kept.extend_from_slice(&from[..from.len() - entries.0.len()]);
            }
            from = entries.0;
        }
        if kept.len() < self.0.len() {
            self.0 = kept.into();
        }
    }

    /// Whether these are the same bytes in memory, not just the same counts.
    #[cfg(test)]
    pub fn is_shared_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The same counts in a map, to go on counting.
    pub fn open(&self) -> BTreeMap<String, V::Open> {
        <Self as Value>::open(self.iter())
    }
}

impl<V: Value> From<&BTreeMap<String, V::Open>> for Packed<V> {
    fn from(map: &BTreeMap<String, V::Open>) -> Self {
        let mut bytes = Vec::new();
        put_entries::<V>(map, &mut bytes);
        let packed = Self(bytes.into(), PhantomData);
        debug_assert!(packed.open() == *map, "packing changed something"); // in every test
        packed
    }
}

impl<V> Clone for Packed<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<V> Default for Packed<V> {
    fn default() -> Self {
        Self(Arc::default(), PhantomData)
    }
}

impl<V> std::fmt::Debug for Packed<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Packed({} bytes)", self.0.len())
    }
}

impl<V: Value> Serialize for Packed<V> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.iter().serialize(to)
    }
}

impl<'de, V: Value> Deserialize<'de> for Packed<V> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut bytes = Vec::new();
        from.deserialize_map(LoadEntries::<V>(&mut bytes, PhantomData))?;
        Ok(Self(bytes.into(), PhantomData))
    }
}

/// The names and values in a [`Packed`], alphabetically.
pub struct Entries<'a, V>(&'a [u8], PhantomData<V>);

impl<V> Clone for Entries<'_, V> {
    fn clone(&self) -> Self {
        Self(self.0, PhantomData)
    }
}

impl<'a, V: Value> Iterator for Entries<'a, V> {
    type Item = (&'a str, V::Read<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let name = std::str::from_utf8(take_name(&mut self.0)).expect("packed from a string");
        Some((name, V::take(&mut self.0)))
    }
}

impl<V: Value> Serialize for Entries<'_, V> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_map(self.clone())
    }
}

impl Entries<'_, u64> {
    /// All the counts together. Quicker than adding them up from the entries, as the names are skipped.
    pub fn total(mut self) -> u64 {
        let mut sum = 0;
        while !self.0.is_empty() {
            if let Some(len) = (take_number(&mut self.0) as usize).checked_sub(CODES) {
                take_bytes(len, &mut self.0);
            }
            sum += take_number(&mut self.0);
        }
        sum
    }
}

/// Reads a map's entries from a file onto the end of the bytes.
struct LoadEntries<'b, V>(&'b mut Vec<u8>, PhantomData<V>);

impl<'de, V: Value> Visitor<'de> for LoadEntries<'_, V> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a map")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let to = self.0;
        let start = to.len();
        let (mut last, mut sorted) = (None, true);
        loop {
            let at = to.len();
            if map.next_key_seed(LoadName(to))?.is_none() {
                break;
            }
            sorted &= last.is_none_or(|last| take_name(&mut &to[last..]) < take_name(&mut &to[at..]));
            last = Some(at);
            map.next_value_seed(LoadValue::<V>(to, PhantomData))?;
        }
        if !sorted {
            sort::<V>(start, to);
        }
        Ok(())
    }
}

struct LoadValue<'b, V>(&'b mut Vec<u8>, PhantomData<V>);

impl<'de, V: Value> DeserializeSeed<'de> for LoadValue<'_, V> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        V::load(from, self.0)
    }
}

struct LoadName<'b>(&'b mut Vec<u8>);

impl<'de> DeserializeSeed<'de> for LoadName<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        from.deserialize_str(self)
    }
}

impl Visitor<'_> for LoadName<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a name")
    }

    fn visit_str<E: Error>(self, name: &str) -> Result<(), E> {
        put_name(name, self.0);
        Ok(())
    }
}

/// Puts the entries from `start` on in order, for a file edited by hand. Of a name that's there
/// twice the last one counts, as in a map.
fn sort<V: Value>(start: usize, bytes: &mut Vec<u8>) {
    let unsorted = bytes.split_off(start);
    let (mut rest, mut entries) = (&unsorted[..], BTreeMap::new());
    while !rest.is_empty() {
        let from = rest;
        let name = take_name(&mut rest);
        V::take(&mut rest);
        entries.insert(name, &from[..from.len() - rest.len()]);
    }
    entries.values().for_each(|entry| bytes.extend_from_slice(entry));
}

fn put_entries<V: Value>(map: &BTreeMap<String, V::Open>, to: &mut Vec<u8>) {
    for (name, value) in map {
        put_name(name, to);
        V::put(value, to);
    }
}

/// How many key codes there are.
const CODES: usize = KEYS.len() + 1;

/// The key codes that are packed as a number: their place in this list, which is alphabetical.
fn codes() -> &'static [&'static str] {
    static CODES: OnceLock<Vec<&str>> = OnceLock::new();
    CODES.get_or_init(|| {
        let mut codes: Vec<_> = KEYS.iter().map(|key| key.code).chain([OTHER]).collect();
        codes.sort_unstable();
        codes
    })
}

/// A key's code as its number; for any other name the numbers after those say how long it is.
fn put_name(name: &str, to: &mut Vec<u8>) {
    match codes().binary_search(&name) {
        Ok(code) => put_number(code as u64, to),
        Err(_) => {
            put_number((CODES + name.len()) as u64, to);
            to.extend_from_slice(name.as_bytes());
        }
    }
}

fn take_name<'a>(from: &mut &'a [u8]) -> &'a [u8] {
    let n = take_number(from) as usize;
    match n.checked_sub(CODES) {
        Some(len) => take_bytes(len, from),
        None => codes()[n].as_bytes(),
    }
}

/// Puts how long everything from `start` on is in front of it.
fn put_length(start: usize, bytes: &mut Vec<u8>) {
    let end = bytes.len();
    put_number((end - start) as u64, bytes);
    let digits = bytes.len() - end;
    bytes[start..].rotate_right(digits);
}

fn take_bytes<'a>(len: usize, from: &mut &'a [u8]) -> &'a [u8] {
    let (bytes, rest) = from.split_at(len);
    *from = rest;
    bytes
}

/// 7 bits to a byte, the lowest first; the top bit says there are more.
fn put_number(mut n: u64, to: &mut Vec<u8>) {
    while n >= 0x80 {
        to.push(n as u8 | 0x80);
        n >>= 7;
    }
    to.push(n as u8);
}

#[inline]
fn take_number(from: &mut &[u8]) -> u64 {
    // Most take one byte or two. Not branching between those makes adding up a quarter faster.
    if let [a, b, ..] = **from
        && a & b < 0x80
    {
        let more = a >> 7;
        *from = &from[1 + usize::from(more)..];
        return u64::from(a & 0x7f) | u64::from(b * more) << 7;
    }
    let (mut n, mut shift) = (0, 0);
    loop {
        let byte = from[0];
        *from = &from[1..];
        n |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return n;
        }
        shift += 7;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Counts = BTreeMap<String, u64>;

    /// Names and counts of every awkward kind: known keys, unknown ones, empty, long, not English.
    fn awkward() -> Counts {
        let long = "x".repeat(20_000);
        let names = ["KeyA", "Other", "Zoom", "", "NotAKey", "code.exe", "a, \"b\"\\\n.exe", "программа.exe", "😀", &long];
        let counts = [0, 1, 127, 128, 16_383, 16_384, u64::from(u32::MAX) + 1, 1 << 63, u64::MAX, 7];
        names.iter().zip(counts).map(|(&name, n)| (name.to_owned(), n)).collect()
    }

    #[test]
    fn packs_and_saves_exactly_what_the_map_would() {
        let map = awkward();
        let packed = Packed::<u64>::from(&map);
        assert_eq!(packed.open(), map);
        assert!(map.iter().all(|(name, &n)| packed.get(name) == Some(n)));
        assert_eq!((packed.get("KeyB"), packed.get("code")), (None, None));
        let small: Counts = map.iter().map(|(name, n)| (name.clone(), n % 1000)).collect();
        assert_eq!(Packed::<u64>::from(&small).iter().total(), small.values().sum::<u64>());
        let json = serde_json::to_string(&map).unwrap();
        assert_eq!(serde_json::to_string(&packed).unwrap(), json);
        assert_eq!(serde_json::from_str::<Packed<u64>>(&json).unwrap().open(), map);

        // One in another, with empty ones among them.
        let nested: BTreeMap<String, Counts> = map.keys().enumerate().map(|(i, name)| (name.clone(), map.clone().into_iter().take(i).collect())).collect();
        let packed = Packed::<Packed<u64>>::from(&nested);
        assert_eq!(packed.open(), nested);
        assert_eq!(packed.get("code.exe").map(Iterator::collect::<Vec<_>>).unwrap().len(), nested["code.exe"].len());
        let json = serde_json::to_string(&nested).unwrap();
        assert_eq!(serde_json::to_string(&packed).unwrap(), json);
        assert_eq!(serde_json::from_str::<Packed<Packed<u64>>>(&json).unwrap().open(), nested);

        let empty = Packed::<u64>::default();
        assert!(empty.is_empty() && serde_json::to_string(&empty).unwrap() == "{}");
        assert!(serde_json::from_str::<Packed<u64>>("{}").unwrap().is_empty());
    }

    #[test]
    fn a_file_out_of_order_or_wrong_reads_as_a_map_does() {
        for json in [
            r#"{"KeyB":1,"KeyA":2,"zoo.exe":3,"KeyB":300,"\u0041pp":5}"#,
            r#"{"b.exe":{"KeyB":1,"KeyA":1},"a.exe":{"KeyZ":9,"KeyZ":8},"b.exe":{"New":1}}"#,
            r#"{"KeyA":-1}"#,
            r#"{"KeyA":1.5}"#,
            r#"{"KeyA":18446744073709551616}"#,
            r#"{"KeyA":null}"#,
            r#"[1]"#,
            r#"{"KeyA":1"#,
        ] {
            let (map, packed) = (serde_json::from_str::<Counts>(json), serde_json::from_str::<Packed<u64>>(json));
            assert_eq!(packed.ok().map(|p| p.open()), map.ok(), "{json}");
            let (map, packed) = (serde_json::from_str::<BTreeMap<String, Counts>>(json), serde_json::from_str::<Packed<Packed<u64>>>(json));
            assert_eq!(packed.ok().map(|p| p.open()), map.ok(), "{json}");
        }
    }

    #[test]
    fn a_name_that_is_dropped_leaves_nothing_behind() {
        let mut packed = Packed::<u64>::from(&awkward());
        let shown = packed.clone();
        packed.retain(|name| name != "gone.exe");
        assert!(packed.is_shared_with(&shown), "nothing to drop, nothing copied");
        packed.retain(|name| name != "code.exe" && name != "KeyA");
        let mut left = awkward();
        left.retain(|name, _| name != "code.exe" && name != "KeyA");
        assert_eq!(packed.open(), left);
        assert!(!packed.0.windows(8).any(|bytes| bytes == b"code.exe"));
        assert_eq!(shown.open(), awkward(), "a copy is on its own");
        packed.retain(|_| false);
        assert!(packed.is_empty());
    }

    #[test]
    fn a_key_and_a_usual_count_take_three_bytes() {
        let day: Counts = KEYS.iter().map(|key| (key.code.to_owned(), 400)).collect();
        assert_eq!(Packed::<u64>::from(&day).0.len(), 3 * day.len());
    }
}
