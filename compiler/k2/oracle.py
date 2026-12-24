"""Install test-only constructors in the isolated reference crate."""

def install(root):
    # Keep opaque payload construction inside the modules that own the fields.
    # These inert markers never enter the live scheduler or a device operation.
    def append(path, source):
        with (root / path).open("a") as f:
            f.write("\n" + source + "\n")

    append("scoped_pointers/heap.rs", """
impl HeapReservation {
    pub(crate) fn scheduler_marker() -> Self {
        Self {slot:0, generation:1, job:1, owner:OwnerAccount{index:0, serial:1}}
    }
}""")
    append("core/heap.rs", """
impl HeapEventPermit {
    pub(crate) fn scheduler_marker(owner:AllocationOwner) -> Self {
        Self {owner, event:1, number:1}
    }
}""")
    append("os/heap_application.rs", """
pub(super) fn scheduler_marker(process:ProcessKey)->HeapFreeWait {
    let owner=AllocationOwner{process,context:1,domain:DomainId(1)};
    HeapFreeWait{owner,reservation:HeapReservation::scheduler_marker(),object:ObjectId(1),
                 event:HeapEventPermit::scheduler_marker(owner)}
}""")
    append("os/native_events.rs", """
pub(super) fn scheduler_marker()->WaitBinding {
    WaitBinding{token:1,context:(1,DomainId(1),1)}
}""")
    append("os.rs", """
pub fn scheduler_reference(p:&mut Process, word:u64)->bool {
    let b=word.to_le_bytes();
    let key=ProcessKey{slot:0,generation:1};
    let device=DeviceBinding{object:ObjectId(1),generation:Generation(1)};
    p.state=[ProcessState::Running,ProcessState::Zombie,ProcessState::Free,
             ProcessState::Retired][b[0] as usize];
    p.waiting_on=(b[1]!=0).then_some(WaitState{child:key,kind:WaitKind::Exec,handle_slot:None});
    p.io_wait=(b[2]!=0).then_some(IoWait{request:DeviceRequestKey{
        device,request:RequestHandle{slot:0,generation:1}}});
    p.recv_wait=(b[3]!=0).then_some(RecvWait{peer:key});
    p.event_wait=(b[4]!=0).then_some(DeviceEventWait{device,observed_sequence:1});
    p.heap_free_wait=(b[5]!=0).then(||heap_application::scheduler_marker(key));
    p.native_paused=b[6]!=0;
    p.native_wait=(b[7]!=0).then(native_events::scheduler_marker);
    p.is_schedulable()
}""")
