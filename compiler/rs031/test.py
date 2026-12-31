"""RS03.1 Cargo rlib tests, run from the RS03 build with fresh target metadata."""
import os
from pathlib import Path
import runpy
import shutil
import subprocess


def unpack(archive, dest):
    # The target uses GNU ar. Darwin ar treats GNU long names as literal offsets.
    raw = archive.read_bytes()
    if not raw.startswith(b"!<arch>\n"):
        raise ValueError(archive)
    pos = 8
    names = b""
    seen = set()
    objects = []
    while pos < len(raw):
        header = raw[pos:pos+60]
        if header[58:] != b"`\n":
            raise ValueError("invalid ar header")
        name = header[:16].rstrip()
        size = int(header[48:58])
        pos += 60
        data = raw[pos:pos+size]
        if len(data) != size:
            raise ValueError("short ar member")
        pos += size + size % 2
        if name == b"/":
            continue
        if name == b"//":
            names = data
            continue
        if name.startswith(b"/"):
            offset = int(name[1:])
            name = names[offset:names.index(b"/\n", offset)]
        name = name.rstrip(b"/")
        if name in seen:
            raise ValueError("duplicate archive member")
        seen.add(name)
        if name == b"lib.rmeta" and data.startswith(b"rust"):
            continue
        if not name.endswith(b".o") or not data.startswith(b"ANKAOM1\0"):
            raise ValueError(f"unexpected member {name!r}")
        (dest / f"{archive.stem}-{len(objects)}.aom").write_bytes(data)
        objects.append(name)
    if b"lib.rmeta" not in seen or pos != len(raw):
        raise ValueError("missing metadata or invalid archive length")
    return objects


def build(work, out, plugin, rs):
    src = work / "cargo-fixture"
    shutil.copytree(Path(__file__).parent / "fixture", src)
    flags = ["-Zunstable-options", f"-Zcodegen-backend={plugin}", "--extern",
             f"core={out}/libcore.rmeta", "--extern", f"compiler_builtins={out}/libcompiler_builtins.rmeta",
             f"-Ldependency={out}"]
    for units in (1, 4):
        dest = out / f"cargo-{units}"
        dest.mkdir()
        target = work / f"cargo-target-{units}"
        env = dict(os.environ, RUSTC=str(rs["STAGE1"]), CARGO_INCREMENTAL="0",
                   CARGO_ENCODED_RUSTFLAGS="\x1f".join([*flags, f"-Ccodegen-units={units}"]))
        subprocess.run([rs["BUILD"] / "host/bin/cargo", "build", "--offline", "--locked",
                        "--target", rs["TARGET"], "--target-dir", target], cwd=src, env=env, check=True)
        deps = target / rs["TARGET"].stem / "debug/deps"
        for krate, count in [("helper", 2), ("consumer", 1)]:
            archive, = deps.glob(f"lib{krate}-*.rlib")
            depfile, = deps.glob(f"{krate}-*.d")
            if not archive.with_suffix(".rmeta").stat().st_size or "src/lib.rs" not in depfile.read_text():
                raise ValueError(f"missing metadata or dep-info for {krate}")
            local = dest / f"lib{krate}.rlib"
            shutil.copyfile(archive, local)
            names = unpack(local, dest)
            if len(names) != count or len({n.split(b"-fn")[0] for n in names}) != min(count, units):
                raise ValueError(f"unexpected unit partition {names}")
        # Force the metadata loader to read just the archive, without Cargo's sidecar.
        subprocess.run([rs["STAGE1"], *flags, "--edition=2024", "--crate-type=lib",
                        "--target", rs["TARGET"], "-Ccodegen-units=1", "--emit=obj",
                        "--extern", f"helper={dest}/libhelper.rlib", src / "src/lib.rs",
                        "-o", dest / "direct.aom"], cwd=dest, check=True)
        if (dest / "direct.aom").read_bytes() != (dest / "libconsumer-0.aom").read_bytes():
            raise ValueError("archive-only consumer differs from Cargo caller")
        print(f"PASS Cargo rlibs, metadata, dep-info and archive-only import ({units} CGUs requested)")

    # A crate can contain only metadata. A rejected item must never leave a
    # linkable partial archive, even when another function is supported.
    controls = work / "library-controls"
    controls.mkdir()
    command = [rs["STAGE1"], *flags, "--edition=2024", "--crate-type=rlib",
               "--target", rs["TARGET"], "-Ccodegen-units=1", "--emit=dep-info,metadata,link"]
    (controls / "empty.rs").write_text("#![no_std]\n")
    subprocess.run([*command, "empty.rs"], cwd=controls, check=True)
    if unpack(controls / "libempty.rlib", controls):
        raise ValueError("unexpected code in empty crate")
    (controls / "mixed.rs").write_text(
        "#![no_std]\npub fn inspect(p: &u64) -> u64 { *p }\npub static mut ANSWER: u64 = 42;\n")
    failed = subprocess.run([*command, "mixed.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "unsupported static ANSWER" not in failed.stderr
            or (controls / "libmixed.rlib").exists()):
        raise RuntimeError(f"expected rejection of unsupported static\n{failed.stderr}")
    print("PASS empty rlib and rejection of partial library")

    dest = out / "integers"
    dest.mkdir()
    for crate in ("integers", "turn"):
        source = Path(__file__).parent / f"{crate}.rs"
        subprocess.run([*command, source], cwd=dest, check=True)
        unpack(dest / f"lib{crate}.rlib", dest)

    (controls / "pair.rs").write_text(
        "#![no_std]\n#[unsafe(no_mangle)] pub fn identity"
        "(x: (u64, *const u8)) -> (u64, *const u8) { x }\n")
    subprocess.run([*command, "pair.rs"], cwd=controls, check=True)
    for ty in ("&mut [*const u8]", "&[*const u8]", "*mut *mut f32", "&[f64; 511]", "*const [*const u8; 1]", "&mut [*const u8; 2]", "(f64, *const u8)", "(f32, *const u8)"):
        (controls / "control.rs").write_text(
            f"#![no_std]\n#[unsafe(no_mangle)] pub fn identity(x: {ty}) -> {ty} {{ x }}\n")
        failed = subprocess.run([*command, "control.rs"], cwd=controls, capture_output=True, text=True)
        if (failed.returncode != 1 or "unsupported scalar ABI" not in failed.stderr
                or (controls / "libcontrol.rlib").exists()):
            raise RuntimeError(f"expected rejection of {ty}\n{failed.stderr}")
    print("PASS integer and rotation rlibs and eight ABI rejection controls")

    # Even names resembling rustc mangling must keep their explicit C linkage.
    (controls / "long.rs").write_text(
        '#![no_std]\n#[unsafe(export_name="_RNv_this_is_a_public_c_symbol_longer_than_the_sixty_three_byte_limit")]\n'
        'pub extern "C" fn ext(x: f64) -> f64 { x }\n')
    failed = subprocess.run([*command, "long.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "external C symbol exceeds 63 AOM name bytes" not in failed.stderr
            or (controls / "liblong.rlib").exists()):
        raise RuntimeError(f"expected rejection of oversized public C name\n{failed.stderr}")
    print("PASS explicit C name preserved at the AOM boundary")

    (controls / "badcast.rs").write_text(
        "#![no_std]\n#[repr(C)] pub struct Bad([*const u8;1]);\n"
        "#[unsafe(no_mangle)] pub fn bad()->Bad { Bad([0 as *const u8]) }\n")
    failed = subprocess.run([*command, "badcast.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "unsupported scalar ABI in badcast::bad" not in failed.stderr
            or (controls / "libbadcast.rlib").exists()):
        raise RuntimeError(f"expected rejection of pointer-bearing cast\n{failed.stderr}")
    (controls / "badenum.rs").write_text(
        "#![no_std]\npub enum Bad { Number(u64), Pointer(*const u8) }\n"
        "#[unsafe(no_mangle)] pub fn bad(x: u64)->Bad { Bad::Number(x) }\n")
    failed = subprocess.run([*command, "badenum.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "unsupported scalar ABI in badenum::bad" not in failed.stderr
            or (controls / "libbadenum.rlib").exists()):
        raise RuntimeError(f"expected rejection of pointer-bearing enum\n{failed.stderr}")
    print("PASS rejection of pointer-bearing aggregate and enum returns")

    # The 4,072-byte logical enum fits, but three protected cells do not.
    # A runtime branch cannot use the single-constructor payload proof.
    for name, body, reason in [
        # Casting a shared field does not turn it into an exclusive borrow.
        ("sharedcell", "pub struct Token(pub *const u8); "
         "#[repr(C)] pub struct State(pub Token,pub usize); "
         "#[repr(transparent)] pub struct Shared<'a>(pub &'a State); "
         "#[unsafe(no_mangle)] pub fn cell_ptr(x:&mut &mut State)->usize {x.1} "
         "pub unsafe fn reject(x:&mut Shared)->usize {"
         "cell_ptr(unsafe{&mut *(&mut x.0 as *mut &State as *mut &mut State)})}",
         "missing opaque NonNull authority"),
        # A user method with the same name can inspect or overwrite elements.
        ("fakeunsize", "use core::mem::MaybeUninit; pub struct Token(pub *const u8); "
         "#[repr(C)] pub struct State(pub Token,pub usize); "
         "#[repr(C)] pub struct Table(pub usize,pub [MaybeUninit<State>;2],pub usize); "
         "#[unsafe(no_mangle)] pub fn as_mut_slice(x:&mut [MaybeUninit<State>;2])"
         "->&mut [MaybeUninit<State>] {x} "
         "pub fn reject(x:&mut Table)->usize {as_mut_slice(&mut x.1).len()}",
         "missing opaque NonNull authority"),
        # An ordinary helper cannot inherit core's access to uninitialized storage.
        ("rawcell", "use core::{cell::UnsafeCell, mem::MaybeUninit}; "
         "pub struct Token(pub *const u8); #[repr(C)] pub struct State(pub Token,pub usize); "
         "#[unsafe(no_mangle)] pub fn fake(_: &mut MaybeUninit<State>)->usize {1} "
         "pub unsafe fn reject(x:&UnsafeCell<MaybeUninit<State>>)->usize "
         "{fake(unsafe {&mut *x.get()})}", "incompatible record argument"),
        # The second lane of this pair is raw, even with a matching pointee.
        ("rawpair", "pub struct Token(pub *const u8); "
         "#[repr(C)] pub struct State(pub Token, pub usize); "
         "#[repr(transparent)] pub struct Wrapper<'a>(pub &'a mut State); "
         "#[unsafe(no_mangle)] pub fn update(s:&mut State)->usize {s.1=95;s.1} "
         "#[unsafe(no_mangle)] pub fn pair(x:Wrapper<'_>,p:*mut State)"
         "->(&mut State,*mut State){(x.0,p)} "
         "pub unsafe fn reject(x:Wrapper<'_>,p:*mut State)->usize "
         "{update(unsafe {&mut *pair(x,p).1})}", "incompatible record argument"),
        # A raw wrapper has no borrowed record layout, even after a cast.
        ("rawwrap", "pub struct Token(pub *const u8); "
         "#[repr(C)] pub struct State(pub Token, pub usize); "
         "#[repr(transparent)] pub struct Wrapper(pub *mut State); "
         "#[unsafe(no_mangle)] pub fn update(s:&mut State)->usize {s.1=95;s.1} "
         "pub unsafe fn reject(w:Wrapper)->usize {update(unsafe {&mut *w.0})}",
         "incompatible record argument"),
        # Equal storage does not give the raw branch a reference field.
        ("mixedborrow", "#[repr(C)] pub struct Leaf(pub *const u8, pub usize); "
         "#[repr(C)] pub struct Row<'a>(pub usize, pub &'a Leaf); "
         "#[repr(C)] pub struct Raw(pub usize, pub *const Leaf); "
         "pub fn reject(left:&Row<'_>,right:&Raw,first:bool)->usize {"
         "let row=if first {left} else {unsafe{&*(right as *const Raw as *const Row<'_>)}};"
         "row.1.1}", "opaque NonNull byte access"),
        ("partialrecord", "#[repr(C)] pub struct Descriptor { pub ptr:*const u8, pub len:usize } "
         "pub fn reject(x:&Descriptor)->u32 {unsafe{*(x as *const Descriptor as *const u32)}}",
         "opaque NonNull byte access"),
        ("integerowner", "pub struct Token(pub *const u8); "
         "pub fn make(n:usize)->Token { Token(n as *const u8) }",
         "unprotected thin pointer return"),
        ("branchowner", "pub struct Token(pub *const u8); "
         "pub fn make(n:usize)->Token { Token(if n==0 {0 as *const u8} "
         "else {n as *const u8}) }", "unprotected thin pointer return"),
        ("tagspace", "pub enum Huge { Bytes([u8;4064]), Pointers([*const u8;3]) } "
         "pub fn make(data:[u8;4064])->Huge { Huge::Bytes(data) }", "unsupported scalar ABI"),
        ("forgedprojection", "pub enum Projected { Words((usize,usize,usize)), "
         "Links((*const u8,usize,usize)) } "
         "pub fn make(n:usize,p:usize)->Projected { if n==0 { "
         "Projected::Links((p as *const u8,1,2)) } else { Projected::Words((n,3,4)) } }",
         "unprotected record field"),
        ("forgedvariant", "pub enum Mixed { Number(u64), Pointer(*const u8), Large([u64;4]) } "
         "pub fn make(n:u64,p:usize)->Mixed { if n==0 { Mixed::Pointer(p as *const u8) } "
         "else { Mixed::Number(n) } }", "unprotected record field"),
    ]:
        source = controls / f"{name}.rs"
        layout = "#[repr(C,u8)]" if body.startswith("pub enum") else ""
        source.write_text(f"#![no_std]\n{layout}\n" + body)
        failed = subprocess.run([*command, "-Copt-level=0", source], cwd=controls,
                                capture_output=True, text=True)
        if (failed.returncode != 1 or reason not in failed.stderr
                or (controls / f"lib{name}.rlib").exists()):
            raise RuntimeError(f"expected rejection of {name}\n{failed.stderr}")
    print("PASS tagged result size, variant and integer pointer rejection")

    (controls / "badinput.rs").write_text(
        "#![no_std]\npub enum Bad { Number(u64), Pointer(*const u8) }\n"
        "#[unsafe(no_mangle)] pub fn bad(_: Bad) {}\n")
    failed = subprocess.run([*command, "badinput.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "unsupported scalar ABI in badinput::bad" not in failed.stderr
            or (controls / "libbadinput.rlib").exists()):
        raise RuntimeError(f"expected rejection of pointer-bearing enum input\n{failed.stderr}")

    (controls / "directptr.rs").write_text(
        "#![no_std]\npub struct Wrapper(*const u8);\n"
        "#[unsafe(no_mangle)] pub fn reject(x: Wrapper) -> u8 { unsafe { *x.0 } }\n")
    failed = subprocess.run([*command, "directptr.rs"], cwd=controls, capture_output=True, text=True)
    if (failed.returncode != 1 or "opaque NonNull byte access" not in failed.stderr
            or (controls / "libdirectptr.rlib").exists()):
        raise RuntimeError(f"expected rejection of direct pointer wrapper dereference\n{failed.stderr}")

    for fields in ("*mut u8", "u8, *mut u8", "[*const u8; 1]"):
        (controls / "wrapper.rs").write_text(
            f"#![no_std]\npub struct Wrapper({fields});\n"
            "#[unsafe(no_mangle)] pub fn reject(_: &mut Wrapper) {}\n")
        failed = subprocess.run([*command, "wrapper.rs"], cwd=controls, capture_output=True, text=True)
        if (failed.returncode != 1 or "unsupported scalar ABI" not in failed.stderr
                or (controls / "libwrapper.rlib").exists()):
            raise RuntimeError(f"expected rejection of Wrapper({fields})\n{failed.stderr}")
    print("PASS rejection of pointer-bearing mutable wrappers")

    references = out / "references"
    references.mkdir()
    subprocess.run([*command, Path(__file__).parent / "references.rs"], cwd=references, check=True)
    unpack(references / "libreferences.rlib", references)

    chain = out / "chain"
    chain.mkdir()
    source = Path(__file__).parent / "chain.rs"
    subprocess.run([*command, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes", source],
                   cwd=chain, check=True)
    unpack(chain / "libchain.rlib", chain)

    controls_to_reject = [
        ("(x: &[u8], tree: &Tree<'_>) -> usize { x.len() + unsafe { (*tree.1.1.1).1 } }"
         " #[repr(C)] pub struct Leaf(pub usize, pub usize);"
         " #[repr(C)] pub struct Inner(pub usize, pub *const Leaf);"
         " #[repr(C)] pub struct Branch(pub usize, pub Inner);"
         " #[repr(C)] pub struct Tree<'a>(pub usize, pub &'a Branch);",
         "opaque NonNull byte access"),
        ("(x: usize) -> usize { receive(x, unsafe { core::mem::transmute(x) }) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn receive(x: usize, t: Option<core::ptr::NonNull<State>>) -> usize"
         " { if t.is_none() { x } else { 1 } }"
         " #[repr(C)] pub struct State(pub *const u8, pub usize);", "missing opaque NonNull authority"),
        ("(x:&Holder<'_>) {let p:&mut State=unsafe{core::mem::transmute(&*x.0)}; update(p)}"
         " pub struct Token(pub *const u8); #[repr(C)] pub struct State(pub Token, pub usize);"
         " #[repr(C)] pub struct Holder<'a>(pub &'a mut State, pub usize);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn update(x:&mut State){x.1=17;}",
         "iterator pair requires writable storage"),
        ("(x: (u64, *const u8)) -> (u64, *const u8) { (x.0, x.0 as *const u8) }",
         "invalid mixed reference return"),
        ("(x: &[Descriptor]) -> &mut [Descriptor] { unsafe { core::mem::transmute(x) } }"
         " #[repr(C)] pub struct Descriptor(u8, *const u8);", "unsupported scalar ABI"),
        ("(x: *const Descriptor) -> u32 { unsafe { *core::ptr::addr_of!((*x).ptr).cast::<u32>() } }"
         " #[repr(C)] pub struct Descriptor { pub kind: u8, pub ptr: *const u8 }",
         "opaque NonNull byte access"),
        ("(x: &core::mem::MaybeUninit<(u32, u32)>) -> *const u128 { x as *const _ as *const u128 }",
         "unprotected thin pointer return"),
        ("(p: *const u32) -> u64 { unsafe { *(p as *const u64) } }", "invalid indirect result field"),
        ("(x: *mut [u128]) -> *mut [&'static dyn core::fmt::Debug] { unsafe { core::mem::transmute(x) } }",
         "missing protected string table"),
        ("(x: *mut [u128]) -> *mut [&'static str] { unsafe { core::mem::transmute(x) } }",
         "missing protected string table"),
        ("(x: core::ptr::NonNull<[&str]>) -> *mut [u128] { unsafe { core::mem::transmute(x) } }",
         "mutable slice return requires writable view"),
        ("(x: core::str::Utf8Chunks<'_>, n: usize) -> impl Iterator<Item = usize> + '_"
         " { x.map(move |_| n) }", "unsupported scalar ABI"),
        ("(x: usize) -> *mut &'static str { x as *mut &'static str }",
         "missing protected string slot"),
        ("(x: &core::fmt::Formatter<'_>) -> u64 { unsafe { *(x as *const _ as *const u64) } }",
         "invalid indirect result field"),
        ("(x: &core::fmt::Formatter<'_>) { edit(unsafe { core::mem::transmute(x) }) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn edit(_: &mut core::fmt::Formatter<'_>) {}",
         "incompatible protected descriptor"),
        ("(p: core::ptr::NonNull<&str>) -> usize { p.as_ptr() as usize }",
         "protected pointer used as integer"),
        ("(x: &[u8], y: &[u8]) -> bool { ge(x.as_ptr().cast(), y.as_ptr().cast()) }"
         " #[inline(never)] pub fn ge(a: *const (), b: *const ()) -> bool { a >= b }",
         "unrelated protected cursors"),
        ("() -> u32 { get(unsafe { core::mem::transmute(&42u8) }) }"
         " #[inline(never)] pub fn get(x: &u32) -> u32 { *x }",
         "invalid promoted scalar reference"),
        ("() { put(unsafe { core::mem::transmute(&42u32) }) }"
         " #[inline(never)] pub fn put(x: &mut u32) { *x = 7; }",
         "missing or incompatible scalar reference"),
        ("(i: usize) { const T: &[u32; 3] = &[17, 9, 8]; unsafe { *T.as_ptr().add(i).cast_mut() = 2; } }",
         "store through read-only aggregate"),
        ("(x: Option<&u32>) -> &mut u32 { unsafe { core::mem::transmute(x) } }",
         "missing or incompatible scalar reference"),
        ("(x: Option<&u32>) -> &u64 { unsafe { core::mem::transmute(x) } }",
         "missing or incompatible scalar reference"),
        ("(p: *const u8) -> usize { (p as usize) & 5 }", "invalid pointer alignment mask"),
        ("(p: *const u8, n: usize) -> usize { (p as usize) & n }", "nonconstant pointer alignment mask"),
        ("(p: *const u8, q: *const u8) -> bool { p < q }", "unrelated protected pointer comparison"),
        ("(p:&[u8],d:&[usize])->*mut usize {recover(p.as_ptr().cast_mut(),d.as_ptr())}"
         " #[unsafe(no_mangle)] #[inline(never)] pub fn recover(p:*mut u8,_:*const usize)->*mut usize"
         " {p.cast()}", "invalid raw cast argument"),
        ("<'a>(z: Zip<IterMut<'a,u32>, Iter<'a,u32>>) -> Zip<IterMut<'a,u32>, IterMut<'a,u32>>"
         " { unsafe { core::mem::transmute(z) } } use core::{iter::Zip,slice::{Iter,IterMut}};",
         "incompatible record copy"),
        ("(p:*const usize,n:usize) { unsafe { *step(p,n).cast_mut().cast::<u8>()=8; } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn step(p:*const usize,n:usize)->*const usize"
         " {p.wrapping_byte_add(n)}", "missing or incompatible scalar reference"),
        ("(x:&[u8;6]) { edit(unsafe{core::mem::transmute(x)}) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn edit(a:&mut [u8;6]){ a[0]=1; }",
         "invalid indirect result field"),
        ("(x:&[u8;6]) { read(unsafe{&*(x.as_ptr().add(1) as *const [u8;6])}); }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn read(a:&[u8;6])->u8{a[0]}",
         "invalid indirect result field"),
        ("(p:*const u8) { unsafe { *change(p) = 7; } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn change(p:*const u8)->*mut u32{p.cast_mut().cast()}",
         "missing or incompatible scalar reference"),
        ("(x: &[u8]) { unsafe { transfer(x.as_ptr().cast_mut(), x.as_ptr(), x.len()); } }"
         ' #[inline(never)] #[unsafe(no_mangle)] pub unsafe extern "C" fn transfer(d:*mut u8,_:*const u8,_:usize)->*mut u8{d}',
         "shared copy destination"),
        ("(x: &[u8]) { unsafe { fill(x.as_ptr().cast_mut(), 1, x.len()); } }"
         ' #[inline(never)] #[unsafe(no_mangle)] pub unsafe extern "C" fn fill(d:*mut u8,_:i32,_:usize)->*mut u8{d}',
         "shared copy destination"),
        ("() {} " ' #[unsafe(no_mangle)] pub extern "C" fn wrong(d:*mut u8,_:i32,_:usize)->*mut u8{d.wrapping_add(1)}',
         "invalid copy result alias"),
        ("() {} " ' #[unsafe(no_mangle)] pub extern "C" fn wrong(_: *mut u8,s:*const u8,_:usize)->*mut u8{s.cast_mut()}',
         "invalid copy result alias"),
        # Only an aligned constant paired with a zero count can stand for an empty slice.
        ("(x: &[u8], n: usize) -> (&[u8], &[u64])"
         " { (x, unsafe { core::mem::transmute((n, 0usize)) }) }", "unprotected record field"),
        ("(x: &[u8]) -> (&[u8], &[u64])"
         " { (x, unsafe { core::mem::transmute((4usize, 0usize)) }) }", "unprotected record field"),
        ("(x: &[u8]) -> (&[u8], &[u64])"
         " { (x, unsafe { core::mem::transmute((8usize, 1usize)) }) }", "unprotected record field"),
        ("(x: &[u8]) -> Option<&mut [u8]> { Some(unsafe { core::mem::transmute(x) }) }",
         "shared nullable slice"),
        ("<'a>(x: &'a str, y: &'a mut str) -> (&'a mut str, &'a mut str)"
         " { (unsafe { core::mem::transmute(x) }, y) }", "shared view in mutable result"),
        ("(x: &(usize, usize)) { edit(unsafe { core::mem::transmute(&x.1) }) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn edit(y: &mut usize) { *y = 37; }",
         "invalid indirect result field"),
        ("(x: &(u32, u32)) -> u64 { read(unsafe { &*(core::ptr::addr_of!(x.1) as *const u64) }) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn read(y: &u64) -> u64 { *y }",
         "invalid indirect result field"),
        ("(x: &H<[*const u8; 2]>) -> &H<[*const u8]> { x }"
         " #[repr(C)] pub struct H<T: ?Sized>(usize, T);", "unsupported scalar ABI"),
        ("(x: &H<[u16]>) -> &mut H<[u16]> { unsafe { core::mem::transmute(x) } }"
         " #[repr(C)] pub struct H<T: ?Sized>(usize, T);", "mutable tail requires writable aggregate"),
        ("(x: &mut H<[*const u8; 2]>) -> &mut H<[*const u8]> { x }"
         " #[repr(C)] pub struct H<T: ?Sized>(usize, T);", "unsupported scalar ABI"),
        ("(x: &mut H<[(); 2]>) -> &mut H<[()]> { x }"
         " #[repr(C)] pub struct H<T: ?Sized>(usize, T);", "unsupported scalar ABI"),
        ("(x: &H<[u16; 4]>) -> &mut H<[u16]> { let y: &mut H<[u16;4]> ="
         " unsafe { core::mem::transmute(x) }; y } #[repr(C)] pub struct H<T: ?Sized>(usize, T);",
         "mutable tail requires writable aggregate"),
        ("(x: &[u16]) -> Wrap<'_> { Wrap(unsafe { core::mem::transmute(x) }) }"
         " pub struct Wrap<'a>(&'a mut [u16]);", "mutable slice return requires writable view"),
        ("(r: &&mut Range) { let p = (&**r as *const Range).cast_mut(); unsafe { (*p).1 = 5; } }"
         " pub struct Range(usize, usize);", "store through read-only aggregate"),
        ("<'a,'b>(p: &'a &'b Pair) -> &'a mut &'b mut Pair { unsafe { core::mem::transmute(p) } }"
         " pub struct Pair(*mut u8, usize);", "unsupported scalar ABI"),
        ("(_: &&mut Pair) {} pub struct Pair(*mut u8, usize);", "unsupported scalar ABI"),
        ("(x: &mut Chunks<'_>) { unsafe { *x.0.as_ptr().cast_mut() = 42; } }"
         " pub struct Chunks<'a>(&'a [u8]);", "store through read-only slice"),
        ("(x: &Pointers) -> &Pointers { x } #[repr(transparent)] pub struct Pointers([*const u8]);",
         "unsupported scalar ABI"),
        ("(_: &mut str, x: &str) -> *mut u8 { x.as_ptr().cast_mut() }",
         "mutable byte cursor requires writable view"),
        ("(x: &u32) -> Option<(usize, &mut u32)> { Some((1, unsafe { core::mem::transmute(x) })) }",
         "mutable option requires writable reference"),
        ("(x: &mut u32) -> Option<(usize, &mut u64)> { Some((1, unsafe { core::mem::transmute(x) })) }",
         "missing or incompatible scalar reference"),
        ("(x: Option<*const u32>) -> Option<*mut u32> { unsafe { core::mem::transmute(x) } }",
         "incompatible tagged raw payload"),
        ("(x: Option<*const u32>) -> Option<*const u64> { unsafe { core::mem::transmute(x) } }",
         "incompatible tagged raw payload"),
        ("(x: Option<&u32>) -> Option<&mut u32> { unsafe { core::mem::transmute(x) } }",
         "unprotected optional reference"),
        ("(p: *const [u64; 2]) { unsafe { mutate(&mut *p.cast_mut()) } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn mutate(x: &mut [u64; 2]) { x[1] = 77; }",
         "invalid mutable aggregate reborrow"),
        ("(p: *mut u64) { unsafe { mutate(&mut *p.cast()) } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn mutate(x: &mut [u64; 2]) { x[1] = 77; }",
         "invalid mutable aggregate reborrow"),
        ("(_: &mut core::iter::Enumerate<core::slice::Iter<'_, ()>>) {}", "unsupported scalar ABI"),
        ("(x: &u32) -> Option<(usize, &u64)> { Some((0, unsafe { core::mem::transmute(x) })) }",
         "missing or incompatible scalar reference"),
        ("(_: &mut core::slice::Iter<'_, ()>) {}", "unsupported scalar ABI"),
        ("(_: &mut core::slice::IterMut<'_, *const u8>) {}", "unsupported scalar ABI"),
        ("(dst: &u64, src: &u64, n: usize) { unsafe { core::ptr::copy_nonoverlapping("
         "(src as *const u64).cast::<u8>(), (dst as *const u64).cast_mut().cast::<u8>(), n) } }",
         "missing or incompatible scalar reference"),
        ('() -> usize { b"anka".as_ptr() as usize }', "data authority used as integer"),
        ("(x: usize) -> *const u128 { x as *const u128 }", "unprotected thin pointer return"),
        ("(x: usize) -> (u64, *const u8, u64) { (0, x as *const u8, 0) }", "unprotected record field"),
        ("(a: &[u64; 4], i: usize, x: u64) { unsafe { *a.as_ptr().cast_mut().add(i) = x; } }",
         "store through read-only aggregate"),
        ("(a: &[u16; 3]) -> &mut [u16; 3] { unsafe { core::mem::transmute(a) } }",
         "invalid protected array reference return"),
        ("(a: &[u16; 3]) -> &[u16; 4] { unsafe { core::mem::transmute(a) } }",
         "invalid protected array reference return"),
        ("(a: &[*const u8; 2]) -> &[*const u8; 2] { a }", "unsupported scalar ABI"),
        ("(p: *const u16, n: usize) -> *mut [u16] { core::ptr::slice_from_raw_parts_mut(p.cast_mut(), n) }",
         "mutable slice return requires writable view"),
        ("(p: *const u16, n: usize) -> *mut [u16] { make(p.cast_mut().cast(), n) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn make(p:*mut (),n:usize)->*mut [u16]"
         " { core::ptr::slice_from_raw_parts_mut(p.cast(), n) }", "mutable raw argument requires writable storage"),
        ("(x: &(u64,u64)) { sink((x as *const (u64,u64)).cast_mut()) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn sink(_: *mut (u64,u64)) {}",
         "mutable raw argument requires writable storage"),
        ("(p: *const u8) { sink(p.cast_mut().cast()) }"
         " #[repr(C)] pub struct Item(u64, *const u8);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn sink(_: *mut Item) {}",
         "mutable raw argument requires writable storage"),
        ("(p: *const Item, n: usize) -> usize { unsafe { p.add(n) as usize } }"
         " #[repr(C)] pub struct Item(u64, *const u8);", "protected pointer used as integer"),
        ("(p: *const ()) -> usize { p as usize }", "protected pointer used as integer"),
        ("(p: *const core::ffi::c_void) -> usize { p as usize }", "protected pointer used as integer"),
        ("(p: *mut ()) -> usize { p as usize }", "protected pointer used as integer"),
        ("(p: *const u16) -> usize { p as usize }", "protected pointer used as integer"),
        ("(p: &u32) -> Option<&mut u32> { Some(unsafe { core::mem::transmute(p) }) }",
         "mutable option requires writable reference"),
        ("(x: &[u16]) -> &mut [u16] { unsafe { core::mem::transmute(x) } }",
         "mutable slice return requires writable view"),
        ("(x: [*const (); 2]) -> [*const (); 2] { x }", "unsupported scalar ABI"),
        ("<'a>(a: &'a dyn core::any::Any, b: &'a dyn core::any::Any) -> &'a dyn core::any::Any {"
         "unsafe { let x: (usize, usize) = core::mem::transmute(a);"
         "let y: (usize, usize) = core::mem::transmute(b); core::mem::transmute((x.0, y.1)) }}",
         "mismatched protected trait object"),
        ("(x: &dyn core::any::Any) -> &mut dyn core::any::Any { unsafe { core::mem::transmute(x) } }",
         "mismatched protected trait object"),
        ("(x: &core::fmt::Arguments<'_>) -> usize { x as *const _ as usize }",
         "protected pointer used as integer"),
        ("(x: &core::fmt::Arguments<'_>) -> u32 { unsafe { *(x as *const _ as *const u32) } }",
         "partial borrowed format load"),
        ("(x: &[usize; 2]) -> usize { take(unsafe { core::mem::transmute(x) }) }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn take(_: &core::fmt::Arguments<'_>) -> usize { 2 }",
         "expected borrowed fmt::Arguments"),
        ("(p: *const u8, tag: usize) -> core::fmt::Arguments<'static>"
         " { unsafe { core::mem::transmute((p, tag)) } }",
         "missing protected format template"),
        ("(x: &()) -> &mut () { unsafe { core::mem::transmute(x) } }",
         "invalid zero-sized reference return"),
        ("(x: usize) -> &'static () { unsafe { &*(x as *const ()) } }",
         "invalid zero-sized reference return"),
        ("(x: Bad) -> Bad { x } pub union Bad { literal: char, escape: [*const u8; 10] }",
         "unsupported scalar ABI"),
        ("(x: &Tagged<dyn core::fmt::Debug>) -> usize { x.0 }"
         " #[repr(C)] pub struct Tagged<T: ?Sized>(usize, T);",
         "opaque NonNull byte access"),
        ("(x: &[()]) -> usize { x.len() }", "unsupported scalar ABI"),
        ("<'a>(_: &mut [u8], y: &'a [u8]) -> &'a mut [u8] { unsafe { core::mem::transmute(y) } }",
         "mutable slice return requires writable view"),
        ("(x: &[u8]) -> usize { x.as_ptr() as usize }", "slice authority used as integer"),
        ("(_: u64, _: u64, _: u64, _: u64, _: u64, _: u64, _: u64, _: u64, _: *mut *mut u8) -> usize { 0 }",
         "unsupported scalar ABI"),
    ]
    # An enum tag and padding cannot become a borrow of its payload.
    for at in (0, 4, 16):
        controls_to_reject.append((
            "(e: &mut Event) -> Option<&mut [u64; 2]> { unsafe {"
            f"Some(&mut *((e as *mut Event as *mut u8).add({at}).cast()))" + " } }"
            " #[repr(C, u8)] pub enum Event { Empty, Pair([u64; 2]) }",
            "invalid optional payload offset"))
    controls_to_reject.extend([
        ("(x: Option<&[u64; 2]>) { if let Some(p) = x { unsafe { update(core::mem::transmute(p)) } } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn update(p: &mut [u64; 2]) { p[1] = 7; }",
         "shared optional aggregate"),
        ("(x: Option<&mut [u64; 2]>) { if let Some(p) = x { unsafe { update(core::mem::transmute(p)) } } }"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn update(p: &mut [u64; 3]) { p[2] = 7; }",
         "optional aggregate argument layout"),
    ])
    # A mutable adapter owns the cursor, never the underlying shared bytes.
    controls_to_reject.extend([
        ("(s: &mut State<'_>) { unsafe { words(&mut *(s as *mut _ as *mut [u64; 2])) } }"
         " #[repr(C)] pub struct State<'a>(Option<core::str::Chars<'a>>, [u32; 10]);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn words(a: &mut [u64; 2]) { a[0] = 9; }",
         "aggregate argument size"),
        ("(s: &State<'_>) { unsafe { advance(core::mem::transmute(s)) } }"
         " #[repr(C)] pub struct State<'a>(Option<core::str::Chars<'a>>, [u32; 10]);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn advance(s: &mut State<'_>) { s.1[0] = 9; }",
         "iterator pair requires writable storage"),
    ])
    # A nested receiver must match the exact iterator type and field window.
    for offset, element, reason in [(0, "u32", "incompatible record argument"),
                                    (8, "u8", "partial record field copy"),
                                    (16, "u8", "incompatible record argument")]:
        controls_to_reject.append((
            "(a: &mut Take<Enumerate<Iter<'_, u8>>>) -> usize {"
            f"unsafe {{ inner(&mut *(a as *mut _ as *mut u8).add({offset}).cast()) }} }}"
            " use core::{iter::{Take, Enumerate}, slice::Iter};"
            " #[unsafe(no_mangle)] #[inline(never)]"
            f" pub fn inner(_: &mut Enumerate<Iter<'_, {element}>>) -> usize {{ 1 }}", reason))
    # Alignment is from rustc's layout, never the stride or runtime input.
    for pair in ("0, 0", "1, 0", "8, 1", "n, 0", "8, n"):
        controls_to_reject.append((
            "(n: usize) -> &'static [u64] { unsafe {"
            f" core::mem::transmute::<(usize, usize), _>(({pair}))" + " } }",
            "unprotected or mismatched slice return"))
    for pair in ("1, 0", "8, 1"):
        controls_to_reject.append((
            "() -> usize { take(unsafe {"
            f" core::mem::transmute::<(usize, usize), _>(({pair}))" + " }) }"
            " #[inline(never)] #[unsafe(no_mangle)] pub fn take(x: &mut [u64]) -> usize { x.len() }",
            "unprotected or mismatched slice argument"))
    # Neither the pointer at zero nor the padding after the byte at eight
    # can form a contiguous pair of borrowed words.
    for start in ("x", "&x.1"):
        controls_to_reject.append((
            "(x:&Stats)->usize {unsafe {pair(&*("
            f"{start} as *const _ as *const [usize;2]))}}}}"
            " pub struct Token(pub *const u8);"
            " #[repr(C)] pub struct Stats(pub Token,pub u8,pub usize,pub usize);"
            " #[unsafe(no_mangle)] #[inline(never)]"
            " pub fn pair(x:&[usize;2])->usize{x[0]+x[1]}",
            "aggregate argument size"))
    for signature, reason in controls_to_reject:
        (controls / "reject.rs").write_text(
            f"#![no_std]\n#![allow(mutable_transmutes)]\n#[unsafe(no_mangle)] pub fn reject{signature}\n")
        failed = subprocess.run([*command, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                                 "reject.rs"], cwd=controls, capture_output=True, text=True)
        if (failed.returncode != 1 or f"Anka64: {reason}" not in failed.stderr
                or (controls / "libreject.rlib").exists()):
            raise RuntimeError(f"expected rejection of {signature}\n{failed.stderr}")
    print(f"PASS protected slice and scalar call rlib and {len(controls_to_reject)} rejection controls")

    layout = out / "layout"
    layout.mkdir()
    subprocess.run([*command, Path(__file__).parent / "layout.rs"], cwd=layout, check=True)
    if len(unpack(layout / "liblayout.rlib", layout)) != 3:
        raise ValueError("expected byte_width, width::<i8> and size_of::<i8>")

    math = out / "math"
    math.mkdir()
    for crate in ("add", "cmp", "math", "high"):
        source = Path(__file__).parent / f"{crate}.rs"
        subprocess.run([*command, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes", source],
                       cwd=math, check=True)
        unpack(math / f"lib{crate}.rlib", math)

    subprocess.run([rs["STAGE1"], *flags, "--edition=2024", "--crate-type=lib",
                    "--target", rs["TARGET"], "-Ccodegen-units=1", "--emit=obj", "-O",
                    "-Zmir-opt-level=4", "-Zinline-mir=yes", Path(__file__).parent / "datum.rs",
                    "-o", out / "datum.aom"], cwd=out, check=True)
    subprocess.run([rs["STAGE1"], *flags, "--edition=2024", "--crate-type=lib",
                    "--target", rs["TARGET"], "-Ccodegen-units=1", "--emit=obj", "-O",
                    Path(__file__).parent / "location.rs", "-o", out / "location.aom"],
                   cwd=out, check=True)

    static_slice = out / "bytes"
    static_slice.mkdir()
    subprocess.run([*command, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                    Path(__file__).parent / "bytes.rs"], cwd=static_slice, check=True)
    if len(unpack(static_slice / "libbytes.rlib", static_slice)) != 2:
        raise ValueError("expected static slice caller and callee")

    # A metadata-only core has no external exports, so rustc otherwise
    # instantiates panic_fmt inside the fixture. Ask stage1 to record
    # normal rlib exports with code generation disabled. Keep this private
    # archive out of the sysroot and link only real Anka objects below.
    deps = work / "panic-deps"
    deps.mkdir()
    library = rs["TREE"] / "library"
    base = [rs["STAGE1"], "-Zunstable-options", "--target", rs["TARGET"],
            "--edition=2024", "--crate-type=lib", "-O"]
    subprocess.run([*base, "-Zno-codegen", "--emit=metadata,link", "--crate-name=core",
                    "-Zalways-encode-mir", library / "core/src/lib.rs"], cwd=deps, check=True)
    native = [*base, f"-Zcodegen-backend={plugin}", "--extern", "core=libcore.rmeta"]
    subprocess.run([*native, "-Zalways-encode-mir", "--emit=metadata",
                    "--crate-name=compiler_builtins", "--cfg", 'feature="compiler-builtins"',
                    library / "compiler-builtins/compiler-builtins/src/lib.rs"], cwd=deps, check=True)
    # Keep the Box producer and core's MaybeUninit::write out of line.
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Zalways-encode-mir", "--emit=metadata", "--crate-name=alloc",
                    library / "alloc/src/lib.rs"], cwd=deps, check=True)
    # Match the std survey's out-of-line Box destructor without changing
    # the optimized alloc metadata used by other fixtures.
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Zalways-encode-mir", "--emit=metadata", "--crate-name=alloc",
                    "-Copt-level=0", "-Zinline-mir=no", library / "alloc/src/lib.rs",
                    "-o", "liballoc_once.rmeta"], cwd=deps, check=True)
    for case, cfg, reason in (
        ("slice_residue", "runtime_divisor", "slice authority used as integer"),
        ("recurse", "nonunit", "recursive import unsupported"),
        ("median", "mismatch", "recursive import unsupported"),
        ("compact", "wrong_type", "slice authority used as integer"),
        ("cells", "wrong_type", "slice authority used as integer"),
        ("authority", "bad", "incompatible string table argument"),
        ("return_join", "integer", "unknown stack value at ss0+0"),
        ("bucket", "integer", "unknown stack value at ss0+0"),
        ("fn_tables", "altered", "unsupported call-path opcode load"),
        ("boxed_once", "extra_arg", "opaque NonNull byte access"),
        ("boxed_move", "altered", "opaque NonNull byte access"),
        ("boxed_call", "altered", "opaque NonNull byte access"),
        ("method_pair", "wrong_type", "opaque NonNull byte access"),
        ("field_copy", "padding", "opaque NonNull byte access"),
        ("opaque_read", "wrong_type", "opaque NonNull byte access"),
        ("guard_reload", "wrong_type", "slice authority used as integer"),
        ("ref_cell", "wrong_type", "slice authority used as integer"),
        ("box_field", "uninit", "opaque NonNull byte access"),
        ("box_borrow", "wrong_type", "incompatible record argument"),
        ("insert_remove", "wrong_cell", "incompatible indexed cell receiver"),
        ("move_copy", "wrong_step", "incompatible pointer table step"),
        ("string_copy", "wrong_type", "incompatible pointer table projection"),
        ("edge_copy", "wrong_type", "incompatible pointer table projection"),
        ("edge_write", "use_borrow", "incompatible record argument"),
        ("box_record", "raw_destination", "missing protected copy destination"),
        ("joined", "reordered", "missing protected copy destination"),
        ("guarded_enum", "wrong_type", "incompatible record argument"),
        ("os_choice", "wrong_type", "invalid block argument home"),
        ("parse_join", "crossed", "unknown stack value at ss0+8"),
        ("path_join", "crossed", "unprotected or mismatched slice argument"),
        ("tag_const", "escape", "unprotected thin pointer return"),
        ("dot_array", "other", "invalid promoted array comparison"),
        ("reverse_dot", "other", "invalid empty option comparison"),
        ("variant_byte", "signed", "scalar borrow of protected record"),
        ("enum_eq", "wrong_type", "slice authority used as integer"),
        ("trim_case", "closure_predicate", "inconsistent record argument slot"),
    ):
        dest = out / case
        dest.mkdir()
        archive = dest / f"lib{case}.rlib"
        alloc_meta = "liballoc_once.rmeta" if case == "boxed_once" else "liballoc.rmeta"
        cmd = [*native, "--extern", f"alloc={alloc_meta}", "--extern",
               "compiler_builtins=libcompiler_builtins.rmeta", "-Ldependency=.", "-Ccodegen-units=1",
               "-Copt-level=0", "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
               "--emit=link", Path(__file__).parent / f"{case}.rs"]
        subprocess.run([*cmd, "-o", archive], cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)
        rejected = deps / f"reject_{case}.rlib"
        failed = subprocess.run([*cmd, "--cfg", cfg, "-o", rejected], cwd=deps,
                                env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
        if (failed.returncode != 1 or f"Anka64: {reason}" not in failed.stderr or rejected.exists()):
            raise RuntimeError(f"expected rejection of {cfg} in {case}\n{failed.stderr}")
        if case == "insert_remove":
            failed = subprocess.run([*cmd, "--cfg", "escape", "-o", rejected], cwd=deps,
                                    env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
            if failed.returncode != 1 or "Anka64: escaping indexed write borrow" not in failed.stderr or rejected.exists():
                raise RuntimeError("expected rejection of an escaping indexed write borrow")
            print("PASS insert_remove rejection for escape")
        if case == "move_copy":
            failed = subprocess.run([*cmd, "--cfg", "two_roots", "-o", rejected], cwd=deps,
                                    env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
            if failed.returncode != 1 or "Anka64: unrelated mutable move projections" not in failed.stderr or rejected.exists():
                raise RuntimeError("expected rejection of unrelated mutable move projections")
            print("PASS move_copy rejection for two_roots")
        if case == "string_copy":
            failed = subprocess.run([*cmd, "--cfg", "wrong_array", "-o", rejected], cwd=deps,
                                    env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
            if failed.returncode != 1 or "Anka64: unverified protected array borrow" not in failed.stderr or rejected.exists():
                raise RuntimeError(f"expected rejection of a cast between string arrays\n{failed.stderr}")
            print("PASS string_copy rejection for wrong_array")
        if case == "compact":
            failed = subprocess.run([*cmd, "--cfg", "wrong_option", "-o", rejected], cwd=deps,
                                    env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
            if failed.returncode != 1 or "Anka64: incompatible compact borrow" not in failed.stderr or rejected.exists():
                raise RuntimeError(f"expected rejection of a different optional type\n{failed.stderr}")
            print("PASS compact rejection for wrong_option")
        if case == "cells":
            failed = subprocess.run([*cmd, "--cfg", "exposed", "-o", rejected], cwd=deps,
                                    env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
            if failed.returncode != 1 or "Anka64: exposed reference cell reload" not in failed.stderr or rejected.exists():
                raise RuntimeError(f"expected rejection of stale reference reload\n{failed.stderr}")
            print("PASS cells rejection after mutable borrow")
        print(f"PASS {case} rejection for {cfg}")
    for case in ("product", "fatal"):
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", "-Coverflow-checks=yes",
                        "--emit=obj", Path(__file__).parent / f"{case}.rs",
                        "-o", out / f"{case}.aom"], cwd=deps, check=True)

    dest = out / "paircases"
    dest.mkdir()
    for case in ("pairs", "tracked"):
        subprocess.run([*command, "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                        Path(__file__).parent / f"{case}.rs"], cwd=dest, check=True)
        unpack(dest / f"lib{case}.rlib", dest)

    # Separate archives ensure static references cannot use a local copy.
    for case in ("stock", "stockuse", "aggmove"):
        dest = out / case
        dest.mkdir()
        archive = dest / f"lib{case}.rlib"
        extra = ["--extern", f"stock={out}/stock/libstock.rlib"] if case == "stockuse" else []
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=4", "-Zmir-opt-level=4",
                        "-Zinline-mir=yes", "--emit=link", *extra,
                        Path(__file__).parent / f"{case}.rs", "-o", archive],
                       cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)

    for case in ("views", "raw", "casts", "ptr", "nullable", "mutref", "memargs", "iter", "flow", "bound", "arrays", "indexing", "chunks", "charabi", "strabi", "indices", "nest", "compare", "pairstr", "dstabi", "fpwide", "offstr", "itemview", "addrprobe", "distances", "capenv", "capfields", "takeiter", "rawagg", "ptriter", "mixedout", "strideiter", "moveiter", "adapters", "layoutabi", "pairabi", "wrapabi", "fieldabi", "zipid", "zipraw", "zipnext", "cstrview", "metaview", "until", "popcounts", "enumraw", "cstrlen", "runtime", "cursorabi", "lookup", "forward", "widetofp", "wide", "widths", "aggregate", "indir", "range", "fill", "merge", "packet", "idx", "numeric", "fp02", "fp03", "fp03_defs"):
        dest = out / case
        dest.mkdir()
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                        "-Zinline-mir=yes", "--emit=link", Path(__file__).parent / f"{case}.rs",
                        "-o", dest / f"lib{case}.rlib"], cwd=deps,
                       env=dict(os.environ, ANKA_TC144="1") if case in ("bound", "arrays", "indexing", "chunks", "charabi", "strabi", "indices", "nest", "compare", "pairstr", "dstabi", "fpwide", "offstr", "itemview", "addrprobe", "distances", "capenv", "capfields", "takeiter", "rawagg", "ptriter", "mixedout", "strideiter", "moveiter", "adapters", "layoutabi", "pairabi", "wrapabi", "fieldabi", "zipid", "zipraw", "zipnext", "cstrview", "metaview", "until", "popcounts", "enumraw", "cstrlen", "runtime", "cursorabi", "lookup", "forward", "widetofp") else None,
                       check=True)
        unpack(dest / f"lib{case}.rlib", dest)

    for case in ("dropcb", "optstr", "liveness", "itemshim", "indescape", "nested", "resview", "byte_result", "niche_result", "borrowed_bytes", "handle", "rawmap", "uninit_write", "nested_slice", "utfmut", "fieldref", "litcopy", "arraycopy", "endpoints"):
        dest = out / case
        dest.mkdir()
        archive = dest / f"lib{case}.rlib"
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                        "-Coverflow-checks=no", "-Zinline-mir=no", "--emit=link",
                        Path(__file__).parent / f"{case}.rs", "-o", archive], cwd=deps,
                       env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)

    # Inline slice indexing to exercise logical and physical record strides.
    dest = out / "rows"
    dest.mkdir()
    archive = dest / "librows.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "--extern", "alloc=liballoc.rmeta", "-Ldependency=.", "-Ccodegen-units=1",
                    "-Cdebug-assertions=no", "-Zmir-opt-level=4", "-Zinline-mir=yes",
                    "--emit=link", Path(__file__).parent / "rows.rs", "-o", archive],
                   cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
    unpack(archive, dest)

    dest = out / "debugabi"
    dest.mkdir()
    archive = dest / "libdebugabi.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                    "-Cdebug-assertions=yes", "-Zinline-mir=no", "--emit=link",
                    Path(__file__).parent / "debugabi.rs", "-o", archive], cwd=deps, check=True)
    unpack(archive, dest)

    for stem in ("dynamic", "fmtview", "fmtborrow"):
        for case, opts in ((stem, ["-Copt-level=0", "-Cdebug-assertions=yes", "-Zinline-mir=no"]),
                           (stem + "_inline", ["-Zmir-opt-level=4", "-Zinline-mir=yes"])):
            dest = out / case
            dest.mkdir()
            archive = dest / f"lib{stem}.rlib"
            subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                            "-Ldependency=.", "-Ccodegen-units=1", *opts, "--emit=link",
                            Path(__file__).parent / f"{stem}.rs", "-o", archive], cwd=deps,
                           env=dict(os.environ, ANKA_TC144="1"), check=True)
            unpack(archive, dest)

    source = deps / "forged.rs"
    source.write_text("#![no_std]\n#[unsafe(no_mangle)] pub fn bad(x: usize, n: usize) -> *const [u8] {"
                      "core::ptr::slice_from_raw_parts(x as *const u8, n) }")
    failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                             "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                             "-Zinline-mir=yes", "--emit=link", source],
                            cwd=deps, capture_output=True, text=True)
    if (failed.returncode != 1 or "unprotected or mismatched slice return" not in failed.stderr
            or (deps / "libforged.rlib").exists()):
        raise RuntimeError(f"expected rejection of a fabricated raw slice\n{failed.stderr}")

    for ty, cast in [
        ("usize", "x as *const u64"),
        ("&u64", "x as *const u64"),
        ("&[u64; 2]", "x as *const [u64; 2]"),
        ("&[u8]", "x.as_ptr()"),
    ]:
        source = deps / "reject_fill.rs"
        source.write_text("#![no_std]\n#![allow(invalid_reference_casting)]\n"
                          f"#[unsafe(no_mangle)] pub unsafe fn reject(x: {ty}, n: usize) {{"
                          f"unsafe {{ core::ptr::write_bytes({cast} as *mut u8, 127, n) }} }}")
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                                 "-Zinline-mir=yes", "--emit=link", source],
                                cwd=deps, capture_output=True, text=True)
        if (failed.returncode != 1 or "Anka64: memset requires protected writable storage" not in failed.stderr
                or (deps / "libreject_fill.rlib").exists()):
            raise RuntimeError(f"expected rejection of memset through {ty}\n{failed.stderr}")

    # Exercise protected scalar cells both with MIR inlining and across
    # real calls with generated and forwarded track_caller locations.
    for case, inline in (("packed", "no"), ("packed_inline", "yes")):
        dest = out / case
        dest.mkdir()
        archive = dest / "libpacked.rlib"
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                        f"-Zinline-mir={inline}", "--emit=link", Path(__file__).parent / "packed.rs",
                        "-o", archive], cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)

    # A volatile call must not manufacture authority, change its width
    # or turn a shared reference into a writable one.
    for signature in [
        "(x: usize) -> u32 { unsafe { core::ptr::read_volatile(x as *const u32) } }",
        "(x: &u8) -> u32 { unsafe { core::ptr::read_volatile(x as *const u8 as *const u32) } }",
        "(x: &u32) { unsafe { core::ptr::write_volatile(x as *const u32 as *mut u32, 1) } }",
    ]:
        source = deps / "reject_volatile.rs"
        source.write_text("#![no_std]\n#![allow(invalid_reference_casting)]\n"
                          f"#[unsafe(no_mangle)] pub fn reject{signature}\n")
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                                 "-Zinline-mir=no", "--emit=link", source],
                                cwd=deps, capture_output=True, text=True)
        if (failed.returncode != 1 or "Anka64: missing or incompatible scalar reference" not in failed.stderr
                or (deps / "libreject_volatile.rlib").exists()):
            raise RuntimeError(f"expected rejection of {signature}\n{failed.stderr}")

    # Keep the inactive Option payload unwritten on the loop exit.
    # Optimized MIR copies both words from a constant instead.
    dest = out / "merge"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=0",
                    "-Zinline-mir=yes", "--emit=link", Path(__file__).parent / "loopcase.rs",
                    "-o", dest / "libloopcase.rlib"], cwd=deps, check=True)
    unpack(dest / "libloopcase.rlib", dest)

    fp06 = Path(__file__).parents[1] / "fp06"
    dest = out / "fp06"
    dest.mkdir()
    archive = dest / "libfp06.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                    "-Zinline-mir=yes", "--emit=link", fp06 / "fp06.rs", "-o", archive],
                   cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
    if len(unpack(archive, dest)) != 13:
        raise ValueError("expected 13 FP06 C ABI functions")
    for source in fp06.glob("*.c"):
        shutil.copyfile(source, dest / source.name)

    fp05 = runpy.run_path(str(Path(__file__).parent / "fp05.py"))
    dest = out / "fp05"
    dest.mkdir()
    source = work / "fp05.rs"
    source.write_text("".join(fp05["casts"]()))
    archive = dest / "libfp05.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Zmir-opt-level=4",
                    "-Zinline-mir=yes", "--emit=link", source, "-o", archive], cwd=deps, check=True)
    if len(unpack(archive, dest)) != 60:
        raise ValueError("expected all 60 FP05 casts")
    fp05["reference"](dest)
    print("PASS FP05 floating conversion rlib and exact reference generation")

    reject_fp03([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                 "-Ldependency=.", "-Ccodegen-units=1"], deps)
    numeric_reference(work, out / "numeric", rs)

    # The same loop must work with projected iterator calls and inlined front updates.
    for case, opts in (("counted", ["-Zmir-opt-level=4", "-Zinline-mir=yes"]),
                       ("uncounted", ["-Copt-level=0", "-Cdebug-assertions=no",
                                      "-Coverflow-checks=no", "-Zinline-mir=no"])):
        dest = out / case
        dest.mkdir()
        archive = dest / "libcounted.rlib"
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", *opts, "--emit=link",
                        Path(__file__).parent / "counted.rs", "-o", archive],
                       cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)

    # A shared DST capture stays read-only through a monomorphized FnOnce call.
    source = deps / "reject_capture.rs"
    source.write_text("""#![no_std]
#[unsafe(no_mangle)]
pub fn reject(x: &[u16]) { invoke(move || unsafe { x.as_ptr().cast_mut().write(7) }) }
#[inline(never)]
fn invoke<F: FnOnce()>(f: F) { f() }
""")
    failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                             "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                             "-Zinline-mir=no", "--emit=link", source], cwd=deps,
                            env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
    if (failed.returncode != 1 or "Anka64: mutable raw argument requires writable storage" not in failed.stderr
            or (deps / "libreject_capture.rlib").exists()):
        raise RuntimeError(f"expected rejection of write through shared capture\n{failed.stderr}")

    # The exclusive scalar capture must not upgrade the shared slice.
    source = deps / "reject_indirect_capture.rs"
    source.write_text("""#![no_std]
#[inline(never)]
fn once(f: impl FnOnce() -> u64) -> u64 { f() }
pub fn reject(x: &[u16], y: &mut u64, k: u64) -> u64 {
    once(move || {
        *y = k;
        unsafe { x.as_ptr().cast_mut().write(7) };
        *y
    })
}
""")
    failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                             "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                             "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                             "--emit=link", source], cwd=deps, env=dict(os.environ, ANKA_TC144="1"),
                            capture_output=True, text=True)
    if (failed.returncode != 1 or "Anka64: mutable raw argument requires writable storage" not in failed.stderr
            or (deps / "libreject_indirect_capture.rlib").exists()):
        raise RuntimeError(f"expected rejection of indirect shared capture write\n{failed.stderr}")

    # Check both a nested scalar-pair environment and an indirect one.
    for ty, action in [
        ("&u64", "core::ptr::from_ref(x).cast_mut().write(7)"),
        ("&[u16]", "x.as_ptr().cast_mut().write(7)"),
    ]:
        source = deps / "reject_nested_capture.rs"
        source.write_text(f"""#![no_std]
#[inline(never)]
fn once(f: impl FnOnce() -> u64) -> u64 {{ f() }}
#[inline(never)]
fn wrap(f: impl FnOnce() -> u64, k: u64) -> u64 {{ once(move || f() ^ k) }}
pub fn reject(x: {ty}) -> u64 {{
    wrap(move || {{ unsafe {{ {action} }}; 0 }}, 1)
}}
""")
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                                 "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                                 "--emit=link", source], cwd=deps, env=dict(os.environ, ANKA_TC144="1"),
                                capture_output=True, text=True)
        if (failed.returncode != 1 or "Anka64: mutable raw argument requires writable storage" not in failed.stderr
                or (deps / "libreject_nested_capture.rlib").exists()):
            raise RuntimeError(f"expected rejection of nested {ty} capture write\n{failed.stderr}")

    # Keep closure return stores and slice joins visible in unoptimized MIR.
    for signature, reason in [
        ("(v:&Fake)->usize {read(unsafe {core::mem::transmute::<&Fake,&&[u8]>(v)})}"
         "#[repr(C)] pub struct Fake(*const u8,usize);"
         "#[inline(never)] fn read(v:&&[u8])->usize{v.len()}",
         "incompatible record argument"),
        ("(v:&mut State) {replace(unsafe {core::mem::transmute::<&mut Fake,&mut &[u8]>(&mut v.1)})}"
         "#[repr(C)] pub struct State(usize,Fake); #[repr(C)] pub struct Fake(*const u8,usize);"
         "#[inline(never)] fn replace(v:&mut &[u8]){*v=&[];}",
         "incompatible record argument"),
        ("(v:&State) {replace(unsafe {core::mem::transmute::<&&[u8],&mut &[u8]>(&v.1)})}"
         "#[repr(C)] pub struct State<'a>(usize,&'a [u8]);"
         "#[inline(never)] fn replace(v:&mut &[u8]){*v=&[];}",
         "iterator pair requires writable storage"),
        ("(v:&Result<&[u8],(usize,usize)>)->usize {"
         "unsafe { *((v as *const _ as *const usize).add(1)) } }",
         "raw cast of protected record"),
        ("(v:&Result<&mut [u8],(usize,usize)>) {"
         "if let Ok(s)=v {unsafe { *s.as_ptr().cast_mut()=7; }} }",
         "missing or incompatible scalar reference"),
        ("(x:usize, token:&core::ptr::NonNull<u8>)->usize {"
         "let p=unsafe{core::mem::transmute::<&usize,&Pair>(&x)};"
         "invoke(move || {let _token=token; total(p)}) }"
         "#[repr(C)] struct Pair(usize,usize);"
         "#[inline(never)] fn total(p:&Pair)->usize {p.0+p.1}"
         "#[inline(never)] fn invoke(f:impl FnOnce()->usize)->usize {f()}",
         "missing opaque NonNull authority"),
        ("(x:usize, token:&core::ptr::NonNull<u8>)->usize {"
         "let pair=Pair(x as u16,5);"
         "let p=unsafe{core::mem::transmute::<&Pair,&usize>(&pair)};"
         "total(&pair)+invoke(move || {let _token=token; *p}) }"
         "#[repr(C)] struct Pair(u16,u16);"
         "#[inline(never)] fn total(p:&Pair)->usize {p.0 as usize+p.1 as usize}"
         "#[inline(never)] fn invoke(f:impl FnOnce()->usize)->usize {f()}",
         "invalid indirect result field"),
        ("(x:u64,a:u64,b:u64)->impl Fn()->u64 {"
         "let r:&'static u64=unsafe{core::mem::transmute(&x)}; move||*r+a+b }",
         "escaping local closure capture"),
        ("(x:&u64)->impl FnMut()->u64+'_ {"
         "let y:&mut u64=unsafe{core::mem::transmute(x)}; move||{*y+=1;*y} }",
         "unprotected thin pointer return"),
        ("<'a>(a:&'a mut [u8], b:&'a [u8], flag:bool)->&'a mut [u8] {"
         "if flag {a} else {unsafe{core::mem::transmute(b)}}}",
         "incompatible slice permissions at join"),
        ("(a:&[u8], x:usize, flag:bool)->usize {"
         "let s=if flag {a} else {unsafe{core::mem::transmute((x,1usize))}}; sink(s)}"
         "#[inline(never)] pub fn sink(s:&[u8])->usize{s.len()}",
         "invalid block argument home"),
    ]:
        source = deps / "reject_unoptimized.rs"
        source.write_text("#![no_std]\n#![allow(mutable_transmutes)]\n"
                          "#[unsafe(no_mangle)] pub fn reject" + signature)
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                                 "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                                 "--emit=link", source], cwd=deps, env=dict(os.environ, ANKA_TC144="1"),
                                capture_output=True, text=True)
        if (failed.returncode != 1 or f"Anka64: {reason}" not in failed.stderr
                or (deps / "libreject_unoptimized.rlib").exists()):
            raise RuntimeError(f"expected unoptimized rejection for {signature}\n{failed.stderr}")

    # Identical CLIF register widths do not make integers protected pointers.
    source = deps / "reject_memcmp.rs"
    source.write_text("""#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]
unsafe extern "C" { fn memcmp(a: usize, b: usize, n: usize) -> i32; }
#[unsafe(no_mangle)]
pub unsafe fn mixed(a: *const u8, b: *const u8, n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a, b, n).wrapping_add(memcmp(0, 0, n)) }
}
""")
    failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                             "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                             "-Zinline-mir=no", "--emit=link", source], cwd=deps,
                            env=dict(os.environ, ANKA_TC144="1"), capture_output=True, text=True)
    if (failed.returncode != 1 or "Anka64: conflicting generated memcmp declaration" not in failed.stderr
            or (deps / "libreject_memcmp.rlib").exists()):
        raise RuntimeError(f"expected memcmp declaration conflict\n{failed.stderr}")

    # Keep calls out of line so these controls reach the AOM backend.
    for body, reason in [
        # Factorial needs the caller's n after the self call.
        ("fn reject(n:usize)->usize { if n<2 {1} else {n*reject(n-1)} }",
         "recursive import unsupported"),
        ("struct Packet<'a>(&'a u64, u32); pub unsafe fn reject(x:&Packet)->u8"
         "{unsafe{*(NonNull::from_ref(x).as_ptr() as *const u8)}}", "invalid typed record field"),
        ("struct Packet<'a>(&'a u64, u32); pub unsafe fn reject(x:&Packet)"
         "{unsafe{(*NonNull::from_ref(x).as_ptr()).1=123}}", "unsupported call-path opcode store"),
        ("unsafe fn reject(x:NonNull<u32>,y:NonNull<u32>)->usize{unsafe{x.offset_from_unsigned(y)}}",
         "incompatible protected cursors"),
        ("fn reject(x:&&u64)->NonNull<()> {let cell=*x;NonNull::from_ref(&cell).cast::<()>()}",
         "escaping local NonNull reference"),
        ("unsafe fn reject(x:&&u64)->u64 {unsafe{*(NonNull::from_ref(x).as_ptr() as *const u64)}}",
         "opaque NonNull byte access"),
        ("fn reject(x:&&u64)->usize {NonNull::from_ref(x).as_ptr() as usize}",
         "protected pointer used as integer"),
        ("fn reject(x:&u64){let mut p=NonNull::from_ref(x).cast::<u8>(); unsafe{*p.as_mut()=1}}",
         "invalid raw cast argument"),
        ("fn reject(x:&u64){unsafe{*NonNull::from_ref(x).as_ptr()=1}}",
         "missing or incompatible scalar reference"),
        ("fn reject(x:u64)->&'static u64 {unsafe{NonNull::from_ref(&x).as_ref()}}",
         "escaping local NonNull reference"),
        ("fn reject()->&'static mut u8 {let mut x=core::mem::MaybeUninit::new(7u8);"
         "unsafe { &mut *project(&mut x) }}"
         "#[inline(never)] fn project(x:&mut core::mem::MaybeUninit<u8>)->*mut u8 {"
         "x as *mut core::mem::MaybeUninit<u8> as *mut u8}",
         "escaping local reference"),
        # Neither a split slice nor an ignored unit may turn an integer
        # into the protected pointer field of a later record argument.
        ("fn reject(x:&[u8],p:usize)->usize {read(x,(),&State(p as *const u8,39))}"
         " #[repr(C)] pub struct State(*const u8,usize);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn read(x:&[u8],_:(),s:&State)->usize"
         " {x.len()+s.1}", "missing or incompatible scalar reference"),
        # Stepping a shared cursor cannot grant write permission.
        ("unsafe fn reject(x:&[u8]) {unsafe{*x.as_ptr().cast_mut().add(1)=17}}",
         "missing or incompatible scalar reference"),
        # A same-signature user method can write through its argument.
        ("unsafe fn reject(x:&[u8])->u8 {unsafe{*add(x.as_ptr().cast_mut(),1)}}"
         " #[inline(never)] #[unsafe(no_mangle)] pub unsafe fn add(p:*mut u8,n:usize)->*mut u8"
         " {unsafe{*p=17;p.add(n)}}", "invalid raw cast argument"),
        # A pointer and an integer in a record do not prove a slice stride.
        ('fn reject() -> usize { H.1 } #[repr(C)] struct Header(&\'static [u8; 6], usize);'
         ' const H: Header = Header(b"abcdef", 3);', "unsupported constant relocation"),
        # Enforce the literal limit in bytes even if the element count fits.
        ("fn reject() -> usize { TABLE.len() } const TABLE: &[(u8, u8)] = &[(1, 2); 2041];",
         "unsupported constant relocation"),
        # Two opaque endpoints do not establish a protected Chars cursor.
        ("fn reject(x:&mut Pair)->usize {read(unsafe{&*(x as *mut Pair as *const Cursor)})}"
         " #[repr(C)] pub struct Pair(*const u8,*const u8,usize,u32,bool);"
         " #[repr(C)] pub struct Cursor<'a>(core::str::Chars<'a>,usize,u32,bool);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn read(x:&Cursor)->usize{x.1}",
         "incompatible record argument"),
        # Equal stride does not make a different pointee a proven write step.
        ("fn reject(x:&mut [MaybeUninit<Entry>])->*mut MaybeUninit<Other> {"
         "accept(unsafe{x.as_mut_ptr().cast::<MaybeUninit<Other>>().add(1)})}"
         " use core::mem::MaybeUninit;"
         " #[repr(C)] pub struct Entry(*const u8,usize);"
         " #[repr(C)] pub struct Other(*const u8,usize);"
         " #[inline(never)] #[unsafe(no_mangle)] pub fn accept(p:*mut MaybeUninit<Other>)"
         " ->*mut MaybeUninit<Other>{p}", "mutable raw argument requires writable storage"),
        # A successful field copy does not make the embedded child a
        # standalone record. Its tag is at parent+64, not child+32.
        ("fn reject(x:&mut Parent,p:*const u8)->&mut Child {"
         "x.0=State::Full(make(p)); match &mut x.0 {State::Full(c)=>c,_=>loop{}}}"
         " #[repr(C)] pub struct Parent(State,usize,usize);"
         " #[repr(u64)] enum State {Empty,Full(Child)}"
         " impl Drop for State {fn drop(&mut self){}}"
         " #[repr(C)] pub struct Child(usize,*const u8,usize,usize);"
         " #[inline(never)] fn make(p:*const u8)->Child {Child(7,p,19,23)}",
         "unprotected thin pointer return"),
        # Equal logical sizes cannot substitute integer words for a physical tag.
        ("unsafe fn reject(x: &mut ManuallyDrop<Words>) -> usize {"
         "let y = unsafe { &mut *(x as *mut _ as *mut ManuallyDrop<State>) };"
         "core::ops::DerefMut::deref_mut(y).1 }"
         "use core::mem::ManuallyDrop;"
         "#[repr(C)] pub struct Words(usize, usize);"
         "#[repr(C)] pub struct State(*const u8, usize);",
         "missing or incompatible thin pointer"),
        # Optimized MIR eliminates forget before its argument reaches the ABI.
        ("fn reject(n: usize) { core::mem::forget(Guard(n as *mut usize)); }"
         " struct Guard<T>(*mut T); impl<T> Drop for Guard<T> { fn drop(&mut self) {} }",
         "missing or incompatible thin pointer"),
        # Only None can omit the file reference. A live location still
        # needs a protected file field, even with the same nested layout.
        ("fn reject(n:usize)->Result<Option<Position<'static>>,Fault> {"
         "Ok(Some(Position {line:Some(1),column:None,"
         "file:unsafe{core::mem::transmute((n,1usize))}}))}"
         " pub struct Position<'a>{pub file:Option<&'a str>,pub line:Option<u32>,pub column:Option<u32>}"
         " #[repr(align(8))] pub struct Fault(pub u32,pub u32,pub u32);",
         "unprotected record field"),
        # A runtime address and a different constant both fail after a tuple spill.
        *[("fn reject(x:usize)->usize {let pair=(unsafe{&*(" + addr + " as *const ())},);"
           "take(pair.0)} #[inline(never)] #[unsafe(no_mangle)] pub fn take(_: &())->usize{1}",
           "invalid zero-sized reference") for addr in ("x", "2usize")],
    ]:
        source = deps / "reject_nonnull.rs"
        source.write_text("#![no_std]\nuse core::ptr::NonNull;\npub " + body)
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                                 "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                                 "--emit=link", source], cwd=deps, capture_output=True, text=True,
                                env=dict(os.environ, ANKA_TC144="1"))
        if (failed.returncode != 1 or f"Anka64: {reason}" not in failed.stderr
                or (deps / "libreject_nonnull.rlib").exists()):
            raise RuntimeError(f"expected lowering rejection of {body}\n{failed.stderr}")

    # Keep the raw cast out of line, as in core::array::from_ref.
    for signature in (
        "(x: &u16) -> &[u16; 2] { unsafe { &*(x as *const u16).cast::<[u16; 2]>() } }",
        "(x: &u16) -> &mut [u16; 1] { unsafe { &mut *((x as *const u16).cast::<[u16; 1]>() as *mut _) } }",
        "(x: &u16) -> &[u16; 1] { unsafe { &*(x as *const u16).cast::<[u16; 1]>().add(1) } }",
        "(x: u16) -> &'static [u16; 1] { unsafe { &*(&x as *const u16).cast::<[u16; 1]>() } }",
    ):
        source = controls / "array_escape.rs"
        source.write_text("#![no_std]\n#![allow(invalid_reference_casting)]\n"
                          f"#[unsafe(no_mangle)] pub fn reject{signature}\n")
        failed = subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                                 "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                                 "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                                 "--emit=link", source], cwd=deps, env=dict(os.environ, ANKA_TC144="1"),
                                capture_output=True, text=True)
        if (failed.returncode != 1 or "Anka64: invalid protected array reference return" not in failed.stderr
                or (deps / "libarray_escape.rlib").exists()):
            raise RuntimeError(f"expected rejection of {signature}\n{failed.stderr}")
    print("PASS four protected array cast rejection controls")

    # Intern the C definitions and synthesized calls in the same CLIF module.
    for name in ("numeric_local", "divrem", "headtail", "projection", "chunkstep", "fmtplace", "capture", "dynfmt", "frameuse",
                 "nonnull", "ctlwindow", "group_probe", "control_table", "nnopaque", "nnpacket", "nnforward", "branchabi", "closureabi", "directenv", "reborrow", "payload", "clret", "readchar", "slicejoin", "grisu", "escapeunion", "case_table", "request", "callersite", "zstref", "dropabi", "fmtrecord", "fmtaccess", "mapview", "mapnext", "memread", "assertion", "project", "tag", "emptyview", "zipdesc", "takewhile", "partsum", "partwrite", "expose", "optionalstr", "fmtcells", "iterborrow", "char_record", "fmtjoin", "strdebug", "decimal", "optjoin", "ptrslot", "exponent", "arraycast", "searchstate", "wordchunks", "pairtable", "panicfields", "polyhint", "sharedindex", "debugfield", "nnstep", "wideiter", "debugmap"):
        dest = out / name
        dest.mkdir()
        archive = dest / f"lib{name}.rlib"
        subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                        "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                        "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
                        "--emit=link", Path(__file__).parent / f"{name}.rs", "-o", archive],
                       cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
        unpack(archive, dest)

    # Keep the unoptimized overflow helper's output-buffer reloads in the test.
    # Exercise separate Iter, Copied and Enumerate calls without a panic runtime.
    dest = out / "step"
    dest.mkdir()
    archive = dest / "libstep.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                    "-Coverflow-checks=off", "-Zinline-mir=no", "--emit=link",
                    Path(__file__).parent / "step.rs", "-o", archive],
                   cwd=deps, env=dict(os.environ, ANKA_TC144="1"), check=True)
    if len(unpack(archive, dest)) != 4:
        raise ValueError("expected step and three separate iterator methods")

    dest = out / "unoptimized"
    dest.mkdir()
    archive = dest / "libunoptimized.rlib"
    subprocess.run([*native, "--extern", "compiler_builtins=libcompiler_builtins.rmeta",
                    "-Ldependency=.", "-Ccodegen-units=1", "-Copt-level=0",
                    "-Zinline-mir=no", "--emit=link", Path(__file__).parent / "unoptimized.rs",
                    "-o", archive], cwd=deps, check=True)
    if len(unpack(archive, dest)) != 20:
        raise ValueError("expected 20 unoptimized wrappers and core methods")
    print("PASS unoptimized integer, aggregate, NonZero and f128 wrappers")


def reject_fp03(flags, deps):
    # Facts erased by CLIF must be checked on the Rust side of the boundary.
    source = deps / "fp03_bad.rs"
    obj = deps / "fp03_bad.aom"
    for body, reason in [
        ("fn full(a:f128,b:f128,c:f128,d:f128,e:f32)->f32{e}", "invalid FP01 signature or register overflow"),
        ("fn wide_out(_:f64,_:f64,_:f64,_:f64,_:f64,_:f64,_:f64)->u128{0}",
         "invalid FP01 signature or register overflow"),
        ("fn pointer(a:f32,p:*const u8)->f32{a}", "unsupported scalar ABI"),
        ("fn shared(x:f64,_:&i32)->f64{x}", "unsupported scalar ABI"),
        ("fn wide_overflow(_:i128,_:u128,_:i128,_:u128,_:i128)->f64{0.0}",
         "invalid FP01 signature or register overflow"),
        ("fn wide(x:u128,y:f128)->u128{x}", "unsupported scalar ABI"),
        ("fn aggregate(x:(u64,u64),y:f64)->f64{y}", "unsupported scalar ABI"),
    ]:
        source.write_text('#![no_std]\n#![feature(f128)]\n#[unsafe(no_mangle)] pub extern "C" ' + body)
        res = subprocess.run([*flags, "--emit=obj", source, "-o", obj], cwd=deps,
                             text=True, capture_output=True)
        if res.returncode != 1 or f"Anka64: {reason}" not in res.stderr or obj.exists():
            raise RuntimeError(f"expected FP03 rejection of {body}\n{res.stderr}")
    print("PASS FP03 register overflow, pointer, wide integer and aggregate rejection")


def numeric_reference(work, dest, rs):
    # Use host rustc's const evaluator, independent of the Anka emitter.
    # Some Darwin hosts lack runtime helpers for u128 -> f16.
    rows = []
    for suffix in ("8", "16", "32", "64", "128", "size"):
        width = 64 if suffix == "size" else int(suffix)
        top = 1 << width
        values = set(range(256)) if width == 8 else {0, 1, 2, 3, top - 1, top - 2}
        for bit in (10, 11, 15, 24, 32, 53, 63, 64, 100, 113, width-1, width):
            if bit > width:
                continue
            for delta in (-1, 0, 1, 2, 3):
                values.add(((1 << bit) + delta) % top)
        for precision in (11, 24, 53, 113):
            if width > precision + 1:
                half = 1 << (width - precision - 1)
                for pivot in (top - half, top // 2 + half, top // 2 + 3 * half):
                    values.update([pivot - 1, pivot, pivot + 1])
        for kind in ("i", "u"):
            ty = kind + suffix
            for raw in sorted(values):
                x = f"({raw}u128 as {ty})"
                bits = ", ".join(f"({x} as f{n}).to_bits() as u128" for n in (16, 32, 64, 128))
                rows.append(f'("{ty}", [{x} as u128, {bits}]),')
    src = work / "numeric_reference.rs"
    src.write_text('#![feature(f16,f128)]\nconst DATA: &[(&str,[u128;5])] = &[\n'
                   + "\n".join(rows) + '\n];\nfn main() { for (ty,[x,h,s,d,q]) in DATA {'
                   'println!("{ty} {x} {h} {s} {d} {q}"); } }\n')
    exe = work / "numeric_reference"
    subprocess.run([rs["BUILD"] / "host/bin/rustc", "--edition=2024", src, "-o", exe],
                   env=dict(os.environ, RUSTC_BOOTSTRAP="1"), check=True)
    with (dest / "reference.txt").open("wb") as output:
        subprocess.run([exe], stdout=output, check=True)
