//! Observable Anka operations shared by the isolated VCode probe and guest.
use alloc::vec::Vec;

/// Source operands grouped by protected definition.
pub type Data = [[u8; 3]; 3];

/// An operation names its SSA role. Register assignments are supplied separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    /// Create A and initialize its byte.
    DefineA([u8; 3]),
    /// Observe A.
    ReadA,
    /// Create B and initialize its byte.
    DefineB([u8; 3]),
    /// Observe B before C is created.
    ReadB,
    /// Create C and initialize its byte.
    DefineC([u8; 3]),
    /// Observe B, then C.
    ObserveBC,
    /// Return the A and C reads.
    ReturnAC,
}

/// An additional protected read between B and C creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Read {
    /// Read A again.
    A,
    /// Read B before the joint observation.
    B,
}

impl Read {
    /// Index in the source data array.
    pub fn slot(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}

/// Test generator input. The CLIF admission pass derives a separate contract.
#[derive(Clone, Copy, Debug)]
pub struct Program<'a> {
    /// Local, cursor and byte for A, B and C.
    pub data: Data,
    /// Ordered observations after B is defined.
    pub reads: &'a [Read],
}

impl Program<'_> {
    /// Original pressure program.
    pub fn baseline(data: Data) -> Self {
        Self { data, reads: &[] }
    }

    /// Standalone oracle for comparing the compiler with the requested program.
    pub fn operations(self) -> Vec<Operation> {
        use Operation::*;
        let [a, b, c] = self.data;
        let mut ops = Vec::from([DefineA(a), ReadA, DefineB(b)]);
        ops.extend(self.reads.iter().map(|r| match r {
            Read::A => ReadA,
            Read::B => ReadB,
        }));
        ops.extend([DefineC(c), ObserveBC, ReturnAC]);
        ops
    }
}
