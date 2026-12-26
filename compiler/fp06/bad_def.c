// Same register width as unsigned long, incompatible signedness.
float c_s(float a, long flag, float b) {
    if (flag) return b;
    return a;
}
