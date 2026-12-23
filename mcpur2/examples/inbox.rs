//! FM16.06 differential replay against uninterrupted endpoint processing.
use mcpur2::{
    restart::{
        inbox::{
            Acceptance::*,
            Event::{self, *},
        },
        *,
    },
    Fault, Outcome,
    Port::{Cpu, Dma},
};
use Command::*;
use Evidence::{CopyFence, Invalidate, Progress as Bytes};
const OWNER: u64 = 102;

#[derive(Copy, Clone, Debug)]
enum Case {
    Writes,
    Copy,
    Late,
    Acks,
    Forward,
}

fn setup(case: Case, reverse: bool) -> (Machine, Worker, Key, [Event; 2]) {
    let (mut m, w) = Machine::new(16, OWNER);
    let [a, b] = if reverse { [Dma, Cpu] } else { [Cpu, Dma] };
    if matches!(case, Case::Writes) {
        // Last final wins at the same offset, making order observable.
        let cpu = m.post(Cpu, 7, &[0xca]).unwrap();
        let dma = m.post(Dma, 7, &[0xda]).unwrap();
        let key = m.close(w).unwrap();
        let event = |p| Final(p, if p == Cpu { cpu } else { dma });
        return (m, w, key, [event(a), event(b)]);
    }
    let key = m.close(w).unwrap();
    m.command(w, key, Begin).unwrap();
    m.evidence(key, Bytes(7)).unwrap();
    if matches!(case, Case::Copy | Case::Late) {
        if matches!(case, Case::Late) {
            m.command(w, key, Interrupt).unwrap();
        }
        return (
            m,
            w,
            key,
            [Signal(key, Bytes(16)), Signal(key, CopyFence(true))],
        );
    }
    m.evidence(key, Bytes(16)).unwrap();
    m.evidence(key, CopyFence(true)).unwrap();
    m.command(w, key, Publish).unwrap();
    if matches!(case, Case::Forward) {
        m.command(w, key, Interrupt).unwrap();
    }
    (
        m,
        w,
        key,
        [Signal(key, Invalidate(a)), Signal(key, Invalidate(b))],
    )
}

fn run(case: Case, reverse: bool, before_fence: usize, second_stop: usize, destroy: bool) {
    let (mut m, w, key, events) = setup(case, reverse);
    let (mut oracle, ow, _, direct) = setup(case, reverse);
    let prior = m.fabric().clone();
    let stop = m.suspend().unwrap();
    for (i, event) in events.iter().copied().map(Some).chain([None]).enumerate() {
        if i == before_fence {
            m.executor_fenced(stop).unwrap();
        }
        if let Some(event) = event {
            assert_eq!(m.arrive(event), Ok(Buffered));
            assert_eq!(m.replay_next(), Err(Fault::Busy));
            assert_eq!(m.buffered(), i + 1);
            assert_eq!(*m.fabric(), prior);
        }
    }
    if destroy {
        m.destroy();
        oracle.destroy();
    }
    let mut worker = m.resume(OWNER).unwrap();
    for i in 0..=2 {
        if i == second_stop {
            let again = m.suspend().unwrap();
            m.executor_fenced(again).unwrap();
            worker = m.resume(OWNER).unwrap();
        }
        assert_eq!(m.buffered(), 2 - i);
        if i < 2 {
            assert_eq!(m.arrive(events[i]), Err(Fault::Busy));
            assert_eq!(m.command(worker, key, Interrupt), Err(Fault::Busy));
            assert_eq!(m.replay_next(), Ok(events[i]));
            assert_eq!(oracle.arrive(direct[i]), Ok(Applied));
            assert_eq!(m.fabric(), oracle.fabric());
        }
    }
    assert_eq!(m.replay_next(), Err(Fault::Phase));
    assert_eq!(m.inspect(worker).unwrap().1, oracle.inspect(ow).unwrap().1);
    assert_eq!(m.inspect(w), Err(Fault::Stale));
    let expected = match case {
        Case::Writes => {
            assert_eq!(
                m.fabric().images()[0].data[7],
                if reverse { 0xca } else { 0xda }
            );
            m.command(worker, key, Begin).unwrap();
            if !destroy {
                m.evidence(key, CopyFence(false)).unwrap();
                m.command(worker, key, Recover).unwrap();
            }
            Outcome::Aborted
        }
        Case::Copy if !destroy => {
            m.command(worker, key, Publish).unwrap();
            for p in [Cpu, Dma] {
                m.evidence(key, Invalidate(p)).unwrap();
            }
            m.command(worker, key, Reclaim).unwrap();
            Outcome::Committed
        }
        Case::Copy | Case::Late => {
            if matches!(case, Case::Copy) {
                assert_eq!(m.command(worker, key, Publish), Err(Fault::Denied));
            }
            m.command(worker, key, Recover).unwrap();
            Outcome::Aborted
        }
        Case::Acks | Case::Forward => {
            m.command(
                worker,
                key,
                if matches!(case, Case::Forward) {
                    Recover
                } else {
                    Reclaim
                },
            )
            .unwrap();
            Outcome::Committed
        }
    };
    let r = m.deliver(worker, key).unwrap();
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
    m.acknowledge(worker, r).unwrap();
    if destroy {
        m.release(worker).unwrap();
    }
}

fn backpressure() {
    let (mut m, w) = Machine::new(16, OWNER);
    let key = m.close(w).unwrap();
    m.command(w, key, Begin).unwrap();
    let stop = m.suspend().unwrap();
    for end in [7, 16] {
        assert_eq!(m.arrive(Signal(key, Bytes(end))), Ok(Buffered));
    }
    let last = Signal(key, CopyFence(true));
    assert_eq!(m.arrive(last), Err(Fault::Busy));
    m.executor_fenced(stop).unwrap();
    let worker = m.resume(OWNER).unwrap();
    assert_eq!(m.replay_next(), Ok(Signal(key, Bytes(7))));
    assert_eq!(m.evidence(key, CopyFence(true)), Err(Fault::Busy));
    assert_eq!(m.arrive(last), Err(Fault::Busy));
    assert_eq!(m.replay_next(), Ok(Signal(key, Bytes(16))));
    assert_eq!(m.arrive(last), Ok(Applied));
    assert_eq!(m.inspect(worker), Ok((Some(key), Progress::Verified)));
    assert_eq!(m.arrive(last), Err(Fault::Phase));
}

fn report() -> String {
    let mut count = 0;
    for case in [
        Case::Writes,
        Case::Copy,
        Case::Late,
        Case::Acks,
        Case::Forward,
    ] {
        for reverse in [false, true] {
            if reverse && matches!(case, Case::Copy | Case::Late) {
                continue;
            }
            for fence in 0..=2 {
                for restart in 0..=2 {
                    for destroy in [false, true] {
                        run(case, reverse, fence, restart, destroy);
                        count += 1;
                    }
                }
            }
        }
    }
    backpressure();
    format!("{count} double-stop schedules, {} retained events matched uninterrupted effects\nfull FIFO refused copy fence, ordered retry verified\n",count*2)
}
fn main() {
    print!("{}", report());
}
#[test]
fn retained_matrix() {
    assert_eq!(report(), include_str!("../evidence/inbox.txt"));
}

#[test]
fn reject_out_of_order_and_stale_attempts() {
    let (mut m, w, old, _) = setup(Case::Copy, false);
    m.evidence(old, CopyFence(false)).unwrap();
    m.command(w, old, Recover).unwrap();
    let receipt = m.deliver(w, old).unwrap();
    m.acknowledge(w, receipt).unwrap();
    let key = m.close(w).unwrap();
    m.command(w, key, Begin).unwrap();
    m.suspend().unwrap();
    assert_eq!(m.arrive(Signal(old, Bytes(16))), Err(Fault::Stale));
    assert_eq!(m.arrive(Signal(key, Invalidate(Cpu))), Err(Fault::Phase));
    assert_eq!(m.arrive(Signal(key, Bytes(17))), Err(Fault::Range));
    let progress = Signal(key, Bytes(7));
    m.arrive(progress).unwrap();
    assert_eq!(m.arrive(progress), Err(Fault::Stale));
    assert_eq!(m.arrive(Signal(key, Bytes(6))), Err(Fault::Range));
    assert_eq!(m.buffered(), 1);

    let (mut n, _, k, _) = setup(Case::Copy, false);
    n.suspend().unwrap();
    n.arrive(Signal(k, CopyFence(false))).unwrap();
    assert_eq!(n.arrive(Signal(k, Bytes(16))), Err(Fault::Phase));
    assert_eq!(n.arrive(Signal(k, CopyFence(true))), Err(Fault::Phase));
}

#[test]
fn reject_foreign_and_repeated_finals() {
    let (mut m, _, _, events) = setup(Case::Writes, false);
    let (_, _, _, foreign) = setup(Case::Writes, false);
    let Final(_, ticket) = events[0] else {
        unreachable!()
    };
    m.suspend().unwrap();
    assert_eq!(m.arrive(foreign[0]), Err(Fault::Stale));
    assert_eq!(m.arrive(Final(Dma, ticket)), Err(Fault::Stale));
    assert_eq!(m.arrive(events[0]), Ok(Buffered));
    assert_eq!(m.arrive(events[0]), Err(Fault::Stale));
    assert_eq!(m.buffered(), 1);
}

#[test]
fn already_applied_receipts_are_rejected() {
    let (mut m, _, _, events) = setup(Case::Forward, false);
    m.arrive(events[0]).unwrap();
    let stop = m.suspend().unwrap();
    assert_eq!(m.arrive(events[0]), Err(Fault::Phase));
    assert_eq!(m.buffered(), 0);
    assert_eq!(m.arrive(events[1]), Ok(Buffered));
    m.executor_fenced(stop).unwrap();
    m.resume(OWNER).unwrap();
    assert_eq!(m.replay_next(), Ok(events[1]));
}

#[test]
fn old_port_ticket_cannot_replace_current_write() {
    let (mut m, _) = Machine::new(8, OWNER);
    let first = m.post(Cpu, 0, &[1]).unwrap();
    m.settle(Cpu, first).unwrap();
    let next = m.post(Cpu, 0, &[2]).unwrap();
    m.suspend().unwrap();
    assert_eq!(m.arrive(Final(Cpu, first)), Err(Fault::Stale));
    assert_eq!(m.arrive(Final(Cpu, next)), Ok(Buffered));
}
