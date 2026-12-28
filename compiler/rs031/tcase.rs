#![no_std]
#![feature(try_blocks, try_trait_v2)]
#[unsafe(no_mangle)]
pub fn probe_branch(x: u64) -> u64 {
    let z: Result<[u64; 2], u64> = try {
        let r: Result<[u64; 2], u64> = if x == 0 { Err(71) } else { Ok([11, x]) };
        r?
    };
    match z {
        Ok(a) => a[1],
        Err(e) => e,
    }
}
#[unsafe(no_mangle)]
pub fn probe_option(x: u64) -> u64 {
    let z: Option<[u64; 2]> = try {
        let r = if x == 0 { None } else { Some([11, x]) };
        r?
    };
    match z {
        Some(a) => a[1],
        None => 91,
    }
}
use core::ops::FromResidual;
#[unsafe(no_mangle)]
pub fn probe_ref(x: u64) -> u64 {
    let err: Result<core::convert::Infallible, &u64> = Err(&x);
    let r: Result<[u64; 2], &u64> = FromResidual::from_residual(err);
    match r {
        Ok(_) => 42,
        Err(e) => *e,
    }
}
