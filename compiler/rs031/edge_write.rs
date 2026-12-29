#![no_std]

extern crate alloc;
use alloc::boxed::Box;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

#[repr(C)]
pub struct Node {
    header: (NonNull<Node>, usize),
    edges: [MaybeUninit<NonNull<Node>>; 3],
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn owner(node: Box<Node>) -> Box<Node> {
    node
}

#[unsafe(no_mangle)]
pub fn initialize(node: Box<Node>, edge: NonNull<Node>) -> Box<Node> {
    let mut node = owner(node);
    #[cfg(use_borrow)]
    {
        let slot = node.edges[0].write(edge);
        *slot = edge;
    }
    #[cfg(not(use_borrow))]
    node.edges[0].write(edge);
    node
}
