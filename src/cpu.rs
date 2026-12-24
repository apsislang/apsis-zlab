//! Integer subset used by the Apsis emitter. No guest-to-host system calls.
use crate::{binder::BASE, Abi, Module, Result};
pub(crate) const RETURN: u64 = 0xa000;
pub(crate) const AREA: usize = 0x800000;
const SAVE: u64 = 0x4000;
const LIST: u64 = 0x4200;
pub const LIMIT: u64 = 2_000_000;
#[derive(Clone, Debug)]
pub struct Call {
    pub args: Vec<i64>,
    pub version: u32,
    pub null: bool,
    pub length: Option<u32>,
    pub limit: u64,
}
impl Default for Call {
    fn default() -> Self {
        Self {
            args: vec![],
            version: 1,
            null: false,
            length: None,
            limit: LIMIT,
        }
    }
}
impl Call {
    pub fn new(args: &[i64]) -> Self {
        Self {
            args: args.to_vec(),
            ..Self::default()
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub rc: u32,
    pub result: Option<i64>,
    pub steps: u64,
}

pub(crate) struct State {
    pub regs: [u64; 16],
    pub data: Vec<u8>,
    pub pc: u64,
    pub area: u64,
    cc: u8,
    low: [u8; 1024],
    code: Vec<u8>,
    batch: bool,
    bits: u8,
}
impl Module {
    /// Recover the group size from the compiler's L/CFI length guard.
    pub fn area_size(&self) -> Result<usize> {
        if self.abi.batch() {
            return Ok(0);
        }
        let prefix = &self.text[self.entry..self.text.len().min(self.entry + 80)];
        for part in prefix.windows(10).step_by(2) {
            if part[..6] == [0x58, 0, 0x10, 0, 0xc2, 0x0d] {
                let n = u32::from_be_bytes(part[6..10].try_into().unwrap()) as usize;
                if (64..=524288).contains(&n) && n.is_multiple_of(8) {
                    return Ok(n);
                }
            }
        }
        Err("missing or invalid area length guard".into())
    }
    pub fn call(&self, call: &Call) -> Result<Outcome> {
        let mut state = State::new(self, call, true)?;
        let saved = state.regs;
        for step in 1..=call.limit.min(LIMIT) {
            let pc = state.pc;
            state.step().map_err(|e| format!("{e} at {pc:#x}"))?;
            if state.pc == RETURN {
                let xp = self.abi == Abi::Xplink64;
                let start = if xp { 4 } else { 2 };
                if state.regs[start..14] != saved[start..14] {
                    return Err("nonvolatile register changed".into());
                }
                let rc = state.regs[if xp { 3 } else { 15 }] as u32;
                let result = if rc == 0 && !self.abi.batch() {
                    Some(state.read(state.area + 8, 8)? as i64)
                } else {
                    None
                };
                return Ok(Outcome {
                    rc,
                    result,
                    steps: step,
                });
            }
        }
        Err("instruction budget exceeded".into())
    }
}

impl State {
    pub fn new(m: &Module, call: &Call, high: bool) -> Result<Self> {
        let size = m.area_size()?;
        if (m.abi.batch()
            && (call.null || !call.args.is_empty() || call.length.is_some() || call.version != 1))
            || call.args.len() > size.saturating_sub(56) / 8
        {
            return Err("arguments do not fit parameter area".into());
        }
        let mut data = vec![0; size];
        if size != 0 {
            data[..4].copy_from_slice(&call.length.unwrap_or(size as u32).to_be_bytes());
            data[4..8].copy_from_slice(&call.version.to_be_bytes());
            for (dst, n) in data[56..].as_chunks_mut::<8>().0.iter_mut().zip(&call.args) {
                dst.copy_from_slice(&n.to_be_bytes())
            }
        }
        let bits = m.abi.bits();
        let area = AREA as u64 + if bits == 64 && high { 1u64 << 32 } else { 0 };
        let entry = BASE + m.entry as u64;
        let mut regs = [0; 16];
        regs[13] = SAVE;
        regs[14] = RETURN;
        regs[15] = entry;
        regs[4] = 0x6000;
        regs[1] = LIST;
        let mut s = Self {
            data,
            regs,
            pc: entry,
            area,
            cc: 0,
            low: [0; 1024],
            code: m.text.clone(),
            batch: m.abi.batch(),
            bits,
        };
        let pointer = if call.null { 0 } else { area };
        match m.abi {
            Abi::Xplink64 => {
                // Materialize the environment and entry descriptor for a single LP64 call.
                s.write(LIST, 8, 0x4300)?;
                s.write(LIST + 8, 8, entry)?;
                s.regs[1] = pointer;
                s.regs[5] = s.read(LIST, 8)?;
                s.regs[6] = s.read(LIST + 8, 8)?;
                s.regs[7] = RETURN - 2;
            }
            Abi::Os31 => s.write(LIST, 4, pointer | 0x80000000)?,
            Abi::Os64 => s.write(LIST, 8, pointer)?,
            _ => {}
        }
        Ok(s)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn low_memory(&self) -> &[u8] {
        &self.low
    }
    fn addr(&self, n: u64) -> u64 {
        if self.bits == 31 {
            n & 0x7fff_ffff
        } else {
            n
        }
    }
    fn range(&mut self, addr: u64, n: usize, store: bool) -> Result<&mut [u8]> {
        let addr = self.addr(addr);
        let (base, buf) = if addr >= self.area {
            (self.area, &mut self.data[..])
        } else if addr >= BASE && (!store || self.batch) {
            (BASE, &mut self.code[..])
        } else {
            (SAVE, &mut self.low[..])
        };
        let off = addr
            .checked_sub(base)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid address")?;
        buf.get_mut(off..off.saturating_add(n))
            .ok_or_else(|| format!("guest storage fault {addr:#x}"))
    }
    fn read(&mut self, addr: u64, n: usize) -> Result<u64> {
        let mut b = [0; 8];
        b[8 - n..].copy_from_slice(self.range(addr, n, false)?);
        Ok(u64::from_be_bytes(b))
    }
    fn write(&mut self, addr: u64, n: usize, v: u64) -> Result<()> {
        self.range(addr, n, true)?
            .copy_from_slice(&v.to_be_bytes()[8 - n..]);
        Ok(())
    }
    fn cmp(&mut self, a: i64, b: i64) {
        self.cc = if a == b {
            0
        } else if a < b {
            1
        } else {
            2
        }
    }
    fn branch(&self, mask: usize) -> bool {
        mask & (8 >> self.cc) != 0
    }
    fn base(&self, r: usize) -> u64 {
        if r == 0 {
            0
        } else {
            self.regs[r]
        }
    }
    fn set32(&mut self, r: usize, v: u64) {
        self.regs[r] = (self.regs[r] & 0xffff_ffff_0000_0000) | (v & 0xffff_ffff)
    }
    fn step(&mut self) -> Result<()> {
        let pc = self.pc;
        let off = pc
            .checked_sub(BASE)
            .and_then(|p| usize::try_from(p).ok())
            .ok_or("bad PC")?;
        let first = *self.code.get(off).ok_or("PC outside text")?;
        if off % 2 != 0 {
            return Err("unaligned instruction".into());
        }
        let len = [2, 4, 4, 6][(first >> 6) as usize];
        let mut op = [0; 6];
        op[..len].copy_from_slice(self.code.get(off..off + len).ok_or("short instruction")?);
        let [a, b, c, d, e, f] = op;
        let x = (b >> 4) as usize;
        let y = (b & 15) as usize;
        let short = i16::from_be_bytes([c, d]) as i64;
        let full = i32::from_be_bytes([c, d, e, f]) as i64;
        let base = self.base((c >> 4) as usize);
        let disp = (((c & 15) as i32) << 8) | d as i32;
        let long = (((e as i32) << 24) >> 12) | disp;
        let rx = base.wrapping_add(disp as u64);
        let rxy = base.wrapping_add_signed(long as i64);
        self.pc += len as u64;
        match a {
            0x07 => {
                if y != 0 && self.branch(x) {
                    self.pc = self.addr(self.regs[y])
                }
            }
            0x12 | 0x18 => {
                self.set32(x, self.regs[y]);
                if a == 0x12 {
                    self.cmp(self.regs[x] as i32 as i64, 0)
                }
            }
            0x47 => {
                if self.branch(x) {
                    self.pc = self.addr(rx.wrapping_add(self.base(y)))
                }
            }
            0x58 => {
                let v = self.read(rx.wrapping_add(self.base(y)), 4)?;
                self.set32(x, v)
            }
            0x90 | 0x98 | 0xeb if a != 0xeb || matches!(f, 4 | 0x24) => {
                let (addr, n) = if a == 0xeb { (rxy, 8) } else { (rx, 4) };
                for i in 0..=((y + 16 - x) % 16) {
                    let r = (x + i) % 16;
                    let dest = addr.wrapping_add((n * i) as u64);
                    if a == 0x90 || (a == 0xeb && f == 0x24) {
                        self.write(dest, n, self.regs[r])?
                    } else {
                        let v = self.read(dest, n)?;
                        if n == 8 {
                            self.regs[r] = v
                        } else {
                            self.set32(r, v)
                        }
                    }
                }
            }
            0xeb if matches!(f, 12 | 13) => {
                let shift = rxy & 63;
                self.regs[x] = if f == 12 {
                    self.regs[y] >> shift
                } else {
                    self.regs[y] << shift
                }
            }
            0xe3 if f == 4 => self.regs[x] = self.read(rxy.wrapping_add(self.base(y)), 8)?,
            0xe3 if f == 0x24 => self.write(rxy.wrapping_add(self.base(y)), 8, self.regs[x])?,
            0xa5 if y == 6 => {
                self.regs[x] &= 0xffff_ffff_0000_ffff | ((short as u16 as u64) << 16);
                self.cc = u8::from(self.regs[x] & 0xffff0000 != 0)
            }
            0xa7 => match y {
                4 => {
                    if self.branch(x) {
                        self.pc = pc.wrapping_add_signed(short * 2)
                    }
                }
                8 => self.set32(x, short as u64),
                9 => self.regs[x] = short as u64,
                15 => self.cmp(self.regs[x] as i64, short),
                _ => return Err("unsupported RI instruction".into()),
            },
            0xb9 if c == 0 => {
                let r = (d >> 4) as usize;
                let s = (d & 15) as usize;
                let l = self.regs[r] as i64;
                let v = self.regs[s] as i64;
                match b {
                    2 => {
                        self.regs[r] = v as u64;
                        self.cmp(v, 0)
                    }
                    3 | 8 | 9 => {
                        let (val, ov) = match b {
                            3 => v.overflowing_neg(),
                            8 => l.overflowing_add(v),
                            _ => l.overflowing_sub(v),
                        };
                        self.regs[r] = val as u64;
                        self.cmp(val, 0);
                        if ov {
                            self.cc = 3
                        }
                    }
                    4 => self.regs[r] = v as u64,
                    12 => self.regs[r] = l.wrapping_mul(v) as u64,
                    13 if r.is_multiple_of(2) => {
                        let dividend = self.regs[r + 1] as i64;
                        self.regs[r + 1] = dividend.checked_div(v).ok_or("divide fault")? as u64;
                        self.regs[r] = (dividend % v) as u64;
                    }
                    0x20 => self.cmp(l, v),
                    0x80..=0x82 => {
                        let z = match b {
                            0x80 => l & v,
                            0x81 => l | v,
                            _ => l ^ v,
                        };
                        self.regs[r] = z as u64;
                        self.cc = u8::from(z != 0)
                    }
                    _ => return Err("unsupported RRE instruction".into()),
                }
            }
            0xc0 => match y {
                0 => self.regs[x] = pc.wrapping_add_signed(full * 2),
                4 => {
                    if self.branch(x) {
                        self.pc = pc.wrapping_add_signed(full * 2)
                    }
                }
                5 => {
                    self.regs[x] = self.pc;
                    self.pc = pc.wrapping_add_signed(full * 2)
                }
                9 => self.set32(x, full as u64),
                14 => self.regs[x] = (full as u64) << 32,
                _ => return Err("unsupported RIL instruction".into()),
            },
            0xc2 if y == 13 => self.cmp(self.regs[x] as i32 as i64, full),
            _ => return Err(format!("unsupported opcode {a:02x}{b:02x}")),
        }
        Ok(())
    }
}
