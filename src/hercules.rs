//! Bare-metal Hercules cross-check. Guest storage, no OS, disks or network devices.
//! The caller owns a fresh directory. Only use trusted code in the external emulator.
use crate::{
    binder::BASE,
    cpu::{State, AREA, RETURN},
    Abi, Call, Module, Outcome, Result,
};
use std::{fs, path::Path};

const START: usize = 0x9000;
const RESULTS: usize = 0xb000;
fn larl(image: &mut [u8], at: usize, r: u8, target: usize) {
    let delta = (target as i32 - at as i32) / 2;
    image[at..at + 2].copy_from_slice(&[0xc0, r << 4]);
    image[at + 2..at + 6].copy_from_slice(&delta.to_be_bytes());
}

impl Module {
    pub fn hercules_image(&self, call: &Call, dir: &Path) -> Result<()> {
        let s = State::new(self, call, false)?;
        let mut mem = vec![0; AREA + s.data.len().max(16)];
        mem[0x4000..0x4400].copy_from_slice(s.low_memory());
        for (i, v) in s.regs.iter().enumerate() {
            mem[0x5000 + 8 * i..0x5008 + 8 * i].copy_from_slice(&v.to_be_bytes())
        }
        // Restore the entry registers from the guest low-memory table and branch.
        larl(&mut mem, START, 1, 0x5000);
        mem[START + 6..START + 14].copy_from_slice(&[0xeb, 0x0f, 0x10, 0, 0, 4, 0x07, 0xff]);
        let at = RETURN as usize;
        larl(&mut mem, at, 1, RESULTS);
        mem[at + 6..at + 12].copy_from_slice(&[0xeb, 0x0f, 0x10, 0, 0, 0x24]);
        larl(&mut mem, at + 12, 2, AREA);
        // Save result and a completion marker before waiting for the panel script.
        mem[at + 18..at + 44].copy_from_slice(&[
            0xe3, 0x30, 0x20, 8, 0, 4, 0xe3, 0x30, 0x10, 128, 0, 0x24, 0xa7, 0x39, 0, 99, 0xe3,
            0x30, 0x10, 136, 0, 0x24, 0xa7, 0xf4, 0, 0,
        ]);
        mem[BASE as usize..BASE as usize + self.text.len()].copy_from_slice(&self.text);
        mem[AREA..AREA + s.data.len()].copy_from_slice(&s.data);
        fs::create_dir(dir).map_err(|e| format!("need a fresh image directory: {e}"))?;
        let write =
            |name: &str, data: &[u8]| fs::write(dir.join(name), data).map_err(|e| e.to_string());
        write("image", &mem)?;
        write(
            "hercules.cnf",
            b"ARCHMODE z/Arch\nMAINSIZE 16\nNUMCPU 1\n000C 3505 /dev/null\n",
        )?;
        write("hercules.rc",format!("loadcore image 0\npsw am={} ia=9000\nstart\npause 1\nstop\npause 1\nsavecore result b000 b08f\nquit\nquit\n",self.abi.bits()).as_bytes())
    }

    pub fn compare_hercules(&self, call: &Call, bytes: &[u8]) -> Result<Outcome> {
        if bytes.len() != 144 {
            return Err("expected 144 bytes from Hercules savecore".into());
        }
        let word = |i: usize| u64::from_be_bytes(bytes[8 * i..8 * i + 8].try_into().unwrap());
        if word(17) != 99 {
            return Err("Hercules did not reach return point".into());
        }
        let s = State::new(self, call, false)?;
        let xp = self.abi == Abi::Xplink64;
        for (i, &saved) in s.regs[..14].iter().enumerate().skip(if xp { 4 } else { 2 }) {
            if word(i) != saved {
                return Err(format!("Hercules register R{i} was not preserved"));
            }
        }
        let expected = self.call(call)?;
        if word(if xp { 3 } else { 15 }) as u32 != expected.rc
            || expected.result.is_some_and(|v| word(16) as i64 != v)
        {
            return Err("Hercules and zlab disagree".into());
        }
        Ok(expected)
    }
}
