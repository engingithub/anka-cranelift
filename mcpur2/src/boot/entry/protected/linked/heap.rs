//! Private linked-user bank. A handle names an issuance, never the
//! physical cell. The live supervisor event supplies the allocation limit.
use super::*;
pub(super) const FIRST: usize = 256;

pub(super) struct Heap {
    storage: Fabric,
    cells: [(usize, usize); 2],
    serial: usize,
}

impl Heap {
    pub(super) fn new() -> Self {
        Self {
            storage: user_stack(0),
            cells: [(0, 0); 2],
            serial: FIRST,
        }
    }

    fn find(&self, p: Pointer) -> Result<usize, Failure> {
        self.cells
            .iter()
            .position(|&(id, _)| id != 0 && id == p.local)
            .ok_or(Failure::Authority)
    }

    pub(super) fn length(&self, p: Pointer) -> Result<usize, Failure> {
        if p.local < FIRST {
            return Ok(16);
        }
        Ok(self.cells[self.find(p)?].1)
    }

    pub(super) fn access(&mut self, p: Pointer) -> Result<(&mut Fabric, usize), Failure> {
        let index = self.find(p)?;
        Ok((&mut self.storage, 16 * index + p.position))
    }

    fn reserve(&mut self, n: u64, limit: usize) -> Result<Option<Pointer>, Failure> {
        if !(1..=16).contains(&n) || self.serial >= u32::MAX as usize - 1 {
            return Ok(None);
        }
        let Some(i) = self.cells[..limit].iter().position(|&(id, _)| id == 0) else {
            return Ok(None);
        };
        if self.storage.images()[0].data[16 * i..16 * i + 16]
            .iter()
            .any(|&v| v != 0)
        {
            return Err(Failure::Authority);
        }
        self.serial += 1;
        self.cells[i] = (self.serial, n as usize);
        Ok(Some(Pointer {
            local: self.serial,
            position: 0,
        }))
    }

    fn release(&mut self, p: Pointer) -> Result<(), Failure> {
        if p.position != 0 {
            return Err(Failure::Authority);
        }
        let i = self.find(p)?;
        transfer(&mut self.storage, 16 * i, 16, Some(&[0; 16]))?;
        self.cells[i] = (0, 0);
        Ok(())
    }
}

impl Linked {
    /// Observer for differential replay. Never mapped into guest registers.
    pub fn heap_state(&self) -> [(usize, usize, bool); 2] {
        std::array::from_fn(|i| {
            let (id, len) = self.heap.cells[i];
            (
                id,
                len,
                self.heap.storage.images()[0].data[i * 16..i * 16 + 16]
                    .iter()
                    .all(|&v| v == 0),
            )
        })
    }

    pub(super) fn heap_reply(&mut self, command: u64, limit: u64) -> Result<(), Failure> {
        let c = &mut self.cpu;
        let f = c.frame.as_ref().ok_or(Failure::Authority)?;
        if limit > 2
            || f.generation != self.stack.generation()
            || c.tagged(0)
            || c.tagged(4)
            || c.registers[4..6] != [0, 0]
        {
            return Err(Failure::Authority);
        }
        let n = c.registers[1];
        match (command, c.registers[0]) {
            (1, 21) if !c.tagged(2) && c.registers[2..4] == [0, 0] => {
                if let Some(p) = self.heap.reserve(n, limit as usize)? {
                    c.install(0, p)?;
                } else {
                    c.registers[..2].fill(0);
                    c.registers[2] = if n > i64::MAX as u64 {
                        2
                    } else {
                        u64::from(n != 0)
                    };
                }
            }
            (2, 22) if n == 0 => {
                if c.tagged(2) {
                    self.heap.release(f.get(c, 2)?)?;
                } else if c.registers[2..4] != [0, 0] {
                    return Err(Failure::Authority);
                }
                c.registers[0] = 0;
            }
            _ => return Err(Failure::Authority),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_requires_base_and_never_revives_an_alias() {
        let mut heap = Heap::new();
        let old = heap.reserve(8, 1).unwrap().unwrap();
        assert!(heap.reserve(8, 1).unwrap().is_none());
        let (bank, off) = heap.access(old).unwrap();
        transfer(bank, off, 8, Some(&[0xaa; 8])).unwrap();
        let interior = Pointer { position: 1, ..old };
        assert_eq!(heap.release(interior), Err(Failure::Authority));
        assert_eq!(heap.length(old), Ok(8));
        assert_eq!(&heap.storage.images()[0].data[..8], &[0xaa; 8]);
        heap.release(old).unwrap();
        assert!(heap.storage.images()[0].data[..16].iter().all(|&v| v == 0));
        let new = heap.reserve(16, 1).unwrap().unwrap();
        assert_ne!(old.local, new.local);
        assert_eq!(heap.release(old), Err(Failure::Authority));
        assert!(heap.access(old).is_err());
        assert_eq!(heap.length(new), Ok(16));
    }

    #[test]
    fn failed_reservations_do_not_consume_ids_or_wrap() {
        let mut heap = Heap::new();
        for (size, limit) in [(0, 1), (17, 1), (8, 0), (u64::MAX, 2)] {
            assert!(heap.reserve(size, limit).unwrap().is_none());
        }
        assert_eq!(heap.serial, FIRST);
        heap.serial = u32::MAX as usize - 2;
        let last = heap.reserve(1, 1).unwrap().unwrap();
        heap.release(last).unwrap();
        assert!(heap.reserve(1, 1).unwrap().is_none());
        assert_eq!(heap.serial, u32::MAX as usize - 1);
    }
}
