//! Replay the reference inputs. Reference outputs are observations, never
//! the oracle for which backing may commit under the serialized contract.
#[path = "replay/device.rs"]
mod device;
use device::{Device, Transfer};
use mcpur2::{Access, Decision, Fabric, Fault, Image, Port};
use std::{collections::BTreeSet, fmt::Write};

const REFERENCE: &str = include_str!("../evidence/reference.txt");

fn trace(out: &mut String, event: &str, f: &Fabric) {
    write!(
        out,
        " {event}[base={:x},g={},e={},grant={},pin={:?}]",
        f.base(),
        f.generation(),
        f.epoch(),
        u8::from(f.live()),
        f.ticket(Port::Cpu)
            .or(f.ticket(Port::Dma))
            .map(|t| t.number())
    )
    .unwrap();
}

fn replay(line: &str, out: &mut String) -> String {
    let mut fields = line.split_whitespace();
    let port = fields.next().unwrap();
    let device = matches!(port, "Rx" | "Tx" | "Block");
    let (size, offset, n) = if device {
        (512, 0, 512)
    } else {
        (
            64,
            8,
            fields
                .next()
                .unwrap()
                .strip_prefix("len=")
                .unwrap()
                .parse()
                .unwrap(),
        )
    };
    let schedule = fields.next().unwrap();
    let access = match port {
        "Tx" | "Read" => Access::Read,
        "Rx" | "Block" | "Write" => Access::Write,
        "Fetch" => Access::Fetch,
        _ => panic!("unknown endpoint"),
    };
    let key = format!("{port}/{n}/{schedule}");
    write!(out, "{key} offset={offset}").unwrap();
    let mut f = Fabric::new(size, access == Access::Fetch);
    let initial = f.images().clone();
    let mut endpoint = match port {
        "Rx" => Some(Device::new(Transfer::Rx(vec![0x33; n]))),
        "Block" => Some(Device::new(Transfer::Block(vec![0x33; n]))),
        "Tx" => Some(Device::new(Transfer::Tx(n))),
        _ => None,
    };
    let ticket = if let Some(d) = &mut endpoint {
        d.tick(&mut f);
        assert!(d.take().is_none());
        f.ticket(Port::Dma).unwrap()
    } else {
        f.issue(
            if n == 13 { Port::Dma } else { Port::Cpu },
            1,
            access,
            offset,
            n,
        )
        .unwrap()
    };
    trace(out, "issue", &f);
    let defer = |f: &mut Fabric, out: &mut String| {
        let before = f.clone();
        assert_eq!(f.relocate(), Decision::Deferred);
        assert_eq!(*f, before);
        trace(out, "defer", f);
    };
    let early = matches!(schedule, "BeforeTranslation" | "MoveEarly");
    let prepared = matches!(schedule, "Prepared" | "MovePrepared" | "RevokePrepared");
    if early {
        defer(&mut f, out)
    }
    if let Some(d) = &mut endpoint {
        d.tick(&mut f);
        assert!(d.take().is_none());
    } else {
        assert_eq!(f.prepare(ticket), Ok(0x1000 + offset));
    }
    trace(out, "prepare", &f);
    if prepared {
        defer(&mut f, out)
    }
    let destroy = matches!(schedule, "Destroy" | "Reuse");
    let revoked = matches!(schedule, "RevokePrepared" | "Revoke");
    if destroy {
        f.destroy();
        assert_eq!(f.release(), Err(Fault::Busy));
        if schedule == "Reuse" {
            assert_eq!(f.recreate(), Err(Fault::Denied))
        }
        trace(out, "destroy_busy", &f);
    } else if revoked {
        f.revoke();
        trace(out, "revoke", &f);
    } else if schedule == "Manager" {
        assert_eq!(f.release(), Err(Fault::Denied));
        assert_eq!(f.recreate(), Err(Fault::Denied));
        trace(out, "deny", &f);
    }

    let payload = vec![0x33; n];
    let result = if let Some(d) = &mut endpoint {
        d.tick(&mut f);
        let completion = d.take().unwrap();
        d.tick(&mut f);
        assert!(d.take().is_none());
        completion
    } else {
        f.finish(
            ticket,
            (access == Access::Write).then_some(payload.as_slice()),
        )
    };
    assert_eq!(
        f.ticket(Port::Cpu)
            .or(f.ticket(Port::Dma))
            .map(|t| t.number()),
        None
    );
    assert_eq!(f.finish(ticket, None), Err(Fault::Stale));
    assert_eq!(f.images()[1], initial[1]);
    if destroy || revoked {
        assert_eq!(result, Err(Fault::Stale));
        assert_eq!(f.images(), &initial);
        assert_eq!(f.generation(), 2);
        let before = f.clone();
        assert_eq!(f.relocate(), Decision::Refused);
        assert_eq!(f, before);
        trace(out, "stale_refused", &f);
        if destroy {
            f.release().unwrap();
            assert_eq!(f.images()[0], Image::clean(size));
            trace(out, "release", &f);
            if schedule == "Reuse" {
                f.recreate().unwrap();
                assert_eq!(f.generation(), 3);
                assert!(!f.live());
                assert_eq!(f.finish(ticket, None), Err(Fault::Stale));
                assert_eq!(f.images()[0].data, vec![0x44; size]);
                assert!(!f.images()[0].tags.contains(&true));
                trace(out, "recreate", &f);
            }
        }
    } else {
        let mut expected = initial[0].clone();
        if access == Access::Write {
            assert_eq!(result, Ok(vec![]));
            for i in offset..offset + n {
                expected.data[i] = 0x33;
                expected.tags[i / 8] = false;
            }
        } else {
            assert_eq!(result, Ok(vec![0x11; n]));
        }
        assert_eq!(f.images()[0], expected);
        assert_eq!(f.base(), 0x1000);
        trace(out, "final", &f);
        if early || prepared || matches!(schedule, "AfterCommit" | "MoveLate") {
            assert_eq!(f.relocate(), Decision::Published);
            assert_eq!((f.base(), f.epoch(), f.generation()), (0x2000, 1, 1));
            assert_eq!(f.images(), &[Image::clean(size), expected]);
            trace(out, "publish", &f);
        }
    }
    out.push('\n');
    key
}

fn matrix() -> String {
    let mut expected = BTreeSet::new();
    for op in ["Read/4", "Write/4", "Fetch/4", "Read/13", "Write/13"] {
        for a in [
            "Stationary",
            "BeforeTranslation",
            "Prepared",
            "RevokePrepared",
            "AfterCommit",
        ] {
            expected.insert(format!("{op}/{a}"));
        }
    }
    for port in ["Rx", "Tx", "Block"] {
        for a in [
            "Manager",
            "MoveEarly",
            "MovePrepared",
            "Revoke",
            "Destroy",
            "Reuse",
            "MoveLate",
        ] {
            expected.insert(format!("{port}/512/{a}"));
        }
    }
    let mut out = String::new();
    for line in REFERENCE.lines() {
        assert!(expected.remove(&replay(line, &mut out)), "{line}");
    }
    assert!(expected.is_empty(), "{expected:?}");
    out
}
fn main() {
    print!("{}", matrix());
}

#[test]
fn replay_all_schedules() {
    assert_eq!(matrix(), include_str!("../evidence/serialized.txt"));
}
