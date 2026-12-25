//! Encode a Wasmtime scalar plan as a typed Anka64 AOM.
use super::{Frame, typed_module};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    ir::Function,
    isa::riscv64::anka::scalar::{Word, lower},
};

fn materialize(w: Word) -> Result<Asm64, String> {
    let mut a = Asm64::new();
    match w {
        Word::Literal(n) if (-131072..=131071).contains(&n) => a.movi(0, n as i32),
        Word::Literal(_) => return Err("constant exceeds MOVI".into()),
        Word::Lane(0) => (),
        Word::Lane(r) => {
            a.plocal(10, 0);
            a.pwrite(r, 10, 8);
            a.pread(0, 10, 8);
        }
    }
    Ok(a)
}

pub fn emit_rs02(f: &Function, name: &str) -> Result<Vec<u8>, String> {
    let plan = lower(f)?;
    let mut a = Asm64::new();
    a.pframe(0);
    let zero = materialize(plan.zero)?;
    let nonzero = materialize(plan.nonzero)?;
    let mut code = if let Some(lane) = plan.lane {
        a.cmpi(lane, 0);
        a.bcc(Cond::Ne, zero.here() as i32 + 2);
        let mut jump = Asm64::new();
        jump.bcc(Cond::Al, nonzero.here() as i32 + 1);
        [
            a.to_bytes(),
            zero.to_bytes(),
            jump.to_bytes(),
            nonzero.to_bytes(),
        ]
        .concat()
    } else {
        [a.to_bytes(), zero.to_bytes()].concat()
    };
    let mut end = Asm64::new();
    end.punframe();
    end.ret();
    code.extend(end.to_bytes());
    typed_module(
        &code,
        &Frame::fixture(),
        name,
        &[],
        &vec![1; f.signature.params.len()],
        &[],
    )
}
