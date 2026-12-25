"""Compile Rust casts and generate bit-level FP05 references using exact rationals."""
import os
from fractions import Fraction
from random import Random

FORMATS = {16: (10, 15), 32: (23, 127), 64: (52, 1023), 128: (112, 16383)}
INTS = [s + str(n) for s in "iu" for n in (8, 16, 32, 64, 128, "size")]


def casts():
    yield "#![no_std]\n#![feature(f16, f128)]\n"
    for width in FORMATS:
        for dst in INTS + [f"f{n}" for n in FORMATS if n != width]:
            yield (f'#[unsafe(no_mangle)]\npub fn f{width}_to_{dst}(x: f{width}) -> {dst} '
                   f'{{ x as {dst} }}\n')


def expected(src, dst, raw):
    frac, bias = FORMATS[src]
    sign, mag = divmod(raw, 1 << (src - 1))
    exp, mantissa = divmod(mag, 1 << frac)
    special = exp == 2 * bias + 1
    # For the integer clamp an infinity only needs a magnitude outside
    # every destination range. Finite inputs are represented exactly.
    value = Fraction(1 << 128) if special else (
        (mantissa + (1 << frac if exp else 0)) * Fraction(2) ** (max(exp, 1) - bias - frac))
    if dst in INTS:
        width = 64 if dst.endswith("size") else int(dst[1:])
        limit = 1 << (width - int(dst.startswith("i")))
        low = -limit if dst.startswith("i") else 0
        integer = 0 if special and mantissa else int(-value if sign else value)
        return min(limit - 1, max(low, integer)) % (1 << max(width, 64))
    width = int(dst[1:])
    frac, bias = FORMATS[width]
    inf = (2 * bias + 1) << frac
    if special and mantissa:
        return inf | (1 << (frac - 1))
    result = sign << (width - 1)
    if special:
        return result | inf
    if not value:
        return result
    # Denominator is a power of two, so the bit-length difference is
    # exactly floor(log2(value)). Round once at the destination spacing.
    e = max(1 - bias, value.numerator.bit_length() - value.denominator.bit_length())
    rounded = round(value * Fraction(2) ** (frac - e))
    return result | min(inf, ((e + bias - 1) << frac) + rounded)


def inputs(width):
    if width == 16 and os.environ.get("ANKA_FP05_ALL_HALF") == "1":
        yield from range(1 << 16)
        return
    frac, bias = FORMATS[width]
    unit = 1 << frac
    inf = (2 * bias + 1) * unit
    points = {0, unit, inf, inf + unit // 2, inf + unit - 1}
    for e in (-1, 0, 1, 7, 8, 15, 16, 31, 32, 63, 64, 127, 128):
        if e <= bias:
            points.add((bias + e) * unit)
    for dst, (p, b) in FORMATS.items():
        if dst < width:
            # Half the least subnormal, last subnormal to normal tie,
            # consecutive ties around one and the overflow midpoint.
            points.update([(bias - b - p) * unit,
                           (bias + 1 - b) * unit - (unit >> p),
                           bias * unit + (unit >> (p + 1)),
                           bias * unit + 3 * (unit >> (p + 1)),
                           (bias + b + 1) * unit - (unit >> (p + 1))])
    for x in sorted(points):
        for delta in (-1, 0, 1):
            if 0 <= x + delta < 1 << (width - 1):
                yield x + delta
                yield (x + delta) | (1 << (width - 1))
    rng = Random(505 + width)
    for _ in range(128):
        yield rng.getrandbits(width)


def reference(dest):
    with (dest / "reference.txt").open("w") as out:
        for src in FORMATS:
            for dst in INTS + [f"f{n}" for n in FORMATS if n != src]:
                for raw in inputs(src):
                    out.write(f"f{src}_to_{dst} {raw:x} {expected(src, dst, raw):x}\n")
