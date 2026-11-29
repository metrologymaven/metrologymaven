#!/usr/bin/env python3
"""Independent reference generator for the IO.CLOUD.E57.CVEC fixtures (crate fid-io-e57).

Written separately from the Rust code, from the leaf's rules (spec/io/cloud/e57/cvec/NODE.md)
and the layout and check order documented in crates/fid-io-e57/src/cvec (packet.rs, mod.rs).
It builds small synthetic E57 files (file header, pages with CRC-32C, one compressed-vector
section, an XML section describing it), and decodes each one with its own reader below to
write the expected outcome. Nothing here runs or reads the Rust code.

Layout [unverified: to confirm against ASTM E2807, cited by designator only, and a corpus
file]: section header (u8 id 1, 7 zero bytes, u64 logical length, u64 data packet physical
offset, u64 index packet physical offset), then packets. Packet: u8 type (0 index, 1 data,
2 empty), u8 flags, u16 length - 1, length a multiple of 4. Data packet: u16 bytestream
count, u16 buffer length per field, the buffers, zero padding below 4 bytes. Index packet:
u16 entry count, u8 level, 9 zero bytes, 16 bytes per entry. Bit-pack: floats as their
IEEE-754 bits little-endian; integers as value - minimum in ceil(log2(max - min + 1)) bits,
least significant bit first, the stream zero-padded to its packing word (8/16/32/64 bits).
Scaled values are offset + scale * raw rounded once, computed here with fractions.Fraction.

Outputs:
  cases.txt          expected outcome of opening and draining every .e57/.bin fixture
  <name>.expected    the decoded records of every fixture that decodes
  scaled_cases.txt   scale, offset, raw -> expected value bits (or 'none')

Run (stdlib only):
  python fixtures/io/cloud/e57/cvec/make_fixtures.py           # rewrite the fixtures
  python fixtures/io/cloud/e57/cvec/make_fixtures.py --check   # fail if any fixture is stale
"""

import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent

PAGE = 256
PAYLOAD = PAGE - 4
HEADER_LEN = 48
SEC_HDR = 32
MAX_PACKET = 65536
BATCH = 65536
DEFAULT_BUDGET = 64 << 20
I64_MIN = -(1 << 63)
I64_MAX = (1 << 63) - 1
NS = "http://www.astm.org/COMMIT/E57/2010-e57-v1.0"


# ---- physical layer ----------------------------------------------------------------------------

def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ 0x82F63B78 if crc & 1 else crc >> 1
    return crc ^ 0xFFFFFFFF


def to_physical(logical: int) -> int:
    return (logical // PAYLOAD) * PAGE + logical % PAYLOAD


def to_logical(physical: int):
    within = physical % PAGE
    if within >= PAYLOAD:
        return None
    return (physical // PAGE) * PAYLOAD + within


def paginate(logical: bytes) -> bytes:
    padded = logical + bytes(-len(logical) % PAYLOAD)
    out = bytearray()
    for i in range(0, len(padded), PAYLOAD):
        chunk = padded[i:i + PAYLOAD]
        out += chunk + crc32c(chunk).to_bytes(4, "big")
    return bytes(out)


def e57_file(section: bytes, xml: bytes) -> bytes:
    """File header, the section at logical 48, the XML after it."""
    xml_logical = HEADER_LEN + len(section)
    total = xml_logical + len(xml)
    pages = -(-total // PAYLOAD)
    header = b"ASTM-E57" + struct.pack("<IIQQQQ", 1, 0, pages * PAGE, to_physical(xml_logical), len(xml), PAGE)
    return paginate(header + section + xml)


SECTION_PHYS = to_physical(HEADER_LEN)


# ---- prototypes and XML ------------------------------------------------------------------------

def fld(name, kind, **kw):
    d = {"name": name, "kind": kind}
    d.update(kw)
    return d


def fmt_real(x: float) -> str:
    return repr(float(x))


def xml_section(fields, records, file_offset=SECTION_PHYS, codecs_child=False) -> bytes:
    out = ['<?xml version="1.0" encoding="UTF-8"?>',
           f'<e57Root type="Structure" xmlns="{NS}">',
           '  <formatName type="String"><![CDATA[ASTM E57 3D Imaging Data File]]></formatName>',
           '  <guid type="String">{C0000000-0000-4000-8000-000000000001}</guid>',
           '  <versionMajor type="Integer">1</versionMajor>',
           '  <versionMinor type="Integer">0</versionMinor>',
           '  <data3D type="Vector" allowHeterogeneousChildren="0">',
           '    <vectorChild type="Structure">',
           '      <guid type="String">{C0000000-0000-4000-8000-000000000002}</guid>',
           f'      <points type="CompressedVector" fileOffset="{file_offset}" recordCount="{records}">',
           '        <prototype type="Structure">']
    for f in fields:
        a = f'<{f["name"]} type="{f["kind"]}"'
        if f["kind"] == "Float" and f.get("precision") is not None:
            a += f' precision="{f["precision"]}"'
        if f["kind"] in ("Integer", "ScaledInteger"):
            if f.get("minimum") is not None:
                a += f' minimum="{f["minimum"]}"'
            if f.get("maximum") is not None:
                a += f' maximum="{f["maximum"]}"'
        if f["kind"] == "ScaledInteger":
            if f.get("scale") is not None:
                a += f' scale="{fmt_real(f["scale"])}"'
            if f.get("offset") is not None:
                a += f' offset="{fmt_real(f["offset"])}"'
        out.append("          " + a + "/>")
    out.append('        </prototype>')
    if codecs_child:
        out.append('        <codecs type="Vector" allowHeterogeneousChildren="1">')
        out.append('          <vectorChild type="Structure"/>')
        out.append('        </codecs>')
    out += ['      </points>', '    </vectorChild>', '  </data3D>', '</e57Root>', '']
    return "\n".join(out).encode("utf-8")


# ---- codec (encoding side) ---------------------------------------------------------------------

def plan(f):
    """(codec, error reason) for one field, defaults applied."""
    k = f["kind"]
    if k == "Float":
        return ("f32" if f.get("precision") == "single" else "f64", 32 if f.get("precision") == "single" else 64), None
    if k == "String":
        return None, "string_field_unsupported"
    lo = f.get("minimum")
    hi = f.get("maximum")
    lo = I64_MIN if lo is None else lo
    hi = I64_MAX if hi is None else hi
    if lo > hi:
        return None, "field_min_gt_max"
    width = (hi - lo).bit_length()
    if k == "Integer":
        return ("int", width, lo, hi), None
    scale = 1.0 if f.get("scale") is None else f["scale"]
    offset = 0.0 if f.get("offset") is None else f["offset"]
    if not math.isfinite(scale) or scale == 0.0:
        return None, "field_scale"
    if not math.isfinite(offset):
        return None, "field_offset"
    return ("scaled", width, lo, hi, scale, offset), None


def word_bits(width):
    for w in (8, 16, 32):
        if width <= w:
            return w
    return 64


def pad_limit(codec):
    if codec[0] in ("f64", "f32") or codec[1] == 0:
        return 1
    return word_bits(codec[1])


def column_bytes(codec):
    return {"f64": 8, "f32": 4, "int": 8, "scaled": 16}[codec[0]]


def stored_values(codec, values):
    """The unsigned stored value of each record."""
    if codec[0] == "f64":
        return [struct.unpack("<Q", struct.pack("<d", v))[0] for v in values]
    if codec[0] == "f32":
        return [struct.unpack("<I", struct.pack("<f", v))[0] for v in values]
    return [v - codec[2] for v in values]


def pack_stream(width, stored, pad_to=None):
    """Least significant bit first; zero-padded to the packing word (or to pad_to bits)."""
    acc = 0
    nbits = 0
    for v in stored:
        acc |= v << nbits
        nbits += width
    word = word_bits(width) if width else 8
    total_bits = nbits if width == 0 else -(-nbits // word) * word
    if pad_to is not None:
        total_bits = pad_to
    return acc.to_bytes(total_bits // 8, "little") if total_bits else b""


def data_packet(buffers, flags=0, count=None, extra_pad=None, pad_byte=0, len_override=None, lengths=None):
    n = len(buffers) if count is None else count
    lens = [len(b) for b in buffers] if lengths is None else lengths
    body = struct.pack("<H", n) + b"".join(struct.pack("<H", x) for x in lens) + b"".join(buffers)
    used = 4 + len(body)
    pad = (-used % 4) if extra_pad is None else extra_pad
    total = used + pad
    length = total if len_override is None else len_override
    return bytes([1, flags]) + struct.pack("<H", length - 1) + body + bytes([pad_byte]) * pad


def index_packet(entries, flags=0, reserved=0, count=None):
    n = len(entries) if count is None else count
    body = struct.pack("<HB", n, 0) + bytes([reserved]) + bytes(8)
    body += b"".join(struct.pack("<QQ", a, b) for a, b in entries)
    return bytes([0, flags]) + struct.pack("<H", 4 + len(body) - 1) + body


def empty_packet(length, reserved=0):
    return bytes([2, reserved]) + struct.pack("<H", length - 1) + bytes(length - 4)


def section(packets, length=None, sec_id=1, reserved=b"\0" * 7, data_phys=None, index_phys=0):
    body = b"".join(packets)
    total = SEC_HDR + len(body) if length is None else length
    data = to_physical(HEADER_LEN + SEC_HDR) if data_phys is None else data_phys
    return bytes([sec_id]) + reserved + struct.pack("<QQQ", total, data, index_phys) + body


def split(buf, cuts):
    """Splits bytes at the given cut positions (ascending)."""
    out = []
    prev = 0
    for c in cuts + [len(buf)]:
        out.append(buf[prev:c])
        prev = c
    return out


# ---- independent reader (the expected outcome) -------------------------------------------------

class Malformed(Exception):
    def __init__(self, packet, field, record, reason):
        super().__init__(reason)
        self.packet, self.field, self.record, self.reason = packet, field, record, reason


def scaled_value(scale: float, offset: float, raw: int):
    """offset + scale * raw rounded once (nearest, ties to even); None if not finite."""
    if not (math.isfinite(scale) and math.isfinite(offset)):
        return None
    exact = Fraction(offset) + Fraction(scale) * raw
    if exact == 0:
        prod_zero = scale == 0.0 or raw == 0
        prod_neg = (math.copysign(1.0, scale) < 0) != (raw < 0)
        if prod_zero and offset == 0.0:
            return -0.0 if prod_neg and math.copysign(1.0, offset) < 0 else 0.0
        return 0.0
    try:
        v = exact.numerator / exact.denominator  # int / int is correctly rounded in CPython
    except OverflowError:
        return None
    if math.isinf(v):
        return None
    if v == 0.0:
        return -0.0 if exact < 0 else 0.0
    return v


def f64_bits(x: float) -> int:
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def u16(b, at):
    return int.from_bytes(b[at:at + 2], "little")


def u64(b, at):
    return int.from_bytes(b[at:at + 8], "little")


def read_packet(logical, end, at, n):
    """Returns (type, length, lengths or None); raises the documented reason."""
    if at + 4 > end:
        raise ValueError("packet_past_section_end")
    kind, flags = logical[at], logical[at + 1]
    length = u16(logical, at + 2) + 1
    if at + length > end:
        raise ValueError("packet_past_section_end")
    if length % 4:
        raise ValueError("packet_length_unaligned")
    if kind == 1:
        if flags:
            raise ValueError("packet_flags")
        if length < 6:
            raise ValueError("packet_short")
        if u16(logical, at + 4) != n:
            raise ValueError("bytestream_count")
        if 6 + 2 * n > length:
            raise ValueError("packet_short")
        lens = [u16(logical, at + 6 + 2 * i) for i in range(n)]
        used = 6 + 2 * n
        for x in lens:
            used += x
        if used > length:
            raise ValueError("bytestream_past_packet")
        pad = length - used
        if pad >= 4 or any(logical[at + used:at + length]):
            raise ValueError("packet_padding")
        return kind, length, lens
    if kind == 0:
        if flags:
            raise ValueError("packet_flags")
        if length < 16:
            raise ValueError("index_packet_length")
        if 16 + 16 * u16(logical, at + 4) != length:
            raise ValueError("index_packet_length")
        if any(logical[at + 7:at + 16]):
            raise ValueError("index_reserved")
        return kind, length, None
    if kind == 2:
        if flags:
            raise ValueError("packet_flags")
        return kind, length, None
    raise ValueError("packet_type")


def logical_of_file(file_bytes):
    page_size = u64(file_bytes, 40)
    assert page_size == PAGE
    out = bytearray()
    for p in range(0, len(file_bytes), PAGE):
        page = file_bytes[p:p + PAGE]
        assert crc32c(page[:PAYLOAD]) == int.from_bytes(page[PAYLOAD:], "big")
        out += page[:PAYLOAD]
    return bytes(out)


def decode(file_bytes, fields, sec_phys, records, codecs=0, budget=DEFAULT_BUDGET):
    """('ok', rows) or ('malformed', packet, field, record, reason) or ('limit_exceeded', required)."""
    if codecs:
        return ("malformed", None, None, None, "codec_unsupported")
    if not fields:
        return ("malformed", None, None, None, "prototype_empty")
    plans = []
    for i, f in enumerate(fields):
        c, err = plan(f)
        if err:
            return ("malformed", None, i, None, err)
        plans.append(c)
    required = 0
    for c in plans:
        required += MAX_PACKET + column_bytes(c) * BATCH + 2
    if required > budget:
        return ("limit_exceeded", required)
    logical = logical_of_file(file_bytes)
    n = len(plans)
    start = to_logical(sec_phys)
    if start is None or start < HEADER_LEN:
        return ("malformed", None, None, None, "section_offset")
    if start + SEC_HDR > len(logical):
        return ("malformed", None, None, None, "section_header_past_file")
    h = logical[start:start + SEC_HDR]
    if h[0] != 1:
        return ("malformed", None, None, None, "section_id")
    if any(h[1:8]):
        return ("malformed", None, None, None, "section_reserved")
    length = u64(h, 8)
    end = start + length
    if length < SEC_HDR or end > len(logical):
        return ("malformed", None, None, None, "section_length")
    data_phys, index_phys = u64(h, 16), u64(h, 24)
    if not (data_phys == to_physical(start + SEC_HDR) or (end == start + SEC_HDR and data_phys == 0)):
        return ("malformed", None, None, None, "data_offset")
    # Packets: collect every field's bytes with the packet index of each byte.
    streams = [bytearray() for _ in range(n)]
    owners = [[] for _ in range(n)]
    at = start + SEC_HDR
    index = 0
    last_data = None
    index_found = False
    while at < end:
        try:
            kind, plen, lens = read_packet(logical, end, at, n)
        except ValueError as e:
            return ("malformed", index, None, None, str(e))
        if kind == 1:
            last_data = index
            off = at + 6 + 2 * n
            for i, x in enumerate(lens):
                streams[i] += logical[off:off + x]
                owners[i] += [index] * x
                off += x
        elif kind == 0 and to_physical(at) == index_phys:
            index_found = True
        at += plen
        index += 1
    if index_phys != 0 and not index_found:
        return ("malformed", None, None, None, "index_offset")
    for i, c in enumerate(plans):
        needed = records * c[1]
        have = len(streams[i]) * 8
        if have < needed:
            return ("malformed", last_data, i, None, "bytestream_short")
        if have - needed >= pad_limit(c):
            return ("malformed", last_data, i, None, "bytestream_long")
    values = [[] for _ in range(n)]
    pos = [0] * n
    done = 0
    while done < records:
        count = min(BATCH, records - done)
        for i, c in enumerate(plans):
            w = c[1]
            s = int.from_bytes(bytes(streams[i]), "little")
            for k in range(count):
                v = (s >> pos[i]) & ((1 << w) - 1) if w else 0
                pos[i] += w
                pkt = owners[i][(pos[i] - 1) // 8] if w else None
                if c[0] == "f64":
                    values[i].append(f"{v:016x}")
                elif c[0] == "f32":
                    values[i].append(f"{v:08x}")
                else:
                    raw = c[2] + v
                    if raw > c[3]:
                        return ("malformed", pkt, i, done + k, "value_out_of_range")
                    if c[0] == "int":
                        values[i].append(str(raw))
                    else:
                        val = scaled_value(c[4], c[5], raw)
                        if val is None:
                            return ("malformed", pkt, i, done + k, "scaled_value_not_finite")
                        values[i].append(f"{raw}:{f64_bits(val):016x}")
        done += count
    for i in range(n):
        s = int.from_bytes(bytes(streams[i]), "little")
        rest = s >> pos[i]
        if rest:
            first = pos[i] + ((rest & -rest).bit_length() - 1)
            return ("malformed", owners[i][first // 8], i, None, "padding_not_zero")
    rows = [" ".join(values[i][r] for i in range(n)) for r in range(records)]
    return ("ok", rows)


def outcome_line(name, out):
    if out[0] == "ok":
        return f"{name} ok records={len(out[1])}"
    if out[0] == "limit_exceeded":
        return f"{name} limit_exceeded required={out[1]}"
    _, packet, field, record, reason = out
    d = lambda v: "-" if v is None else str(v)
    return f"{name} malformed packet={d(packet)} field={d(field)} record={d(record)} reason={reason}"


# ---- seeded data -------------------------------------------------------------------------------

class Lcg:
    def __init__(self, seed):
        self.x = seed

    def next(self):
        self.x = (self.x * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return self.x >> 11  # 53 bits

    def below(self, n):
        return self.next() % n


def f32_round(x):
    return struct.unpack("<f", struct.pack("<f", x))[0]


# ---- fixtures ----------------------------------------------------------------------------------

def build_file(fields, cols, records, packets_of, sec_kw=None, xml_kw=None):
    """cols: list of per-field value lists. packets_of(buffers) -> packet list."""
    bufs = []
    for f, col in zip(fields, cols):
        c, _ = plan(f)
        bufs.append(pack_stream(c[1], stored_values(c, col)))
    packets = packets_of(bufs)
    sec = section(packets, **(sec_kw or {}))
    return e57_file(sec, xml_section(fields, records, **(xml_kw or {})))


def mixed_fields():
    return [
        fld("cartesianX", "Float", precision="double"),
        fld("cartesianY", "Float", precision="single"),
        fld("cartesianZ", "ScaledInteger", minimum=-1000000, maximum=1000000, scale=1e-4, offset=2.5),
        fld("colorRed", "Integer", minimum=0, maximum=255),
        fld("rowIndex", "Integer", minimum=-3, maximum=1000),
        fld("columnIndex", "Integer", minimum=7, maximum=7),
        fld("timeStamp", "Integer"),
        fld("cartesianInvalidState", "Integer", minimum=0, maximum=1),
    ]


def mixed_columns(records, seed):
    g = Lcg(seed)
    xs, ys, zs, reds, rows, consts, bigs, flags = [], [], [], [], [], [], [], []
    for r in range(records):
        xs.append((g.below(1 << 40) - (1 << 39)) / 4096.0)
        ys.append(f32_round((g.below(1 << 24) - (1 << 23)) / 1024.0))
        zs.append(g.below(2000001) - 1000000)
        reds.append(g.below(256))
        rows.append(g.below(1004) - 3)
        consts.append(7)
        bigs.append(I64_MIN + g.below(1 << 53) * 1024 + r if r % 3 else I64_MAX - r)
        flags.append(g.below(2))
    xs[0], ys[0] = -0.0, f32_round(-0.0)
    return [xs, ys, zs, reds, rows, consts, bigs, flags]


def mixed_packets(bufs, index_entries=((0, 0),)):
    """Five packets: data, empty, index, data, data. Field 0 lives in packet 0 only, field 1
    in packet 4 only, the others are cut at odd byte positions so values straddle packets."""
    p0, p3, p4 = [], [], []
    for i, b in enumerate(bufs):
        if i == 0:
            parts = [b, b"", b""]
        elif i == 1:
            parts = [b"", b"", b]
        else:
            a = len(b) // 3 + 1 if len(b) > 2 else len(b)
            c = (2 * len(b)) // 3 + 1 if len(b) > 2 else len(b)
            parts = split(b, [min(a, len(b)), min(c, len(b))])
        p0.append(parts[0])
        p3.append(parts[1])
        p4.append(parts[2])
    return [data_packet(p0), empty_packet(12), index_packet(list(index_entries)), data_packet(p3), data_packet(p4)]


def index_phys_of_mixed(bufs):
    pk = mixed_packets(bufs)
    at = HEADER_LEN + SEC_HDR + len(pk[0]) + len(pk[1])
    return to_physical(at)


def bufs_of(fields, cols):
    out = []
    for f, col in zip(fields, cols):
        c, _ = plan(f)
        out.append(pack_stream(c[1], stored_values(c, col)))
    return out


def generate():
    files = {}
    cases = []  # (name, fields, records, codecs, section phys)

    def add(name, fields, records, file_bytes, codecs=0, sec_phys=SECTION_PHYS):
        files[name] = file_bytes
        cases.append((name, fields, records, codecs, sec_phys))

    # ok_mixed: every field kind, values straddling packets, an index and an empty packet.
    mf = mixed_fields()
    records = 150
    cols = mixed_columns(records, seed=2807)
    bufs = bufs_of(mf, cols)
    iphys = index_phys_of_mixed(bufs)
    ok_sec = section(mixed_packets(bufs), index_phys=iphys)
    add("ok_mixed.e57", mf, records, e57_file(ok_sec, xml_section(mf, records)))

    # ok_empty: no records, no packets.
    add("ok_empty.e57", mf[:2], 0, e57_file(section([]), xml_section(mf[:2], 0)))

    # ok_zero_width: only constant fields, records but no packets.
    zf = [fld("columnIndex", "Integer", minimum=-4, maximum=-4)]
    add("ok_zero_width.e57", zf, 1000, e57_file(section([]), xml_section(zf, 1000)))

    # AC-2: scaled integers, scale 1e-4, raw values +-2^20 (and an offset field).
    sf = [fld("sphericalRange", "ScaledInteger", minimum=-(1 << 20), maximum=1 << 20, scale=1e-4, offset=0.0),
          fld("sphericalAzimuth", "ScaledInteger", minimum=-(1 << 20), maximum=1 << 20, scale=1e-4, offset=1000.5)]
    g = Lcg(57)
    raws = [-(1 << 20), 1 << 20, 0, 1, -1, 3, 12345, -(1 << 20) + 1, (1 << 20) - 1]
    while len(raws) < 200:
        raws.append(g.below((1 << 21) + 1) - (1 << 20))
    sb = bufs_of(sf, [raws, raws[::-1]])
    add("scaled.e57", sf, len(raws),
        e57_file(section([data_packet([split(b, [len(b) // 2])[0] for b in sb]),
                          data_packet([split(b, [len(b) // 2])[1] for b in sb])]),
                 xml_section(sf, len(raws))))

    # AC-3: packet 3's buffers run past its declared length.
    af = [fld("cartesianX", "Float"), fld("colorRed", "Integer", minimum=0, maximum=255)]
    acols = [[i * 0.25 for i in range(40)], [i * 5 for i in range(40)]]
    ab = bufs_of(af, acols)
    q = [split(b, [len(b) // 4, len(b) // 2, 3 * len(b) // 4]) for b in ab]
    short = data_packet([q[0][2], q[1][2]], len_override=8 + len(q[0][2]))
    add("short_packet.bin", af, 40,
        e57_file(section([data_packet([q[0][0], q[1][0]]), empty_packet(8), data_packet([q[0][1], q[1][1]]),
                          short, data_packet([q[0][3], q[1][3]])]), xml_section(af, 40)))

    # AC-4: record 9 of field 1 is 7, above the declared maximum 5 (3 bits).
    vf = [fld("cartesianX", "Float"), fld("rowIndex", "Integer", minimum=0, maximum=5)]
    vcols = [[float(i) for i in range(20)], [i % 6 for i in range(20)]]
    vb = bufs_of(vf, vcols)
    s1 = int.from_bytes(vb[1], "little") | (7 << (9 * 3))
    vb[1] = s1.to_bytes(len(vb[1]), "little")
    add("value_out_of_range.e57", vf, 20, e57_file(section([data_packet(vb)]), xml_section(vf, 20)))

    # ---- hostile sections, each one rule broken ----
    hb = bufs_of(af, acols)
    good = [data_packet([hb[0][:160], hb[1][:20]]), data_packet([hb[0][160:], hb[1][20:]])]
    hx = xml_section(af, 40)

    def hostile(name, sec_bytes, fields=af, records=40, xml=None, codecs=0, sec_phys=SECTION_PHYS):
        add(name, fields, records, e57_file(sec_bytes, hx if xml is None else xml), codecs, sec_phys)

    hostile("bad_section_id.e57", section(good, sec_id=2))
    hostile("bad_section_reserved.e57", section(good, reserved=b"\0\0\0\x01\0\0\0"))
    hostile("bad_section_length_small.e57", section(good, length=16))
    hostile("bad_section_length_past.e57", section(good, length=1 << 40))
    hostile("bad_data_offset.e57", section(good, data_phys=to_physical(HEADER_LEN + SEC_HDR + 4)))
    hostile("bad_index_offset.e57", section(good, index_phys=to_physical(HEADER_LEN + SEC_HDR)))
    hostile("bad_section_offset_checksum.e57", section(good), xml=xml_section(af, 40, file_offset=PAGE - 2),
            sec_phys=PAGE - 2)
    hostile("bad_section_offset_header.e57", section(good), xml=xml_section(af, 40, file_offset=8), sec_phys=8)
    far = to_physical(100 * PAYLOAD + 10)
    hostile("bad_section_header_past_file.e57", section(good), sec_phys=far, xml=xml_section(af, 40, file_offset=far))
    hostile("bad_packet_type.e57", section([good[0], bytes([3, 0]) + struct.pack("<H", 7) + bytes(4), good[1]]))
    hostile("bad_packet_flags.e57", section([good[0], data_packet([hb[0][160:], hb[1][20:]], flags=1)]))
    hostile("bad_empty_reserved.e57", section([empty_packet(8, reserved=1)] + good))
    hostile("bad_packet_unaligned.e57", section([good[0], bytes([2, 0]) + struct.pack("<H", 5) + bytes(2), good[1]]))
    hostile("bad_packet_past_end.e57", section([good[0], empty_packet(8)], length=SEC_HDR + len(good[0]) + 4))
    hostile("bad_packet_tail.e57", section(good + [bytes([2, 0])]))
    hostile("bad_packet_short.e57", section([bytes([1, 0]) + struct.pack("<H", 3)] + good))
    hostile("bad_bytestream_count.e57", section([data_packet([hb[0][:160], hb[1][:20]], count=3), good[1]]))
    hostile("bad_table_short.e57", section([bytes([1, 0, 7, 0, 2, 0, 0, 0])] + good))
    hostile("bad_packet_padding.e57",
            section([data_packet([hb[0][:160], hb[1][:22]], extra_pad=4), data_packet([hb[0][160:], hb[1][22:]])]))
    hostile("bad_packet_padding_nonzero.e57",
            section([data_packet([hb[0][:160], hb[1][:21]], pad_byte=9), data_packet([hb[0][160:], hb[1][21:]])]))
    hostile("bad_index_length.e57", section([good[0], index_packet([(0, 0)], count=2), good[1]]))
    hostile("bad_index_short.e57", section([good[0], bytes([0, 0, 7, 0]) + bytes(4), good[1]]))
    hostile("bad_index_reserved.e57", section([good[0], index_packet([(0, 0)], reserved=5), good[1]]))
    hostile("bad_index_flags.e57", section([good[0], index_packet([(0, 0)], flags=2), good[1]]))
    hostile("bad_bytestream_short.e57", section(good), xml=xml_section(af, 41), records=41)
    hostile("bad_bytestream_long.e57", section(good), xml=xml_section(af, 39), records=39)
    # field 1 (8-bit): one extra byte beyond 40 records -> its word is 8 bits -> long.
    hostile("bad_bytestream_long_int.e57",
            section([data_packet([hb[0], hb[1] + b"\0"])]))
    # 3-bit field, 20 records = 60 bits, packed to 64: set a padding bit.
    pf = [fld("rowIndex", "Integer", minimum=0, maximum=5)]
    pb = bufs_of(pf, [[i % 6 for i in range(20)]])
    pb0 = (int.from_bytes(pb[0], "little") | (1 << 62)).to_bytes(len(pb[0]), "little")
    hostile("bad_padding_not_zero.e57", section([data_packet([pb0[:3]]), data_packet([pb0[3:]])]),
            fields=pf, records=20, xml=xml_section(pf, 20))
    # Scaled value overflow: scale 1e308, raw up to 2^20.
    of = [fld("cartesianX", "ScaledInteger", minimum=0, maximum=1 << 20, scale=1e308, offset=0.0)]
    ob = bufs_of(of, [[0, 1, 2, 1 << 20]])
    hostile("bad_scaled_not_finite.e57", section([data_packet(ob)]), fields=of, records=4, xml=xml_section(of, 4))
    # Prototype errors.
    tf = [fld("cartesianX", "Float"), fld("label", "String")]
    hostile("bad_string_field.e57", section(good), fields=tf, xml=xml_section(tf, 40))
    hostile("bad_codecs.e57", section(good), xml=xml_section(af, 40, codecs_child=True), codecs=1)
    wide = [fld(f"f{i}", "Float") for i in range(114)]
    hostile("bad_budget.e57", section([]), fields=wide, records=0, xml=xml_section(wide, 0))
    under = [fld(f"f{i}", "Float") for i in range(113)]
    hostile("ok_budget_113_fields.e57", section([]), fields=under, records=0, xml=xml_section(under, 0))

    lines = ["# Expected outcome of opening the first scan's points with CvecReader::open_scan (default",
             "# options) and draining every batch, per fixture. Written by make_fixtures.py; do not edit."]
    for name, fields, recs, codecs, sec_phys in sorted(cases):
        out = decode(files[name], fields, sec_phys, recs, codecs)
        lines.append(outcome_line(name, out))
        if out[0] == "ok" and recs > 0:
            stem = name.rsplit(".", 1)[0]
            files[stem + ".expected"] = ("\n".join(out[1]) + "\n").encode("ascii")
    files["cases.txt"] = ("\n".join(lines) + "\n").encode("ascii")
    files["scaled_cases.txt"] = scaled_cases()
    return files


def scaled_cases() -> bytes:
    """scale offset raw -> value bits (hex) or none."""
    p = lambda k: math.ldexp(1.0, k)
    rows = [
        (1e-4, 0.0, 1 << 20), (1e-4, 0.0, -(1 << 20)), (1e-4, 0.0, 0), (1e-4, 0.0, 1), (1e-4, 0.0, -1),
        (1e-4, 1000.5, 12345), (0.1, -0.3, 3), (1.0, 0.0, I64_MAX), (1.0, 0.0, I64_MIN), (-1.0, 0.0, I64_MIN),
        (1.0, -5.0, 5), (-0.0, -0.0, 5), (-0.0, -0.0, -5), (0.0, -0.0, 5), (-0.0, 0.0, 5), (2.0, -0.0, 0),
        (-2.0, -0.0, 0), (1.0, -0.0, 0), (p(-53), 1.0, 1), (p(-53), 1.0, 3), (p(-53), 1.0 + p(-52), 1),
        (p(-200), 1.0, 1), (-p(-200), 1.0, 1), (1.0, 1e-300, (1 << 62) + (1 << 9)), (1.0, -1e-300, (1 << 62) + (1 << 9)),
        (1.0, 0.0, (1 << 62) + (1 << 9)), (1.0, 0.0, (1 << 62) + (1 << 9) + 1), (1e300, 0.0, I64_MAX),
        (1e300, -1e308, I64_MIN), (5e-324, 0.0, 3), (5e-324, 0.0, -7), (p(-1080), 0.0, 32), (p(-1080), 0.0, 33),
        (p(-1080), 0.0, -32), (p(-1080), 5e-324, -32), (5e-324, 1e-320, -2000), (1e-300, 1e300, 1),
        (1e300, 1e-300, 1), (p(1023), p(1023), 1), (p(1023), -p(1023), 1), (p(970), 0.0, I64_MAX),
        (1.7976931348623157e308, 0.0, 1), (1.7976931348623157e308, 0.0, -1), (1.7976931348623157e308, 0.0, 2),
        (math.inf, 0.0, 1), (1.0, math.nan, 1), (p(-1074), p(-1022), -1), (3.0, p(60), -(1 << 59)),
        (p(-60), 1.0, I64_MAX), (p(-60), -1.0, I64_MIN),
    ]
    g = Lcg(31)
    while len(rows) < 400:
        e1 = g.below(140) - 70
        e2 = e1 + g.below(140) - 70 if g.below(4) else g.below(2000) - 1000
        s = math.ldexp((g.next() | 1) / float(1 << 53) + 0.5, e1) * (-1.0 if g.below(2) else 1.0)
        o = math.ldexp((g.next()) / float(1 << 53) + 0.5, e2) * (-1.0 if g.below(2) else 1.0)
        k = g.below(64)
        raw = (g.next() << 11 | g.below(1 << 11)) >> (63 - k) if k else 0
        raw = max(I64_MIN, min(I64_MAX, -raw if g.below(2) else raw))
        rows.append((s, o, raw))
    out = ["# scale_bits offset_bits raw expected_bits|none for scaled_value (one rounding), from",
           "# make_fixtures.py using fractions.Fraction; do not edit."]
    for s, o, r in rows:
        v = scaled_value(s, o, r)
        out.append(f"{f64_bits(s):016x} {f64_bits(o):016x} {r} {'none' if v is None else format(f64_bits(v), '016x')}")
    return ("\n".join(out) + "\n").encode("ascii")


def main():
    check = "--check" in sys.argv[1:]
    stale = []
    for name, data in sorted(generate().items()):
        target = HERE / name
        if check:
            if not target.exists() or target.read_bytes() != data:
                stale.append(name)
        else:
            target.write_bytes(data)
    if check and stale:
        print("stale fixtures: " + ", ".join(stale))
        return 1
    if not check:
        print("fixtures written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
