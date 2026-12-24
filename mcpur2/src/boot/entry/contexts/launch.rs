//! One root, one immutable v7 image and one reusable hardware slot.
//! IDs are local to the supervisor port. Never infer authority from an ID
//! supplied by a user. Dropping a domain invalidates its entire handle set.
use super::*;

#[derive(Default)]
struct Domain {
    id: u64,
    grants: [u64; 2],
    mapped: [bool; 2],
    context: u64,
    published: bool,
}

pub(super) struct Launch {
    image: Vec<u8>,
    code: usize,
    serial: u64,
    domain: Domain,
}

impl Contexts {
    pub fn launch(kernel: &[u8], image: &[u8], code: usize) -> Result<Self, Failure> {
        if kernel.is_empty()
            || kernel.len() > 4096
            || kernel.len() % 4 != 0
            || code == 0
            || code > 4096
            || code % 4 != 0
            || image.len() > 8192
            || image.len() < code.next_multiple_of(8)
            || !Linked::valid_image(&image[..code], &image[code.next_multiple_of(8)..])
            || image[code..code.next_multiple_of(8)]
                .iter()
                .any(|&b| b != 0)
        {
            return Err(Failure::Input);
        }
        let mut b = Self::provision(kernel, [0, kernel.len() as u64, 0, 0], 0, 0, None)?;
        b.page[76..81].copy_from_slice(&[1, 0, 1, code as u64, image.len() as u64]);
        b.launch = Some(Launch {
            image: image.to_vec(),
            code,
            serial: 1,
            domain: Domain::default(),
        });
        Ok(b)
    }

    pub(super) fn command(&mut self, op: u64) -> Result<(), Failure> {
        let l = self.launch.as_mut().unwrap();
        let p = &mut self.page;
        p[75] = 0;
        // Root, object and generation must name this board's immutable descriptor.
        if p[65..68] != p[76..79] {
            return Ok(());
        }
        let d = &mut l.domain;
        if p[68] != d.id || (op != 1 && d.id == 0) {
            return Ok(());
        }
        let issue = || l.serial.checked_add(1).ok_or(Failure::Exhausted);
        p[75] = match op {
            1 if d.id == 0 => {
                l.serial = issue()?;
                d.id = l.serial;
                d.id
            }
            2 | 3 if d.context == 0 => {
                // Descriptors are exact, disjoint parent extents. No stitching,
                // padding, writable aliases or translation into the stack.
                let n = l.code as u64;
                let start = n.next_multiple_of(8);
                let i = match (p[69], p[70], p[71]) {
                    (0, len, 5) if len == n => 0,
                    (base, len, 1) if base == start && len == l.image.len() as u64 - start => 1,
                    _ => return Ok(()),
                };
                if op == 2 && d.grants[i] == 0 {
                    l.serial = issue()?;
                    d.grants[i] = l.serial;
                    l.serial
                } else if op == 3
                    && !d.mapped[i]
                    && p[72] != 0
                    && p[72] == d.grants[i]
                    && p[73] == p[69]
                {
                    d.mapped[i] = true;
                    1
                } else {
                    0
                }
            }
            4 if d.mapped == [true, true] && d.context == 0 && p[74] == 0 => {
                let u = Linked::load(
                    &l.image[..l.code],
                    &l.image[l.code.next_multiple_of(8)..],
                    p[74],
                    [0; 2],
                )?;
                l.serial = issue()?;
                d.context = l.serial;
                self.jobs = Some(Box::new(Jobs::isolated(u)));
                d.context
            }
            5 if d.context != 0 && p[72] == d.context && !d.published => {
                d.published = true;
                1
            }
            6 if d.published && p[72] == d.context && !self.started[1] => {
                self.started[1] = true;
                self.slot = 1;
                self.ticks = 0;
                1
            }
            7 if d.published && p[72] == d.context && self.pending[1] => {
                self.jobs.as_mut().unwrap().discard(1)?;
                self.pending[1] = false;
                self.started[1] = false;
                p[0..2].fill(0);
                p[8..11].fill(0);
                self.jobs = None;
                *d = Domain::default();
                1
            }
            8 if !d.published => {
                self.jobs = None;
                *d = Domain::default();
                1
            }
            _ => 0,
        };
        Ok(())
    }
}
impl Launch {
    pub(super) fn live(&self) -> bool {
        self.domain.id != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROM: &[u8] = include_bytes!("../../../../../docs/evidence/k4l2/launch.bin");
    const IMAGE: &[u8] = include_bytes!("../../../../../docs/evidence/k4p/user.bin");

    #[test]
    fn exhausted_ids_do_not_wrap_or_publish() {
        let mut b = Contexts::launch(ROM, IMAGE, 76).unwrap();
        b.page[65..68].copy_from_slice(&[1, 0, 1]);
        b.launch.as_mut().unwrap().serial = u64::MAX;
        assert!(matches!(b.command(1), Err(Failure::Exhausted)));
        assert!(!b.launch.unwrap().live());
        assert!(b.jobs.is_none());
    }

    #[test]
    fn abort_staged_context_invalidates_all_handles() {
        let mut b = Contexts::launch(ROM, IMAGE, 76).unwrap();
        for _ in 0..500 {
            if b.jobs.is_some() {
                break;
            }
            b.step().unwrap();
        }
        assert!(b.jobs.is_some());
        let old = b.page[68];
        let handle = b.page[75];
        b.command(8).unwrap();
        assert_eq!(b.page[75], 1);
        assert!(b.jobs.is_none());
        b.page[68] = 0;
        b.command(1).unwrap();
        assert_ne!(b.page[75], old);
        let fresh = b.page[75];
        b.page[68] = old;
        b.command(8).unwrap();
        assert_eq!(b.page[75], 0);
        b.page[68] = fresh;
        b.page[72] = handle;
        for op in [4, 5, 6, 7] {
            b.command(op).unwrap();
            assert_eq!(b.page[75], 0);
        }
    }
}
