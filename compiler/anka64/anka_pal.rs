//! Anka64 PAL cross-build. The driver extracts the remaining stubs from rust-src.
#![feature(never_type)]
#![allow(dead_code)]

include!("unsupported.rs");

// Compiler bindings. A guest buffer remains a protected slice through SYS_WRITE.
// The current AOM ABI projects the Result to a count or u64::MAX on denial.
unsafe extern "Rust" {
    safe fn anka_sys_write(buf: &[u8]) -> io::Result<usize>;
    safe fn anka_sys_exit(code: i32) -> !;
}

pub struct Stdout;

impl io::Write for Stdout {
    #[unsafe(export_name = "anka_stdout_write")]
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        anka_sys_write(buf)
    }

    #[unsafe(export_name = "anka_stdout_flush")]
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[unsafe(export_name = "anka_exit")]
pub fn exit(code: i32) -> ! {
    anka_sys_exit(code)
}

#[unsafe(export_name = "anka_abort_internal")]
pub fn abort_internal() -> ! {
    anka_sys_exit(101)
}
