//! Warm controller restart for the one-object fixture. Only the worker
//! goes away. The supervisor, Fabric, endpoint records and result sink
//! remain powered. Methods on Machine are trusted hardware inputs.
//! No mutable reference to the protected Fabric escapes this boundary.
pub mod executor;
pub mod inbox;
use super::{Access, Attempt, Fabric, Fault, Gate, Outcome, Port, Ticket};
use executor::Pipeline;
use inbox::Inbox;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Worker {
    machine: u64,
    owner: u64,
    incarnation: u64,
}

/// A stop request names exactly one execution to fence.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Stop(Worker);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Execution {
    Running,
    Suspended,
    Fenced,
}

/// Stable across worker incarnations. Attempt numbers never wrap.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Key {
    machine: u64,
    generation: u64,
    epoch: u64,
    attempt: Attempt,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Posted(u64, Ticket);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct ResultRecord {
    pub key: Key,
    pub outcome: Outcome,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Receipt(ResultRecord);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Command {
    Begin,
    Interrupt,
    Publish,
    Reclaim,
    Recover,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Evidence {
    Progress(usize),
    CopyFence(bool),
    Invalidate(Port),
}

/// The replacement execution reconstructs its continuation from this
/// protected projection. No caller-supplied checkpoint is installed.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Progress {
    Idle,
    Drain,
    Copy { prefix: usize, timed_out: bool },
    Verified,
    Discard,
    Published([bool; 2]),
    Forward([bool; 2]),
    Pending(Outcome),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Machine {
    fabric: Fabric,
    worker: Worker,
    execution: Execution,
    pipeline: Pipeline,
    inbox: Inbox,
    active: Option<Key>,
    pending: Option<ResultRecord>,
    // A single in-order consumer needs just its last accepted attempt.
    sink: Option<ResultRecord>,
    deliveries: u64,
}

impl Machine {
    pub fn new(size: usize, owner: u64) -> (Self, Worker) {
        let machine = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("fixture identity exhausted");
        let worker = Worker {
            machine,
            owner,
            incarnation: 0,
        };
        (
            Self {
                fabric: Fabric::new(size, false),
                worker,
                execution: Execution::Running,
                pipeline: Pipeline::default(),
                inbox: Inbox::default(),
                active: None,
                pending: None,
                sink: None,
                deliveries: 0,
            },
            worker,
        )
    }
    pub fn fabric(&self) -> &Fabric {
        &self.fabric
    }
    pub fn sink(&self) -> (Option<ResultRecord>, u64) {
        (self.sink, self.deliveries)
    }

    fn executing(&self) -> Result<(), Fault> {
        if self.execution != Execution::Running {
            return Err(Fault::Busy);
        }
        Ok(())
    }
    // Resume is separate from replay. Give retained events priority
    // over new work, while still allowing another supervisor stop.
    fn running(&self) -> Result<(), Fault> {
        self.executing()?;
        if self.buffered() != 0 {
            return Err(Fault::Busy);
        }
        Ok(())
    }
    fn authorize(&self, w: Worker) -> Result<(), Fault> {
        self.running()?;
        if w != self.worker {
            return Err(Fault::Stale);
        }
        Ok(())
    }
    fn idle(&self) -> Result<(), Fault> {
        self.running()?;
        if self.active.is_some() {
            return Err(Fault::Busy);
        }
        Ok(())
    }
    fn current(&self, key: Key) -> Result<(), Fault> {
        self.running()?;
        self.check_key(key)
    }
    fn check_key(&self, key: Key) -> Result<(), Fault> {
        if self.active != Some(key) {
            return Err(Fault::Stale);
        }
        if self.pending.is_some() {
            return Err(Fault::Phase);
        }
        Ok(())
    }

    pub fn suspend(&mut self) -> Result<Stop, Fault> {
        self.executing()?;
        self.execution = Execution::Suspended;
        Ok(Stop(self.worker))
    }
    /// Complete the stop only after the modeled executor is empty.
    /// This never fences DMA, drains a CPU store or completes a copy.
    pub fn executor_fenced(&mut self, stop: Stop) -> Result<(), Fault> {
        if stop.0 != self.worker {
            return Err(Fault::Stale);
        }
        if self.execution != Execution::Suspended {
            return Err(Fault::Phase);
        }
        self.pipeline.require_empty()?;
        self.execution = Execution::Fenced;
        Ok(())
    }
    pub fn resume(&mut self, owner: u64) -> Result<Worker, Fault> {
        if self.execution != Execution::Fenced {
            return Err(Fault::Busy);
        }
        if owner != self.worker.owner {
            return Err(Fault::Denied);
        }
        self.worker.incarnation = self
            .worker
            .incarnation
            .checked_add(1)
            .ok_or(Fault::Exhausted)?;
        self.execution = Execution::Running;
        Ok(self.worker)
    }
    pub fn inspect(&self, w: Worker) -> Result<(Option<Key>, Progress), Fault> {
        self.authorize(w)?;
        let phase = if let Some(result) = self.pending {
            Progress::Pending(result.outcome)
        } else {
            match self.fabric.gate {
                Gate::Open => Progress::Idle,
                Gate::Drain(_) => Progress::Drain,
                Gate::Copy {
                    prefix, timed_out, ..
                } => Progress::Copy { prefix, timed_out },
                Gate::Verified(_) => Progress::Verified,
                Gate::Discard(_) => Progress::Discard,
                Gate::Published(_, acks) => Progress::Published(acks),
                Gate::Forward(_, acks) => Progress::Forward(acks),
            }
        };
        Ok((self.active, phase))
    }

    // A single atomic endpoint event posts the whole write. Rejected
    // payloads fail issue before any pin becomes visible.
    pub fn post(&mut self, p: Port, offset: usize, data: &[u8]) -> Result<Posted, Fault> {
        self.idle()?;
        let t = self.fabric.issue(
            p,
            self.fabric.generation(),
            Access::Write,
            offset,
            data.len(),
        )?;
        self.fabric.prepare(t)?;
        self.fabric.reply_write(t, data)?;
        Ok(Posted(self.worker.machine, t))
    }
    pub fn settle(&mut self, p: Port, posted: Posted) -> Result<(), Fault> {
        self.running()?;
        self.apply_final(p, posted)
    }
    fn apply_final(&mut self, p: Port, posted: Posted) -> Result<(), Fault> {
        if posted.0 != self.worker.machine {
            return Err(Fault::Stale);
        }
        self.fabric.fence(p, posted.1)
    }
    /// Independent policy input is available even during suspension.
    pub fn destroy(&mut self) {
        self.fabric.destroy()
    }
    pub fn release(&mut self, w: Worker) -> Result<(), Fault> {
        self.authorize(w)?;
        self.idle()?;
        self.fabric.release()
    }
    pub fn close(&mut self, w: Worker) -> Result<Key, Fault> {
        self.authorize(w)?;
        self.idle()?;
        let key = Key {
            machine: w.machine,
            generation: self.fabric.generation(),
            epoch: self.fabric.epoch(),
            attempt: self.fabric.close()?,
        };
        self.active = Some(key);
        Ok(key)
    }
    /// Original endpoint events name the work, not the new executor.
    pub fn evidence(&mut self, key: Key, event: Evidence) -> Result<(), Fault> {
        self.running()?;
        self.apply_evidence(key, event)
    }
    fn apply_evidence(&mut self, key: Key, event: Evidence) -> Result<(), Fault> {
        self.check_key(key)?;
        match event {
            Evidence::Progress(end) => self.fabric.copy_to(key.attempt, end),
            Evidence::CopyFence(ok) => self.fabric.copy_fence(key.attempt, ok),
            Evidence::Invalidate(p) => self.fabric.invalidate(key.attempt, p),
        }
    }
    pub fn command(&mut self, w: Worker, key: Key, cmd: Command) -> Result<(), Fault> {
        self.authorize(w)?;
        self.pipeline.require_empty()?;
        self.apply(key, cmd)
    }

    // The serialized API and queued executor share one commit point.
    // Recheck the attempt and phase here, even for previously queued work.
    fn apply(&mut self, key: Key, cmd: Command) -> Result<(), Fault> {
        self.current(key)?;
        let id = key.attempt;
        // The inner compatibility API can publish directly from drain.
        // This path always requires explicit progress and a final fence.
        let outcome = match cmd {
            Command::Begin => match self.fabric.begin_copy(id) {
                Err(Fault::Denied) => Outcome::Aborted,
                other => return other,
            },
            Command::Interrupt => return self.fabric.interrupt(id),
            Command::Publish => {
                if self.fabric.gate != Gate::Verified(id) {
                    return Err(Fault::Phase);
                }
                return self.fabric.publish(id);
            }
            Command::Reclaim => {
                self.fabric.reclaim(id)?;
                Outcome::Committed
            }
            Command::Recover => self.fabric.recover(id)?,
        };
        // Same exclusive event as release. The outer gate remains closed
        // until a matching acknowledgement retires this result.
        self.pending = Some(ResultRecord { key, outcome });
        Ok(())
    }

    /// Delivery and acknowledgement are separate crash boundaries.
    /// Redelivery returns the same receipt without a second sink effect.
    pub fn deliver(&mut self, w: Worker, key: Key) -> Result<Receipt, Fault> {
        self.authorize(w)?;
        self.pipeline.require_empty()?;
        let result = self.pending.ok_or(Fault::Phase)?;
        if result.key != key {
            return Err(Fault::Stale);
        }
        if self.sink != Some(result) {
            self.sink = Some(result);
            self.deliveries += 1;
        }
        Ok(Receipt(result))
    }
    pub fn acknowledge(&mut self, w: Worker, receipt: Receipt) -> Result<(), Fault> {
        self.authorize(w)?;
        self.pipeline.require_empty()?;
        if self.pending != Some(receipt.0) || self.sink != Some(receipt.0) {
            return Err(Fault::Stale);
        }
        self.pending = None;
        self.active = None;
        Ok(())
    }
}

#[test]
fn exhausted_incarnation_stays_fenced() {
    let (mut m, _) = Machine::new(8, 102);
    m.worker.incarnation = u64::MAX;
    let stop = m.suspend().unwrap();
    m.executor_fenced(stop).unwrap();
    assert_eq!(m.resume(102), Err(Fault::Exhausted));
    assert_eq!(m.execution, Execution::Fenced);
}
