//! FM16.01 isolated RAM pilot. No guest entry point or host OS bridge.
//! The single worker owns one object and an equally sized private spare.
//! All physical effects here are synchronous and uncached.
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pin {
    ticket: u64,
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
    images: [Image; 2],
    side: usize,
    epoch: u64,
    generation: u64,
    stage: Stage,
    sealed: bool,
    last: u64,
    pin: Option<Pin>,
}

impl Fabric {
    // Fixture provisioning only. Both physical slots have disjoint 4 KiB windows.
    pub fn new(size: usize, sealed: bool) -> Self {
        assert!(size > 0 && size <= 4096);
        let mut images = [Image::clean(size), Image::clean(size)];
        for (image, marker) in images.iter_mut().zip([0x11, 0x22]) {
            image.data.fill(marker);
            image.initialized.fill(true);
            image.tags.fill(true);
        }
        Self {
            images,
            side: 0,
            epoch: 0,
            generation: 1,
            stage: Stage::Granted,
            sealed,
            last: 0,
            pin: None,
        }
    }
    pub fn images(&self) -> &[Image; 2] {
        &self.images
    }
    pub fn base(&self) -> usize {
        (self.side + 1) * 4096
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
    pub fn ticket(&self) -> Option<u64> {
        self.pin.as_ref().map(|p| p.ticket)
    }

    pub fn issue(
        &mut self,
        generation: u64,
        access: Access,
        offset: usize,
        len: usize,
    ) -> Result<u64, Fault> {
        if !self.live() || generation != self.generation {
            return Err(Fault::Stale);
        }
        if self.pin.is_some() {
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
        let ticket = self.last.checked_add(1).ok_or(Fault::Exhausted)?;
        self.last = ticket;
        self.pin = Some(Pin {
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
    pub fn prepare(&mut self, t: u64) -> Result<usize, Fault> {
        let p = self
            .pin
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
        Ok((p.side + 1) * 4096 + p.span.start)
    }
    // Final-effect boundary. No other agent can post writes behind this
    // call. Invalid ticket cannot remove another operation's reservation.
    pub fn finish(&mut self, t: u64, payload: Option<&[u8]>) -> Result<Vec<u8>, Fault> {
        let p = self
            .pin
            .as_ref()
            .filter(|p| p.ticket == t)
            .ok_or(Fault::Stale)?;
        if !self.live()
            || p.generation != self.generation
            || p.epoch != self.epoch
            || p.side != self.side
        {
            self.pin = None;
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
        self.pin = None;
        Ok(result)
    }
    pub fn revoke(&mut self) {
        if self.live() {
            self.stage = Stage::Revoked;
            self.generation = self.generation.saturating_add(1);
        }
    }
    pub fn destroy(&mut self) {
        self.revoke();
        if self.stage == Stage::Revoked {
            self.stage = Stage::Closing;
        }
    }
    pub fn release(&mut self) -> Result<(), Fault> {
        if self.stage != Stage::Closing {
            return Err(Fault::Denied);
        }
        if self.pin.is_some() {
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
    // Trusted experiment only. A deferral queues nothing. A caller must
    // explicitly retry. A serialized call models immediate engine, both
    // translation acknowledgements and scrub in this uncached profile.
    pub fn relocate(&mut self) -> Decision {
        if !self.live() || self.epoch == u64::MAX {
            return Decision::Refused;
        }
        if self.pin.is_some() {
            return Decision::Deferred;
        }
        let old = self.side;
        self.images[1 - old] = self.images[old].clone();
        self.side = 1 - old;
        self.epoch += 1;
        self.images[old] = Image::clean(self.images[old].data.len());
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
            assert_eq!(f.issue(1, Access::Read, o, n), Err(Fault::Range));
        }
        assert_eq!(f.issue(1, Access::Fetch, 0, 4), Err(Fault::Denied));
        assert_eq!(
            Fabric::new(64, true).issue(1, Access::Write, 0, 4),
            Err(Fault::Denied)
        );
        assert_eq!(f.ticket(), None);
    }

    #[test]
    fn wrong_ticket_phase_or_payload_cannot_steal_pin() {
        let mut f = Fabric::new(64, false);
        let t = f.issue(1, Access::Write, 7, 2).unwrap();
        assert_eq!(f.finish(t, None), Err(Fault::Phase));
        assert_eq!(f.prepare(t), Ok(4103));
        assert_eq!(f.prepare(t), Err(Fault::Phase));
        assert_eq!(f.finish(t, Some(&[1])), Err(Fault::Range));
        assert_eq!(f.issue(1, Access::Read, 0, 4), Err(Fault::Busy));
        f.finish(t, Some(&[1, 2])).unwrap();
        assert_eq!(&f.images[0].tags[..3], &[false, false, true]);
        let next = f.issue(1, Access::Read, 0, 4).unwrap();
        assert_eq!(f.finish(t, None), Err(Fault::Stale));
        assert_eq!(f.ticket(), Some(next));
    }

    #[test]
    fn exhausted_counters_do_not_wrap() {
        let mut f = Fabric::new(64, false);
        f.epoch = u64::MAX;
        f.last = u64::MAX;
        f.generation = u64::MAX;
        let before = f.clone();
        assert_eq!(f.relocate(), Decision::Refused);
        assert_eq!(f.issue(u64::MAX, Access::Read, 0, 1), Err(Fault::Exhausted));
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
        let t = f.issue(1, Access::Read, 0, 4).unwrap();
        f.revoke();
        assert_eq!(f.prepare(t), Err(Fault::Stale));
        assert_eq!(f.release(), Err(Fault::Denied));
        f.destroy();
        assert_eq!(f.release(), Err(Fault::Busy));
        assert_eq!(f.finish(t, None), Err(Fault::Stale));
        f.release().unwrap();
        f.recreate().unwrap();
        for g in [1, 3] {
            assert_eq!(f.issue(g, Access::Read, 0, 4), Err(Fault::Stale));
        }
    }
}
