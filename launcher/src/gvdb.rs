// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A reader for GVDB files, the hash table format of dconf's databases
//! (`~/.config/dconf/user`, `/etc/dconf/db/*`). A port of GLib's
//! `gvdb-reader.c` (the copy dconf builds against), for the dconf reader
//! (dconf.rs).
//!
//! The files are written by other programs, so every offset is checked
//! against the file before it is used, as in GLib. Values are GVariants
//! in normal form (gvariant.rs); a value in any other form reads as
//! missing. Naming the items of a table (`names`) has a cost limit, since
//! a corrupted file can chain its items so that the names grow with the
//! square of their number, and so does listing a directory, whose entries
//! may name one item many times. Lookups count their work (items scanned,
//! parents followed, bytes hashed, compared, listed and parsed;
//! [`Gvdb::work`]): a file
//! that puts all its items in one bucket or nests them thousands deep
//! makes every lookup slow, and past [`WORK_MAX`] a file's lookups find
//! nothing, so its reader can stop. A value counts by its bytes and by the
//! values inside it, of which it may hold far more than it has bytes; one
//! that holds more than `VALUE_MAX_NODES` reads as missing.

use std::cell::Cell;

use crate::gvariant::{self, Type, Value};

const HEADER: usize = 24;
const ITEM: usize = 24;
const ROOT_PARENT: u32 = u32::MAX;
/// Most bytes `names` builds for one table, and `list` for one list.
pub const NAMES_MAX_BYTES: usize = 16 << 20;
/// Most work (in [`Gvdb::work`]'s units) the lookups in one file may do;
/// an ordinary database needs a few per lookup.
pub const WORK_MAX: u64 = 10_000_000;
/// Bytes hashed or compared that count as one unit of work.
const BYTES_PER_WORK: u64 = 64;
/// Bytes of a value parsed that count as one unit of work (parsing costs
/// more than comparing; an ordinary value is a few dozen bytes).
const VALUE_BYTES_PER_WORK: u64 = 8;
/// Most values inside one value (`gvariant::from_data_within`), each of
/// which is one unit of work. An ordinary value has a few.
const VALUE_MAX_NODES: u64 = 1 << 20;

/// An open GVDB file.
pub struct Gvdb {
    data: Vec<u8>,
    /// The values' numbers are big-endian.
    values_be: bool,
    /// The work the lookups have done so far.
    work: Cell<u64>,
}

/// A hash table of a file: the root table or one nested in it (`.locks`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Table {
    bloom: usize,
    n_bloom: u32,
    buckets: usize,
    n_buckets: u32,
    items: usize,
    n_items: u32,
}

struct Item {
    hash: u32,
    parent: u32,
    key_start: u32,
    key_size: u16,
    typ: u8,
    start: u32,
    end: u32,
}

fn u32_at(d: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]])
}

/// GVDB's hash of a key (djb2 over signed chars).
pub fn hash(key: &[u8]) -> u32 {
    key.iter()
        .fold(5381u32, |h, &b| h.wrapping_mul(33).wrapping_add(b as i8 as i32 as u32))
}

impl Gvdb {
    /// `gvdb_table_new_from_bytes`: `None` unless the header is a GVDB
    /// header (in either byte order).
    pub fn new(data: Vec<u8>) -> Option<Gvdb> {
        if data.len() < HEADER || u32_at(&data, 8) != 0 {
            return None;
        }
        let swapped = match &data[..8] {
            b"GVariant" => false,
            b"raVGtnai" => true,
            _ => return None,
        };
        // the signature is compared in the host's byte order
        let values_be = swapped != cfg!(target_endian = "big");
        Some(Gvdb {
            data,
            values_be,
            work: Cell::new(0),
        })
    }

    /// The work the lookups in this file have done: items scanned,
    /// parents followed, and bytes hashed or compared (per 64).
    pub fn work(&self) -> u64 {
        self.work.get()
    }

    /// Count `n` units of work; `false` once the file is past
    /// [`WORK_MAX`].
    fn spend(&self, n: u64) -> bool {
        let w = self.work.get().saturating_add(n);
        self.work.set(w);
        w <= WORK_MAX
    }

    /// The root table.
    pub fn root(&self) -> Table {
        self.setup(u32_at(&self.data, 16), u32_at(&self.data, 20))
    }

    fn deref(&self, start: u32, end: u32, align: u32) -> Option<&[u8]> {
        if start > end || end as usize > self.data.len() || start & (align - 1) != 0 {
            return None;
        }
        Some(&self.data[start as usize..end as usize])
    }

    /// `gvdb_table_setup_root`: what does not fit stays empty.
    fn setup(&self, start: u32, end: u32) -> Table {
        let mut t = Table::default();
        let Some(h) = self.deref(start, end, 4) else { return t };
        if h.len() < 8 {
            return t;
        }
        let mut size = h.len() - 8;
        let n_bloom = u32_at(h, 0) & ((1 << 27) - 1);
        let n_buckets = u32_at(h, 4);
        let base = start as usize + 8;
        if n_bloom as usize * 4 > size {
            return t;
        }
        t.bloom = base;
        t.n_bloom = n_bloom;
        size -= n_bloom as usize * 4;
        if n_buckets as usize * 4 > size {
            return t;
        }
        t.buckets = base + n_bloom as usize * 4;
        t.n_buckets = n_buckets;
        size -= n_buckets as usize * 4;
        if size % ITEM != 0 {
            return t;
        }
        t.items = t.buckets + n_buckets as usize * 4;
        t.n_items = (size / ITEM) as u32;
        t
    }

    fn item(&self, t: &Table, i: u32) -> Item {
        let o = t.items + i as usize * ITEM;
        let d = &self.data;
        Item {
            hash: u32_at(d, o),
            parent: u32_at(d, o + 4),
            key_start: u32_at(d, o + 8),
            key_size: u16::from_le_bytes([d[o + 12], d[o + 13]]),
            typ: d[o + 14],
            start: u32_at(d, o + 16),
            end: u32_at(d, o + 20),
        }
    }

    fn key(&self, it: &Item) -> Option<&[u8]> {
        let start = it.key_start as usize;
        let end = start + it.key_size as usize;
        if end > self.data.len() || end > u32::MAX as usize {
            return None;
        }
        Some(&self.data[start..end])
    }

    /// `gvdb_table_check_name`: the item's key and its parents' make up
    /// `key`.
    fn check_name(&self, t: &Table, mut it: Item, key: &[u8]) -> bool {
        let mut len = key.len();
        loop {
            let Some(this) = self.key(&it) else { return false };
            if !self.spend(1 + this.len() as u64 / BYTES_PER_WORK) {
                return false;
            }
            if this.len() > len || &key[len - this.len()..len] != this {
                return false;
            }
            len -= this.len();
            if len == 0 && it.parent == ROOT_PARENT {
                return true;
            }
            if it.parent >= t.n_items || this.is_empty() {
                return false;
            }
            it = self.item(t, it.parent);
        }
    }

    fn bloom(&self, t: &Table, h: u32) -> bool {
        if t.n_bloom == 0 {
            return true;
        }
        let word = (h / 32) % t.n_bloom;
        // GLib's reader never sets the bloom shift: both bits are one
        let mask = 1u32 << (h & 31);
        u32_at(&self.data, t.bloom + word as usize * 4) & mask == mask
    }

    /// `gvdb_table_lookup`
    fn lookup(&self, t: &Table, key: &[u8], typ: u8) -> Option<Item> {
        if t.n_buckets == 0 || t.n_items == 0 {
            return None;
        }
        if !self.spend(1 + key.len() as u64 / BYTES_PER_WORK) {
            return None;
        }
        let h = hash(key);
        if !self.bloom(t, h) {
            return None;
        }
        let bucket = h % t.n_buckets;
        let mut itemno = u32_at(&self.data, t.buckets + bucket as usize * 4);
        let lastno = if bucket == t.n_buckets - 1 {
            t.n_items
        } else {
            u32_at(&self.data, t.buckets + (bucket as usize + 1) * 4).min(t.n_items)
        };
        while itemno < lastno {
            if !self.spend(1) {
                return None;
            }
            let it = self.item(t, itemno);
            if it.hash == h && it.typ == typ {
                let parent_ok = self.check_name(t, self.item(t, itemno), key);
                if parent_ok {
                    return Some(it);
                }
            }
            itemno += 1;
        }
        None
    }

    /// `gvdb_table_list`: the keys of the children of the list item `key`
    /// (an entry that is not a valid item reads as empty).
    pub fn list(&self, t: &Table, key: &[u8]) -> Option<Vec<Vec<u8>>> {
        let it = self.lookup(t, key, b'L')?;
        let l = self.deref(it.start, it.end, 4)?;
        if l.len() % 4 != 0 {
            return None;
        }
        // the entries may name one item with a long key many times: the
        // names count as work, and past NAMES_MAX_BYTES the list reads
        // as missing
        let mut bytes = 0usize;
        let mut out = Vec::with_capacity(l.len() / 4);
        for c in l.chunks(4) {
            let n = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let name = if n < t.n_items {
                self.key(&self.item(t, n)).unwrap_or_default()
            } else {
                &[]
            };
            bytes += name.len();
            if bytes > NAMES_MAX_BYTES || !self.spend(1 + name.len() as u64 / BYTES_PER_WORK) {
                return None;
            }
            out.push(name.to_vec());
        }
        Some(out)
    }

    /// `gvdb_table_has_value`
    pub fn has_value(&self, t: &Table, key: &[u8]) -> bool {
        self.lookup(t, key, b'v')
            .is_some_and(|it| self.deref(it.start, it.end, 8).is_some())
    }

    /// `gvdb_table_get_value`: the value stored at `key` (the content of
    /// the stored variant), with its type. `None` when it is missing or not
    /// in normal form.
    pub fn get_value(&self, t: &Table, key: &[u8]) -> Option<(Type, Value)> {
        let it = self.lookup(t, key, b'v')?;
        let d = self.deref(it.start, it.end, 8)?;
        // items may share their value bytes: the bytes parsed count as work
        if !self.spend(d.len() as u64 / VALUE_BYTES_PER_WORK) {
            return None;
        }
        let most = WORK_MAX.saturating_sub(self.work.get()).min(VALUE_MAX_NODES);
        let mut left = most;
        let value = gvariant::from_data_within(&Type::Variant, d, self.values_be, &mut left);
        self.spend(most - left);
        match value? {
            Value::Variant(ty, v) => Some((ty, *v)),
            _ => None,
        }
    }

    /// `gvdb_table_get_table`
    pub fn get_table(&self, t: &Table, key: &[u8]) -> Option<Table> {
        let it = self.lookup(t, key, b'H')?;
        Some(self.setup(it.start, it.end))
    }

    /// `gvdb_table_get_names`: the full names of the items whose parents
    /// lead to the root without a loop. `None` when they would take more
    /// than [`NAMES_MAX_BYTES`].
    pub fn names(&self, t: &Table) -> Option<Vec<Vec<u8>>> {
        #[derive(Clone)]
        enum S {
            Unknown,
            Busy,
            Done(Option<Vec<u8>>),
        }
        let n = t.n_items as usize;
        let mut state = vec![S::Unknown; n];
        let mut total = 0usize;
        for i in 0..n {
            // the chain of items whose names are not known yet
            let mut chain = Vec::new();
            let mut j = i;
            let mut base: Option<Vec<u8>> = loop {
                match &state[j] {
                    S::Done(v) => break v.clone(),
                    S::Busy => break None,
                    S::Unknown => {}
                }
                state[j] = S::Busy;
                chain.push(j);
                let p = self.item(t, j as u32).parent;
                if p == ROOT_PARENT {
                    break Some(Vec::new());
                }
                if p as usize >= n {
                    break None;
                }
                j = p as usize;
            };
            for &k in chain.iter().rev() {
                base = match base {
                    Some(mut b) => self.key(&self.item(t, k as u32)).map(|key| {
                        b.extend_from_slice(key);
                        b
                    }),
                    None => None,
                };
                if let Some(b) = &base {
                    total += b.len();
                    if total > NAMES_MAX_BYTES {
                        return None;
                    }
                }
                state[k] = S::Done(base.clone());
            }
        }
        Some(
            state
                .into_iter()
                .filter_map(|s| match s {
                    S::Done(v) => v,
                    _ => None,
                })
                .collect(),
        )
    }
}

/// Writing GVDB files in dconf's layout, for tests and fuzz seeds: one
/// bucket, no bloom filter, an item per directory and key with its parent
/// directory, and a nested `.locks` table.
pub mod writer {
    use super::*;
    use std::collections::BTreeMap;

    struct WItem {
        key: Vec<u8>,
        parent: u32,
        typ: u8,
        val: WVal,
    }

    enum WVal {
        Data(Vec<u8>),
        List(Vec<u32>),
        Table(Vec<WItem>),
    }

    fn align(out: &mut Vec<u8>, a: usize) {
        while out.len() % a != 0 {
            out.push(0);
        }
    }

    fn full_name(items: &[WItem], mut i: usize) -> Vec<u8> {
        let mut parts = Vec::new();
        loop {
            parts.push(items[i].key.clone());
            if items[i].parent == ROOT_PARENT {
                break;
            }
            i = items[i].parent as usize;
        }
        parts.into_iter().rev().flatten().collect()
    }

    fn write_table(out: &mut Vec<u8>, items: &[WItem]) -> (u32, u32) {
        align(out, 4);
        let start = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let items_at = out.len();
        out.resize(items_at + items.len() * ITEM, 0);
        let end = out.len();
        for (i, it) in items.iter().enumerate() {
            let key_start = out.len() as u32;
            out.extend_from_slice(&it.key);
            let (vs, ve) = match &it.val {
                WVal::Data(d) => {
                    align(out, 8);
                    let s = out.len();
                    out.extend_from_slice(d);
                    (s as u32, out.len() as u32)
                }
                WVal::List(l) => {
                    align(out, 4);
                    let s = out.len();
                    for n in l {
                        out.extend_from_slice(&n.to_le_bytes());
                    }
                    (s as u32, out.len() as u32)
                }
                WVal::Table(t) => write_table(out, t),
            };
            let o = items_at + i * ITEM;
            let mut rec = Vec::with_capacity(ITEM);
            rec.extend_from_slice(&hash(&full_name(items, i)).to_le_bytes());
            rec.extend_from_slice(&it.parent.to_le_bytes());
            rec.extend_from_slice(&key_start.to_le_bytes());
            rec.extend_from_slice(&(it.key.len() as u16).to_le_bytes());
            rec.push(it.typ);
            rec.push(0);
            rec.extend_from_slice(&vs.to_le_bytes());
            rec.extend_from_slice(&ve.to_le_bytes());
            out[o..o + ITEM].copy_from_slice(&rec);
        }
        (start as u32, end as u32)
    }

    fn variant(ty: &Type, v: &Value) -> Vec<u8> {
        gvariant::serialise(&Type::Variant, &Value::Variant(ty.clone(), Box::new(v.clone())), false)
    }

    /// A dconf database with `values` (key path, type, value) and the
    /// `locks` (key paths).
    pub fn dconf_db(values: &[(&str, Type, Value)], locks: &[&str]) -> Vec<u8> {
        let mut items: Vec<WItem> = Vec::new();
        let mut index: BTreeMap<String, usize> = BTreeMap::new();
        let mut children: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
        fn dir(
            path: &str,
            items: &mut Vec<WItem>,
            index: &mut BTreeMap<String, usize>,
            children: &mut BTreeMap<usize, Vec<u32>>,
        ) -> usize {
            if let Some(&i) = index.get(path) {
                return i;
            }
            let (parent, key) = if path == "/" {
                (ROOT_PARENT, "/".to_string())
            } else {
                let trimmed = &path[..path.len() - 1];
                let cut = trimmed.rfind('/').unwrap_or(0) + 1;
                let p = dir(&path[..cut], items, index, children);
                (p as u32, path[cut..].to_string())
            };
            let i = items.len();
            items.push(WItem {
                key: key.into_bytes(),
                parent,
                typ: b'L',
                val: WVal::List(Vec::new()),
            });
            index.insert(path.to_string(), i);
            if parent != ROOT_PARENT {
                children.entry(parent as usize).or_default().push(i as u32);
            }
            i
        }
        dir("/", &mut items, &mut index, &mut children);
        for (path, ty, v) in values {
            let cut = path.rfind('/').unwrap_or(0) + 1;
            let p = dir(&path[..cut], &mut items, &mut index, &mut children);
            let i = items.len();
            items.push(WItem {
                key: path.as_bytes()[cut..].to_vec(),
                parent: p as u32,
                typ: b'v',
                val: WVal::Data(variant(ty, v)),
            });
            children.entry(p).or_default().push(i as u32);
        }
        for (p, c) in children {
            items[p].val = WVal::List(c);
        }
        if !locks.is_empty() {
            let empty = variant(&Type::Basic(b's'), &Value::Str(String::new()));
            let l = locks
                .iter()
                .map(|k| WItem {
                    key: k.as_bytes().to_vec(),
                    parent: ROOT_PARENT,
                    typ: b'v',
                    val: WVal::Data(empty.clone()),
                })
                .collect();
            items.push(WItem {
                key: b".locks".to_vec(),
                parent: ROOT_PARENT,
                typ: b'H',
                val: WVal::Table(l),
            });
        }
        let mut out = b"GVariant".to_vec();
        out.resize(HEADER, 0);
        let (s, e) = write_table(&mut out, &items);
        out[16..20].copy_from_slice(&s.to_le_bytes());
        out[20..24].copy_from_slice(&e.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> Value {
        Value::Str(x.into())
    }

    #[test]
    fn reads_what_the_writer_wrote() {
        let st = Type::Basic(b's');
        let data = writer::dconf_db(
            &[
                ("/org/example/app/name", st.clone(), s("a")),
                ("/org/example/app/sub/n", Type::Basic(b'u'), Value::Uint32(5)),
                ("/org/other/x", st.clone(), s("b")),
            ],
            &["/org/example/app/name"],
        );
        let db = Gvdb::new(data).unwrap();
        let root = db.root();
        assert_eq!(
            db.get_value(&root, b"/org/example/app/name"),
            Some((st.clone(), s("a")))
        );
        assert_eq!(
            db.get_value(&root, b"/org/example/app/sub/n"),
            Some((Type::Basic(b'u'), Value::Uint32(5)))
        );
        assert_eq!(db.get_value(&root, b"/org/example/app/nope"), None);
        // a dir is a list, not a value
        assert_eq!(db.get_value(&root, b"/org/example/app/"), None);
        let mut l = db.list(&root, b"/org/example/app/").unwrap();
        l.sort();
        assert_eq!(l, vec![b"name".to_vec(), b"sub/".to_vec()]);
        assert_eq!(db.list(&root, b"/").unwrap(), vec![b"org/".to_vec()]);
        let locks = db.get_table(&root, b".locks").unwrap();
        assert!(db.has_value(&locks, b"/org/example/app/name"));
        assert!(!db.has_value(&locks, b"/org/other/x"));
        assert_eq!(db.names(&locks).unwrap(), vec![b"/org/example/app/name".to_vec()]);
        let mut names = db.names(&root).unwrap();
        names.sort();
        assert!(names.contains(&b"/org/example/app/sub/n".to_vec()), "{:?}", names);
    }

    #[test]
    fn refuses_other_headers() {
        assert!(Gvdb::new(b"GVariant".to_vec()).is_none());
        let mut d = writer::dconf_db(&[], &[]);
        d[8] = 1; // version
        assert!(Gvdb::new(d).is_none());
        assert!(Gvdb::new(vec![0; 64]).is_none());
    }

    #[test]
    fn byteswapped_files_have_big_endian_values() {
        let mut d = writer::dconf_db(&[("/a/k", Type::Basic(b'u'), Value::Uint32(0x0102_0304))], &[]);
        d[..8].copy_from_slice(b"raVGtnai");
        let db = Gvdb::new(d).unwrap();
        assert_eq!(
            db.get_value(&db.root(), b"/a/k"),
            Some((Type::Basic(b'u'), Value::Uint32(0x0403_0201)))
        );
    }

    #[test]
    fn corrupt_tables_read_as_empty_or_missing() {
        let good = writer::dconf_db(&[("/a/k", Type::Basic(b's'), s("v"))], &["/a/k"]);
        // every single-byte change and every truncation: no panic
        for i in 0..good.len() {
            for b in [0u8, 1, 0x7f, 0xff] {
                let mut d = good.clone();
                d[i] = b;
                if let Some(db) = Gvdb::new(d) {
                    let r = db.root();
                    let _ = db.get_value(&r, b"/a/k");
                    let _ = db.list(&r, b"/");
                    let _ = db.list(&r, b"/a/");
                    let _ = db.names(&r);
                    if let Some(l) = db.get_table(&r, b".locks") {
                        let _ = db.has_value(&l, b"/a/k");
                        let _ = db.names(&l);
                    }
                }
            }
            if let Some(db) = Gvdb::new(good[..i].to_vec()) {
                let _ = db.get_value(&db.root(), b"/a/k");
            }
        }
    }

    /// Tuples take no bytes of their own: each element of this array is 124
    /// of them around an empty array and takes 2 bytes, its offset. The
    /// values inside count as work, and a value with too many is missing.
    #[test]
    fn values_inside_a_value_count_as_work() {
        let ty = Type::parse(&format!("a{}ay{}", "(".repeat(124), ")".repeat(124))).unwrap();
        let element = (0..124).fold(Value::Array(vec![]), |v, _| Value::Tuple(vec![v]));
        let read = |n: usize| {
            let v = Value::Array(vec![element.clone(); n]);
            let db = Gvdb::new(writer::dconf_db(&[("/a/k", ty.clone(), v)], &[])).unwrap();
            let found = db.get_value(&db.root(), b"/a/k").is_some();
            (found, db.work(), db.data.len())
        };
        let (found, work, file) = read(1000);
        assert!(found);
        assert!(file < 4000, "{} bytes", file);
        assert!(work > 125_000, "{} units of work", work);
        let (found, work, file) = read(9000);
        assert!(!found, "{} bytes", file);
        assert!((VALUE_MAX_NODES..VALUE_MAX_NODES + 10_000).contains(&work), "{}", work);
    }

    /// An array's element type can be as long as the array: its alignment
    /// and size are worked out once, not for every element.
    #[test]
    fn long_element_types_are_walked_once() {
        let ty = Type::parse(&format!("aa({})", "y".repeat(1 << 16))).unwrap();
        let v = Value::Array(vec![Value::Array(vec![]); 1 << 15]);
        let t = std::time::Instant::now();
        let db = Gvdb::new(writer::dconf_db(&[("/a/k", ty.clone(), v.clone())], &[])).unwrap();
        assert!(db.get_value(&db.root(), b"/a/k") == Some((ty, v)));
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "{:?}", t.elapsed());
    }

    #[test]
    fn names_skip_loops_and_bad_parents() {
        let mut d = writer::dconf_db(&[("/a/k", Type::Basic(b's'), s("v"))], &[]);
        let db = Gvdb::new(d.clone()).unwrap();
        let t = db.root();
        assert_eq!(db.names(&t).unwrap().len(), t.n_items as usize);
        // item 1 ("a/") made its own parent: it and its children lose their names
        let o = t.items + ITEM + 4;
        d[o..o + 4].copy_from_slice(&1u32.to_le_bytes());
        let db = Gvdb::new(d).unwrap();
        let names = db.names(&db.root()).unwrap();
        assert_eq!(names, vec![b"/".to_vec()]);
    }
}
