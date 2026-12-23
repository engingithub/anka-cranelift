//! Stop the executor in every occupancy pattern around each command.
//! A synchronous run is the oracle for committed effects. Noncommitted
//! commands must leave the same record as a run without the command.
use mcpur2::{
    restart::{executor::Disposition::*, *},
    Fault, Outcome, Port,
};
use Command::*;
use Evidence::{CopyFence, Invalidate};
use Port::{Cpu, Dma};

const OWNER: u64 = 102;
fn setup(cmd: Command) -> (Machine, Worker, Key) {
    let (mut m, w) = Machine::new(16, OWNER);
    let key = m.close(w).unwrap();
    if cmd != Begin {
        m.command(w, key, Begin).unwrap();
        m.evidence(key, Evidence::Progress(8)).unwrap();
        if cmd != Interrupt {
            if cmd == Recover {
                m.evidence(key, CopyFence(false)).unwrap();
            } else {
                m.evidence(key, Evidence::Progress(16)).unwrap();
                m.evidence(key, CopyFence(true)).unwrap();
                if cmd == Reclaim {
                    m.command(w, key, Publish).unwrap();
                    m.evidence(key, Invalidate(Cpu)).unwrap();
                    m.evidence(key, Invalidate(Dma)).unwrap();
                }
            }
        }
    }
    (m, w, key)
}

fn run(cmd: Command, mask: u8, destroy: bool) -> usize {
    let (mut m, w, key) = setup(cmd);
    let (mut oracle, ow, okey) = setup(cmd);
    let mut expected = Vec::new();
    let mut tokens = Vec::new();
    // Oldest slot holds the command under test. Younger entries are
    // speculative repeats. None may commit once suspension begins.
    let mut head = None;
    if mask & 4 != 0 {
        let t = m.enqueue(w, key, cmd).unwrap();
        m.dispatch(t).unwrap();
        head = Some(t);
        tokens.push(t);
        expected.push(Completed(t, Ok(())));
    }
    // Queue the next entry before committing the head. Once a terminal
    // result is pending no further enqueues are legal.
    let second = if mask & 3 != 0 {
        let t = m.enqueue(w, key, cmd).unwrap();
        tokens.push(t);
        expected.push(Cancelled(t));
        Some(t)
    } else {
        None
    };
    if let Some(t) = head {
        m.commit(t).unwrap();
        oracle.command(ow, okey, cmd).unwrap();
    }
    if mask & 2 != 0 {
        m.dispatch(second.unwrap()).unwrap();
    }
    if mask & 3 == 3 {
        let result = m.enqueue(w, key, cmd);
        if mask == 7 && matches!(cmd, Reclaim | Recover) {
            assert_eq!(result, Err(Fault::Phase));
        } else {
            let t = result.unwrap();
            tokens.push(t);
            expected.push(Cancelled(t));
        }
    }
    if mask != 0 {
        assert_eq!(m.command(w, key, cmd), Err(Fault::Busy));
        assert_eq!(m.deliver(w, key), Err(Fault::Busy));
    }
    let stop = m.suspend().unwrap();
    if destroy {
        m.destroy();
        oracle.destroy();
    }
    assert_eq!(m.enqueue(w, key, cmd), Err(Fault::Busy));
    for &t in &tokens {
        assert_eq!(m.dispatch(t), Err(Fault::Busy));
        assert_eq!(m.commit(t), Err(Fault::Busy));
        assert_eq!(m.retire(t), Err(Fault::Busy));
    }
    for disposition in &expected {
        assert_eq!(m.executor_fenced(stop), Err(Fault::Busy));
        assert_eq!(m.resume(OWNER), Err(Fault::Busy));
        assert_eq!(m.drain_executor(stop), Ok(*disposition));
    }
    assert_eq!(m.drain_executor(stop), Err(Fault::Phase));
    assert_eq!(m.resume(OWNER), Err(Fault::Busy));
    m.executor_fenced(stop).unwrap();
    let next = m.resume(OWNER).unwrap();
    assert_eq!(
        m.inspect(next).unwrap(),
        (Some(key), oracle.inspect(ow).unwrap().1)
    );
    assert_eq!(m.fabric(), oracle.fabric());
    for &t in &tokens {
        assert_eq!(m.dispatch(t), Err(Fault::Stale));
        assert_eq!(m.commit(t), Err(Fault::Stale));
        assert_eq!(m.retire(t), Err(Fault::Stale));
    }
    // Drive the retained work to a disposition using only rediscovered
    // state. A faulted publication changes phase before returning Denied.
    for _ in 0..10 {
        let (active, phase) = m.inspect(next).unwrap();
        assert_eq!(active, Some(key));
        match phase {
            Progress::Drain => m.command(next, key, Begin).unwrap(),
            Progress::Copy { prefix, .. } => {
                if prefix < 16 {
                    m.evidence(key, Evidence::Progress(16)).unwrap();
                }
                m.evidence(key, CopyFence(true)).unwrap();
            }
            Progress::Verified => {
                let result = m.command(next, key, Publish);
                assert_eq!(result, if destroy { Err(Fault::Denied) } else { Ok(()) });
            }
            Progress::Discard => m.command(next, key, Recover).unwrap(),
            Progress::Published(acks) => {
                for (i, p) in [Cpu, Dma].into_iter().enumerate() {
                    if !acks[i] {
                        m.evidence(key, Invalidate(p)).unwrap();
                    }
                }
                m.command(next, key, Reclaim).unwrap();
            }
            Progress::Pending(outcome) => {
                let switched = cmd == Reclaim || (cmd == Publish && mask & 4 != 0);
                let abort =
                    cmd == Recover || (cmd == Interrupt && mask & 4 != 0) || (destroy && !switched);
                assert_eq!(
                    outcome,
                    if abort {
                        Outcome::Aborted
                    } else {
                        Outcome::Committed
                    }
                );
                let ack = m.deliver(next, key).unwrap();
                assert_eq!(m.deliver(next, key), Ok(ack));
                assert_eq!(m.sink().1, 1);
                m.acknowledge(next, ack).unwrap();
                if destroy {
                    m.release(next).unwrap();
                }
                return expected.len();
            }
            _ => panic!("unexpected continuation {phase:?}"),
        }
    }
    panic!("unfinished {cmd:?} mask={mask}")
}

fn report() -> String {
    let mut blocked = 0;
    let mut schedules = 0;
    for cmd in [Begin, Interrupt, Publish, Reclaim, Recover] {
        for mask in 0..8 {
            for destroy in [false, true] {
                blocked += run(cmd, mask, destroy);
                schedules += 1;
            }
        }
    }
    format!("5 commands x 8 requested masks x 2 destruction choices = {schedules} schedules\n{blocked} premature fences refused\n")
}
fn main() {
    print!("{}", report());
}

#[test]
fn fence_matrix() {
    assert_eq!(report(), include_str!("../evidence/executor.txt"));
}

#[test]
fn stalled_status_and_stale_tokens_cannot_overwrite_work() {
    let (mut m, w, key) = setup(Begin);
    let a = m.enqueue(w, key, Begin).unwrap();
    assert_eq!(m.enqueue(w, key, Publish), Err(Fault::Busy));
    m.dispatch(a).unwrap();
    let b = m.enqueue(w, key, Interrupt).unwrap();
    assert_eq!(m.dispatch(b), Err(Fault::Busy));
    assert_eq!(m.commit(b), Err(Fault::Stale));
    m.commit(a).unwrap();
    assert_eq!(m.dispatch(a), Err(Fault::Stale));
    m.dispatch(b).unwrap();
    assert_eq!(m.commit(b), Err(Fault::Busy));
    assert_eq!(
        m.inspect(w).unwrap().1,
        Progress::Copy {
            prefix: 0,
            timed_out: false
        }
    );
    assert_eq!(m.retire(b), Err(Fault::Stale));
    assert_eq!(m.retire(a), Ok(Completed(a, Ok(()))));
    assert_eq!(m.commit(a), Err(Fault::Stale));
    m.commit(b).unwrap();
    assert_eq!(m.retire(b), Ok(Completed(b, Ok(()))));
    assert_eq!(m.retire(b), Err(Fault::Stale));
    assert_eq!(
        m.inspect(w).unwrap().1,
        Progress::Copy {
            prefix: 0,
            timed_out: true
        }
    );
}

#[test]
fn revocation_is_rechecked_at_commit() {
    let (mut m, w, key) = setup(Publish);
    let t = m.enqueue(w, key, Publish).unwrap();
    m.dispatch(t).unwrap();
    m.destroy();
    m.commit(t).unwrap();
    let stop = m.suspend().unwrap();
    assert_eq!(m.drain_executor(stop), Ok(Completed(t, Err(Fault::Denied))));
    m.executor_fenced(stop).unwrap();
    let next = m.resume(OWNER).unwrap();
    assert_eq!(m.inspect(next), Ok((Some(key), Progress::Discard)));
    assert_eq!(m.fabric().epoch(), 0);
    m.command(next, key, Recover).unwrap();
    assert_eq!(
        m.inspect(next),
        Ok((Some(key), Progress::Pending(Outcome::Aborted)))
    );
}

#[test]
fn executor_fence_leaves_device_ticket_live() {
    let (mut m, w) = Machine::new(16, OWNER);
    let debt = m.post(Dma, 3, &[0xee]).unwrap();
    let key = m.close(w).unwrap();
    let t = m.enqueue(w, key, Begin).unwrap();
    m.dispatch(t).unwrap();
    let stop = m.suspend().unwrap();
    assert_eq!(m.drain_executor(stop), Ok(Cancelled(t)));
    m.executor_fenced(stop).unwrap();
    let next = m.resume(OWNER).unwrap();
    let current = m.enqueue(next, key, Begin).unwrap();
    let next_stop = m.suspend().unwrap();
    assert_eq!(m.drain_executor(stop), Err(Fault::Stale));
    assert_eq!(m.drain_executor(next_stop), Ok(Cancelled(current)));
    m.executor_fenced(next_stop).unwrap();
    let worker = m.resume(OWNER).unwrap();
    assert_eq!(m.command(worker, key, Begin), Err(Fault::Busy));
    m.settle(Dma, debt).unwrap();
    m.command(worker, key, Begin).unwrap();
    m.evidence(key, Evidence::Progress(16)).unwrap();
    assert_eq!(m.fabric().images()[1].data[3], 0xee);
}

#[test]
fn copy_engine_is_independent_of_executor() {
    let (mut m, w, key) = setup(Interrupt);
    let t = m.enqueue(w, key, Interrupt).unwrap();
    m.dispatch(t).unwrap();
    m.commit(t).unwrap();
    let stop = m.suspend().unwrap();
    assert_eq!(m.drain_executor(stop), Ok(Completed(t, Ok(()))));
    m.executor_fenced(stop).unwrap();
    let next = m.resume(OWNER).unwrap();
    assert_eq!(m.command(next, key, Recover), Err(Fault::Busy));
    m.evidence(key, Evidence::Progress(16)).unwrap();
    m.evidence(key, CopyFence(true)).unwrap();
    m.command(next, key, Recover).unwrap();
    assert_eq!(
        m.inspect(next),
        Ok((Some(key), Progress::Pending(Outcome::Aborted)))
    );
}
