//! FM16.04. Interrupt a worker at every boundary of fixed schedules.
//! The protected state stays in Machine. No saved worker frame is loaded.
use mcpur2::{restart::*, Fault, Image, Outcome, Port};
use Command::*;
use Evidence::{CopyFence, Invalidate, Progress as Bytes};
use Port::{Cpu, Dma};

const OWNER: u64 = 102;

#[derive(Debug, Clone, Copy)]
enum Event {
    Close,
    Final(Port),
    Cmd(Command),
    Signal(Evidence),
    Send,
    Ack,
}

fn restart(m: &mut Machine, old: Worker) -> Worker {
    let prior = m.inspect(old).unwrap();
    let image = m.fabric().clone();
    let sink = m.sink();
    let stop = m.suspend().unwrap();
    assert_eq!(m.inspect(old), Err(Fault::Busy));
    assert_eq!(m.resume(OWNER), Err(Fault::Busy));
    assert_eq!(m.suspend(), Err(Fault::Busy));
    m.executor_fenced(stop).unwrap();
    assert_eq!(m.executor_fenced(stop), Err(Fault::Phase));
    assert_eq!(m.resume(202), Err(Fault::Denied));
    let w = m.resume(OWNER).unwrap();
    assert_ne!(old, w);
    assert_eq!(m.inspect(w).unwrap(), prior);
    assert_eq!(m.inspect(old), Err(Fault::Stale));
    assert_eq!(m.close(old), Err(Fault::Stale));
    if let Some(key) = prior.0 {
        assert_eq!(m.command(old, key, Interrupt), Err(Fault::Stale));
        assert_eq!(m.deliver(old, key), Err(Fault::Stale));
    }
    assert_eq!(*m.fabric(), image);
    assert_eq!(m.sink(), sink);
    w
}

fn replay(events: &[Event], cut: usize, expected: Outcome) {
    let (mut m, mut w) = Machine::new(16, OWNER);
    let cpu = m.post(Cpu, 0, &[0xaa]).unwrap();
    let dma = m.post(Dma, 1, &[0xbb]).unwrap();
    let mut receipt = None;
    for i in 0..=events.len() {
        if i == cut {
            let old = w;
            w = restart(&mut m, w);
            if let Some(r) = receipt.take() {
                assert_eq!(m.acknowledge(old, r), Err(Fault::Stale));
                // The worker lost its local receipt. Rediscover the key
                // and deliver again to the independently retained sink.
                let key = m.inspect(w).unwrap().0.unwrap();
                receipt = Some(m.deliver(w, key).unwrap());
                assert_eq!(receipt, Some(r));
            }
        }
        if i == events.len() {
            break;
        }
        let (key, phase) = m.inspect(w).unwrap();
        if let Progress::Pending(outcome) = phase {
            assert_eq!(outcome, expected);
            assert_eq!(m.close(w), Err(Fault::Busy));
            assert_eq!(m.post(Cpu, 0, &[0]), Err(Fault::Busy));
            assert_eq!(m.command(w, key.unwrap(), Recover), Err(Fault::Phase));
        }
        match events[i] {
            Event::Close => {
                m.close(w).unwrap();
            }
            Event::Final(p) => {
                assert_eq!(m.command(w, key.unwrap(), Begin), Err(Fault::Busy));
                m.settle(p, if p == Cpu { cpu } else { dma }).unwrap();
            }
            Event::Cmd(cmd) => m.command(w, key.unwrap(), cmd).unwrap(),
            Event::Signal(e) => m.evidence(key.unwrap(), e).unwrap(),
            Event::Send => {
                assert_eq!(m.sink(), (None, 0));
                receipt = Some(m.deliver(w, key.unwrap()).unwrap());
                assert_eq!(m.sink().1, 1);
            }
            Event::Ack => {
                let r = receipt.take().unwrap();
                m.acknowledge(w, r).unwrap();
                assert_eq!(m.acknowledge(w, r), Err(Fault::Stale));
            }
        }
    }
    assert_eq!(m.inspect(w), Ok((None, Progress::Idle)));
    let (result, count) = m.sink();
    assert_eq!(count, 1);
    assert_eq!(result.unwrap().outcome, expected);
    let side = usize::from(expected == Outcome::Committed);
    assert_eq!(m.fabric().base(), 4096 * (side + 1));
    assert_eq!(m.fabric().epoch(), side as u64);
    assert_eq!(m.fabric().images()[1 - side], Image::clean(16));
    let live = &m.fabric().images()[side];
    assert_eq!(&live.data[..2], &[0xaa, 0xbb]);
    assert_eq!(live.tags, [false, true]);
    assert!(live.initialized.iter().all(|b| *b));
}

// FM15.07: latch destruction during suspension on either side of the
// switch. Releasing the survivor must wait for result consumption.
fn destroy_race(published: bool) {
    let (mut m, w) = Machine::new(16, OWNER);
    let key = m.close(w).unwrap();
    m.command(w, key, Begin).unwrap();
    m.evidence(key, Bytes(16)).unwrap();
    m.evidence(key, CopyFence(true)).unwrap();
    if published {
        m.command(w, key, Publish).unwrap();
    }
    let stop = m.suspend().unwrap();
    m.destroy();
    assert_eq!(m.release(w), Err(Fault::Busy));
    m.executor_fenced(stop).unwrap();
    let new = m.resume(OWNER).unwrap();
    let expected = if published {
        m.command(new, key, Interrupt).unwrap();
        m.evidence(key, Invalidate(Cpu)).unwrap();
        assert_eq!(m.command(new, key, Recover), Err(Fault::Busy));
        m.evidence(key, Invalidate(Dma)).unwrap();
        Outcome::Committed
    } else {
        assert_eq!(m.command(new, key, Publish), Err(Fault::Denied));
        Outcome::Aborted
    };
    m.command(new, key, Recover).unwrap();
    assert_eq!(m.release(new), Err(Fault::Busy));
    let receipt = m.deliver(new, key).unwrap();
    let next = restart(&mut m, new);
    assert_eq!(m.deliver(next, key), Ok(receipt));
    assert_eq!(
        m.sink(),
        (
            Some(ResultRecord {
                key,
                outcome: expected
            }),
            1
        )
    );
    m.acknowledge(next, receipt).unwrap();
    m.release(next).unwrap();
    assert_eq!(m.fabric().images(), &[Image::clean(16), Image::clean(16)]);
}

fn report() -> String {
    use Event::*;
    let mut paths = 0;
    let mut runs = 0;
    let mut gaps = 0;
    for [first, second] in [[Cpu, Dma], [Dma, Cpu]] {
        let prefix = [
            Close,
            Final(first),
            Final(second),
            Cmd(Begin),
            Signal(Bytes(7)),
        ];
        let mut exercise = |tail: &[Event], outcome| {
            let events = [&prefix[..], tail, &[Send, Ack]].concat();
            paths += 1;
            for cut in 0..=events.len() {
                replay(&events, cut, outcome);
                runs += 1;
                if cut == events.len() - 1 {
                    gaps += 1;
                }
            }
        };
        exercise(
            &[
                Cmd(Interrupt),
                Signal(Bytes(16)),
                Signal(CopyFence(true)),
                Cmd(Recover),
            ],
            Outcome::Aborted,
        );
        exercise(&[Signal(CopyFence(false)), Cmd(Recover)], Outcome::Aborted);
        exercise(
            &[
                Signal(Bytes(16)),
                Signal(CopyFence(true)),
                Cmd(Interrupt),
                Cmd(Recover),
            ],
            Outcome::Aborted,
        );
        for order in [[Cpu, Dma], [Dma, Cpu]] {
            for fault in 0..=3 {
                let mut tail = vec![Signal(Bytes(16)), Signal(CopyFence(true)), Cmd(Publish)];
                for i in 0..=2 {
                    if fault == i {
                        tail.push(Cmd(Interrupt));
                    }
                    if let Some(&port) = order.get(i) {
                        tail.push(Signal(Invalidate(port)));
                    }
                }
                tail.push(Cmd(if fault == 3 { Reclaim } else { Recover }));
                exercise(&tail, Outcome::Committed);
            }
        }
    }
    destroy_race(false);
    destroy_race(true);
    format!("{paths} paths, {runs} single-restart schedules including {gaps} lost acknowledgements\n2 destruction races with a second restart during delivery\n")
}

fn main() {
    print!("{}", report());
}

#[test]
fn restart_matrix() {
    assert_eq!(report(), include_str!("../evidence/restart.txt"));
}

#[test]
fn stale_stop_cannot_authorize_a_later_resume() {
    let (mut m, _) = Machine::new(16, OWNER);
    let first = m.suspend().unwrap();
    m.executor_fenced(first).unwrap();
    m.resume(OWNER).unwrap();
    let second = m.suspend().unwrap();
    assert_eq!(m.executor_fenced(first), Err(Fault::Stale));
    assert_eq!(m.resume(OWNER), Err(Fault::Busy));
    m.executor_fenced(second).unwrap();
    m.resume(OWNER).unwrap();
}

#[test]
fn isolated_work_survives_suspension() {
    let (mut m, w) = Machine::new(16, OWNER);
    let (mut other, foreign) = Machine::new(16, OWNER);
    let t = m.post(Dma, 0, &[1]).unwrap();
    let wrong = other.post(Dma, 0, &[2]).unwrap();
    assert_eq!(m.settle(Dma, wrong), Err(Fault::Stale));
    let key = m.close(w).unwrap();
    let unrelated = other.close(foreign).unwrap();
    assert_eq!(m.command(foreign, key, Begin), Err(Fault::Stale));
    assert_eq!(m.command(w, unrelated, Begin), Err(Fault::Stale));
    let stop = m.suspend().unwrap();
    m.destroy();
    assert_eq!(m.settle(Dma, t), Err(Fault::Busy));
    assert_eq!(m.command(w, key, Begin), Err(Fault::Busy));
    m.executor_fenced(stop).unwrap();
    let new = m.resume(OWNER).unwrap();
    assert_eq!(m.command(new, key, Begin), Err(Fault::Busy));
    m.settle(Dma, t).unwrap();
    assert_eq!(m.fabric().images()[0].data[0], 1);
    m.command(new, key, Begin).unwrap();
    assert_eq!(
        m.inspect(new),
        Ok((Some(key), Progress::Pending(Outcome::Aborted)))
    );
    let ack = m.deliver(new, key).unwrap();
    m.acknowledge(new, ack).unwrap();
    m.release(new).unwrap();
}

#[test]
fn previous_attempt_cannot_consume_next_result() {
    let (mut m, w) = Machine::new(16, OWNER);
    let mut prior = None;
    for n in 1..=3 {
        let key = m.close(w).unwrap();
        assert_eq!(m.command(w, key, Publish), Err(Fault::Phase));
        m.command(w, key, Begin).unwrap();
        if let Some((old, _)) = prior {
            assert_eq!(m.evidence(old, Bytes(16)), Err(Fault::Stale));
        }
        m.evidence(key, CopyFence(false)).unwrap();
        m.command(w, key, Recover).unwrap();
        if let Some((old, receipt)) = prior {
            assert_eq!(m.deliver(w, old), Err(Fault::Stale));
            assert_eq!(m.acknowledge(w, receipt), Err(Fault::Stale));
        }
        let receipt = m.deliver(w, key).unwrap();
        assert_eq!(m.sink().1, n);
        m.acknowledge(w, receipt).unwrap();
        prior = Some((key, receipt));
    }
}
