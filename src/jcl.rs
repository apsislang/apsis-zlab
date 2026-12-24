//! Small, deterministic job runner. No shell, filesystem DDs or REXX interpreter.
use crate::{name_ok, services::Region, Call, Module, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug)]
pub struct Job {
    pub rc: u32,
    pub spool: Vec<String>,
}
#[derive(Default)]
struct Step {
    name: String,
    pgm: String,
    cond: Option<(u32, String, Option<String>)>,
    dd: BTreeMap<String, String>,
    control: Vec<String>,
    parm: String,
}
fn decode(source: &str) -> Result<Module> {
    let (_, cards) = source.split_once("//CARDS DD *\n").ok_or("missing CARDS")?;
    let (cards, _) = cards.split_once("\n/*").ok_or("missing end of CARDS")?;
    let mut deck = vec![];
    for (i, s) in cards.lines().enumerate() {
        if s.len() != [64, 64, 32][i % 3]
            || !s
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
        {
            return Err("invalid CARDS row".into());
        }
        for j in (0..s.len()).step_by(2) {
            deck.push(u8::from_str_radix(&s[j..j + 2], 16).unwrap())
        }
    }
    let sig = deck
        .iter()
        .fold(0u64, |a, b| (a * 257 + u64::from(*b)) % 1000000007);
    let expected = include_str!("batch.jcl.in")
        .replace("@COUNT@", &(deck.len() / 80).to_string())
        .replace("@CHECK@", &sig.to_string())
        .replace("@CARDS@", cards);
    if expected.trim_end() != source.trim_end() {
        return Err("APSTEST template, count or checksum mismatch".into());
    }
    let m = Module::bind(&deck)?;
    if m.name != "APSBATCH" || m.abi != crate::Abi::Batch31 {
        return Err("APSTEST requires APSBATCH AMODE 31".into());
    }
    Ok(m)
}
fn parse(src: &str) -> Result<Vec<Step>> {
    let mut steps = Vec::<Step>::new();
    let mut names = BTreeSet::new();
    let mut lines = src
        .lines()
        .map(str::trim_end)
        .filter(|s| !s.is_empty() && !s.starts_with("//*"));
    let job = lines.next().ok_or("missing JOB")?;
    let mut words = job
        .strip_prefix("//")
        .ok_or("expected //")?
        .split_whitespace();
    if !words.next().is_some_and(name_ok) || words.next() != Some("JOB") {
        return Err("invalid JOB".into());
    }
    while let Some(line) = lines.next() {
        let mut stmt = line.strip_prefix("//").ok_or("missing //")?.to_owned();
        while stmt.ends_with(',') {
            let next = lines
                .next()
                .and_then(|s| s.strip_prefix("// "))
                .ok_or("missing continuation")?;
            stmt.push_str(next.trim_start())
        }
        let (name, rest) = stmt.split_once(' ').ok_or("missing statement")?;
        let rest = rest.trim_start();
        if let Some(args) = rest.strip_prefix("EXEC PGM=") {
            if !name_ok(name) || !names.insert(name.to_owned()) || steps.len() >= 256 {
                return Err("invalid, duplicate or excessive job steps".into());
            }
            let (pgm, opts) = args.split_once(',').unwrap_or((args, ""));
            if !name_ok(pgm) {
                return Err("invalid program name".into());
            }
            let mut s = Step {
                name: name.into(),
                pgm: pgm.into(),
                ..Default::default()
            };
            if let Some(c) = opts
                .strip_prefix("COND=(")
                .and_then(|v| v.strip_suffix(')'))
            {
                let parts: Vec<_> = c.split(',').collect();
                if !(2..=3).contains(&parts.len())
                    || !matches!(parts[1], "EQ" | "NE" | "LT" | "LE" | "GT" | "GE")
                {
                    return Err("invalid COND".into());
                }
                s.cond = Some((
                    parts[0].parse().map_err(|_| "invalid condition code")?,
                    parts[1].into(),
                    parts.get(2).map(|p| p.to_string()),
                ))
            } else if !opts.is_empty() {
                s.parm = opts
                    .strip_prefix("PARM='")
                    .and_then(|v| v.strip_suffix('\''))
                    .filter(|_| pgm == "IEWL")
                    .ok_or("unsupported EXEC options")?
                    .into()
            }
            steps.push(s);
        } else if let Some(args) = rest.strip_prefix("DD ") {
            let step = steps.last_mut().ok_or("DD before EXEC")?;
            if args == "*" && name.is_empty() && step.pgm == "IEWL" && step.control.is_empty() {
                loop {
                    let row = lines.next().ok_or("unterminated binder input")?;
                    if row == "/*" {
                        break;
                    }
                    step.control.push(row.trim().into());
                }
            } else {
                let allowed = match step.pgm.as_str() {
                    "IEWL" => matches!(name, "SYSLIN" | "SYSLMOD" | "SYSUT1" | "SYSPRINT"),
                    "PAYMENT" | "CHECKBAL" | "INIT" => name == "LEDGER",
                    _ => name == "STEPLIB",
                };
                if !allowed || step.dd.insert(name.into(), args.into()).is_some() {
                    return Err(format!("unsupported or duplicate DD {name}"));
                }
            }
        } else {
            return Err("expected EXEC or DD".into());
        }
    }
    if steps.is_empty() {
        return Err("job has no steps".into());
    }
    Ok(steps)
}
impl Step {
    fn dsn(&self, key: &str) -> Result<&str> {
        self.dd
            .get(key)
            .and_then(|v| v.strip_prefix("DSN="))
            .and_then(|v| v.split(',').next())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("missing {key} DSN"))
    }
    fn skip(&self, rcs: &BTreeMap<String, u32>) -> Result<bool> {
        let Some((v, op, name)) = &self.cond else {
            return Ok(false);
        };
        let test = |&rc: &u32| match op.as_str() {
            "EQ" => *v == rc,
            "NE" => *v != rc,
            "LT" => *v < rc,
            "LE" => *v <= rc,
            "GT" => *v > rc,
            _ => *v >= rc,
        };
        if let Some(n) = name {
            Ok(test(rcs.get(n).ok_or("missing prior step RC")?))
        } else {
            Ok(rcs.values().any(test))
        }
    }
}

pub fn run(src: &str, objects: &[Module]) -> Result<Job> {
    if src.len() > crate::binder::MAX {
        return Err("job too large".into());
    }
    let src = src.replace("\r\n", "\n");
    let mut job = Job::default();
    if src.contains("//CARDS DD *") {
        if !objects.is_empty() {
            return Err("APSTEST is self-contained".into());
        }
        let m = decode(&src)?;
        let r = m.call(&Call::default())?;
        return Ok(Job {
            rc: r.rc,
            spool: vec![
                "MAKE IEBGENER RC=0000".into(),
                "DECODE IRXJCL RC=0000".into(),
                format!("BIND IEWL RC=0000 {}", m.map()),
                format!("RUN APSBATCH RC={:04}", r.rc),
            ],
        });
    }
    let mut catalog = BTreeMap::new();
    for m in objects {
        if catalog.insert(m.name.as_str(), m).is_some() {
            return Err("duplicate module".into());
        }
    }
    let mut libs = BTreeSet::new();
    let mut rc_by_step = BTreeMap::new();
    let mut files = BTreeMap::new();
    for s in parse(&src)? {
        if s.skip(&rc_by_step)? {
            job.spool.push(format!("{} SKIPPED", s.name));
            continue;
        }
        let get = |key: &str| {
            catalog
                .get(key)
                .copied()
                .ok_or_else(|| format!("unresolved member {key}"))
        };
        let rc = match s.pgm.as_str() {
            "IEWL" => {
                let input = s.dsn("SYSLIN")?;
                let (_, name) = input
                    .strip_suffix(')')
                    .and_then(|v| v.rsplit_once('('))
                    .ok_or("expected OBJ(member)")?;
                let m = get(name)?;
                let flags = if m.abi.batch() { "REUS" } else { "RENT" };
                if s.control != [format!("ENTRY {name}"), format!("NAME {name}")]
                    || s.parm != format!("LIST,MAP,AMODE={},RMODE=ANY,{flags}", m.abi.bits())
                {
                    return Err("unsupported binder controls or AMODE".into());
                }
                libs.insert((s.dsn("SYSLMOD")?.to_owned(), name.to_owned()));
                job.spool.push(m.map());
                0
            }
            "INIT" => {
                files.insert(s.dsn("LEDGER")?.to_owned(), Region::seed());
                0
            }
            "PAYMENT" | "CHECKBAL" => {
                let r = files
                    .get_mut(s.dsn("LEDGER")?)
                    .ok_or("unallocated ledger")?;
                if s.pgm == "PAYMENT" {
                    let reply = r.payment(get("APSSETTL")?, 12500, "post")?;
                    job.spool.extend(reply.trace);
                    reply.status as u32
                } else if r.vsam.read(42) == Some(37450)
                    && r.db.select(42) == Ok(37450)
                    && r.db.postings.len() == 1
                {
                    0
                } else {
                    8
                }
            }
            pgm => {
                if s.dd.contains_key("STEPLIB")
                    && !libs.contains(&(s.dsn("STEPLIB")?.into(), pgm.to_owned()))
                {
                    return Err("STEPLIB member not bound".into());
                }
                let m = get(pgm)?;
                if !m.abi.batch() {
                    return Err("EXEC requires batch linkage".into());
                }
                m.call(&Call::default())?.rc
            }
        };
        job.rc = job.rc.max(rc);
        job.spool.push(format!("{} {} RC={rc:04}", s.name, s.pgm));
        rc_by_step.insert(s.name, rc);
    }
    Ok(job)
}
