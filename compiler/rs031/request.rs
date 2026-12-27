#![no_std]
#![feature(error_generic_member_access)]
use core::{error::Request, fmt};

#[unsafe(no_mangle)]
pub fn relay_request(request: &Request<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    fmt::Debug::fmt(request, f)
}
