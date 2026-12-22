#!/usr/bin/env python3
"""natdis: read GTA VI 1.0.2.1 (Xbox exe) native handlers statically.

Run with `python3 -I`. Needs `capstone` and `pefile`.
Never commit the exe or raw disassembly dumps; write up addresses, hashes and words only.

  natdis.py EXE DB info  NAME|0xHASH|0xRVA      one native's table entry
  natdis.py EXE DB near  NAME|0xHASH|0xRVA [N]  the N natives before/after it in code order
  natdis.py EXE DB dis   NAME|0xHASH|0xRVA [DEPTH] [MAXINSN]
                                                disassemble the handler; follow direct calls DEPTH deep
  natdis.py EXE DB func  0xRVA                  bounds of the function holding RVA (.pdata)
  natdis.py EXE DB xref  0xRVA                  functions with a rel32 call/jmp/lea to RVA
  natdis.py EXE DB grep  REGEX                  natives whose name matches

DB is a native table JSON: {"natives": {NAME: {rva, id, args, ret, params, namespace, confidence}}}
(format of the public scripthook-vi NativeDB, build 1794606036). EXE is game_scarlett_master.exe.

What the disassembly annotates:
  - `ctx` reads: handlers are `void h(ctx*)`, with ctx+0x00 = pointer to the argument cells
    (8 bytes each; an entity GUID or a Vec3 takes two), ctx+0x08 = pointer to the return cells,
    ctx+0x10 = an i32 the handler tests for < 0 (then it stores its own hash in arg cell 0).
    `arg cell 3` is `[args+0x18]`.
  - calls and jumps to other natives (by name), to plain functions (by RVA),
  - RIP-relative data (section + RVA) and any ASCII string at the target.
"""
import bisect
import json
import re
import struct
import sys

import capstone
import pefile
from capstone import x86_const as X


# The lock every handler takes and releases around its body (script-command guard at .data 0xaad44e0).
SKIP = {0x4B40, 0x4D9DAB0}


class Image:
    def __init__(self, path):
        self.pe = pefile.PE(path, fast_load=True)
        self.base = self.pe.OPTIONAL_HEADER.ImageBase
        with open(path, "rb") as f:
            self.raw = f.read()
        self.secs = [
            (s.VirtualAddress, max(s.Misc_VirtualSize, s.SizeOfRawData), s.PointerToRawData,
             s.SizeOfRawData, s.Name.rstrip(b"\0").decode())
            for s in self.pe.sections
        ]
        pd = next(s for s in self.secs if s[4] == ".pdata")
        blob = self.raw[pd[2]:pd[2] + pd[3]]
        self.funcs = []
        for i in range(0, len(blob) - 11, 12):
            b, e, _ = struct.unpack_from("<III", blob, i)
            if b and e > b:
                self.funcs.append((b, e))
        self.funcs.sort()
        self.starts = [f[0] for f in self.funcs]
        self.md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
        self.md.detail = True

    def sec(self, rva):
        for va, vs, _, _, name in self.secs:
            if va <= rva < va + vs:
                return name
        return "?"

    def off(self, rva):
        for va, _, ptr, rs, _ in self.secs:
            if va <= rva < va + rs:
                return ptr + (rva - va)
        return None

    def read(self, rva, n):
        o = self.off(rva)
        return self.raw[o:o + n] if o is not None else b""

    def func(self, rva):
        """Whole function for rva. .pdata splits one function into chunks; a native handler's
        first chunk starts at its rva, so take chunks until the next one is not contiguous."""
        i = bisect.bisect_right(self.starts, rva) - 1
        if i < 0 or not (self.funcs[i][0] <= rva < self.funcs[i][1]):
            return None
        return self.funcs[i]

    def string(self, rva):
        b = self.read(rva, 80)
        m = re.match(rb"[\x20-\x7e]{4,}", b)
        return m.group().decode() if m else None


class DB:
    def __init__(self, path):
        d = json.load(open(path))
        self.n = d["natives"]
        self.by_rva = {}
        self.by_id = {}
        for k, v in self.n.items():
            self.by_rva[int(v["rva"], 16)] = k
            self.by_id[int(v["id"], 16)] = k
        self.order = sorted(self.by_rva)

    def find(self, key):
        if key in self.n:
            return key
        try:
            x = int(key, 16)
        except ValueError:
            sys.exit(f"unknown native {key}")
        return self.by_id.get(x) or self.by_rva.get(x) or sys.exit(f"unknown native {key}")

    def line(self, name):
        v = self.n[name]
        return (f"{name} id={v['id']} rva={v['rva']} cells={v['args']} ret={v['ret']} "
                f"params={v['params']} ns={v['namespace']} [{v['confidence']}]")


def dis(img, db, rva, depth, maxinsn, seen, indent=""):
    f = img.func(rva)
    leaf = not f
    if leaf:  # leaf functions have no .pdata entry: read linearly up to the first ret / tail jmp
        f = (rva, rva + 0x300)
    b, e = f
    name = db.by_rva.get(b)
    print(f"{indent}== {b:#x}" + ("(leaf)" if leaf else f"..{e:#x} ({e - b} bytes)") + f" {name or ''}")
    code = img.read(b, min(e - b, 0x4000))
    args_regs = set()   # registers holding ctx->args
    ctx_regs = {X.X86_REG_RCX}
    todo = []
    for k, ins in enumerate(img.md.disasm(code, img.base + b)):
        if k >= maxinsn:
            print(f"{indent}  ... (cut at {maxinsn} instructions)")
            break
        note = []
        ops = ins.operands
        for op in ops:
            if op.type == X.X86_OP_MEM and op.mem.base == X.X86_REG_RIP:
                t = ins.address + ins.size + op.mem.disp - img.base
                s = img.string(t)
                note.append(f"{img.sec(t)}:{t:#x}" + (f' "{s}"' if s else ""))
            elif op.type == X.X86_OP_MEM and op.mem.base in args_regs and op.mem.index == 0:
                note.append(f"arg cell {op.mem.disp // 8}")
            elif op.type == X.X86_OP_MEM and op.mem.base in ctx_regs and op.mem.index == 0:
                note.append({0: "ctx.args", 8: "ctx.ret", 0x10: "ctx.flag"}.get(op.mem.disp, f"ctx+{op.mem.disp:#x}"))
        if ins.id == X.X86_INS_MOV and len(ops) == 2 and ops[0].type == X.X86_OP_REG:
            dst = ops[0].reg
            if ops[1].type == X.X86_OP_MEM and ops[1].mem.base in ctx_regs and ops[1].mem.disp == 0:
                args_regs.add(dst)
            elif ops[1].type == X.X86_OP_REG and ops[1].reg in ctx_regs:
                ctx_regs.add(dst)
            else:
                args_regs.discard(dst)
                if dst != X.X86_REG_RCX or k > 0:
                    ctx_regs.discard(dst)
        if ins.id in (X.X86_INS_CALL, X.X86_INS_JMP) and ops and ops[0].type == X.X86_OP_IMM:
            t = ops[0].imm - img.base
            if not (b <= t < e):
                n = db.by_rva.get(t)
                note.append(f"-> {n or 'fn'} {t:#x}")
                if depth > 0 and t not in seen and not n and t not in SKIP:
                    seen.add(t)
                    todo.append(t)
        if ins.id == X.X86_INS_CALL:
            # volatile registers die across a call
            for r in (X.X86_REG_RAX, X.X86_REG_RCX, X.X86_REG_RDX, X.X86_REG_R8, X.X86_REG_R9,
                      X.X86_REG_R10, X.X86_REG_R11):
                args_regs.discard(r)
                ctx_regs.discard(r)
        print(f"{indent}  {ins.address - img.base:#09x}  {ins.mnemonic:<8} {ins.op_str:<46}"
              + ("  ; " + ", ".join(note) if note else ""))
        if leaf and (ins.id in (X.X86_INS_RET, X.X86_INS_INT3)
                     or (ins.id == X.X86_INS_JMP and ops and ops[0].type == X.X86_OP_IMM
                         and not (b <= ops[0].imm - img.base < e))):
            break
    for t in todo:
        dis(img, db, t, depth - 1, maxinsn, seen, indent + "    ")


def xref(img, target):
    """rel32 call/jmp/lea/mov references to target, by brute force over .text."""
    va, vs, ptr, rs, _ = next(s for s in img.secs if s[4] == ".text")
    data = img.raw[ptr:ptr + rs]
    out = set()
    for m in re.finditer(rb"[\xe8\xe9]", data):
        i = m.start()
        if i + 5 > len(data):
            break
        rel = struct.unpack_from("<i", data, i + 1)[0]
        if va + i + 5 + rel == target:
            f = img.func(va + i)
            out.add((f[0] if f else 0, va + i, "call/jmp"))
    return sorted(out)


def xref_data(img, target):
    """Functions with a RIP-relative operand resolving to target (insn ends right after disp32, or +1/+4 imm)."""
    va, vs, ptr, rs, _ = next(s for s in img.secs if s[4] == ".text")
    data = img.raw[ptr:ptr + rs]
    out = set()
    import numpy as np
    a = np.frombuffer(data, dtype=np.uint8)
    n = len(a) - 4
    d = (a[:n].astype(np.int64) | (a[1:n + 1].astype(np.int64) << 8) | (a[2:n + 2].astype(np.int64) << 16)
         | (a[3:n + 3].astype(np.int64) << 24))
    d = np.where(d >= 2 ** 31, d - 2 ** 32, d)
    idx = np.arange(n, dtype=np.int64)
    for tail in (0, 1, 4):
        hits = np.nonzero(va + idx + 4 + tail + d == target)[0]
        for i in hits:
            f = img.func(va + int(i))
            out.add((f[0] if f else 0, va + int(i), f"rip+disp(tail {tail})"))
    return sorted(out)


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    exe, dbp, cmd, key = sys.argv[1:5]
    rest = sys.argv[5:]
    db = DB(dbp)
    if cmd == "grep":
        for k in sorted(db.n):
            if re.search(key, k):
                print(db.line(k))
        return
    img = Image(exe)
    if cmd == "func":
        print(img.func(int(key, 16)))
        return
    if cmd == "xref":
        t = int(key, 16)
        for f, at, kind in xref(img, t) + xref_data(img, t):
            print(f"fn {f:#x} at {at:#x} {kind} {db.by_rva.get(f, '')}")
        return
    if cmd == "disrva":
        dis(img, db, int(key, 16), int(rest[0]) if rest else 0, int(rest[1]) if len(rest) > 1 else 400, set())
        return
    name = db.find(key)
    if cmd == "info":
        print(db.line(name))
    elif cmd == "near":
        n = int(rest[0]) if rest else 8
        i = db.order.index(int(db.n[name]["rva"], 16))
        for r in db.order[max(0, i - n):i + n + 1]:
            print(("> " if r == db.order[i] else "  ") + db.line(db.by_rva[r]))
    elif cmd == "dis":
        print(db.line(name))
        dis(img, db, int(db.n[name]["rva"], 16), int(rest[0]) if rest else 0,
            int(rest[1]) if len(rest) > 1 else 400, set())
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
