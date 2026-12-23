//! Standalone Anka64 CPU and Fabric experiments. No hosted OS bridge.
pub mod boot;
pub mod cpu;
pub mod restart;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Fetch,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Range,
    Denied,
    Busy,
    Stale,
    Phase,
    Exhausted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Refused,
    Deferred,
    Published,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub data: Vec<u8>,
    pub initialized: Vec<bool>,
    pub tags: Vec<bool>,
}
impl Image {
    pub fn clean(size: usize) -> Self {
        Self {
            data: vec![0; size],
            initialized: vec![false; size],
            tags: vec![false; size.div_ceil(8)],
        }
    }
    fn store(&mut self, r: Range<usize>, data: &[u8]) {
        self.data[r.clone()].copy_from_slice(data);
        self.initialized[r.clone()].fill(true);
        self.tags[r.start / 8..=(r.end - 1) / 8].fill(false);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Cpu,
    Dma,
}

// The port is part of the identity even when both counters equal one.
// The harness owns the endpoints. There is no guest ticket constructor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    port: Port,
    number: u64,
}
impl Ticket {
    pub fn number(self) -> u64 {
        self.number
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempt(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Aborted,
    Committed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    Open,
    Drain(Attempt),
    Copy {
        id: Attempt,
        prefix: usize,
        timed_out: bool,
    },
    Verified(Attempt),
    Discard(Attempt),
    Published(Attempt, [bool; 2]),
    Forward(Attempt, [bool; 2]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pin {
    ticket: Ticket,
    posted: Option<Vec<u8>>,
    generation: u64,
    epoch: u64,
    side: usize,
    span: Range<usize>,
    prepared: bool,
    access: Access,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    Granted,
    Revoked,
    Closing,
    Released,
    Fresh,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fabric {
    // Immutable instruction attributes travel with this code object through
    // grant cloning. No address-only cache survives retirement.
    byte_sites: Option<boot::entry::protected::byte::Sites>,
    // ROM2 private mappings bind each physical object to a context.
    owner: Option<u64>,
    // First of two adjacent physical windows, fixed at provisioning.
    origin: usize,
    images: [Image; 2],
    side: usize,
    epoch: u64,
    generation: u64,
    stage: Stage,
    sealed: bool,
    last: [u64; 2],
    pins: [Option<Pin>; 2],
    gate: Gate,
    attempt: u64,
}

impl Fabric {
    /// Boot provisioning has no guest-visible writable phase. Unlike
    /// migration markers, code starts without synthetic pointer tags.
    pub fn sealed_code(bytes: &[u8]) -> Result<Self, Fault> {
        if bytes.is_empty() || bytes.len() > Self::MAX_IMAGE {
            return Err(Fault::Range);
        }
        let mut code = Self::new(bytes.len(), true);
        code.images[0].store(0..bytes.len(), bytes);
        code.images[1] = Image::clean(bytes.len());
        Ok(code)
    }

    pub const MAX_IMAGE: usize = 4096;

    // Fixture provisioning only. Both physical slots have disjoint 4 KiB windows.
    pub fn new(size: usize, sealed: bool) -> Self {
        assert!(size > 0 && size <= Self::MAX_IMAGE);
        let mut images = [Image::clean(size), Image::clean(size)];
        for (image, marker) in images.iter_mut().zip([0x11, 0x22]) {
            image.data.fill(marker);
            image.initialized.fill(true);
            image.tags[..size / 8].fill(true);
        }
        Self {
            byte_sites: None,
            owner: None,
            origin: Self::MAX_IMAGE,
            images,
            side: 0,
            epoch: 0,
            generation: 1,
            stage: Stage::Granted,
            sealed,
            last: [0; 2],
            pins: [None, None],
            gate: Gate::Open,
            attempt: 0,
        }
    }
    pub fn images(&self) -> &[Image; 2] {
        &self.images
    }
    pub fn base(&self) -> usize {
        self.origin + self.side * Self::MAX_IMAGE
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn live(&self) -> bool {
        self.stage == Stage::Granted
    }
    pub fn ticket(&self, port: Port) -> Option<Ticket> {
        self.pins[port as usize].as_ref().map(|p| p.ticket)
    }

    // The return gate needs the same grant, span and ticket checks as
    // real issue, without reserving a pin or advancing a ticket counter.
    fn preflight(
        &self,
        port: Port,
        generation: u64,
        access: Access,
        offset: usize,
        len: usize,
    ) -> Result<u64, Fault> {
        if !self.live() || generation != self.generation {
            return Err(Fault::Stale);
        }
        let slot = port as usize;
        if self.gate != Gate::Open || self.pins[slot].is_some() {
            return Err(Fault::Busy);
        }
        if matches!(
            (self.sealed, access),
            (true, Access::Write) | (false, Access::Fetch)
        ) {
            return Err(Fault::Denied);
        }
        let end = offset.checked_add(len).ok_or(Fault::Range)?;
        if len == 0 || end > self.images[self.side].data.len() {
            return Err(Fault::Range);
        }
        if port == Port::Dma && access == Access::Fetch {
            return Err(Fault::Denied);
        }
        let number = self.last[slot].checked_add(1).ok_or(Fault::Exhausted)?;
        Ok(number)
    }

    pub fn issue(
        &mut self,
        port: Port,
        generation: u64,
        access: Access,
        offset: usize,
        len: usize,
    ) -> Result<Ticket, Fault> {
        let number = self.preflight(port, generation, access, offset, len)?;
        let slot = port as usize;
        let end = offset + len; // checked by preflight above
        let ticket = Ticket { port, number };
        self.last[slot] = number;
        self.pins[slot] = Some(Pin {
            posted: None,
            ticket,
            generation,
            epoch: self.epoch,
            side: self.side,
            span: offset..end,
            prepared: false,
            access,
        });
        Ok(ticket)
    }
    pub fn prepare(&mut self, t: Ticket) -> Result<usize, Fault> {
        let p = self.pins[t.port as usize]
            .as_mut()
            .filter(|p| p.ticket == t)
            .ok_or(Fault::Stale)?;
        if p.prepared {
            return Err(Fault::Phase);
        }
        if self.stage != Stage::Granted {
            return Err(Fault::Stale);
        }
        p.prepared = true;
        Ok(self.origin + p.side * Self::MAX_IMAGE + p.span.start)
    }
    // Final-effect boundary. No other agent can post writes behind this
    // call. Invalid ticket cannot remove another operation's reservation.
    pub fn finish(&mut self, t: Ticket, payload: Option<&[u8]>) -> Result<Vec<u8>, Fault> {
        let p = self.pins[t.port as usize]
            .as_ref()
            .filter(|p| p.ticket == t)
            .ok_or(Fault::Stale)?;
        // A posted operation already answered. Even revocation cannot
        // turn finish into a second answer or discard the physical debt.
        if p.posted.is_some() {
            return Err(Fault::Phase);
        }
        if !self.live()
            || p.generation != self.generation
            || p.epoch != self.epoch
            || p.side != self.side
        {
            self.pins[t.port as usize] = None;
            return Err(Fault::Stale);
        }
        if !p.prepared {
            return Err(Fault::Phase);
        }
        let image = &mut self.images[p.side];
        let result = match (p.access, payload) {
            (Access::Write, Some(data)) if data.len() == p.span.len() => {
                image.store(p.span.clone(), data);
                Vec::new()
            }
            (Access::Read | Access::Fetch, None) => image.data[p.span.clone()].to_vec(),
            _ => return Err(Fault::Range),
        };
        self.pins[t.port as usize] = None;
        Ok(result)
    }
    pub fn revoke(&mut self) {
        if self.live() {
            self.stage = Stage::Revoked;
            self.generation = self.generation.saturating_add(1);
        }
    }
    pub fn destroy(&mut self) {
        self.byte_sites = None;
        self.revoke();
        if self.stage == Stage::Revoked {
            self.stage = Stage::Closing;
        }
    }
    pub fn release(&mut self) -> Result<(), Fault> {
        if self.stage != Stage::Closing {
            return Err(Fault::Denied);
        }
        if self.gate != Gate::Open || self.pins.iter().any(Option::is_some) {
            return Err(Fault::Busy);
        }
        self.images[self.side] = Image::clean(self.images[self.side].data.len());
        self.stage = Stage::Released;
        Ok(())
    }
    pub fn recreate(&mut self) -> Result<(), Fault> {
        if self.stage != Stage::Released {
            return Err(Fault::Denied);
        }
        let next = self.generation.checked_add(1).ok_or(Fault::Exhausted)?;
        let size = self.images[self.side].data.len();
        let mut fresh = Image::clean(size);
        fresh.store(0..size, &vec![0x44; size]);
        self.images[self.side] = fresh;
        self.generation = next;
        self.stage = Stage::Fresh;
        Ok(())
    }
    /// Acknowledge a prepared write, retaining the actual bytes until
    /// the endpoint confirms visibility. Reads still finish synchronously.
    pub fn reply_write(&mut self, t: Ticket, data: &[u8]) -> Result<(), Fault> {
        if !self.live() {
            return Err(Fault::Stale);
        }
        let p = self.pins[t.port as usize]
            .as_mut()
            .filter(|p| p.ticket == t)
            .ok_or(Fault::Stale)?;
        if !p.prepared || p.posted.is_some() || p.access != Access::Write {
            return Err(Fault::Phase);
        }
        if data.len() != p.span.len() {
            return Err(Fault::Range);
        }
        p.posted = Some(data.to_vec());
        Ok(())
    }

    /// This trusted final may arrive after closure or revocation. It
    /// settles only the captured binding, without consulting a new grant.
    pub fn fence(&mut self, endpoint: Port, t: Ticket) -> Result<(), Fault> {
        let slot = endpoint as usize;
        let p = self.pins[slot]
            .as_ref()
            .filter(|p| p.ticket == t)
            .ok_or(Fault::Stale)?;
        if p.side != self.side || p.epoch != self.epoch {
            return Err(Fault::Stale);
        }
        let data = p.posted.as_ref().ok_or(Fault::Phase)?;
        self.images[p.side].store(p.span.clone(), data);
        self.pins[slot] = None;
        Ok(())
    }

    /// Exclusive access serializes this gate change with either port's
    /// issue. The slots themselves are the census. No detached snapshot.
    pub fn close(&mut self) -> Result<Attempt, Fault> {
        if !self.live() {
            return Err(Fault::Denied);
        }
        if self.gate != Gate::Open {
            return Err(Fault::Busy);
        }
        if self.epoch == u64::MAX {
            return Err(Fault::Exhausted);
        }
        self.attempt = self.attempt.checked_add(1).ok_or(Fault::Exhausted)?;
        let id = Attempt(self.attempt);
        self.gate = Gate::Drain(id);
        Ok(id)
    }

    /// Reserve the private side for a contiguous transfer. Source bytes
    /// are immutable until the gate opens again. Both pins must be idle.
    pub fn begin_copy(&mut self, id: Attempt) -> Result<(), Fault> {
        if self.gate != Gate::Drain(id) {
            return Err(Fault::Stale);
        }
        if self.pins.iter().any(Option::is_some) {
            return Err(Fault::Busy);
        }
        if !self.live() {
            self.gate = Gate::Open;
            return Err(Fault::Denied);
        }
        self.clear_spare();
        self.gate = Gate::Copy {
            id,
            prefix: 0,
            timed_out: false,
        };
        Ok(())
    }

    /// The engine owns the entire transfer. A timeout cannot cancel
    /// already issued work, so progress can still arrive in quarantine.
    pub fn copy_to(&mut self, id: Attempt, end: usize) -> Result<(), Fault> {
        let Gate::Copy {
            id: current,
            prefix,
            timed_out,
        } = self.gate
        else {
            return Err(Fault::Phase);
        };
        if current != id {
            return Err(Fault::Stale);
        }
        let [a, b] = &mut self.images;
        let (source, dest) = if self.side == 0 { (a, b) } else { (b, a) };
        if end <= prefix || end > source.data.len() {
            return Err(Fault::Range);
        }
        dest.data[prefix..end].copy_from_slice(&source.data[prefix..end]);
        dest.initialized[prefix..end].copy_from_slice(&source.initialized[prefix..end]);
        // A short trailing cell can never carry a valid pointer tag.
        // Advance authority only for complete, initialized cells.
        let cells = end / 8;
        dest.tags[prefix / 8..cells].copy_from_slice(&source.tags[prefix / 8..cells]);
        self.gate = Gate::Copy {
            id,
            prefix: end,
            timed_out,
        };
        Ok(())
    }

    /// A trusted final fence consumes engine custody, even on failure.
    /// A short report, bad metadata or a late success selects discard.
    pub fn copy_fence(&mut self, id: Attempt, success: bool) -> Result<(), Fault> {
        let Gate::Copy {
            id: current,
            prefix,
            timed_out,
        } = self.gate
        else {
            return Err(Fault::Phase);
        };
        if current != id {
            return Err(Fault::Stale);
        }
        let complete = prefix == self.images[self.side].data.len();
        self.gate = if success && !timed_out && complete && self.images[0] == self.images[1] {
            Gate::Verified(id)
        } else {
            Gate::Discard(id)
        };
        Ok(())
    }

    /// Fail at a controller boundary. No interruption is itself a fence.
    pub fn interrupt(&mut self, id: Attempt) -> Result<(), Fault> {
        if id.0 != self.attempt {
            return Err(Fault::Stale);
        }
        self.gate = match self.gate {
            Gate::Copy {
                prefix,
                timed_out: false,
                ..
            } => Gate::Copy {
                id,
                prefix,
                timed_out: true,
            },
            Gate::Verified(_) => Gate::Discard(id),
            Gate::Published(_, acks) => Gate::Forward(id, acks),
            _ => return Err(Fault::Phase),
        };
        Ok(())
    }

    /// The original synchronous path runs the very same transfer to
    /// completion. An explicit transfer must supply its own final fence.
    pub fn publish(&mut self, id: Attempt) -> Result<(), Fault> {
        if id.0 != self.attempt {
            return Err(Fault::Stale);
        }
        if self.gate == Gate::Drain(id) {
            self.begin_copy(id)?;
            self.copy_to(id, self.images[self.side].data.len())?;
            self.copy_fence(id, true)?;
        }
        if self.gate != Gate::Verified(id) {
            return Err(Fault::Phase);
        }
        // Revalidate at the switch. Verification and publication can
        // be separated by other controller events.
        if !self.live() || self.images[0] != self.images[1] {
            self.gate = Gate::Discard(id);
            return Err(Fault::Denied);
        }
        let old = self.side;
        self.side = 1 - old;
        self.epoch += 1;
        self.gate = Gate::Published(id, [false; 2]);
        Ok(())
    }
    pub fn invalidate(&mut self, id: Attempt, endpoint: Port) -> Result<(), Fault> {
        let (Gate::Published(current, acks) | Gate::Forward(current, acks)) = &mut self.gate else {
            return Err(Fault::Phase);
        };
        if *current != id {
            return Err(Fault::Stale);
        }
        let ack = &mut acks[endpoint as usize];
        if *ack {
            return Err(Fault::Phase);
        }
        *ack = true;
        Ok(())
    }
    pub fn reclaim(&mut self, id: Attempt) -> Result<(), Fault> {
        let Gate::Published(current, acks) = self.gate else {
            return Err(Fault::Phase);
        };
        if current != id {
            return Err(Fault::Stale);
        }
        if acks != [true, true] {
            return Err(Fault::Busy);
        }
        self.clear_spare();
        self.gate = Gate::Open;
        Ok(())
    }

    /// Trusted recovery worker in this single-object fixture. The active
    /// side determines the scrub target. Never select it from caller data.
    pub fn recover(&mut self, id: Attempt) -> Result<Outcome, Fault> {
        if id.0 != self.attempt {
            return Err(Fault::Stale);
        }
        let outcome = match self.gate {
            Gate::Discard(_) => Outcome::Aborted,
            Gate::Forward(_, [true, true]) => Outcome::Committed,
            Gate::Forward(..) | Gate::Copy { .. } => return Err(Fault::Busy),
            _ => return Err(Fault::Phase),
        };
        self.clear_spare();
        self.gate = Gate::Open;
        Ok(outcome)
    }

    fn clear_spare(&mut self) {
        let old = 1 - self.side;
        self.images[old] = Image::clean(self.images[old].data.len());
    }
    /// FM16.01 synchronous compatibility path for the uncached fixture.
    pub fn relocate(&mut self) -> Decision {
        if !self.live() || self.epoch == u64::MAX || self.attempt == u64::MAX {
            return Decision::Refused;
        }
        if self.gate != Gate::Open || self.pins.iter().any(Option::is_some) {
            return Decision::Deferred;
        }
        let id = self.close().unwrap();
        self.publish(id).unwrap();
        self.invalidate(id, Port::Cpu).unwrap();
        self.invalidate(id, Port::Dma).unwrap();
        self.reclaim(id).unwrap();
        Decision::Published
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_and_rights() {
        let mut f = Fabric::new(64, false);
        for (o, n) in [(0, 0), (61, 4), (usize::MAX, 2)] {
            assert_eq!(f.issue(Port::Cpu, 1, Access::Read, o, n), Err(Fault::Range));
        }
        assert_eq!(
            f.issue(Port::Cpu, 1, Access::Fetch, 0, 4),
            Err(Fault::Denied)
        );
        assert_eq!(
            Fabric::new(64, true).issue(Port::Cpu, 1, Access::Write, 0, 4),
            Err(Fault::Denied)
        );
        assert_eq!(f.ticket(Port::Cpu), None);
    }

    #[test]
    fn wrong_ticket_phase_or_payload_cannot_steal_pin() {
        let mut f = Fabric::new(64, false);
        let t = f.issue(Port::Cpu, 1, Access::Write, 7, 2).unwrap();
        assert_eq!(f.finish(t, None), Err(Fault::Phase));
        assert_eq!(f.prepare(t), Ok(4103));
        assert_eq!(f.prepare(t), Err(Fault::Phase));
        assert_eq!(f.finish(t, Some(&[1])), Err(Fault::Range));
        assert_eq!(f.issue(Port::Cpu, 1, Access::Read, 0, 4), Err(Fault::Busy));
        f.finish(t, Some(&[1, 2])).unwrap();
        assert_eq!(&f.images[0].tags[..3], &[false, false, true]);
        let next = f.issue(Port::Cpu, 1, Access::Read, 0, 4).unwrap();
        assert_eq!(f.finish(t, None), Err(Fault::Stale));
        assert_eq!(f.ticket(Port::Cpu), Some(next));
    }

    #[test]
    fn exhausted_counters_do_not_wrap() {
        let mut f = Fabric::new(64, false);
        f.epoch = u64::MAX;
        f.last = [u64::MAX; 2];
        f.generation = u64::MAX;
        let before = f.clone();
        assert_eq!(f.relocate(), Decision::Refused);
        assert_eq!(
            f.issue(Port::Cpu, u64::MAX, Access::Read, 0, 1),
            Err(Fault::Exhausted)
        );
        assert_eq!(before, f);
        f.destroy();
        f.release().unwrap();
        assert_eq!(f.recreate(), Err(Fault::Exhausted));
        assert!(!f.live());
    }

    #[test]
    fn movement_preserves_sidecars_and_changes_only_epoch() {
        let mut f = Fabric::new(64, false);
        f.images[0].initialized[0] = false;
        f.images[0].tags[0] = false;
        let image = f.images[0].clone();
        for n in 1..=2 {
            assert_eq!(f.relocate(), Decision::Published);
            assert_eq!(f.images[f.side], image);
            assert_eq!(f.images[1 - f.side], Image::clean(64));
            assert_eq!((f.generation, f.epoch), (1, n));
        }
    }

    #[test]
    fn revoked_before_prepare_requires_final_settlement() {
        let mut f = Fabric::new(64, false);
        let t = f.issue(Port::Cpu, 1, Access::Read, 0, 4).unwrap();
        f.revoke();
        assert_eq!(f.prepare(t), Err(Fault::Stale));
        assert_eq!(f.release(), Err(Fault::Denied));
        f.destroy();
        assert_eq!(f.release(), Err(Fault::Busy));
        assert_eq!(f.finish(t, None), Err(Fault::Stale));
        f.release().unwrap();
        f.recreate().unwrap();
        for g in [1, 3] {
            assert_eq!(f.issue(Port::Cpu, g, Access::Read, 0, 4), Err(Fault::Stale));
        }
    }
}

#[cfg(test)]
mod concurrent {
    use super::*;
    use Port::{Cpu, Dma};

    fn post(f: &mut Fabric, p: Port, value: u8) -> Ticket {
        let t = f.issue(p, 1, Access::Write, 0, 1).unwrap();
        f.prepare(t).unwrap();
        f.reply_write(t, &[value]).unwrap();
        t
    }

    #[test]
    fn identity_includes_endpoint_and_ticket() {
        let mut f = Fabric::new(32, false);
        let c = post(&mut f, Cpu, 1);
        let d = post(&mut f, Dma, 2);
        assert_eq!(c.number(), d.number());
        let snapshot = f.clone();
        assert_eq!(f.fence(Cpu, d), Err(Fault::Stale));
        assert_eq!(f.fence(Dma, c), Err(Fault::Stale));
        assert_eq!(f, snapshot);
        f.fence(Dma, d).unwrap();
        let next = post(&mut f, Dma, 3);
        assert_eq!(f.fence(Dma, d), Err(Fault::Stale));
        assert_eq!(f.ticket(Dma), Some(next));
        f.fence(Cpu, c).unwrap();
        f.fence(Dma, next).unwrap();
        assert_eq!(f.images()[0].data[0], 3);
    }

    #[test]
    fn silent_dma_holds_custody_through_revocation() {
        let mut f = Fabric::new(32, false);
        let d = post(&mut f, Dma, 0xab);
        let id = f.close().unwrap();
        f.destroy();
        let before = f.clone();
        for _ in 0..16 {
            assert_eq!(f.publish(id), Err(Fault::Busy));
            assert_eq!(f.release(), Err(Fault::Busy));
            assert_eq!(f.finish(d, None), Err(Fault::Phase));
        }
        assert_eq!(f, before);
        f.fence(Dma, d).unwrap();
        assert_eq!(f.images()[0].data[0], 0xab);
        assert_eq!(f.publish(id), Err(Fault::Denied));
        assert_eq!((f.base(), f.epoch()), (4096, 0));
        f.release().unwrap();
        assert_eq!(f.images()[0], Image::clean(32));
    }

    #[test]
    fn old_receipt_cannot_clear_next_attempt() {
        let mut f = Fabric::new(32, false);
        let old = f.close().unwrap();
        f.publish(old).unwrap();
        f.invalidate(old, Cpu).unwrap();
        f.invalidate(old, Dma).unwrap();
        f.reclaim(old).unwrap();
        let next = f.close().unwrap();
        assert_eq!(f.publish(old), Err(Fault::Stale));
        f.publish(next).unwrap();
        f.destroy();
        assert_eq!(f.release(), Err(Fault::Busy));
        assert_eq!(f.invalidate(old, Dma), Err(Fault::Stale));
        f.invalidate(next, Cpu).unwrap();
        assert_eq!(f.reclaim(next), Err(Fault::Busy));
        f.invalidate(next, Dma).unwrap();
        assert_eq!(f.reclaim(old), Err(Fault::Stale));
        f.reclaim(next).unwrap();
        assert!(!f.live());
        assert_eq!((f.base(), f.epoch()), (4096, 2));
        f.release().unwrap();
    }

    #[test]
    fn invalid_replies_do_not_retire_or_post() {
        let mut f = Fabric::new(32, false);
        let t = f.issue(Cpu, 1, Access::Write, 0, 1).unwrap();
        assert_eq!(f.reply_write(t, &[0]), Err(Fault::Phase));
        f.prepare(t).unwrap();
        assert_eq!(f.reply_write(t, &[]), Err(Fault::Range));
        assert_eq!(f.fence(Cpu, t), Err(Fault::Phase));
        let d = f.issue(Dma, 1, Access::Read, 0, 1).unwrap();
        f.prepare(d).unwrap();
        assert_eq!(f.reply_write(d, &[0]), Err(Fault::Phase));
        f.revoke();
        assert_eq!(f.reply_write(t, &[0]), Err(Fault::Stale));
        assert_eq!(f.finish(t, None), Err(Fault::Stale));
        assert_eq!(f.finish(d, None), Err(Fault::Stale));
    }

    #[test]
    fn exhaustion_is_local_and_cannot_wrap() {
        let mut f = Fabric::new(32, true);
        assert_eq!(f.issue(Dma, 1, Access::Fetch, 0, 4), Err(Fault::Denied));
        f.last[Cpu as usize] = u64::MAX;
        assert_eq!(f.issue(Cpu, 1, Access::Fetch, 0, 4), Err(Fault::Exhausted));
        assert!(f.issue(Dma, 1, Access::Read, 0, 4).is_ok());
        f.attempt = u64::MAX;
        assert_eq!(f.close(), Err(Fault::Exhausted));
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn damaged_candidate_never_publishes() {
        for after_fence in [false, true] {
            for field in 0..3 {
                let mut f = Fabric::new(16, false);
                let source = f.images[0].clone();
                let id = f.close().unwrap();
                f.begin_copy(id).unwrap();
                f.copy_to(id, 16).unwrap();
                if after_fence {
                    f.copy_fence(id, true).unwrap();
                }
                match field {
                    0 => f.images[1].data[8] ^= 1,
                    1 => f.images[1].initialized[8] = false,
                    _ => f.images[1].tags[1] = false,
                }
                if !after_fence {
                    f.copy_fence(id, true).unwrap();
                }
                assert_eq!(
                    f.publish(id),
                    Err(if after_fence {
                        Fault::Denied
                    } else {
                        Fault::Phase
                    })
                );
                assert_eq!(f.recover(id), Ok(Outcome::Aborted));
                assert_eq!(f.images, [source, Image::clean(16)]);
                assert_eq!((f.base(), f.epoch()), (4096, 0));
            }
        }
    }

    #[test]
    fn stale_engine_reports_and_invalid_ranges_are_inert() {
        let mut f = Fabric::new(16, false);
        let old = f.close().unwrap();
        f.begin_copy(old).unwrap();
        f.copy_fence(old, false).unwrap();
        f.recover(old).unwrap();
        let id = f.close().unwrap();
        f.begin_copy(id).unwrap();
        f.copy_to(id, 7).unwrap();
        let snapshot = f.clone();
        for end in [0, 6, 7, 17, usize::MAX] {
            assert_eq!(f.copy_to(id, end), Err(Fault::Range));
        }
        assert_eq!(f.copy_to(old, 8), Err(Fault::Stale));
        assert_eq!(f.copy_fence(old, true), Err(Fault::Stale));
        assert_eq!(f.interrupt(old), Err(Fault::Stale));
        assert_eq!(f.recover(old), Err(Fault::Stale));
        assert_eq!(snapshot, f);
        f.interrupt(id).unwrap();
        assert_eq!(f.interrupt(id), Err(Fault::Phase));
        f.copy_fence(id, false).unwrap();
        assert_eq!(f.copy_to(id, 16), Err(Fault::Phase));
        assert_eq!(f.copy_fence(id, true), Err(Fault::Phase));
        assert_eq!(f.recover(id), Ok(Outcome::Aborted));
    }

    #[test]
    fn destruction_during_copy_waits_for_fence_and_scrub() {
        let mut f = Fabric::new(8, false);
        let id = f.close().unwrap();
        f.begin_copy(id).unwrap();
        f.copy_to(id, 4).unwrap();
        f.destroy();
        assert_eq!(f.release(), Err(Fault::Busy));
        f.copy_to(id, 8).unwrap();
        f.copy_fence(id, true).unwrap();
        assert_eq!(f.publish(id), Err(Fault::Denied));
        assert_eq!(f.release(), Err(Fault::Busy));
        f.recover(id).unwrap();
        f.release().unwrap();
        assert_eq!(f.images, [Image::clean(8), Image::clean(8)]);
    }
}
