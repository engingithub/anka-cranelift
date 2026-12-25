#![no_std]

// Require the target core metadata and exercise its const implementation.
use core::num::NonZero;

const VALUE: NonZero<u64> = NonZero::new(42).unwrap();
const _: () = assert!(VALUE.get() == 42);

pub fn choose(flag: bool) -> Option<NonZero<u64>> {
    if flag { Some(VALUE) } else { None }
}
