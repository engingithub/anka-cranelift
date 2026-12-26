_Float16 c_h(_Float16 a, unsigned long flag, _Float16 b) {
    if (flag) return b;
    return a;
}
float c_s(float a, unsigned long flag, float b) {
    if (flag) return b;
    return a;
}
double c_d(double a, unsigned long flag, double b) {
    if (flag) return b;
    return a;
}
_Float128 c_q(_Float128 a, unsigned long flag, _Float128 b) {
    if (flag) return b;
    return a;
}
_Float128 c_pick(float a, _Float128 b, unsigned long flag, _Float128 d) {
    if (flag) return d;
    return b;
}
_Float128 c_store(float a, _Float128 b, unsigned char *p, _Float16 h) {
    *p = 93;
    return b;
}
