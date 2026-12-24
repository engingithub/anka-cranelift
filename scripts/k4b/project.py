"""Port Anka scheduler guards and lifecycle ABI to two hardware contexts."""
import re

def project(anka):
    os = (anka / "src/anka64/os.rs").read_text()
    guard = os.split("pub fn is_schedulable(&self) -> bool {", 1)[1].split("}", 1)[0]
    fields = re.findall(r'self\.(\w+)\.is_none\(\)', guard)
    if fields != ['waiting_on','io_wait','recv_wait','event_wait','heap_free_wait','native_wait']:
        raise ValueError(guard)
    exit_decl = re.search(r'pub const SYS_EXIT: u64 = \d+;', os)[0]
    native = (anka / "src/anka64/os/native_events.rs").read_text()
    abi = (anka / "src/anka64/os/native_events/syscall.rs").read_text()
    event = re.search(r'pub const SYS_NATIVE_EVENT:u64=\d+;', os)[0]
    errors = re.search(r'pub enum Error \{.*?\}', native, re.S)[0]
    if "self.native_wait_install(key,words[2],words[3],block)" not in abi:
        raise ValueError("Review NE147 ABI")
    source = '#![no_std]\n'+exit_decl+'\n'+event+'\n#[repr(u64)]\n'+errors+"""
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
// One ordered endpoint with receive grant 2 and delegated POST grant 3.
// The hardware binds the completion doorbell to a single suspended event.
// The guest owns admission, blocking, grant rechecks and wakeup policy.
#[inline(always)]
unsafe fn answer(p:*mut u64, target:u64,ticket:u64,status:u64,value:u64){
    set(p,45,target);set(p,43,status);set(p,44,value);set(p,42,ticket);
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p:*mut u64)->u64 {
    let current=get(p,0);
    if current==0 {
        set(p,16,1);set(p,24,1);set(p,6,get(p,2));
        set(p,48,2);set(p,49,3);
        if get(p,46)==2 {return 2;}
        return 1;
    }
    if get(p,1)==0 {
        let op=get(p,35);
        let ticket=get(p,41);
        if op==SYS_EXIT {
            if current==1 {set(p,3,get(p,36));set(p,16,2);set(p,15,1);}
            else {set(p,32,get(p,36));set(p,24,2);set(p,15,2);}
        } else if op==SYS_NATIVE_EVENT {
            let grant=get(p,37);
            if get(p,34)!=0 {answer(p,current,ticket,Error::Denied as u64,0);}
            else if current==1 && get(p,36)==4 {
                let observed=get(p,38);
                let block=get(p,39);
                let cursor=get(p,33);
                if block>1 {answer(p,current,ticket,Error::Denied as u64,0);}
                else if grant==get(p,49) {answer(p,current,ticket,Error::Denied as u64,0);}
                else if grant!=get(p,48) {answer(p,current,ticket,Error::Stale as u64,0);}
                else if observed>cursor {answer(p,current,ticket,Error::Stale as u64,0);}
                else if cursor!=0 {answer(p,current,ticket,0,cursor);}
                else if block==0 {answer(p,current,ticket,Error::WouldBlock as u64,0);}
                else {
                    set(p,50,grant);set(p,51,observed);set(p,22,ticket);
                }
            } else if current==2 && get(p,36)==1 && grant==get(p,49) {
                // Trusted diagnostic revocation between installation and POST.
                // The producer cannot choose this input.
                if get(p,47)==1 {set(p,48,0);}
                set(p,52,get(p,38));set(p,33,1);
                let wait=get(p,22);
                if wait!=0 {
                    if get(p,48)!=get(p,50) {answer(p,1,wait,Error::Stale as u64,0);}
                    else if get(p,33)>get(p,51) {answer(p,1,wait,0,get(p,33));}
                    else {return 0;}
                    set(p,22,0);set(p,50,0);set(p,51,0);
                }
                answer(p,current,ticket,0,1);
            } else {answer(p,current,ticket,Error::Denied as u64,0);}
        } else {return 0;}
    } else {
        set(p,43,99);set(p,44,99);
    }
    if current==1 && ready24(p) {return 2;}
    if ready16(p) {return 1;}
    if ready24(p) {return 2;}
    0
}
""".replace("ready16(p)", "("+predicates[16]+")").replace("ready24(p)", "("+predicates[24]+")")
