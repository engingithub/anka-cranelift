"""Restricted scalar CLIF to Anka64 Asm64 for the K3 supervisor.

Use constant-offset supervisor MMIO only. Preserve SSA values across edges
in the private scratch bank, distinct from event and device registers.
"""
import re


def lower(ir, startup, processes=False, events=False):
    lines = [s.strip() for s in ir.splitlines()]
    if not re.fullmatch(r'function u0:\d+\(i64\) -> i64 system_v \{', lines[0]):
        raise ValueError("unexpected entry ABI")
    params = dict(re.findall(r'^(block\d+)\((v\d+): i64\):', ir, re.M))
    addr = {'v0': 0}
    const, compares, slots = {}, {}, {}
    for line in lines:
        match = re.fullmatch(r'(v\d+) = iconst.i64 (.+)', line)
        if match:
            const[match[1]] = int(match[2], 0)
            if not -131072 <= const[match[1]] < 131072:
                raise ValueError("immediate overflow")
        if line.endswith(' = stack_addr.i64 ss0'):
            addr[line.split()[0]] = 384
    # Block layout need not place the dominating address definition first.
    for line in lines:
        m = re.fullmatch(r"(v[0-9]+) = iadd.i64 v0, (v[0-9]+)", line)
        if m and m[2] in const:
            addr[m[1]] = const[m[2]]
    labels, code = {}, []

    def slot(v):
        return slots.setdefault(v, 512 + len(slots)*8)

    def read(v, reg):
        if v in const:
            code.append(f'movi({reg},{const[v]})')
        elif v in slots:
            code.append(f'ld({reg},12,{slot(v)})')
        else:
            raise ValueError(f"unbound value {v}")

    def branch(cond, dest):
        code.append((cond, dest))

    for v in params.values():
        if v != 'v0':
            slot(v)
    for line in lines:
        if ' = load.i64' in line or ' = isub' in line:
            slot(line.split()[0])
    code.append('movi(12,0x5000)')
    for i, line in enumerate(lines[1:], 1):
        t = line.replace(',', '').split()
        if line.startswith('block'):
            labels[line.split('(')[0].rstrip(':')] = len(code)
        elif line in ('nop', '}', 'ss0 = explicit_slot 48, align = 8'):
            continue
        elif t[0] == 'jump':
            dest, arg = re.fullmatch(r'(block\d+)(?:\((v\d+)\))?', t[1]).groups()
            if arg:
                read(arg, 0)
                code.append(f'st(0,12,{slot(params[dest])})')
            if lines[i+1] != dest + ':':
                branch('Al', dest)
        elif t[0] in ('brif','brif.i64','brif.i8'):
            _, flag, yes, no = t
            if flag in compares:
                cond, a, b = compares[flag]
                read(a, 0)
                read(b, 1)
                code.append('cmp(0,1)')
            else:
                read(flag, 0)
                code.append('cmpi(0,0)')
                cond = 'ne'
            inverse = dict(eq='ne', ne='eq', ule='ugt', ugt='ule', ult='uge', uge='ult')
            if lines[i+1] == yes + ':':
                branch(inverse[cond].capitalize(), no)
            else:
                branch(cond.capitalize(), yes)
                if lines[i+1] != no + ':':
                    branch('Al', no)
        elif t[0] == 'return':
            read(t[1], 0)
            # Launch doorbell and ERET are board ABI stubs. An unsupported
            # protected service stops instead of resuming the caller.
            if processes:
                code.extend(['cmpi(0,0)','bcc(Cond::Eq,3)','st(0,12,56)','eret()','halt()'])
            elif startup:
                code.extend(['cmpi(0,1)','bcc(Cond::Ne,2)','st(0,12,224)','halt()'])
            else:
                code.extend(['cmpi(0,-2)','bcc(Cond::Eq,2)','eret()','halt()'])
        elif t[0] in ('store', 'store.i64') and t[1]=='notrap':
            off = addr[t[3]]
            if processes:
                if off not in range(24,280,8) and not (events and off in (336,344,352,360,384,392,400,408,416)):
                    raise ValueError('outside process bank')
            elif off not in range(152,217,8) and off not in range(384,432,8):
                raise ValueError("store outside staging")
            read(t[2], 0)
            code.append(f'st(0,12,{off})')
        elif t[1] == '=':
            v, _, op, *args = t
            if v in const or v in addr:
                continue
            if op in ('iadd','iadd.i64'):
                addr[v] = addr[args[0]] + const[args[1]]
            elif op == 'load.i64' and args[0]=='notrap':
                off = addr[args[1]]
                if off not in range(0,424 if events else 328,8):
                    raise ValueError("load outside event")
                code.extend([f'ld(0,12,{off})',f'st(0,12,{slot(v)})'])
            elif op == 'icmp.i64':
                compares[v] = args
            elif op in ('isub','isub.i64'):
                read(args[0],0)
                read(args[1],1)
                code.extend(['sub(0,0,1)',f'st(0,12,{slot(v)})'])
            else:
                raise ValueError(line)
        else:
            raise ValueError(line)
    if max(slots.values()) >= 4096:
        raise ValueError("scratch overflow")
    for i, op in enumerate(code):
        if isinstance(op, tuple):
            cond, target = op
            code[i] = f'bcc(Cond::{cond},{labels[target]-i})'
    return '{ let mut a=Asm64::new();\n' + ''.join('a.'+op+';\n' for op in code) + 'a }'
