use anka_pal::{Stdout, exit};
use std::io::Write;

#[unsafe(no_mangle)]
pub fn guest() -> ! {
    let message = *b"Anka64!\n";
    match Stdout.write(&message) {
        Ok(8) => exit(0),
        _ => exit(1),
    }
}
