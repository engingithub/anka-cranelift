//! Enumerate interleavings, without relying on host thread timing.
//! Stage 0 tries to issue once. Closure may reject it. Accepted writes
//! advance through prepare, posted reply and final fence in port order.
use mcpur2::{Access, Attempt, Fabric, Fault, Image, Port, Ticket};
use std::{collections::BTreeMap, fmt::Write};

const PORTS: [Port; 2] = [Port::Cpu, Port::Dma];
#[derive(Clone)]
struct Run {
    fabric: Fabric,
    // Independent byte oracle. Overlap at byte 8 makes fence order visible.
    expected: Image,
    stage: [usize; 2],
    tickets: [Option<Ticket>; 2],
    closed: Option<Attempt>,
    path: String,
}
#[derive(Default)]
struct Stats {
    cuts: BTreeMap<[usize; 2], usize>,
    schedules: usize,
    blocked: usize,
    witness: String,
}

impl Run {
    fn step(&mut self, i: usize) {
        let port = PORTS[i];
        let (offset, bytes) = if i == 0 {
            (7, [0xc1, 0xc2])
        } else {
            (8, [0xd1, 0xd2])
        };
        let name = ["issue", "prepare", "reply", "fence"][self.stage[i]];
        write!(self.path, " {port:?}.{name}").unwrap();
        let f = &mut self.fabric;
        match self.stage[i] {
            0 => {
                let result = f.issue(port, 1, Access::Write, offset, 2);
                if self.closed.is_some() {
                    assert_eq!(result, Err(Fault::Busy));
                    self.stage[i] = 4;
                    return;
                }
                self.tickets[i] = Some(result.unwrap());
            }
            1 => assert_eq!(f.prepare(self.tickets[i].unwrap()), Ok(4096 + offset)),
            2 => {
                let t = self.tickets[i].unwrap();
                f.reply_write(t, &bytes).unwrap();
                let snapshot = f.clone();
                assert_eq!(f.finish(t, Some(&bytes)), Err(Fault::Phase));
                assert_eq!(f.reply_write(t, &bytes), Err(Fault::Phase));
                assert_eq!(*f, snapshot);
            }
            3 => {
                let t = self.tickets[i].take().unwrap();
                f.fence(port, t).unwrap();
                assert_eq!(f.fence(port, t), Err(Fault::Stale));
                for (j, b) in bytes.into_iter().enumerate() {
                    self.expected.data[offset + j] = b;
                    self.expected.tags[(offset + j) / 8] = false;
                }
            }
            _ => unreachable!(),
        }
        self.stage[i] += 1;
    }

    fn explore(self, stats: &mut Stats) {
        let mut f = self.fabric.clone();
        assert_eq!(f.base(), 4096);
        assert_eq!(f.epoch(), 0);
        assert_eq!(f.images()[0], self.expected);
        assert_eq!(f.images()[1].data, vec![0x22; 32]);
        for (i, p) in PORTS.into_iter().enumerate() {
            assert_eq!(f.ticket(p), self.tickets[i]);
        }
        if let Some(id) = self.closed {
            let snapshot = f.clone();
            for p in PORTS {
                assert_eq!(f.issue(p, 1, Access::Read, 0, 1), Err(Fault::Busy));
            }
            assert_eq!(f.close(), Err(Fault::Busy));
            if self.tickets.iter().any(Option::is_some) {
                assert_eq!(f.publish(id), Err(Fault::Busy));
                stats.blocked += 1;
            }
            assert_eq!(f, snapshot);
            if self.stage == [4, 4] {
                f.publish(id).unwrap();
                assert_eq!((f.base(), f.epoch(), f.generation()), (8192, 1, 1));
                assert_eq!(f.images(), &[self.expected.clone(), self.expected.clone()]);
                for [first, second] in [PORTS, [Port::Dma, Port::Cpu]] {
                    let mut g = f.clone();
                    assert_eq!(g.reclaim(id), Err(Fault::Busy));
                    g.invalidate(id, first).unwrap();
                    let snapshot = g.clone();
                    assert_eq!(g.invalidate(id, first), Err(Fault::Phase));
                    assert_eq!(g.reclaim(id), Err(Fault::Busy));
                    for p in PORTS {
                        assert_eq!(g.issue(p, 1, Access::Read, 0, 1), Err(Fault::Busy));
                    }
                    assert_eq!(g, snapshot);
                    g.invalidate(id, second).unwrap();
                    g.reclaim(id).unwrap();
                    assert_eq!(g.images(), &[Image::clean(32), self.expected.clone()]);
                    let read = g.issue(first, 1, Access::Read, 7, 3).unwrap();
                    assert_eq!(g.prepare(read), Ok(8199));
                    assert_eq!(g.finish(read, None).unwrap(), self.expected.data[7..10]);
                    stats.schedules += 1;
                }
                if self.path.contains("Cpu.reply Dma.reply close") && stats.witness.is_empty() {
                    stats.witness = format!(
                        "{} publish -> bytes 7..10 = {:02x?}",
                        self.path.trim(),
                        &self.expected.data[7..10]
                    );
                }
                return;
            }
        } else {
            let mut next = self.clone();
            next.closed = Some(next.fabric.close().unwrap());
            next.path.push_str(" close");
            *stats.cuts.entry(self.stage).or_default() += 1;
            next.explore(stats);
        }
        for i in 0..2 {
            if self.stage[i] != 4 {
                let mut next = self.clone();
                next.step(i);
                next.explore(stats);
            }
        }
    }
}

fn report() -> String {
    let fabric = Fabric::new(32, false);
    let run = Run {
        expected: fabric.images()[0].clone(),
        fabric,
        stage: [0, 0],
        tickets: [None, None],
        closed: None,
        path: String::new(),
    };
    let mut stats = Stats::default();
    run.explore(&mut stats);
    assert_eq!(stats.cuts.len(), 25);
    assert!(!stats.witness.is_empty());
    let mut text=format!("{} complete schedules, {} blocked publication probes\n{}\nCPU stage, DMA stage, closure prefixes\n",stats.schedules,stats.blocked,stats.witness);
    for ([cpu, dma], count) in stats.cuts {
        writeln!(text, "{cpu}, {dma}, {count}").unwrap();
    }
    text
}
fn main() {
    print!("{}", report());
}

#[test]
fn closure_races() {
    assert_eq!(report(), include_str!("../evidence/drain.txt"));
}
