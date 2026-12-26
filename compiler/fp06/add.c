_Float128 rust_add(_Float128 x, _Float128 y);
_Float128 c_add(_Float128 x, _Float128 y) {
    return rust_add(x, y);
}
