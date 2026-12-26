"""Exact rational reference for FP04, independent of compiler-builtins."""
from fractions import Fraction
from random import Random


def vectors():
    rng = Random(404)
    for width, frac in [(16, 10), (32, 23), (64, 52), (128, 112)]:
        sign = 1 << (width - 1)
        unit = 1 << frac
        bias = sign // (2 * unit) - 1
        one = bias * unit
        inf = sign - unit
        nan = inf + unit // 2

        def decode(x):
            e, m = divmod(x, unit)
            return (m + (unit if e else 0)) * Fraction(2) ** (max(e, 1) - bias - frac)

        def answer(op, x, y, z=0):
            if op == "sub":
                y ^= sign
                op = "add"
            a, b = x % sign, y % sign
            s = (x ^ y) & sign
            if max(a, b) > inf:
                return nan
            if op == "fused":
                c = z % sign
                if c > inf:
                    return nan
                if max(a, b) == inf:
                    return nan if min(a, b) == 0 or (c == inf and z & sign != s) else s | inf
                if c == inf:
                    return z
                prod = decode(a) * decode(b)
                v = (-prod if s else prod) + (-decode(c) if z & sign else decode(c))
                s = sign if v < 0 or (not prod and s and z == sign) else 0
                v = abs(v)
            elif op == "add":
                if a == b == inf and s:
                    return nan
                if a == inf or b == inf:
                    return x if a == inf else y
                v = decode(a) * (-1 if x & sign else 1) + decode(b) * (-1 if y & sign else 1)
                s = sign if v < 0 or x == y == sign else 0
                v = abs(v)
            elif op == "mul":
                if max(a, b) == inf:
                    return nan if min(a, b) == 0 else s | inf
                v = decode(a) * decode(b)
            else:
                if a == b and a in (0, inf):
                    return nan
                if a == inf or not b:
                    return s | inf
                if b == inf:
                    return s
                v = decode(a) / decode(b)
            if not v:
                return s
            # Find floor(log2(v)) exactly. Below the smallest normal,
            # keep the subnormal spacing fixed. Fraction rounds ties to even.
            k = v.numerator.bit_length() - v.denominator.bit_length()
            if v < Fraction(2) ** k:
                k -= 1
            e = max(k, 1 - bias)
            rounded = round(v * Fraction(2) ** (frac - e))
            return s | min(inf, (e + bias - 1) * unit + rounded)

        special = [0, sign, 1, 3, unit - 1, unit, one - 1, one, one + 1,
                   one + unit // 2, one + unit, sign | one, inf - 1,
                   inf, inf | sign, inf + 1, sign | nan | 1]
        pairs = [(x, y) for x in special for y in special]
        # Halfway sums in both directions, overflow and cancellation.
        half_ulp = (bias - frac - 1) * unit
        pairs += [(one + i, half_ulp + j) for i in (0, 1) for j in (-1, 0, 1)]
        pairs += [(inf - 1, (2 * bias - frac - 1) * unit + j) for j in (-1, 0, 1)]
        pairs += [(unit * 2 - 1, one + unit), (unit + 1, one + unit), (unit, one + 1),
                  (one + 1, sign | one), (sign | 3, one + unit), (sign | 1, one + unit)]
        pairs += [(rng.getrandbits(width), rng.getrandbits(width)) for _ in range(96)]
        for op in ("add", "sub", "mul", "div"):
            for x, y in pairs:
                yield f"{op}{width} {x:x} {y:x} {answer(op, x, y):x}\n"
            if op == "div" and width == 16:
                # An odd stride visits every divisor encoding exactly once.
                for x in range(65536):
                    y = (40503 * x + 12345) % 65536
                    yield f"div16 {x:x} {y:x} {answer(op, x, y):x}\n"

        # (1+ulp)*(1-ulp)-1 is nonzero only with a single rounding.
        triples = [(one+1, one-2, sign | one), (inf-1, one+unit, sign | (inf-1)),
                   (1, one-unit, 1), (1, one-unit, 0), (sign, one, sign),
                   (inf, one, sign | inf), (0, inf, one), (one, one, sign | one)]
        gen = Random(width)
        triples += [(x, y, gen.choice(special)) for x in special for y in special]
        triples += [(gen.getrandbits(width), gen.getrandbits(width), gen.getrandbits(width))
                    for _ in range(512 - len(triples))]
        for x, y, z in triples:
            yield f"fused{width} {x:x} {y:x} {z:x} {answer('fused', x, y, z):x}\n"
