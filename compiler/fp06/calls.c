_Float16 rust_h(_Float16 a, unsigned long flag, _Float16 b);
float rust_s(float a, unsigned long flag, float b);
double rust_d(double a, unsigned long flag, double b);
_Float128 rust_q(_Float128 a, unsigned long flag, _Float128 b);
_Float16 call_h(_Float16 a, unsigned long flag, _Float16 b) {
    return rust_h(a, flag, b);
}
float call_s(float a, unsigned long flag, float b) {
    return rust_s(a, flag, b);
}
double call_d(double a, unsigned long flag, double b) {
    return rust_d(a, flag, b);
}
_Float128 call_q(_Float128 a, unsigned long flag, _Float128 b) {
    return rust_q(a, flag, b);
}
