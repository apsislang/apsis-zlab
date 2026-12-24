use apsis_zlab::{Call, Module, Outcome, Result};
use std::{env, fs, process::ExitCode};

fn read(path: &str) -> Result<Vec<u8>> {
    if fs::metadata(path)
        .map_err(|e| format!("{path}: {e}"))?
        .len()
        > apsis_zlab::binder::MAX as u64
    {
        return Err("input exceeds 4 MiB".into());
    }
    fs::read(path).map_err(|e| format!("{path}: {e}"))
}
fn number(s: &str) -> Result<i64> {
    s.parse()
        .map_err(|_| format!("expected an integer, got {s}"))
}
fn report(m: &Module, r: Outcome) -> u8 {
    println!(
        "{} RC={:04} RESULT={} STEPS={}",
        m.name,
        r.rc,
        r.result.map_or_else(|| "-".into(), |x| x.to_string()),
        r.steps
    );
    r.rc.min(255) as u8
}
fn cli(args: &[String]) -> Result<u8> {
    let help = "zlab inspect OBJECT | bind OBJECT OUTPUT.zlm | run OBJECT [INT ...]
zlab job FILE.jcl [OBJECT ...]
zlab payment OBJECT DEBIT_RP [post|quote|duplicate|stale|rewrite|syncpoint]
zlab image OBJECT NEW_DIR [INT ...] | compare OBJECT SAVECORE [INT ...]";
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!("{help}");
        return Ok(0);
    }
    let cmd = &args[0];
    let input = args.get(1).ok_or(help)?;
    let bytes = read(input)?;
    if cmd == "job" {
        let objects = args[2..]
            .iter()
            .map(|p| Module::load(&read(p)?))
            .collect::<Result<Vec<_>>>()?;
        let job = apsis_zlab::jcl::run(
            std::str::from_utf8(&bytes).map_err(|_| "expected UTF-8 JCL")?,
            &objects,
        )?;
        println!("{}", job.spool.join("\n"));
        return Ok(job.rc.min(255) as u8);
    }
    let m = Module::load(&bytes)?;
    match cmd.as_str() {
        "payment" if matches!(args.len(), 3 | 4) => {
            let reply = apsis_zlab::services::Region::seed().payment(
                &m,
                number(&args[2])?,
                args.get(3).map_or("post", String::as_str),
            )?;
            println!("{}\n{}", m.map(), reply.trace.join("\n"));
            return Ok(reply.status as u8);
        }
        "inspect" if args.len() == 2 => println!("{} AREA {}", m.map(), m.area_size()?),
        "bind" if args.len() == 3 => {
            use std::io::Write;
            fs::File::create_new(&args[2])
                .and_then(|mut f| f.write_all(&m.encode()))
                .map_err(|e| e.to_string())?;
            println!("{}", m.map())
        }
        "run" | "image" | "compare" => {
            let start = if cmd == "run" { 2 } else { 3 };
            let call = Call::new(
                &args
                    .get(start..)
                    .ok_or(help)?
                    .iter()
                    .map(|x| number(x))
                    .collect::<Result<Vec<_>>>()?,
            );
            match cmd.as_str() {
                "run" => return Ok(report(&m, m.call(&call)?)),
                "image" => m.hercules_image(&call, args[2].as_ref())?,
                _ => {
                    let r = m.compare_hercules(&call, &read(&args[2])?)?;
                    print!("Hercules matched ");
                    report(&m, r);
                }
            }
        }
        _ => return Err(help.into()),
    }
    Ok(0)
}
fn main() -> ExitCode {
    match cli(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(rc) => rc.into(),
        Err(e) => {
            eprintln!("zlab: {e}");
            ExitCode::FAILURE
        }
    }
}
