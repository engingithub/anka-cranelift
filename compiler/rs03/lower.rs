//! Verify the allocation effects on every straight-line path before emission.
use super::{Frame, typed_module};
use anka::anka64::{
    isa::{Asm64, Cond},
    os::{SYS_FREE, SYS_MALLOC},
};
use cranelift_codegen::{
    ir::{Endianness, ExternalName, Function, InstructionData as D, Opcode as O, Value, types},
    settings, verify_function,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Word {
    Input,
    Imm(i64),
    Ptr(u8),
    Read(u8),
}
#[derive(Debug, PartialEq, Eq, Clone)]
enum Effect {
    Shim,
    New(bool),
    Test(Word),
    Store(Word, Word),
    Load(Word),
    Free(Word),
    Return(Word),
}
use Effect::*;
use Word::*;

fn path(f: &Function, ids: [u32; 4], choices: &[bool]) -> Option<Vec<Effect>> {
    let d = &f.dfg;
    let mut b = f.layout.entry_block()?;
    let [input] = d.block_params(b)[..] else {
        return None;
    };
    let mut values = HashMap::from([(input, Input)]);
    let mut effects = vec![];
    let mut seen = HashSet::new();
    let mut branches = choices.iter();
    let mut count = 0;
    'blocks: while seen.insert(b) {
        for i in f.layout.block_insts(b) {
            let get = |v: Value| values.get(&d.resolve_aliases(v)).copied();
            let edge = |e: cranelift_codegen::ir::BlockCall| {
                (e.len(&d.value_lists) == 0).then(|| e.block(&d.value_lists))
            };
            let result = match d.insts[i] {
                D::NullAry { opcode: O::Nop } => continue,
                D::Jump {
                    opcode: O::Jump,
                    destination,
                } => {
                    b = edge(destination)?;
                    continue 'blocks;
                }
                D::Brif {
                    opcode: O::Brif,
                    arg,
                    blocks,
                } => {
                    effects.push(Test(get(arg)?));
                    b = edge(blocks[usize::from(!*branches.next()?)])?;
                    continue 'blocks;
                }
                D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                } => Imm(imm.bits()),
                D::Call {
                    opcode: O::Call,
                    func_ref,
                    ..
                } => {
                    let ext = &d.ext_funcs[func_ref];
                    let ExternalName::User(key) = ext.name else {
                        return None;
                    };
                    let sym = &f.params.user_named_funcs()[key];
                    if sym.namespace != 0 {
                        return None;
                    }
                    let shim = ids.iter().position(|id| *id == sym.index)?;
                    let args = d
                        .inst_args(i)
                        .iter()
                        .map(|&a| get(a))
                        .collect::<Option<Vec<_>>>()?;
                    match (shim, args.as_slice()) {
                        (0, []) => {
                            effects.push(Shim);
                            continue;
                        }
                        (1 | 2, [Imm(8), Imm(8)]) => {
                            effects.push(New(shim == 2));
                            count += 1;
                            Ptr(count)
                        }
                        (3, [p, Imm(8), Imm(8)]) => {
                            effects.push(Free(*p));
                            continue;
                        }
                        _ => return None,
                    }
                }
                D::Store {
                    opcode: O::Store,
                    args: [v, p],
                    offset,
                    flags,
                } if i32::from(offset) == 0
                    && d.value_type(v) == types::I64
                    && flags.notrap()
                    && flags.endianness(Endianness::Little) == Endianness::Little =>
                {
                    effects.push(Store(get(p)?, get(v)?));
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if i32::from(offset) == 0
                    && flags.notrap()
                    && flags.endianness(Endianness::Little) == Endianness::Little =>
                {
                    let p = get(arg)?;
                    let Ptr(n) = p else { return None };
                    effects.push(Load(p));
                    Read(n)
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } => {
                    let [v] = d.inst_args(i) else { return None };
                    if branches.next().is_some() {
                        return None;
                    }
                    effects.push(Return(get(*v)?));
                    return Some(effects);
                }
                _ => return None,
            };
            let [v] = d.inst_results(i) else { return None };
            if d.value_type(*v) != types::I64 {
                return None;
            }
            values.insert(*v, result);
        }
        return None;
    }
    None
}

fn admit(f: &Function, ids: [u32; 4]) -> Result<(), String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let check = |choices: &[bool], want: &[Effect]| {
        if path(f, ids, choices).as_deref() != Some(want) {
            return Err("unsupported allocation layout or data flow".to_owned());
        }
        Ok(())
    };
    let mut prefix = vec![Shim, New(false), Test(Ptr(1))];
    prefix.push(Return(Imm(1)));
    check(&[false], &prefix)?;
    prefix.pop();
    for extra in [false, true] {
        let mut seq = vec![
            Store(Ptr(1), Input),
            Load(Ptr(1)),
            Shim,
            New(false),
            Test(Ptr(2)),
        ];
        if extra {
            seq.push(Free(Ptr(2)))
        }
        seq.extend([Free(Ptr(1)), Shim, New(true), Test(Ptr(3)), Return(Imm(2))]);
        let mut want = prefix.iter().chain(&seq).cloned().collect::<Vec<_>>();
        check(&[true, extra, false], &want)?;
        want.pop();
        want.extend([Load(Ptr(3)), Free(Ptr(3)), Test(Read(3)), Return(Read(1))]);
        check(&[true, extra, true, false], &want)?;
        want.pop();
        want.push(Return(Imm(3)));
        check(&[true, extra, true, true], &want)?;
    }
    Ok(())
}

fn malloc(a: &mut Asm64) {
    a.movi(0, SYS_MALLOC as i32);
    a.movi(1, 8);
    for reg in 2..6 {
        a.movi(reg, 0)
    }
    a.trap(0);
    a.cmpi(2, 0);
}
fn free(a: &mut Asm64, p: u8) {
    a.pmov(2, p);
    a.movi(0, SYS_FREE as i32);
    a.movi(1, 0);
    a.trap(0);
}

pub fn emit_heap(f: &Function, name: &str, ids: [u32; 4]) -> Result<Vec<u8>, String> {
    admit(f, ids)?;
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 0);
    a.pwrite(0, 2, 8);
    a.pread(6, 2, 8);
    malloc(&mut a);
    a.bcc(Cond::Eq, 4);
    a.movi(0, 1);
    a.punframe();
    a.ret();
    a.pmov(8, 0);
    a.pwrite(6, 8, 8);
    a.pread(6, 8, 8);
    malloc(&mut a);
    a.bcc(Cond::Ne, 5);
    free(&mut a, 0);
    free(&mut a, 8);
    malloc(&mut a);
    a.bcc(Cond::Eq, 5);
    a.movi(8, 0);
    a.movi(0, 2);
    a.punframe();
    a.ret();
    a.pread(7, 0, 8);
    free(&mut a, 0);
    a.movi(2, 0);
    a.movi(8, 0);
    a.cmpi(7, 0);
    a.bcc(Cond::Eq, 3);
    a.movi(0, 3);
    a.bcc(Cond::Al, 4);
    a.plocal(2, 0);
    a.pwrite(6, 2, 8);
    a.pread(0, 2, 8);
    a.punframe();
    a.ret();
    typed_module(&a.to_bytes(), &Frame::fixture(), name, &[], &[1], &[])
}
