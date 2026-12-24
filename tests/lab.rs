use apsis_zlab::{Call, Module};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("examples/objects/{name}.obj")).unwrap()
}
fn member(name: &str) -> Module {
    Module::bind(&fixture(name)).unwrap()
}

#[test]
fn settlement() {
    for name in ["APSSETTL", "APSOS64", "APSXP64"] {
        let m = member(name);
        let load = Module::load(&m.encode()).unwrap();
        assert_eq!(m.name, name);
        assert_eq!(load.map(), m.map());
        assert_eq!(load.area_size().unwrap(), 352);
        for (args, value) in [
            ([50000, 12500, 50], 37450),
            ([0, 1, 50], -51),
            ([-99999999999, 1, 50], -50),
            ([12, 0, 9], 12),
        ] {
            let r = load.call(&Call::new(&args)).unwrap();
            assert_eq!((r.rc, r.result), (0, Some(value)), "{name}");
        }
        for call in [
            Call {
                length: Some(12),
                ..Call::default()
            },
            Call {
                version: 2,
                ..Call::default()
            },
        ] {
            assert_eq!(m.call(&call).unwrap().rc, 12);
        }
    }
}

#[test]
fn integer_and_batch() {
    for (name, args, rc, value) in [
        ("APSBATCH", vec![], 0, None),
        ("APSTOOBG", vec![], 16, None),
        ("APSRECON", vec![50000, 12550, 4, 0], 0, Some(8)),
        ("APSMONTH", vec![], 0, Some(12350)),
        ("APSBITS", vec![123, 5], 0, Some(1021)),
        ("APSDIV", vec![-17, 3], 0, Some(-5)),
        ("APSDIV", vec![1, 0], 16, None),
        ("APSDIV", vec![i64::MIN, -1], 16, None),
    ] {
        let r = member(name).call(&Call::new(&args)).unwrap();
        assert_eq!((r.rc, r.result), (rc, value), "{name}");
    }
}

use apsis_zlab::{
    jcl,
    services::{Fault, Ksds, Region},
};

#[test]
fn null_group_and_batch64() {
    for name in ["APSSETTL", "APSOS64", "APSXP64"] {
        assert_eq!(
            member(name)
                .call(&Call {
                    null: true,
                    ..Default::default()
                })
                .unwrap()
                .rc,
            12
        );
    }
    let b = member("APST64");
    assert_eq!(b.abi.bits(), 64);
    assert_eq!(b.call(&Call::default()).unwrap().rc, 0);
    assert!(b.call(&Call::new(&[1])).is_err());
}
#[test]
fn reject_bad_goff() {
    let deck = fixture("APSSETTL");
    for n in 0..deck.len() {
        assert!(Module::bind(&deck[..n]).is_err())
    }
    for i in [
        0,
        1,
        80 + 7,
        160 + 27,
        240 + 60,
        240 + 72,
        320 + 15,
        320 + 22,
        deck.len() - 79,
    ] {
        let mut bad = deck.clone();
        bad[i] ^= 7;
        assert!(Module::bind(&bad).is_err(), "offset {i}");
    }
    let xp = fixture("APSXP64");
    for i in [
        55,
        4 * 80 + 1,
        7 * 80 + 72,
        xp.len() - 240 + 10,
        xp.len() - 160 + 17,
    ] {
        let mut bad = xp.clone();
        bad[i] ^= 3;
        assert!(Module::bind(&bad).is_err(), "offset {i}");
    }
}
#[test]
fn reject_bad_load_and_faults() {
    let xp = member("APSXP64").encode();
    for n in 0..xp.len() {
        assert!(Module::load(&xp[..n]).is_err())
    }
    for i in [6, 7, 10, 12, 19, xp.len() - 1, xp.len() - 50] {
        let mut bad = xp.clone();
        bad[i] ^= 0xff;
        assert!(Module::load(&bad).is_err());
    }
    let b = member("APSBATCH");
    assert!(b
        .call(&Call {
            limit: 2,
            ..Default::default()
        })
        .unwrap_err()
        .contains("budget"));
    let mut raw = b.encode();
    raw[20] = 0xff;
    assert!(Module::load(&raw)
        .unwrap()
        .call(&Call::default())
        .unwrap_err()
        .contains("opcode"));
    raw[20..24].copy_from_slice(&[0x58, 0, 0, 0]);
    assert!(Module::load(&raw)
        .unwrap()
        .call(&Call::default())
        .unwrap_err()
        .contains("address"));
}
#[test]
fn decimal_records() {
    let mut f = Ksds::default();
    f.insert(99, 99_999_999_999).unwrap();
    f.insert(42, -12345).unwrap();
    let data = f.records();
    assert_eq!(
        &data[..11],
        &[240, 240, 240, 244, 242, 0, 0, 0, 0x12, 0x34, 0x5d]
    );
    assert_eq!(Ksds::from_records(&data).unwrap(), f);
    assert!(Ksds::from_records(&data[..21]).is_err());
    assert!(Ksds::from_records(&data.repeat(2)).is_err());
    for i in [0, 6, 10] {
        let mut bad = data.clone();
        bad[i] = 0xaa;
        assert!(Ksds::from_records(&bad).is_err())
    }
    assert!(f.insert(1, i64::MIN).is_err());
    assert!(f.insert(100000, 0).is_err());
    assert!(f.rewrite(1, 100).is_err());
    f.rewrite(42, 0).unwrap();
    assert_eq!(f.read(42), Some(0));
}
#[test]
fn payment_and_replay() {
    let mut r = Region::seed();
    let m = member("APSSETTL");
    let before = r.clone();
    assert_eq!(r.payment(&m, 12500, "quote").unwrap().closing, 37450);
    assert_eq!(before, r);
    assert_eq!(r.payment(&m, 12500, "post").unwrap().closing, 37450);
    assert_eq!(r.vsam.read(42), Some(37450));
    assert_eq!(r.db.select(42), Ok(37450));
    let after = r.clone();
    let reply = r.payment(&m, 12500, "post").unwrap();
    assert_eq!(reply.status, 24);
    assert!(reply.trace.join(" ").contains("SQLCODE=-803"));
    assert_eq!(r, after);
}
#[test]
fn backout() {
    for (scenario, debit, status) in [
        ("post", 0, 12),
        ("post", 49951, 28),
        ("rewrite", 500, 8),
        ("syncpoint", 1, 32),
        ("stale", 1, 4),
    ] {
        let mut r = Region::seed();
        if scenario == "stale" {
            r.db.accounts.insert(42, 49999);
        }
        let before = r.clone();
        let reply = r.payment(&member("APSXP64"), debit, scenario).unwrap();
        assert_eq!((reply.status, reply.closing), (status, 0));
        assert_eq!(r, before);
    }
    assert_eq!(
        Region::seed()
            .payment(&member("APSDIV"), 10, "post")
            .unwrap()
            .status,
        20
    );
    assert_eq!(
        Region::seed()
            .payment(&member("APSOS64"), 49950, "post")
            .unwrap()
            .status,
        0
    );
}
#[test]
fn commarea() {
    let mut r = Region::seed();
    let mut area = [0; 35];
    let m = member("APSSETTL");
    assert!(r.link(&m, "APSPOST", &mut area, Fault::None).is_err());
    assert_eq!(area, [0; 35]);
    assert_eq!(
        r.link(&m, "APSQUOTE", &mut area, Fault::None)
            .unwrap()
            .status,
        12
    );
    for (dst, b) in area.iter_mut().zip(b"00042000000125000000050") {
        *dst = b + 0xc0
    }
    assert_eq!(
        r.link(&m, "APSQUOTE", &mut area, Fault::None)
            .unwrap()
            .status,
        0
    );
    assert_eq!(&area[27..], &37450i64.to_be_bytes());
    r.db.accounts.clear();
    assert_eq!(
        r.link(&m, "APSQUOTE", &mut area, Fault::None)
            .unwrap()
            .status,
        16
    );
    area[0] = 0xf1;
    assert_eq!(
        r.link(&m, "APSQUOTE", &mut area, Fault::None)
            .unwrap()
            .status,
        8
    );
}
#[test]
fn jobs() {
    let job = include_str!("../examples/APSTEST.jcl");
    let spool = jcl::run(job, &[]).unwrap().spool;
    assert_eq!(spool.len(), 4);
    assert!(spool.iter().all(|l| l.contains("RC=0000")));
    for bad in [
        job.replace("sig <> ", "sig <> 1"),
        job.replace("n = 28", "n = 29"),
        job.replace("exit 0", "exit 1"),
        job.replace("03F0", "03G0"),
    ] {
        assert!(jcl::run(&bad, &[]).is_err())
    }
    let bind = include_str!("../examples/bind.jcl");
    let modules = [member("APSBATCH")];
    assert_eq!(jcl::run(bind, &modules).unwrap().rc, 0);
    assert!(jcl::run(bind, &[]).is_err());
    assert!(jcl::run(&bind.replace("AMODE=31", "AMODE=64"), &modules).is_err());
    assert!(jcl::run(&bind.replace("NAME APSBATCH", "NAME XXX"), &modules).is_err());
    let accounts = include_str!("../examples/accounts.jcl");
    assert_eq!(jcl::run(accounts, &[member("APSSETTL")]).unwrap().rc, 0);
    assert!(jcl::run(
        &accounts.replacen("DEMO.", "OTHER.", 1),
        &[member("APSSETTL")]
    )
    .is_err());
}
#[test]
fn condition_codes() {
    let job="//T JOB\n//BAD EXEC PGM=APSTOOBG\n//SKIP EXEC PGM=UNKNOWN,COND=(0,LT,BAD)\n//GOOD EXEC PGM=APSBATCH,COND=(16,NE)\n";
    let modules = [member("APSBATCH"), member("APSTOOBG")];
    let result = jcl::run(job, &modules).unwrap();
    assert_eq!(result.rc, 16);
    assert_eq!(result.spool[1], "SKIP SKIPPED");
    assert!(result.spool[2].contains("RC=0000"));
    assert!(jcl::run(&job.replace("0,LT", "0,GT"), &modules).is_err());
    assert!(jcl::run(&job.replace("LT,BAD", "LT,MISSING"), &modules).is_err());
    assert!(jcl::run(&job.replace("GOOD EXEC", "BAD EXEC"), &modules).is_err());
    assert!(jcl::run(job, &[member("APSBATCH"), member("APSBATCH")]).is_err());
}
