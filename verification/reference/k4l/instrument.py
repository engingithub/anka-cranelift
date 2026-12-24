"""Instrument only a disposable Anka source tree. Fail on ambiguous anchors."""
from pathlib import Path

HERE = Path(__file__).resolve().parent


def instrument(src):
    def patch(file, old, new, count=1):
        path = src / file
        text = path.read_text()
        if text.count(old) != count:
            raise ValueError(f"review {file} anchor {old!r}")
        path.write_text(text.replace(old, new))

    def before(file, anchor, code, count=1):
        patch(file, anchor, code + "\n" + anchor, count)

    def after(file, anchor, code, count=1):
        patch(file, anchor, anchor + "\n" + code, count)

    os = "os.rs"
    dev = "dev_runner.rs"
    with (src / os).open("a") as f:
        f.write("\npub(crate) mod k4l {\n" + (HERE/"trace.rs").read_text() + "\n}\n")
    after("os/application_entry.rs", "mod tc123_tests {", (HERE/"reference.rs").read_text())
    with (src / dev).open("a") as f:
        f.write("\nuse super::os::k4l;\n")
    # Faults alter inputs before sealing, admission or boot. The source
    # validation, dispatch, grant derivation and collection paths stay intact.
    before(dev, "    // Allocate both transient PM-managed objects", """
    let mut control_bytes=control_bytes;
    match k4l::case().as_str() {
        "bad-layout"=>control_bytes[56]=1,
        "mismatched-size"=>control_bytes[8..16].copy_from_slice(&(artifact.code_size-4).to_le_bytes()),
        _=>{}
    }
    if k4l::case()=="callable" {
        k4l::save("supervisor.bin",&supervisor_code);
        k4l::save("control.bin",&control_bytes);
    }
    k4l::log(format!("CONTROL {:?}",control_bytes.chunks_exact(8)
        .map(|w|u64::from_le_bytes(w.try_into().unwrap())).collect::<Vec<_>>()));
    """)
    before(dev, "    let entry_selection = if callable_entry {", """
    let mut boot_info=boot_info;
    let mut artifact=artifact;
    match k4l::case().as_str() {
        "no-rx"=>boot_info.grants.retain(|g|g.obj!=artifact.key.object || g.offset!=0),
        "no-read"=>boot_info.grants.retain(|g|g.obj!=artifact.key.object || g.offset==0),
        "no-control"=>boot_info.grants.retain(|g|g.obj!=control_obj),
        "bad-entry"=>artifact.entry=4,
        _=>{}
    }
    k4l::log(format!("SELECT entry={} code={} literals={} image={}",artifact.entry,
        artifact.code_size,artifact.lit_start,artifact.logical_size));
    """)
    before(dev, "    if let Err(err) = kernel.boot(&boot_info) {",
           '    k4l::log(format!("BOOT {boot_info:?}"));')
    before(dev, "    let child_result = match wait_tag {",
           '    k4l::log(format!("WAIT_RESULT {wait_tag} {wait_detail}"));')
    patch("core.rs", "Ok(word) => self.execute_fetched(fabric, word),", """
        Ok(word) => {
            super::os::k4l::log(format!("FETCH {} {} {:08x}", self.domain.0,self.pc,word));
            self.execute_fetched(fabric, word)
        },""")
    after(os, "let key = self.spawn(core);", """
        k4l::log(format!("PREPARE {} {} domain={} pc={} stack={} size={} trap={} protected_ok={}",
            key.slot,key.generation,dom.0,self.processes[key.slot].core.pc,
            layout.stack_vaddr,layout.stack_size,layout.trap_vaddr,protected.is_ok()));
        if let Ok(Some((_,Some(bytes))))=&startup {
            if k4l::case()=="callable" {k4l::save("launcher.bin",bytes);}
        }""")
    after(os,"fn handle_spawn(&mut self, idx: usize) {",
          'k4l::log(format!("SPAWN {} {:?}",idx,&self.processes[idx].core.r[1..9]));')
    after(os,"let handle = self.install_lifecycle(idx, child_key);",
          'k4l::log(format!("HANDLE {} {} {} {}",idx,handle.as_u64(),child_key.slot,child_key.generation));',2)
    after(os,"let raw_handle = self.processes[idx].core.r[R1 as usize];",
          'k4l::log(format!("WAIT {} {}",idx,raw_handle));')
    before(os,"// Child still running — block the parent",
           'k4l::log(format!("BLOCK {} {}",idx,child_idx));')
    before(os,"self.processes[slot].result = Some(result);",
           'k4l::log(format!("EXIT {} {:?}",slot,result));')
    after(os,"self.processes[slot].state = ProcessState::Free;",
          'k4l::log(format!("FREE {} {}",slot,next_g));')
    before("fabric.rs", "        Some(cap)\n    }\n\n    /// Delegate a narrow DMA span", """
        super::os::k4l::log(format!("DERIVE {} {} {} {} {} {:?}",domain.0,
            parent.object().0,parent.generation().0,child_offset,child_length,child_perms));
    """)
