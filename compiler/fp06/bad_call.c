// The real Rust definition takes and returns double.
float rust_d(float a, unsigned long flag, float b);
float wrong(float a, unsigned long flag, float b) {
    return rust_d(a, flag, b);
}
