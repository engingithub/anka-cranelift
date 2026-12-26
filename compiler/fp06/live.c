_Float128 rust_pick(float a, _Float128 b, unsigned long flag, _Float128 d);
_Float128 c_live(float a, _Float128 b, unsigned long flag, _Float128 d) {
    _Float128 value = rust_pick(a, d, 1, b);
    if (flag) return d;
    return value;
}
