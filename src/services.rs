//! In-memory service models for the APSQUOTE and APSPOST host examples.
use crate::{Call, Module, Result};
use std::collections::BTreeMap;

const MAX: i64 = 99_999_999_999;
fn digits(bytes: &[u8]) -> Option<i64> {
    bytes.iter().try_fold(0, |v, &b| {
        (0xf0..=0xf9)
            .contains(&b)
            .then_some(v * 10 + i64::from(b & 15))
    })
}
/// Fixed 11-byte records. The leading DISPLAY key is also the primary index.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Ksds(BTreeMap<u32, i64>);
impl Ksds {
    pub fn from_records(bytes: &[u8]) -> Result<Self> {
        if !bytes.len().is_multiple_of(11) {
            return Err("partial KSDS record".into());
        }
        let mut file = Self::default();
        for row in bytes.as_chunks::<11>().0 {
            let id = digits(&row[..5]).ok_or("invalid account key")? as u32;
            let mut value = 0;
            for k in 0..11 {
                let b = row[5 + k / 2];
                let digit = if k % 2 == 0 { b >> 4 } else { b & 15 };
                if digit > 9 {
                    return Err("invalid COMP-3 digit".into());
                }
                value = value * 10 + i64::from(digit);
            }
            match row[10] & 15 {
                12 | 15 => {}
                13 => value = -value,
                _ => return Err("invalid COMP-3 sign".into()),
            }
            file.insert(id, value)?;
        }
        Ok(file)
    }
    pub fn records(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, v) in &self.0 {
            out.extend(format!("{id:05}").bytes().map(|b| b + 0xc0));
            let mut n = v.abs();
            let mut packed = if *v < 0 { 13u64 } else { 12u64 };
            for k in 1..=11 {
                packed |= ((n % 10) as u64) << (4 * k);
                n /= 10;
            }
            out.extend(&packed.to_be_bytes()[2..]);
        }
        out
    }
    pub fn insert(&mut self, id: u32, v: i64) -> Result<()> {
        if id > 99999 || !(-MAX..=MAX).contains(&v) {
            return Err("record outside PIC bounds".into());
        }
        if self.0.contains_key(&id) {
            return Err("duplicate KSDS key".into());
        }
        self.0.insert(id, v);
        Ok(())
    }
    pub fn read(&self, id: u32) -> Option<i64> {
        self.0.get(&id).copied()
    }
    pub fn rewrite(&mut self, id: u32, v: i64) -> Result<()> {
        if !(-MAX..=MAX).contains(&v) {
            return Err("COMP-3 overflow".into());
        }
        *self.0.get_mut(&id).ok_or("record not found")? = v;
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Posting {
    pub account: u32,
    pub debit: i64,
    pub fee: i64,
    pub closing: i64,
}
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Db2 {
    pub accounts: BTreeMap<u32, i64>,
    pub postings: BTreeMap<i64, Posting>,
}
impl Db2 {
    pub fn select(&self, id: u32) -> std::result::Result<i64, i32> {
        self.accounts.get(&id).copied().ok_or(100)
    }
    pub fn insert(&mut self, key: i64, row: Posting) -> i32 {
        if self.postings.contains_key(&key) {
            return -803;
        }
        self.postings.insert(key, row);
        0
    }
    pub fn update(&mut self, id: u32, old: i64, new: i64) -> i32 {
        if self.select(id) != Ok(old) {
            return 100;
        }
        self.accounts.insert(id, new);
        0
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub vsam: Ksds,
    pub db: Db2,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    Rewrite,
    Syncpoint,
}
#[derive(Debug)]
pub struct Reply {
    pub status: i32,
    pub closing: i64,
    pub trace: Vec<String>,
}
impl Region {
    pub fn seed() -> Self {
        let mut r = Self::default();
        r.vsam.insert(42, 50000).unwrap();
        r.db.accounts.insert(42, 50000);
        r
    }
    /// Exact-length DFHCOMMAREA, EBCDIC DISPLAY input and big-endian COMP-5 output.
    pub fn link(
        &mut self,
        m: &Module,
        program: &str,
        area: &mut [u8],
        fault: Fault,
    ) -> Result<Reply> {
        let off = match program {
            "APSPOST" => 16,
            "APSQUOTE" => 0,
            _ => return Err("CICS PGMIDERR".into()),
        };
        if area.len() != off + 35 {
            return Err("CICS LENGERR".into());
        }
        let mut trace = vec![format!("CICS LINK {program} EIBCALEN={}", area.len())];
        let mut staged = self.clone();
        let res = staged.apply(m, &area[..off + 23], fault, &mut trace);
        let (status, closing) = match res {
            Ok(v) => {
                if off != 0 {
                    trace.push("CICS SYNCPOINT COMMIT".into());
                    *self = staged
                }
                (0, v)
            }
            Err(status) => {
                if off != 0 && status != 12 {
                    trace.push("CICS SYNCPOINT ROLLBACK".into())
                }
                (status, 0)
            }
        };
        area[off + 23..off + 27].copy_from_slice(&status.to_be_bytes());
        area[off + 27..].copy_from_slice(&closing.to_be_bytes());
        Ok(Reply {
            status,
            closing,
            trace,
        })
    }
    fn apply(
        &mut self,
        m: &Module,
        input: &[u8],
        fault: Fault,
        trace: &mut Vec<String>,
    ) -> std::result::Result<i64, i32> {
        let (key, fields) = input.split_at(input.len() - 23);
        let post = !key.is_empty();
        let request = digits(key).ok_or(12)?;
        let id = digits(&fields[..5]).ok_or(12)? as u32;
        let debit = digits(&fields[5..16]).ok_or(12)?;
        let fee = digits(&fields[16..]).ok_or(12)?;
        if post && (request == 0 || debit == 0) {
            return Err(12);
        }
        trace.push(format!(
            "VSAM READ{} APSACCT KEY={id:05}",
            if post { " UPDATE" } else { "" }
        ));
        let open = self.vsam.read(id).ok_or(8)?;
        let expected = open - debit - fee;
        if post && expected < 0 {
            trace.push("Insufficient funds".into());
            return Err(28);
        }
        if !post {
            let mirror = self.db.select(id);
            trace.push(format!("Db2 SELECT SQLCODE={}", mirror.err().unwrap_or(0)));
            if mirror.map_err(|_| 16)? != open {
                return Err(4);
            }
            if debit > 0 && expected < -MAX {
                return Err(12);
            }
        }
        let call = m.call(&Call::new(&[open, debit, fee])).map_err(|e| {
            trace.push(e);
            20
        })?;
        trace.push(format!(
            "CALL {} RC={:04} STEPS={}",
            m.name, call.rc, call.steps
        ));
        let closing = call.result.ok_or(20)?;
        if !post {
            return Ok(closing);
        }
        if closing != expected {
            return Err(20);
        }
        let code = self.db.insert(
            request,
            Posting {
                account: id,
                debit,
                fee,
                closing,
            },
        );
        trace.push(format!("Db2 INSERT APSIS.POSTINGS SQLCODE={code}"));
        if code != 0 {
            return Err(if code == -803 { 24 } else { 16 });
        }
        let code = self.db.update(id, open, closing);
        trace.push(format!("Db2 UPDATE APSIS.ACCOUNTS SQLCODE={code}"));
        if code != 0 {
            return Err(if code == 100 { 4 } else { 16 });
        }
        trace.push("VSAM REWRITE APSACCT".into());
        if fault == Fault::Rewrite {
            return Err(8);
        }
        self.vsam.rewrite(id, closing).map_err(|_| 8)?;
        if fault == Fault::Syncpoint {
            return Err(32);
        }
        Ok(closing)
    }
    pub fn payment(&mut self, m: &Module, debit: i64, scenario: &str) -> Result<Reply> {
        if !(0..=MAX).contains(&debit) {
            return Err("debit outside PIC 9(11)".into());
        }
        let mut area = vec![0; 51];
        let fields = format!("000000000000000100042{debit:011}0000050");
        for (dst, b) in area.iter_mut().zip(fields.bytes()) {
            *dst = b + 0xc0
        }
        let fault = match scenario {
            "post" | "quote" => Fault::None,
            "stale" => {
                self.db.accounts.insert(42, 49999);
                Fault::None
            }
            "duplicate" => {
                self.db.insert(
                    1,
                    Posting {
                        account: 42,
                        debit: 100,
                        fee: 50,
                        closing: 50000,
                    },
                );
                Fault::None
            }
            "rewrite" => Fault::Rewrite,
            "syncpoint" => Fault::Syncpoint,
            _ => return Err("unknown scenario".into()),
        };
        let mut reply = if scenario == "quote" {
            self.link(m, "APSQUOTE", &mut area[16..], fault)?
        } else {
            self.link(m, "APSPOST", &mut area, fault)?
        };
        reply.trace.push(format!(
            "STATUS={:04} CLOSING={} VSAM={} DB2={} POSTINGS={} (rappen)",
            reply.status,
            reply.closing,
            self.vsam.read(42).unwrap_or_default(),
            self.db.select(42).unwrap_or_default(),
            self.db.postings.len()
        ));
        Ok(reply)
    }
}
