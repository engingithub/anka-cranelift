//! K2. Lower one verified Rust match to a protected Anka64 leaf.
//! The compiler hook checks the Rust type and layout. This pass verifies
//! every reachable CLIF operation before generating the first instruction.
use super::{typed_module, Frame};
use anka::anka64::isa::{Asm64, Cond, R0, R2, R4, R5, R6};
use cranelift_codegen::{
    ir::{condcodes::IntCC, types, Block, Function, InstructionData as D, Opcode as O},
    settings, verify_function,
};

pub const NAME: &str = "encode_wait_result";
// AnkaCC type 1001 = int*. The two pointers refer to a two-word input
// record and writable detail respectively. The tag is the scalar return.
pub const PARAMS: &[u64] = &[1001, 1001];

#[derive(Debug, Copy, Clone)]
enum Detail {
    Payload,
    Immediate(i32),
}

fn admit(f: &Function) -> Result<Vec<(i32, Detail)>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    if f.signature.params.len() != 1
        || f.signature.returns.len() != 2
        || f.signature
            .params
            .iter()
            .chain(&f.signature.returns)
            .any(|a| a.value_type != types::I64)
    {
        return Err("wrong Rust signature".into());
    }
    let entry = f.layout.entry_block().ok_or("missing entry")?;
    let input = d.block_params(entry)[0];
    let ops = |b: Block| {
        f.layout
            .block_insts(b)
            .filter(|&i| d.insts[i].opcode() != O::Nop)
            .collect::<Vec<_>>()
    };
    let res = |i| d.first_result(i);
    let block = |b: cranelift_codegen::ir::BlockCall| b.block(&d.value_lists);
    let check = || -> Option<Vec<(i32, Detail)>> {
        // Rustc's single argument home only carries the original reference.
        // Fold that stack round trip into a live pair, never two integer moves.
        let [save, jump] = ops(entry)[..] else {
            return None;
        };
        let D::StackStore {
            arg,
            stack_slot,
            offset,
            ..
        } = d.insts[save]
        else {
            return None;
        };
        if arg != input || i32::from(offset) != 0 {
            return None;
        }
        let D::Jump { destination, .. } = d.insts[jump] else {
            return None;
        };
        let [base, tag, guard, br] = ops(block(destination))[..] else {
            return None;
        };
        let origin = |i| matches!(d.insts[i],D::StackLoad{stack_slot:s,offset,..} if s==stack_slot && i32::from(offset)==0 && d.value_type(res(i))==types::I64);
        let load = |i, v| matches!(d.insts[i],D::Load{opcode:O::Load,arg,offset,flags} if arg==v && i32::from(offset)==0 && flags.notrap() && flags.endianness(cranelift_codegen::ir::Endianness::Little)==cranelift_codegen::ir::Endianness::Little && d.value_type(res(i))==types::I64);
        if !origin(base) || !load(tag, res(base)) {
            return None;
        }
        let D::IntCompareImm {
            cond: IntCC::UnsignedGreaterThan,
            arg,
            imm,
            ..
        } = d.insts[guard]
        else {
            return None;
        };
        if arg != res(tag) || imm.bits() != i64::from(u32::MAX) {
            return None;
        }
        let D::Brif {
            arg,
            blocks: [bad, good],
            ..
        } = d.insts[br]
        else {
            return None;
        };
        if arg != res(guard) {
            return None;
        }
        let [trap] = ops(block(bad))[..] else {
            return None;
        };
        if !matches!(
            d.insts[trap],
            D::Trap {
                opcode: O::Trap,
                ..
            }
        ) {
            return None;
        }
        let [reduce, dispatch] = ops(block(good))[..] else {
            return None;
        };
        if !matches!(d.insts[reduce],D::Unary{opcode:O::Ireduce,arg} if arg==res(tag) && d.value_type(res(reduce))==types::I32)
        {
            return None;
        }
        let D::BranchTable { arg, table, .. } = d.insts[dispatch] else {
            return None;
        };
        let table = &d.jump_tables[table];
        if arg != res(reduce)
            || block(table.default_block()) != block(bad)
            || table.as_slice().len() != 4
        {
            return None;
        }
        let number = |i| match d.insts[i] {
            D::UnaryImm {
                opcode: O::Iconst,
                imm,
            } if (-131072..131072).contains(&imm.bits()) => Some(imm.bits() as i32),
            _ => None,
        };
        table.as_slice().iter().enumerate().map(|(index,&dest)|{
            let body=ops(block(dest));
            let (tag,detail,ret,value)=match body.as_slice(){
                &[home,add,read,t,r] if index==0 && origin(home)=>{
                    if !matches!(d.insts[add],D::BinaryImm64{opcode:O::IaddImm,arg,imm} if arg==res(home) && imm.bits()==8) || !load(read,res(add)){return None}
                    (t,read,r,Detail::Payload)
                }
                &[t,x,r] if index!=0=>(t,x,r,Detail::Immediate(number(x)?)),
                _=>return None,
            };
            let code=number(tag)?;
            if d.insts[ret].opcode()!=O::Return||d.inst_args(ret)!=[res(tag),res(detail)] {return None}
            Some((code,value))
        }).collect()
    };
    check().ok_or_else(|| "unsupported wait control flow, return values or pointer origin".into())
}

pub fn emit_wait(f: &Function) -> Result<Vec<u8>, String> {
    let arms = admit(f)?;
    let mut a = Asm64::new();
    a.pframe(0);
    a.pread(R4, R0, 8);
    // Full-width comparisons subsume the CLIF range guard and ireduce.
    // Invalid external inputs never enter the Rust enum domain. Return the
    // invalid tag without writing detail or dispatching a supervisor TRAP.
    for (index, (tag, detail)) in arms.into_iter().enumerate() {
        a.cmpi(R4, index as i32);
        let skip = a.here();
        a.bcc(Cond::Ne, 0);
        match detail {
            Detail::Payload => {
                a.movi(R5, 8);
                a.padd(R6, R0, R5);
                a.pread(R5, R6, 8);
            }
            Detail::Immediate(n) => a.movi(R5, n),
        }
        a.pwrite(R5, R2, 8);
        a.movi(R0, tag);
        a.punframe();
        a.ret();
        let mut patch = Asm64::new();
        patch.bcc(Cond::Ne, a.here() - skip);
        a.words_mut()[skip as usize] = patch.words_mut()[0];
    }
    a.movi(R0, -1);
    a.punframe();
    a.ret();
    typed_module(&a.to_bytes(), &Frame::fixture(), NAME, &[], PARAMS, &[])
}
