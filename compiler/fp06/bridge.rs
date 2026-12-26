pub fn fp06_stage() -> Vec<u8> {
    let cc = bootstrap_extended_ccb().unwrap();
    compile_c_with_extended_ccb(
        &cc,
        include_bytes!("../../userspace/system/compiler/ankacc2_stage3.c"),
    )
    .unwrap()
    .bytes
}
pub fn fp06_compile(stage: &[u8], source: &[u8]) -> Vec<u8> {
    compile_c_with_geometry(
        stage,
        false,
        source,
        development_compiler_output_size(),
        None,
        2,
    )
    .unwrap()
    .bytes
}
