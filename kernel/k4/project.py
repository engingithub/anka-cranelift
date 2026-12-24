"""Port Anka scheduler guards and lifecycle ABI to two hardware contexts."""
import re

def project(anka):
    os = (anka / "src/anka64/os.rs").read_text()
    guard = os.split("pub fn is_schedulable(&self) -> bool {", 1)[1].split("}", 1)[0]
    fields = re.findall(r'self\.(\w+)\.is_none\(\)', guard)
    if fields != ['waiting_on','io_wait','recv_wait','event_wait','heap_free_wait','native_wait']:
        raise ValueError(guard)
    constants = [re.search(r'pub const SYS_'+s+r': u64 = \d+;', os)[0]
                 for s in ('SPAWN','WAIT','YIELD','SEND','RECV','EXIT','MALLOC','FREE')]
    encode = re.search(r'fn encode_wait_result\(.*?^}', os, re.S|re.M)[0]
    source = '#![no_std]\n'+'\n'.join(constants)+"""
enum ProcessResult { Forced, Exited(u64), SupervisorFault, ProtectionFault }
#[inline(always)]
""" + encode + """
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
// Hardware slots are numbered 1 and 2. State 0 is vacant, 1 running,
// 2 exited, 3 reaped. Only the parent owns the single child handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p:*mut u64)->u64 {
    let current=get(p,0);
    if current==0 {
        set(p,16,1);
        set(p,6,get(p,2));
        return 1;
    }
    if get(p,1)==0 {
        if current==1 {
            let op=get(p,8);
            if op==SYS_SPAWN {
                if get(p,24)==0 && get(p,9)==2 {
                    set(p,24,1);
                    set(p,8,0);
                } else {set(p,8,u64::MAX);}
            } else if op==SYS_YIELD {set(p,8,0);}
            else if op==SYS_WAIT {
                if get(p,9)!=0 {set(p,8,u64::MAX);set(p,9,0);}
                else if get(p,24)==1 {set(p,17,2);}
                else if get(p,24)==2 {
                    set(p,24,3);set(p,8,0);set(p,9,get(p,32));
                } else {set(p,8,u64::MAX);set(p,9,0);}
            } else if op==SYS_RECV {
                if get(p,33)==1 {
                    set(p,33,0);set(p,8,get(p,34));set(p,9,1);
                } else {set(p,8,0);set(p,9,0);}
            } else if op==SYS_MALLOC {
                if get(p,4)==0 && get(p,9)==8 {
                    set(p,5,0);set(p,4,1);set(p,8,24576);
                } else {set(p,8,u64::MAX);}
            } else if op==SYS_EXIT {
                if get(p,4)==1 {set(p,4,0);set(p,5,0);}
                set(p,16,2);set(p,3,get(p,9));set(p,15,1);
            } else {set(p,8,u64::MAX);}
        } else {
            let op=get(p,12);
            if op==SYS_MALLOC {
                if get(p,4)==0 && get(p,13)==8 {
                    set(p,5,0);set(p,4,2);set(p,12,24576);
                } else {set(p,12,u64::MAX);}
            } else if op==SYS_FREE {
                if get(p,4)==2 && get(p,13)==24576 {
                    set(p,4,0);set(p,5,0);set(p,12,0);
                } else {set(p,12,u64::MAX);}
            } else if op==SYS_SEND {
                if get(p,13)==1 && get(p,16)==1 && get(p,33)==0 {
                    set(p,34,get(p,14));set(p,33,1);set(p,12,0);
                } else {set(p,12,u64::MAX);}
            } else if op==SYS_YIELD {set(p,12,0);}
            else if op==SYS_EXIT {
                if get(p,4)==2 {set(p,4,0);set(p,5,0);}
                let (tag, detail)=encode_wait_result(&ProcessResult::Exited(get(p,13)));
                set(p,32,detail);
                if get(p,17)==2 {
                    set(p,17,0);set(p,24,3);set(p,8,tag);set(p,9,detail);
                } else {set(p,24,2);}
                set(p,15,2);
            } else {set(p,12,u64::MAX);}
        }
    }
    if current==1 && ready24(p) {return 2;}
    if ready16(p) {return 1;}
    if ready24(p) {return 2;}
    0
}
""".replace("ready16(p)", "("+predicates[16]+")").replace("ready24(p)", "("+predicates[24]+")")
