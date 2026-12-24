//! Strict reader for the FB80 subset emitted by apsis-codegen.
//! Addresses are simulated guest addresses, never host pointers.
use crate::{name_ok, Result};
use std::collections::BTreeMap;

pub const BASE: u64 = 0x10000;
pub const LE_START: u64 = 0x8000;
pub const MAX: usize = 4 << 20;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Abi {
    Batch31,
    Os31,
    Batch64,
    Os64,
    Xplink64,
}
impl Abi {
    pub fn batch(self) -> bool {
        matches!(self, Self::Batch31 | Self::Batch64)
    }
    pub fn bits(self) -> u8 {
        if matches!(self, Self::Os31 | Self::Batch31) {
            31
        } else {
            64
        }
    }
}
#[derive(Clone, Debug)]
pub struct Module {
    pub name: String,
    pub abi: Abi,
    pub entry: usize,
    pub(crate) text: Vec<u8>,
    pub(crate) le_table: Vec<u8>,
}
fn u32at(buf: &[u8], i: usize) -> usize {
    u32::from_be_bytes(buf[i..i + 4].try_into().unwrap()) as usize
}
fn half(buf: &[u8], i: usize) -> usize {
    u16::from_be_bytes([buf[i], buf[i + 1]]) as usize
}
fn decode(bytes: &[u8]) -> Result<String> {
    bytes
        .iter()
        .map(|&b| {
            Ok(match b {
                0xc1..=0xc9 => b'A' + (b - 0xc1),
                0xd1..=0xd9 => b'J' + (b - 0xd1),
                0xe2..=0xe9 => b'S' + (b - 0xe2),
                0xf0..=0xf9 => b'0' + (b - 0xf0),
                0x81..=0x89 => b'a' + (b - 0x81),
                0x91..=0x99 => b'j' + (b - 0x91),
                0xa2..=0xa9 => b's' + (b - 0xa2),
                0x6d => b'_',
                0x7c => b'@',
                0x4b => b'.',
                0x50 => b'&',
                _ => return Err(format!("unsupported IBM-1047 name byte {b:02x}")),
            } as char)
        })
        .collect()
}

#[derive(Debug)]
struct Symbol {
    kind: u8,
    parent: usize,
    name: String,
    raw: [u8; 80],
}
impl Module {
    pub fn code(&self) -> &[u8] {
        &self.text
    }
    pub fn map(&self) -> String {
        let mut s = format!(
            "{} AMODE {} {:?} ENTRY {:#x} TEXT {} bytes",
            self.name,
            self.abi.bits(),
            self.abi,
            BASE + self.entry as u64,
            self.text.len()
        );
        if self.abi == Abi::Xplink64 {
            s.push_str(" CELQSTRT=0x8000 (simulated) RLD=4")
        }
        s
    }
    pub fn bind(input: &[u8]) -> Result<Self> {
        if input.len() > MAX || input.len() < 480 || !input.len().is_multiple_of(80) {
            return Err("expected a bounded binary FB80 GOFF deck".into());
        }
        let cards: Vec<_> = input.chunks_exact(80).collect();
        if cards[0][1] != 0xf0
            || cards.last().unwrap()[1] != 0x40
            || cards.iter().any(|c| c[0] != 3 || c[2] != 0)
        {
            return Err("invalid GOFF HDR, END or record prefix".into());
        }
        let mut symbols = BTreeMap::new();
        let mut data: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
        let mut relocs = vec![];
        let mut i = 1;
        while i < cards.len() - 1 {
            let c = cards[i];
            let id = u32at(c, 4);
            match c[1] {
                0 | 1 if data.is_empty() => {
                    let n = half(c, 70);
                    if id == 0
                        || symbols.len() >= 32
                        || !(1..=85).contains(&n)
                        || (n > 8) != (c[1] == 1)
                    {
                        return Err("invalid ESD identity or name length".into());
                    }
                    let mut name = c[72..].to_vec();
                    if n > 8 {
                        i += 1;
                        if cards[i][1] != 2 {
                            return Err("missing ESD continuation".into());
                        }
                        name.extend(&cards[i][3..])
                    }
                    let sym = Symbol {
                        kind: c[3],
                        parent: u32at(c, 8),
                        name: decode(&name[..n])?,
                        raw: c.try_into().unwrap(),
                    };
                    if symbols.insert(id, sym).is_some() {
                        return Err(format!("duplicate ESDID {id}"));
                    }
                }
                0x10 if relocs.is_empty() => {
                    let n = half(c, 22);
                    if !symbols.contains_key(&id) || !(1..=56).contains(&n) || c[3] != 0 {
                        return Err("invalid TXT".into());
                    }
                    let target = data.entry(id).or_default();
                    if u32at(c, 12) != target.len() {
                        return Err(format!("gap or overlap in TXT card {i}"));
                    }
                    target.extend(&c[24..24 + n]);
                }
                0x20 if half(c, 4) == 40 && relocs.len() < 4 => {
                    for pos in [6, 26] {
                        let item = &c[pos..pos + 20];
                        if item[0] != 0
                            || item[1] != 0
                            || !matches!(item[2], 0 | 2)
                            || item[3] != 0
                            || item[5..8] != [0; 3]
                        {
                            return Err("unsupported RLD encoding".into());
                        }
                        relocs.push((
                            u32at(item, 8),
                            u32at(item, 12),
                            u32at(item, 16),
                            item[4],
                            item[2] == 2,
                        ));
                    }
                }
                _ => return Err(format!("unsupported GOFF card {i} type {:02x}", c[1])),
            }
            i += 1;
        }
        let sym = |id: usize, kind: u8, parent: usize| {
            symbols
                .get(&id)
                .filter(|s| s.kind == kind && s.parent == parent)
                .ok_or_else(|| format!("bad or missing ESDID {id}"))
        };
        let section = sym(1, 0, 0)?;
        let ed = sym(2, 1, 1)?;
        let xp = ed.name == "C_CODE64";
        if !xp && ed.name != "B_TEXT" {
            return Err("unknown code class".into());
        }
        let ld = sym(if xp { 7 } else { 3 }, 2, 2)?;
        if !name_ok(&ld.name) || section.name != ld.name || symbols.len() != if xp { 9 } else { 3 }
        {
            return Err("ambiguous section or entry".into());
        }
        let entry = u32at(&ld.raw, 16);
        let mut text = data.remove(&2).ok_or("no code")?;
        if text.len() != u32at(&ed.raw, 24)
            || entry >= text.len()
            || text.len() % 2 != 0
            || ld.raw[63] != 2
            || ld.raw[65] != if xp { 4 } else { 3 }
            || ed.raw[61] != if xp { 4 } else { 3 }
            || cards[0][55] != u8::from(xp)
        {
            return Err("invalid code length or entry".into());
        }
        let abi = match (
            xp,
            ld.raw[60],
            ld.raw[66],
            section.raw[63],
            ed.raw[63],
            entry,
        ) {
            (false, 2, 0, 0x40, 2, 0) => Abi::Batch31,
            (false, 2, 0, 0x60, 10, 0) => Abi::Os31,
            (false, 4, 0, 0x40, 2, 0) => Abi::Batch64,
            (false, 4, 0, 0x60, 10, 0) => Abi::Os64,
            (true, 4, 32, 0x60, 8, 16) => Abi::Xplink64,
            _ => return Err("unsupported GOFF linkage attributes".into()),
        };
        let mut le_table = vec![];
        if xp {
            for (id, kind, parent, name) in [
                (3, 1, 1, "C_@@QPPA2"),
                (4, 3, 3, ".&ppa2"),
                (5, 2, 2, ".BASE"),
                (6, 4, 1, "CELQSTRT"),
                (8, 1, 1, "C_WSA64"),
                (9, 3, 8, ".WSA"),
            ] {
                if sym(id, kind, parent)?.name != name {
                    return Err(format!("unresolved symbol {name}"));
                }
            }
            let ppa2 = check_ppa(&text, &ld.name)?;
            le_table = data.remove(&4).ok_or("missing LE table")?;
            if u32at(&text, ppa2 + 4) as i32 != -(ppa2 as i32)
                || le_table != (ppa2 as u64).to_be_bytes()
                || relocs
                    != [
                        (6, 2, ppa2 + 4, 4, false),
                        (5, 2, ppa2 + 4, 4, true),
                        (5, 4, 0, 8, false),
                        (6, 4, 0, 8, true),
                    ]
            {
                return Err("invalid XPLINK relocation pairs".into());
            }
            // Apply the signed CELQSTRT - PPA2 and PPA2 - CELQSTRT fixups.
            let delta = BASE + ppa2 as u64 - LE_START;
            text[ppa2 + 4..ppa2 + 8].copy_from_slice(&(-(delta as i32)).to_be_bytes());
            le_table.copy_from_slice(&delta.to_be_bytes());
        } else if !relocs.is_empty() {
            return Err("unexpected OS-linkage RLD".into());
        }
        if !data.is_empty() {
            return Err("unbound TXT class".into());
        }
        Ok(Self {
            name: ld.name.clone(),
            abi,
            entry,
            text,
            le_table,
        })
    }

    /// The portable load member is private to zlab. It is not a PDSE program object.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = b"ZLAB01".to_vec();
        out.extend([self.abi as u8, self.name.len() as u8]);
        out.extend((self.text.len() as u32).to_be_bytes());
        out.extend(self.name.as_bytes());
        out.extend(&self.text);
        out.extend(&self.le_table);
        out
    }
    pub fn load(raw: &[u8]) -> Result<Self> {
        if !raw.starts_with(b"ZLAB01") {
            return Self::bind(raw);
        }
        if raw.len() < 12 || raw.len() > MAX {
            return Err("invalid member length".into());
        }
        let abi = match raw[6] {
            0 => Abi::Batch31,
            1 => Abi::Os31,
            2 => Abi::Batch64,
            3 => Abi::Os64,
            4 => Abi::Xplink64,
            _ => return Err("unknown member ABI".into()),
        };
        let start = 12 + raw[7] as usize;
        let size = u32at(raw, 8);
        let xp = abi == Abi::Xplink64;
        if size == 0
            || size > MAX
            || !size.is_multiple_of(2)
            || start + size + if xp { 8 } else { 0 } != raw.len()
        {
            return Err("invalid member bounds".into());
        }
        let name = std::str::from_utf8(&raw[12..start])
            .map_err(|_| "invalid member name")?
            .to_owned();
        if !name_ok(&name) {
            return Err("invalid member name".into());
        }
        let text = raw[start..start + size].to_vec();
        let le_table = raw[start + size..].to_vec();
        if xp {
            let ppa2 = check_ppa(&text, &name)?;
            let d = BASE + ppa2 as u64 - LE_START;
            if u32at(&text, ppa2 + 4) as i32 != -(d as i32) || le_table != d.to_be_bytes() {
                return Err("invalid LE table".into());
            }
        }
        Ok(Self {
            name,
            abi,
            entry: if xp { 16 } else { 0 },
            text,
            le_table,
        })
    }
}
fn check_ppa(text: &[u8], name: &str) -> Result<usize> {
    if text.len() < 32
        || !text.starts_with(&[0, 195, 0, 197, 0, 197, 0, 241])
        || u32at(text, 12) != 8
    {
        return Err("invalid XPLINK entry marker".into());
    }
    let a = u32at(text, 8);
    if a < 18
        || a > text.len() - 32
        || text[a..a + 2] != [2, 206]
        || text[a + 8..a + 14] != [0x80, 0x80, 0, 0x81, 0, 2]
        || u32at(text, a + 14) != a
        || half(text, a + 18) != name.len()
        || decode(&text[a + 20..a + 20 + name.len()])? != name
    {
        return Err("invalid PPA1".into());
    }
    let b = u32at(text, a + 4);
    if b != (20 + name.len()).next_multiple_of(4) + 4
        || a + b + 46 != text.len()
        || u32at(text, a + b - 4) as i32 != -(a as i32)
        || text[a + b..a + b + 4] != [3, 0, 34, 4]
    {
        return Err("invalid PPA2".into());
    }
    Ok(a + b)
}
