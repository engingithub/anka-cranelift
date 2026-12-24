//! Guest-controlled scalar resource board. See docs/K4L.3b-resources.md.
//! A context is a private CPU image. No process or lifecycle decisions here.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
const LIMIT: u64 = 1 << 17;

struct Object {
    fabric: Fabric,
    rights: u64,
    len: u64,
}

struct Map {
    domain: u64,
    obj: u64,
    off: u64,
    va: u64,
    len: u64,
    rights: u64,
}
#[derive(PartialEq)]
enum Phase {
    Staged,
    Published,
    Active,
    Parked,
}

struct Bank {
    domain: u64,
    cpu: Cpu,
    phase: Phase,
    event: u64,
    cause: u64,
    read: Option<(u64, u64, crate::Ticket)>,
}

/// One root port and separately bounded tables for the active boot.
pub struct Resources {
    rom: Fabric,
    supervisor: Cpu,
    port: [u64; 512],
    serial: u64,
    objects: BTreeMap<u64, Object>,
    domains: BTreeSet<u64>,
    maps: Vec<Map>,
    banks: BTreeMap<u64, Bank>,
    active: u64,
    selected: u64,
    ticks: u64,
    halted: bool,
}
impl Resources {
    pub fn new(rom: &[u8], limits: [usize; 4]) -> Result<Self, Failure> {
        if rom.len() % 4 != 0 || limits.iter().any(|n| !(1..=4096).contains(n)) {
            return Err(Failure::Input);
        }
        let mut port = [0; 512];
        port[17..21].copy_from_slice(&limits.map(|n| n as u64));
        Ok(Self {
            rom: Fabric::sealed_code(rom).map_err(|_| Failure::Input)?,
            supervisor: Cpu::new(0, 1),
            port,
            serial: 1,
            objects: BTreeMap::new(),
            domains: BTreeSet::new(),
            maps: vec![],
            banks: BTreeMap::new(),
            active: 0,
            selected: 0,
            ticks: 0,
            halted: false,
        })
    }
    pub fn registers(&self) -> &[u64; 512] {
        &self.port
    }
    pub fn halted(&self) -> bool {
        self.halted
    }
    pub fn active(&self) -> u64 {
        self.active
    }
    fn issue(&mut self) -> Option<u64> {
        self.serial = self.serial.checked_add(1)?;
        Some(self.serial)
    }
    // A mapped object cannot be released. Incarnation IDs are never recycled.
    fn resolve(&self, d: u64, va: u64, n: u64, rights: u64) -> Option<(u64, usize)> {
        let end = va.checked_add(n)?;
        let m = self.maps.iter().find(|m| {
            m.domain == d && va >= m.va && end <= m.va + m.len && m.rights & rights == rights
        })?;
        Some((m.obj, (m.off + (va - m.va)) as usize))
    }
    // Validate the complete request before publication. Only the supervisor
    // reaches this decoder. User loads/stores always use resolve() instead.
    fn command(&mut self, op: u64) -> Option<u64> {
        let [root, d, o, off, n, va, r, c, e]: [u64; 9] = self.port[1..10].try_into().ok()?;
        if root != 1 {
            return None;
        }
        let room = |i: usize, count: usize| count < self.port[i] as usize;
        let domain = self.domains.contains(&d);
        let bound = self.banks.get(&c).filter(|b| b.domain == d);
        let vacant = domain && !self.banks.values().any(|b| b.domain == d);
        match op {
            1 if room(18, self.domains.len()) => {
                let id = self.issue()?;
                self.domains.insert(id);
                Some(id)
            }
            2 if room(17, self.objects.len()) && (1..=4096).contains(&n) => {
                let len = n as usize;
                let mut fabric = match r {
                    5 => Fabric::sealed_code(
                        self.rom.images()[0]
                            .data
                            .get(off as usize..off.checked_add(n)? as usize)?,
                    )
                    .ok()?,
                    3 if off == 0 => {
                        let mut f = Fabric::new(len, false);
                        f.images = [crate::Image::clean(len), crate::Image::clean(len)];
                        protected::transfer(&mut f, 0, len, Some(&vec![0; len])).ok()?;
                        f
                    }
                    _ => return None,
                };
                let id = self.issue()?;
                // Separate backing and physical address range for every occupied bank.
                let origin = (1..=self.port[17] as usize)
                    .map(|i| i * 8192)
                    .find(|a| self.objects.values().all(|x| x.fabric.base() != *a))?;
                fabric.origin = origin;
                self.objects.insert(
                    id,
                    Object {
                        fabric,
                        len: n,
                        rights: r,
                    },
                );
                Some(id)
            }
            3 if vacant && room(19, self.maps.len()) => {
                let obj = self.objects.get(&o)?;
                let end = va.checked_add(n)?;
                if n == 0
                    || end > LIMIT
                    || off.checked_add(n)? > obj.len
                    || !matches!(r, 1 | 3 | 5)
                    || r & obj.rights != r
                    || self
                        .maps
                        .iter()
                        .any(|m| m.domain == d && m.va < end && va < m.va + m.len)
                {
                    return None;
                }
                self.maps.push(Map {
                    domain: d,
                    obj: o,
                    off,
                    va,
                    len: n,
                    rights: r,
                });
                Some(1)
            }
            4 if vacant && room(20, self.banks.len()) && va % 4 == 0 && off % 8 == 0 => {
                self.resolve(d, va, 4, 5)?;
                self.resolve(d, off.checked_sub(8)?, 8, 3)?;
                let mut cpu = Cpu::new(va, 1);
                cpu.registers[SP] = off;
                let id = self.issue()?;
                self.banks.insert(
                    id,
                    Bank {
                        cpu,
                        domain: d,
                        phase: Phase::Staged,
                        event: 0,
                        cause: 0,
                        read: None,
                    },
                );
                Some(id)
            }
            5 if bound?.phase == Phase::Staged => {
                self.banks.get_mut(&c)?.phase = Phase::Published;
                Some(1)
            }
            6 if bound?.phase == Phase::Published => {
                self.activate(c);
                Some(1)
            }
            7 | 8 | 11
                if bound?.phase == Phase::Parked && bound?.event == e && bound?.read.is_none() =>
            {
                if op == 7 && bound?.cause != 3 {
                    self.selected = c
                } else if op == 8 {
                    self.drop_domain(d)
                } else if op == 11 && va % 8 == 0 {
                    let (id, addr) = self.resolve(d, va, 8, 1)?;
                    // Reject a competing read before consuming a new identity.
                    if self.objects.get(&id)?.fabric.ticket(Port::Dma).is_some() {
                        return None;
                    }
                    let token = self.issue()?;
                    let f = &mut self.objects.get_mut(&id)?.fabric;
                    let t = f
                        .issue(Port::Dma, f.generation(), Access::Read, addr, 8)
                        .ok()?;
                    f.prepare(t).ok()?;
                    self.banks.get_mut(&c)?.read = Some((token, id, t));
                    return Some(token);
                } else {
                    return None;
                }
                Some(1)
            }
            9 if vacant || bound?.phase == Phase::Staged => {
                self.drop_domain(d);
                Some(1)
            }
            10 if !self.maps.iter().any(|m| m.obj == o) => {
                let f = &mut self.objects.get_mut(&o)?.fabric;
                f.destroy();
                f.release().ok()?;
                self.objects.remove(&o);
                Some(1)
            }
            12 => {
                let (token, id, t) = bound?.read?;
                if token != e {
                    return None;
                }
                let data = self.objects.get_mut(&id)?.fabric.finish(t, None).ok()?;
                self.port[16] = u64::from_le_bytes(data.try_into().ok()?);
                self.banks.get_mut(&c)?.read = None;
                Some(1)
            }
            _ => None,
        }
    }
    fn drop_domain(&mut self, d: u64) {
        self.banks.retain(|_, b| b.domain != d);
        self.maps.retain(|m| m.domain != d);
        self.domains.remove(&d);
    }
    // Saved registers never cross the scalar command port. Only a matching
    // event followed immediately by ERET may reselect a parked bank.
    fn activate(&mut self, c: u64) {
        self.banks.get_mut(&c).unwrap().phase = Phase::Active;
        self.active = c;
        self.ticks = self.port[10];
        self.selected = 0;
    }
    fn park(&mut self, cause: u64) -> Result<(), Failure> {
        let event = self.issue().ok_or(Failure::Exhausted)?;
        let b = self.banks.get_mut(&self.active).unwrap();
        b.event = event;
        b.cause = cause;
        b.phase = Phase::Parked;
        self.port[12..16].copy_from_slice(&[cause, event, self.active, b.cpu.registers[1]]);
        self.supervisor = Cpu::new(0, 1);
        self.active = 0;
        Ok(())
    }
    pub fn step(&mut self) -> Result<(), Failure> {
        if self.halted {
            return Err(Failure::Stopped);
        }
        let result = self.execute();
        if result.is_err() {
            self.halted = true
        }
        result
    }
    fn execute(&mut self) -> Result<(), Failure> {
        let user = self.active != 0;
        let mut step = if user {
            let b = &self.banks[&self.active];
            let Some((id, addr)) = self.resolve(b.domain, b.cpu.pc, 4, 5) else {
                return self.park(3);
            };
            let f = &mut self.objects.get_mut(&id).unwrap().fabric;
            let t = f
                .issue(Port::Cpu, f.generation(), Access::Fetch, addr, 4)
                .map_err(|_| Failure::Authority)?;
            let address = f.prepare(t).map_err(|_| Failure::Authority)?;
            let bytes = f.finish(t, None).map_err(|_| Failure::Authority)?;
            Step {
                word: u32::from_le_bytes(bytes.try_into().unwrap()),
                address,
                ticket: t.number(),
                pc: b.cpu.pc,
                write: None,
            }
        } else {
            self.supervisor
                .fetch(&mut self.rom)
                .map_err(Failure::Fetch)?
        };
        let w = step.word;
        if self.selected != 0 {
            if w != 0xe8000000 {
                return Err(Failure::Continuation);
            }
            self.activate(self.selected);
            return Ok(());
        }
        let op = w >> 26;
        let d = ((w >> 22) & 15) as usize;
        let cpu = if user {
            &self.banks[&self.active].cpu
        } else {
            &self.supervisor
        };
        match w {
            0xf8000000 if !user => {
                if !self.objects.is_empty() || !self.domains.is_empty() {
                    return Err(Failure::Continuation);
                }
                self.halted = true;
            }
            0xe4000000 if user => {
                self.banks.get_mut(&self.active).unwrap().cpu.pc += 4;
                return self.park(2);
            }
            _ if matches!(op, 32 | 33) => {
                let addr = common::address(cpu, w).filter(|a| a % 8 == 0);
                let value = cpu.registers[d];
                if user {
                    let b = &self.banks[&self.active];
                    let Some((id, pos)) = addr
                        .and_then(|a| self.resolve(b.domain, a, 8, if op == 32 { 1 } else { 2 }))
                    else {
                        return self.park(3);
                    };
                    let bytes = value.to_le_bytes();
                    let data = protected::transfer(
                        &mut self.objects.get_mut(&id).unwrap().fabric,
                        pos,
                        8,
                        if op == 33 { Some(&bytes[..]) } else { None },
                    )
                    .map_err(|_| Failure::Authority)?;
                    let b = self.banks.get_mut(&self.active).unwrap();
                    if op == 32 {
                        b.cpu.registers[d] = u64::from_le_bytes(data.try_into().unwrap())
                    }
                    b.cpu.pc += 4;
                } else {
                    let i = ((addr
                        .filter(|a| (0x5000..0x6000).contains(a))
                        .ok_or(Failure::Authority)?
                        - 0x5000)
                        / 8) as usize;
                    if op == 32 {
                        self.supervisor.registers[d] = self.port[i]
                    } else if i == 0 {
                        self.port[11] = self.command(value).unwrap_or(0)
                    } else if (11..=20).contains(&i) {
                        return Err(Failure::Authority);
                    } else {
                        self.port[i] = value
                    }
                    self.supervisor.pc += 4;
                }
            }
            _ if op == 0x16 && (w >> 18) & 15 == 0
                || op == 9 && d == 0 && w & 0x3fff == 0
                || op == 0x15 && d == 0
                || (!user && op == 0x30 && matches!(d, 0 | 1 | 6..=9 | 15)) =>
            {
                let c = if user {
                    &mut self.banks.get_mut(&self.active).unwrap().cpu
                } else {
                    &mut self.supervisor
                };
                common::execute(c, &self.rom, &mut step)?;
            }
            _ if user => return self.park(3),
            _ => return Err(Failure::Handler(w)),
        }
        if user && self.ticks != 0 {
            self.ticks -= 1;
            if self.ticks == 0 {
                return self.park(1);
            }
        }
        Ok(())
    }
}
