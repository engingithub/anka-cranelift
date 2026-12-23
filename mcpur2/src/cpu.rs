//! MCPUR2.02 scalar execution profile. The PC is a byte offset into one
//! sealed object. No physical address or host service is a guest operand.
use crate::{Access, Fabric, Fault, Port};

/// Independent hand encoding. Do not derive the fixture from the decoder.
pub const SMOKE: [u8; 12] = [
    0x28, 0, 0, 0x58, // movi r0, 40
    0x02, 0, 0, 0x40, // addi r0, r0, 2
    0, 0, 0, 0xf8, // halt
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    pub z: bool,
    pub n: bool,
    pub c: bool,
    pub v: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpu {
    pub registers: [u64; 16],
    pub pc: u64,
    pub flags: Flags,
    pub(crate) frame: Option<crate::boot::entry::protected::Frame>,
    halted: bool,
    pub(crate) returns: Vec<(u64, u64)>,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Halted,
    BudgetExhausted,
    MisalignedFetch,
    FetchFault(Fault),
    UnsupportedInstruction(u32),
}

/// One entry per committed instruction, including HALT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub pc: u64,
    pub address: usize,
    pub ticket: u64,
    pub word: u32,
    pub write: Option<(usize, u64)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub steps: Vec<Step>,
    pub stop: Stop,
}

impl Cpu {
    pub fn call_depth(&self) -> usize {
        self.returns.len()
    }

    pub fn new(pc: u64, generation: u64) -> Self {
        Self {
            pc,
            generation,
            registers: [0; 16],
            flags: Flags::default(),
            frame: None,
            halted: false,
            returns: Vec::new(),
        }
    }

    pub(crate) fn fetch(&self, fabric: &mut Fabric) -> Result<Step, Stop> {
        let pc = self.pc;
        if pc & 3 != 0 {
            return Err(Stop::MisalignedFetch);
        }
        let offset = usize::try_from(pc).map_err(|_| Stop::FetchFault(Fault::Range))?;
        // Exclusive access covers all three phases. A successful issue
        // bounds PC+4 by the object size. Finish retires the fetch pin
        // even when the instruction is outside the supported subset.
        let t = fabric
            .issue(Port::Cpu, self.generation, Access::Fetch, offset, 4)
            .map_err(Stop::FetchFault)?;
        let address = fabric.prepare(t).map_err(Stop::FetchFault)?;
        let data = fabric.finish(t, None).map_err(Stop::FetchFault)?;
        let word = u32::from_le_bytes(
            data.try_into()
                .map_err(|_| Stop::FetchFault(Fault::Range))?,
        );
        Ok(Step {
            pc,
            address,
            ticket: t.number(),
            word,
            write: None,
        })
    }

    fn execute(&mut self, fabric: &mut Fabric) -> Result<Step, Stop> {
        let step = self.fetch(fabric)?;
        self.scalar(step)
    }

    pub(crate) fn scalar(&mut self, mut step: Step) -> Result<Step, Stop> {
        let word = step.word;
        let rd = ((word >> 22) & 15) as usize;
        let rs = ((word >> 18) & 15) as usize;
        // Shift the sign bit of the low 18 bits to bit 31 before
        // arithmetic right shift. The register file holds raw bits.
        let imm = (((word << 14) as i32) >> 14) as i64;
        let value = match word >> 26 {
            0x16 => imm as u64,
            0x10 => {
                let source = self.registers[rs];
                let (value, carry) = source.overflowing_add(imm as u64);
                self.flags = Flags {
                    z: value == 0,
                    n: (value as i64) < 0,
                    c: carry,
                    v: (source as i64).checked_add(imm).is_none(),
                };
                value
            }
            0x3e => {
                // Reference HALT terminates before the usual PC advance.
                self.halted = true;
                return Ok(step);
            }
            _ => return Err(Stop::UnsupportedInstruction(word)),
        };
        self.registers[rd] = value;
        step.write = Some((rd, value));
        self.pc += 4;
        Ok(step)
    }

    /// Exhaustion leaves the next instruction untouched. A halted CPU
    /// cannot fetch again. This profile has no branches, so the image
    /// size bounds the trace even with a very large caller budget.
    pub fn run(&mut self, fabric: &mut Fabric, budget: usize) -> Report {
        let mut steps = Vec::new();
        let stop = loop {
            if self.halted {
                break Stop::Halted;
            }
            if steps.len() == budget {
                break Stop::BudgetExhausted;
            }
            match self.execute(fabric) {
                Ok(step) => steps.push(step),
                Err(reason) => break reason,
            }
        };
        Report { steps, stop }
    }
}
