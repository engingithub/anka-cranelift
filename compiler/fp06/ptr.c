_Float128 rust_forward(float a, _Float128 b, unsigned char *p, _Float16 h);
_Float128 c_forward(float a, _Float128 b, unsigned char *p, _Float16 h) {
    return rust_forward(a, b, p, h);
}
