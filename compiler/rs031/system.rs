#![no_std]
#![feature(staged_api)]
#![allow(internal_features)]
#![unstable(feature = "anka_test", issue = "none")]
extern crate alloc as rust_alloc;
pub mod alloc {
    pub use core::alloc::{GlobalAlloc, Layout};
    pub struct System;
    mod anka {
        include!("system.rs");
    }
}
