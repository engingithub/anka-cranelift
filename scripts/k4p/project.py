"""Port Anka scheduler guards and lifecycle ABI to two hardware contexts."""
import re

def project(anka):
    os = (anka / "src/anka64/os.rs").read_text()
    guard = os.split("pub fn is_schedulable(&self) -> bool {", 1)[1].split("}", 1)[0]
    fields = re.findall(r'self\.(\w+)\.is_none\(\)', guard)
    if fields != ['waiting_on','io_wait','recv_wait','event_wait','heap_free_wait','native_wait']:
        raise ValueError(guard)
    exit_decl = re.search(r'pub const SYS_EXIT: u64 = \d+;', os)[0]
    source = '#![no_std]\n'+exit_decl+"""
#[inline(always)]
unsafe fn get(p:*mut u64, i:usize)->u64 {p.add(i).read_volatile()}
#[inline(always)]
unsafe fn set(p:*mut u64, i:usize, v:u64) {p.add(i).write_volatile(v)}
"""
    predicates={}
    for base in [16,24]:
        test = guard.replace('self.state == ProcessState::Running',f'get(p,{base}) == 1')
        for i,field in enumerate(fields):
            test=test.replace(f'self.{field}.is_none()',f'get(p,{base+i+1}) == 0')
        test=test.replace('!self.native_paused',f'get(p,{base+7}) == 0')
        predicates[base]=test
    return source + """
// Two pre-admitted protected jobs. Only EXIT is needed. Timer entry
// cannot export a reply even when the supervisor modifies its scratch words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p:*mut u64)->u64 {
    let current=get(p,0);
    if current==0 {
        set(p,16,1);
        set(p,24,1);
        set(p,6,get(p,2));
        return 1;
    }
    if get(p,1)==0 {
        if current==1 {
            if get(p,8)!=SYS_EXIT {return 0;}
            set(p,3,get(p,9));set(p,16,2);set(p,15,1);
        } else {
            if get(p,12)!=SYS_EXIT {return 0;}
            set(p,32,get(p,13));set(p,24,2);set(p,15,2);
        }
    } else if current==1 {
        set(p,8,99);set(p,9,99);set(p,10,99);
    } else {
        set(p,12,99);set(p,13,99);set(p,14,99);
    }
    if current==1 && ready24(p) {return 2;}
    if ready16(p) {return 1;}
    if ready24(p) {return 2;}
    0
}
""".replace("ready16(p)", "("+predicates[16]+")").replace("ready24(p)", "("+predicates[24]+")")
