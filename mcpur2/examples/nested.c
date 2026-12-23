int leaf(int x) {
    if (x == 40) return x + 1;
    return 0;
}
int nested(int x) {
    int saved = 1;
    int value = leaf(x);
    return value + saved;
}
