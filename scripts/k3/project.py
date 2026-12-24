"""Extract the shared K3 guards and specialize the hosted interfaces to the board."""
import re
from pathlib import Path


def project(anka):
    os = (anka / 'src/anka64/os.rs').read_text()
    app = (anka / 'src/anka64/os/application_run.rs').read_text()

    def one(pattern, src=os):
        result, = re.findall(pattern, src, re.M | re.S)
        return result

    boot = one(r'pub fn boot\(&mut self, info: &BootInfo\).*?\n(.*?)        // Image backing range')
    checks = re.findall(r'if ([^\n{]+) \{\s+return Err\(BootError::\w+\);', boot)
    if len(checks) != 8:
        raise ValueError(checks)
    boot_body = ''
    for i, test in enumerate(checks):
        if i == 1:
            boot_body += "if !exists {return 0;}\n"
        if i == 5:
            boot_body += "let image_size=obj_size-img.code_offset;\n"
        test = test.replace('self.booted','booted').replace('obj.state != ObjectState::Sealed','!sealed')
        if i >= 6:
            test = 'img.lit_start != 0 && (' + test + ')'
        boot_body += 'if '+test+' {return 0;}\n'
    dispatch = one(r'(match words\[R0 as usize\]) \{[^;]*?',os[os.index('    fn handle_syscall('):])
    arm = one(r'^                (SYS_WRITE => )self.handle_protected_buffer_write\(idx, words, kinds\),$')
    write = one(r'    fn handle_protected_buffer_write\(.*?\n(.*?)\n    }')
    guard = one(r'if (words\[1\].*?length > MAX_WRITE) \{',write)
    for i in (0,2):
        guard = guard.replace(f'kinds[{i}].is_some()',f'kind{i} != 0')
    if write.count("core.syscall_read_span(") != 3 or 'None => u64::MAX' not in write:
        raise ValueError("review the staging contract")
    constants = [one(r'^pub const SYS_WRITE: u64 = \d+;'),one(r'^const MAX_WRITE: u64 = .*?;')]
    for n in ('OUTPUT_BYTES','IO_CHUNK'):
        constants.append(one(rf'^pub\(crate\) const {n}[^;]+;',app))
    constants.append(one(r'^pub\(crate\) fn output_fits\(.*?^}',app))
    # The only guest pointers used here address supervisor registers. The
    # saved caller pointer never becomes an integer address in guest code.
    source = '#![no_std]\n'+'\n'.join(constants)+"""
const R0:u8=0;
struct Image{code_size:u64,entry:u64,code_offset:u64,lit_start:u64}
#[inline(always)]
unsafe fn get(p:*mut u64,i:usize)->u64{p.add(i).read_volatile()}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn startup(p:*mut u64)->u64{
    let booted=get(p,0)!=0;
    let sealed=get(p,1)==1;
    let img=Image{code_size:get(p,2),entry:get(p,3),code_offset:get(p,4),lit_start:get(p,6)};
    let obj_size=get(p,5);
    let exists=get(p,7)==1;
""" + boot_body + """
    1
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vector(p:*mut u64)->u64{
    let words=[get(p,0),get(p,1),get(p,2),get(p,3),get(p,4),get(p,5)];
    let kind0=get(p,6);
    let kind2=get(p,8);
    """ + dispatch + """ {
        """ + arm + """ {},
        _=>return u64::MAX-1,
    }
    let length = words[4];
    if """+guard+""" {return u64::MAX;}
    if !output_fits(get(p,9) as usize,length){return u64::MAX;}
    if get(p,7)!=1 || get(p,10)!=1 {return u64::MAX;}
"""
    # Fixed stack-backed port, one word per staged byte. The hardware
    # checks the saved pair and the entire span again on each access.
    for i in range(8):
        source += f"""
    if length>{i} {{
        if get(p,{32+i})!=1 {{return u64::MAX;}}
        p.add({19+i}).write_volatile(get(p,{11+i}));
    }}
"""
    return source+"""
    if length>8 || get(p,40)!=1 {return u64::MAX;}
    p.add(27).write_volatile(length);
    length
}
"""
