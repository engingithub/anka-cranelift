//! ADR 0007. Development-only boot authority is supplied by the board,
//! never inferred from a magic number or a guest-provided grant mask.
use super::{
    rom::{Error, Rom},
    *,
};
use crate::Image;

pub(super) const VECTOR: u64 = 0x9050;
const TABLE: u64 = 0x9100;
const HEADER: usize = 176;
const DATA: u64 = 0xa000;
const REQUIRED: u64 = 0xf;
const PAGE: u64 = 4096;

/// Fixed test hardware profile. No machine credentials or installed-boot path.
pub struct DevelopmentBoard {
    pub epoch: u64,
    pub devices: u64,
    pub ram_fill: u8,
    // Independent offsets from the selected link map. Range checks alone
    // would allow substitution of a different aligned instruction.
    pub reset_pc: u64,
    pub vector_pc: u64,
    pub init_pc: u64,
}

impl Default for DevelopmentBoard {
    fn default() -> Self {
        Self {
            epoch: 1,
            devices: REQUIRED,
            ram_fill: 0xa5,
            reset_pc: 68,
            vector_pc: 0,
            init_pc: 4,
        }
    }
}

pub(super) struct Handoff {
    pub archive: Option<Vec<u8>>,
    pub integrated: bool,
    pub admission: bool,
    pub byte_access: bool,
    pub child: Option<process::ChildSlot>,
    pub pool: Option<grants::Pool>,
    table: [u8; HEADER],
    data: Fabric,
    installed: bool,
}

impl DevelopmentBoard {
    pub fn byte_access() -> Self {
        Self {
            devices: 1023,
            ..Self::admission()
        }
    }
    pub fn admission() -> Self {
        Self {
            devices: 511,
            init_pc: 0,
            ..Self::kernel()
        }
    }
    pub fn storage() -> Self {
        Self {
            devices: 255,
            ..Self::kernel()
        }
    }
    pub fn kernel() -> Self {
        Self {
            devices: 127,
            reset_pc: 328,
            ..Self::default()
        }
    }
    pub fn schedule() -> Self {
        Self {
            devices: 63,
            reset_pc: 172,
            ..Self::default()
        }
    }

    pub fn reset(self, bytes: &[u8]) -> Result<Rom, Error> {
        let bad = Error::Boot(BootError::Image);
        let table: [u8; HEADER] = bytes.get(..HEADER).ok_or(bad)?.try_into().unwrap();
        if &table[..8] != b"MCP2ROM3" {
            return Err(bad);
        }
        let field = |i: usize| u64::from_le_bytes(table[i..i + 8].try_into().unwrap());
        let byte = self.devices == 1023;
        let admission = byte || self.devices == 511;
        let storage = admission || self.devices == 255;
        let integrated = storage || self.devices == 127;
        let schedule = integrated || self.devices == 63;
        let protected = schedule || self.devices == 31;
        if field(40)
            != if byte {
                7
            } else if admission {
                6
            } else if storage {
                5
            } else if integrated {
                4
            } else if schedule {
                3
            } else if protected {
                2
            } else {
                1
            }
            || self.epoch == 0
            || field(48) != self.epoch
            || field(56) != self.devices
            || (!protected && self.devices != REQUIRED)
        {
            return Err(Error::Boot(BootError::Identity));
        }
        // Each fixed Fabric bank owns two pages including its inactive
        // placement. Page zero and the complete MMIO page are reserved.
        // Requiring this exact ordered map also rejects disjoint remaps.
        let mut end = PAGE;
        for (offset, len) in [
            (64, 2 * PAGE),
            (72, 2 * PAGE),
            (80, 2 * PAGE),
            (88, 2 * PAGE),
            (96, PAGE),
            (112, 2 * PAGE),
        ] {
            if field(offset) != end {
                return Err(bad);
            }
            end = end.checked_add(len).ok_or(bad)?;
        }
        if field(104) != PAGE
            || field(152) != if schedule { end + 4 * PAGE } else { end }
            || field(144) != super::super::STACK_TOP
            || field(120) != 16
            || field(128) != 32
        {
            return Err(bad);
        }
        let size = |i| {
            let n = usize::try_from(field(i)).map_err(|_| bad)?;
            let cap = if admission && i == 8 {
                131072
            } else {
                Fabric::MAX_IMAGE
            };
            if !(4..=cap).contains(&n) || n & 3 != 0 {
                return Err(bad);
            }
            Ok(n)
        };
        let k = size(8)?;
        let u = size(32)?;
        let end = HEADER + k + u;
        if end
            + if byte {
                7168
            } else if storage {
                block::SIZE as usize
            } else {
                0
            }
            != bytes.len()
        {
            return Err(bad);
        }
        let init = field(136);
        if (field(16), field(24), init) != (self.reset_pc, self.vector_pc, self.init_pc) {
            return Err(Error::Entry);
        }
        if protected
            && (init != if admission { 0 } else { 4 }
                || u != if admission {
                    16
                } else if integrated {
                    172
                } else if schedule {
                    72
                } else {
                    56
                })
        {
            return Err(Error::Entry);
        }
        if init & 3 != 0 || init >= u as u64 || field(16) == field(24) {
            return Err(Error::Entry);
        }
        let board = if admission {
            admission::board(&bytes[HEADER..HEADER + k], self.epoch, &bytes[end..])?
        } else {
            Board::provision(&bytes[HEADER..HEADER + k], self.epoch).map_err(Error::Boot)?
        };
        let mut d = board.descriptor();
        d.reset_pc = field(16);
        d.trap_pc = field(24);
        let mut kernel = board.reset(d).map_err(Error::Boot)?;
        // Reset validated the proposed vector, but it is not live yet.
        kernel.descriptor.trap_pc = u64::MAX;
        kernel.cpu.registers[SP] = 0;
        kernel.cpu.registers[6] = TABLE;
        let split = end - if schedule { 16 } else { 0 };
        let child = if schedule {
            Some(process::ChildSlot::new(
                Fabric::sealed_code(&bytes[split..end]).map_err(|_| bad)?,
            ))
        } else {
            None
        };
        // Admission has no provisioned init. An unsealed bank cannot enter the grant pool.
        let mut text = if admission {
            Fabric::new(8, false)
        } else {
            Fabric::sealed_code(&bytes[HEADER + k..split]).map_err(|_| bad)?
        };
        text.origin = field(80) as usize;
        let size = (field(120) + field(128)) as usize;
        let mut data = Fabric::new(size, false);
        data.origin = DATA as usize;
        data.images = std::array::from_fn(|_| Image::clean(size));
        data.images[0].data.fill(self.ram_fill);
        Ok(Rom {
            kernel,
            text,
            peer: None,
            handoff: Some(Handoff {
                table,
                data,
                archive: storage.then(|| bytes[end..].to_vec()),
                admission,
                byte_access: byte,
                integrated,
                child,
                pool: protected.then(grants::Pool::new),
                installed: false,
            }),
        })
    }
}

impl Handoff {
    pub fn read(&self, addr: u64) -> Result<u64, Error> {
        // Extra eight sectors of firmware reference data for the BA155 AOM.
        if (0xb000..0xc000).contains(&addr) && addr.is_multiple_of(8) {
            let start = 3072 + (addr - 0xb000) as usize;
            let word = self
                .archive
                .as_ref()
                .and_then(|a| a.get(start..start + 8))
                .ok_or(Error::Device)?;
            return Ok(u64::from_le_bytes(word.try_into().unwrap()));
        }
        if addr >= TABLE + HEADER as u64 {
            let i = addr - (TABLE + HEADER as u64);
            if !i.is_multiple_of(8) || i >= block::SIZE {
                return Err(Error::Device);
            }
            let archive = self.archive.as_ref().ok_or(Error::Device)?;
            return Ok(u64::from_le_bytes(
                archive[i as usize..i as usize + 8].try_into().unwrap(),
            ));
        }
        let offset = addr
            .checked_sub(TABLE)
            .filter(|n| n & 7 == 0 && *n < HEADER as u64)
            .ok_or(Error::Device)? as usize;
        Ok(u64::from_le_bytes(
            self.table[offset..offset + 8].try_into().unwrap(),
        ))
    }

    pub fn contains(cpu: &Cpu, word: u32) -> bool {
        matches!(word >> 26, 0x20 | 0x21)
            && common::address(cpu, word).is_some_and(|a| (DATA..DATA + PAGE).contains(&a))
    }

    pub fn access(
        &mut self,
        cpu: &mut Cpu,
        step: &mut Step,
    ) -> Result<Option<(usize, u64)>, Failure> {
        // Hardware cannot expose the dirty backing through a pre-init load.
        if step.word >> 26 == 0x20 {
            let off = common::address(cpu, step.word)
                .and_then(|a| a.checked_sub(DATA))
                .filter(|&n| n < PAGE)
                .ok_or(Failure::Data)? as usize;
            if !self.data.images[0]
                .initialized
                .get(off..off + 8)
                .is_some_and(|r| r.iter().all(|b| *b))
            {
                return Err(Failure::Data);
            }
        }
        common::memory_word(cpu, &mut self.data, DATA, step).map_err(|_| Failure::Data)
    }

    pub fn install(&mut self, k: &mut Supervisor, pc: u64) -> Result<(), Error> {
        if self.installed
            || pc != self.read(TABLE + 24)?
            || k.cpu.registers[SP] != k.descriptor.sp
            || !self.data.images[0].initialized.iter().all(|b| *b)
        {
            return Err(Error::Device);
        }
        k.bank
            .code
            .preflight(
                Port::Cpu,
                k.descriptor.code.generation,
                Access::Fetch,
                pc as usize,
                4,
            )
            .map_err(|_| Error::Entry)?;
        k.descriptor.trap_pc = pc;
        self.installed = true;
        Ok(())
    }

    pub fn check_write(&self, k: &Supervisor, addr: u64, value: u64) -> Result<(), Error> {
        if addr == 0x9018 || (matches!(addr, 0x9010 | 0x9038) && !self.installed) {
            return Err(Error::Device);
        }
        if addr == 0x9010
            && (value != self.read(TABLE + 136)?
                || k.cpu.registers[SP] != k.descriptor.sp
                || k.descriptor.trap_pc != self.read(TABLE + 24)?
                || !ready(&self.data)
                || !ready(&k.bank.stack)
                || k.bank.stack.generation() != k.descriptor.stack.generation
                || k.bank.incarnation != self.read(TABLE + 48)?
                || k.interrupts_enabled
                || k.bank.slot.is_some())
        {
            return Err(Error::Entry);
        }
        Ok(())
    }
}

impl Machine {
    /// Read-only observation for board tests, never a guest mapping.
    pub fn kernel_data(&self) -> Option<&[u8]> {
        self.handoff
            .as_ref()
            .map(|h| h.data.images[0].data.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No executable fixture needed. Exercise the boundary before the first
    // fetch and simulate loss of a backing grant just before publication.
    #[test]
    fn dirty_ram_and_revoked_bindings() {
        let mut image = b"MCP2ROM3".to_vec();
        for word in [
            72u64, 68, 0, 8, 1, 1, 15, 4096, 12288, 20480, 28672, 36864, 4096, 40960, 16, 32, 4,
            16384, 49152, 41, 0x1234,
        ] {
            image.extend(word.to_le_bytes());
        }
        image.resize(HEADER + 80, 0);
        for fill in [0xa5, 0x5a] {
            let mut rom = DevelopmentBoard {
                ram_fill: fill,
                ..Default::default()
            }
            .reset(&image)
            .unwrap();
            let k = &mut rom.kernel;
            assert!(!k.interrupts_enabled);
            assert_eq!(k.cpu.registers[SP], 0);
            assert_eq!(k.descriptor.trap_pc, u64::MAX);
            assert!(k.bank.code.sealed && rom.text.sealed);
            let h = rom.handoff.as_mut().unwrap();
            assert_eq!(h.data.images[0].data, [fill; 48]);
            assert!(!h.data.images[0].initialized.iter().any(|b| *b));
            assert!(h.read(TABLE + 1).is_err());
            assert!(h.read(TABLE + HEADER as u64).is_err());
            h.data.images[0].store(0..48, &[0; 48]);
            k.cpu.registers[SP] = k.descriptor.sp;
            h.install(k, 0).unwrap();
            assert_eq!(h.check_write(k, 0x9010, 4), Ok(()));
            if fill == 0xa5 {
                h.data.revoke();
            } else {
                k.bank.stack.revoke();
            }
            assert_eq!(h.check_write(k, 0x9010, 4), Err(Error::Entry));
        }
    }
}

#[cfg(test)]
#[allow(unused_attributes)]
#[path = "../../../evidence/output.rs"]
mod native;

#[cfg(test)]
mod quota {
    use super::*;
    #[test]
    fn linked_policy_matches_native_rust() {
        for used in [0usize, 1, 61440, 65534, 65535, 65536, 65537, usize::MAX] {
            for count in [0, 1, 2, 4096, 4097, u64::MAX] {
                let (_, mut m) = DevelopmentBoard::kernel()
                    .reset(include_bytes!("../../../evidence/integrated.rom"))
                    .unwrap()
                    .enter(101)
                    .unwrap();
                // Inject only the test inputs before event capture. Execute
                // the actual linked function through the handler's CALL.
                for _ in 0..6 {
                    m.step().unwrap();
                }
                assert_eq!(m.user.pc, 28);
                m.user.registers[6] = count;
                m.handoff.as_mut().unwrap().data.images[0].data[40..48]
                    .copy_from_slice(&used.to_le_bytes());
                let mut subtract = false;
                for _ in 0..50 {
                    let t = m.step().unwrap();
                    if t.instruction.pc == 0x2b4 {
                        subtract = true;
                    }
                    if t.instruction.pc == 0x40 && m.phase() == Phase::Service {
                        break;
                    }
                }
                assert_eq!(m.kernel.cpu.pc, 0x44);
                assert_eq!(
                    m.kernel.cpu.registers[0],
                    u64::from(native::output_fits(used, count)),
                    "{used} {count}"
                );
                assert_eq!(subtract, used <= 65536 && count <= 4096);
            }
        }
    }
}
