#!/usr/bin/env python3
"""Minimal Java class-file constant-pool patcher (no external deps).

Subcommands (applied in order, in one pass):
  retarget-ref  <owner> <name> <desc> <newName>   rename Methodref NameAndType (call sites only)
  delete-method <name> <desc>                     drop a method_info (its attributes go with it)
  expect-use-in-method <owner> <name> <desc> <method>  candidate check only: the `b8 <idx>` byte
                                                pattern of the retargeted Methodrefs must occur once,
                                                in method <method>. It cannot prove instruction
                                                boundaries; run.sh confirms with `javap -c`.
Every lookup is by parsed constant pool / method table; nothing depends on absolute BCI.
"""
import struct, sys

class Reader:
    def __init__(self, data):
        self.d = data; self.p = 0
    def u1(self):
        v = self.d[self.p]; self.p += 1; return v
    def u2(self):
        v = struct.unpack_from('>H', self.d, self.p)[0]; self.p += 2; return v
    def u4(self):
        v = struct.unpack_from('>I', self.d, self.p)[0]; self.p += 4; return v
    def take(self, n):
        b = self.d[self.p:self.p + n]; self.p += n; return b

class Entry:
    def __init__(self, tag, raw, info):
        self.tag, self.raw, self.info = tag, raw, info

def parse_cp(r):
    count = r.u2()
    cp = [None] * count
    i = 1
    while i < count:
        start = r.p
        tag = r.u1()
        if tag == 1:
            n = r.u2(); s = r.take(n).decode('utf-8', 'surrogateescape'); raw = r.d[start:r.p]
            cp[i] = Entry(tag, raw, s)
        elif tag in (3, 4):
            r.take(4); cp[i] = Entry(tag, r.d[start:r.p], None)
        elif tag in (5, 6):
            r.take(8); cp[i] = Entry(tag, r.d[start:r.p], None); i += 1
        elif tag in (7, 8, 16, 19, 20):
            idx = r.u2(); cp[i] = Entry(tag, r.d[start:r.p], idx)
        elif tag in (9, 10, 11, 12, 17, 18):
            a = r.u2(); b = r.u2(); cp[i] = Entry(tag, r.d[start:r.p], (a, b))
        elif tag == 15:
            a = r.u1(); b = r.u2(); cp[i] = Entry(tag, r.d[start:r.p], (a, b))
        else:
            raise SystemExit('unknown cp tag %d at index %d' % (tag, i))
        i += 1
    return count, cp

def utf8_index(cp, s):
    hits = [i for i, e in enumerate(cp) if e and e.tag == 1 and e.info == s]
    if len(hits) != 1:
        raise SystemExit('expected exactly one UTF8 %r, found %r' % (s, hits))
    return hits[0]

def class_name(cp, idx):
    e = cp[idx]; assert e.tag == 7
    return cp[e.info].info

def member(r, cp):
    start = r.p
    flags = r.u2(); name = r.u2(); desc = r.u2(); n = r.u2()
    code = None
    for _ in range(n):
        an = r.u2(); ln = r.u4(); body = r.take(ln)
        if cp[an].info == 'Code':
            code = body
    return {'raw': r.d[start:r.p], 'name': cp[name].info, 'desc': cp[desc].info,
            'flags': flags, 'code': code}

def attrs(r, cp):
    start = r.p
    n = r.u2()
    for _ in range(n):
        r.u2(); ln = r.u4(); r.take(ln)
    return r.d[start:r.p]

def main(argv):
    if len(argv) < 2:
        raise SystemExit(__doc__)
    path, ops = argv[1], argv[2:]
    data = open(path, 'rb').read()
    r = Reader(data)
    magic = r.take(8)
    count, cp = parse_cp(r)
    flags = r.take(6)                       # access, this, super
    ifc = r.u2(); interfaces = struct.pack('>H', ifc) + r.take(2 * ifc)
    nfields = r.u2(); fields = [member(r, cp) for _ in range(nfields)]
    nmethods = r.u2(); methods = [member(r, cp) for _ in range(nmethods)]
    class_attrs = attrs(r, cp)
    assert r.p == len(data), 'trailing bytes'

    def find_method(name, desc):
        hits = [m for m in methods if m['name'] == name and m['desc'] == desc]
        if len(hits) != 1:
            raise SystemExit('expected exactly one method %s%s, found %d' % (name, desc, len(hits)))
        return hits[0]

    def find_refs(owner, name, desc):
        hits = find_refs_all(owner, name, desc)
        if len(hits) != 1:
            raise SystemExit('expected exactly one Methodref %s.%s%s, found %r' % (owner, name, desc, hits))
        return hits[0]

    def find_refs_all(owner, name, desc):
        hits = []
        for i, e in enumerate(cp):
            if e and e.tag in (9, 10):
                c, nt = e.info
                if class_name(cp, c) == owner and cp[cp[nt].info[0]].info == name and cp[cp[nt].info[1]].info == desc:
                    hits.append(i)
        if not hits:
            raise SystemExit('no Methodref %s.%s%s' % (owner, name, desc))
        return hits

    retargeted = None
    i = 0
    while i < len(ops):
        op = ops[i]
        if op == 'retarget-ref':
            owner, name, desc, new = ops[i + 1:i + 5]; i += 5
            ref = find_refs(owner, name, desc)
            nt = cp[ref].info[1]
            new_idx = len(cp)
            raw = struct.pack('>BH', 1, len(new.encode())) + new.encode()
            cp.append(Entry(1, raw, new)); count += 1
            cp[nt] = Entry(12, struct.pack('>BHH', 12, new_idx, cp[nt].info[1]), (new_idx, cp[nt].info[1]))
            retargeted = (ref, owner, new, desc)
            print('retarget-ref: Methodref #%d %s.%s%s -> %s (new UTF8 #%d)' % (ref, owner, name, desc, new, new_idx))
        elif op == 'delete-method':
            name, desc = ops[i + 1:i + 3]; i += 3
            m = find_method(name, desc)
            methods.remove(m); nmethods -= 1
            print('delete-method: %s%s (flags=0x%x)' % (name, desc, m['flags']))
        elif op == 'expect-use-in-method':
            owner, name, desc, meth = ops[i + 1:i + 5]; i += 5
            refs = find_refs_all(owner, name, desc)
            uses = []
            for ref in refs:
                pat = b'\xb8' + struct.pack('>H', ref)
                for m in methods:
                    code = m['code']
                    pos = code.find(pat)
                    while pos != -1:
                        uses.append((ref, m['name'], m['desc'], pos - 8))  # code[] starts 8 bytes into the Code body
                        pos = code.find(pat, pos + 1)
            print('expect-use-in-method: Methodrefs %s.%s%s = %r' % (owner, name, desc, refs))
            if len(uses) != 1 or uses[0][1] != meth:
                raise SystemExit('expected exactly one invokestatic of any of %r in %s, found %r' % (refs, meth, uses))
            print('expect-use-in-method: invokestatic #%d in %s at BCI %d' % (uses[0][0], meth, uses[0][3]))
        else:
            raise SystemExit('unknown op ' + op)
    out = bytearray(magic)
    out += struct.pack('>H', count)
    for e in cp[1:]:
        if e is not None:
            out += e.raw
    out += flags + interfaces + struct.pack('>H', nfields)
    for m in fields: out += m['raw']
    out += struct.pack('>H', nmethods)
    for m in methods: out += m['raw']
    out += class_attrs
    open(path, 'wb').write(out)
    print('wrote %s (%d -> %d bytes)' % (path, len(data), len(out)))

if __name__ == '__main__':
    main(sys.argv)
