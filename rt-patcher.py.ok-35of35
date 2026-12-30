#!/usr/bin/env python3
"""RT Patcher — faz binários x86-64 compilados para ISA alta (v2/v3/v4)
rodarem numa CPU mais simples, SEM QEMU.

Contexto: binários como o `rt-v13` (RT Lab) compilados com
-march=x86-64-v3 trazem na nota ELF `.note.gnu.property` a exigência
"x86 ISA needed: x86-64-v2, x86-64-v3". Num CPU tipo Pentium E5300
(que só tem o nível baseline, com SSSE3), o glibc recusa o binário com
"CPU ISA level is lower than required" antes do programa começar.

Este patcher:
  1. lê a nota e o nível de ISA exigido pelo binário;
  2. detecta o nível da CPU atual a partir de /proc/cpuinfo;
  3. escaneia o código (via objdump) procurando instruções que a CPU
     realmente não tem (AVX/AVX-512/SSE4.1/POPCNT/BMI/FMA/...);
  4. TRADUZ para o equivalente legado (SSE/SSE2) as instruções VEX
     (AVX) de 128 bits que têm tradução fiel no mesmo espaço — ex.:
     vmovsd→movsd, vaddps→addps, vpxor→pxor, vzeroupper→nop —
     preenchendo o restante com NOPs;
  5. se o código estiver limpo (ou traduzido), baixa a exigência da
     nota para o nível da CPU e grava uma cópia `<nome>-cpu`
     (original intacto, candidato verificado antes de gravar);
  6. se restarem instruções sem tradução segura, RECUSA patchear
     (seria um SIGILL na certa) e sugere recompilar com
     -march=x86-64.

Uso CLI:
  rt-patcher arquivo                 analisa e cria arquivo-cpu
  rt-patcher --dry-run arquivo       só analisa, não escreve nada
  rt-patcher -o saida arquivo        nome de saída específico
  rt-patcher --inplace arquivo       patcheia no lugar (backup .bak)
  rt-patcher --no-translate arquivo  não traduz instruções, só a nota
  rt-patcher --no-scan arquivo       pula o scan (e a tradução)
  rt-patcher --force arquivo         aplica o que der, mesmo com resto
  rt-patcher --gui [arquivo]         abre a janela (GTK4)

Código de saída: 0 = ok/compatível/patcheado, 2 = bloqueado por
instruções incompatíveis, 1 = outro erro.
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

__version__ = "2.0.0"

GNU_PROPERTY_X86_ISA_1_NEEDED = 0xC0008002
EM_X86_64 = 62

LEVEL_NAMES = {
    0: "abaixo de x86-64 baseline",
    1: "x86-64 baseline (v1)",
    2: "x86-64-v2",
    3: "x86-64-v3",
    4: "x86-64-v4",
}

# ---------- nível de ISA da CPU ----------

_LEVEL_FLAGS = {
    1: {"cmov", "cx8", "fpu", "fxsr", "mmx", "sse", "sse2"},
    2: {"cx16", "lahf_lm", "popcnt", "pni", "ssse3", "sse4_1", "sse4_2"},
    3: {"avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "lzcnt", "movbe"},
    4: {"avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl"},
}


def cpu_flags() -> set[str]:
    try:
        text = Path("/proc/cpuinfo").read_text(errors="ignore")
    except OSError:
        return set()
    for line in text.splitlines():
        if line.startswith("flags"):
            return set(line.split(":", 1)[1].split())
    return set()


def host_isa_level(flags: set[str] | None = None) -> int:
    flags = cpu_flags() if flags is None else flags
    level = 0
    for lvl in (1, 2, 3, 4):
        need = set(_LEVEL_FLAGS[lvl])
        if lvl == 3:
            if not ({"osxsave", "xsave"} & flags):
                break
        if need <= flags:
            level = lvl
        else:
            break
    return level


def mask_to_level(mask: int) -> int:
    lvl = 0
    for i in range(4):
        if mask & (1 << i):
            lvl = i + 1
    return lvl


def level_to_mask(level: int) -> int:
    return (1 << max(0, level)) - 1 if level > 0 else 0


# ---------- leitura da nota ELF ----------


class PatcherError(Exception):
    pass


class RefusedError(PatcherError):
    def __init__(self, message: str, unsupported: list[str] | None = None):
        super().__init__(message)
        self.unsupported = unsupported or []


def _align(value: int, alignment: int) -> int:
    return (value + alignment - 1) & ~(alignment - 1)


def _parse_notes(data: bytes, start: int, end: int, props: list[dict]) -> None:
    pos = start
    while pos + 12 <= end:
        namesz, descsz, ntype = struct.unpack_from("<III", data, pos)
        desc_start = pos + 12 + _align(namesz, 4)
        desc_end = desc_start + descsz
        if desc_end > end or namesz == 0:
            break
        name = data[pos + 12 : pos + 12 + namesz].rstrip(b"\x00")
        if ntype == 5 and name == b"GNU":  # NT_GNU_PROPERTY_TYPE_0
            p = desc_start
            while p + 8 <= desc_end:
                pr_type, pr_datasz = struct.unpack_from("<II", data, p)
                data_off = p + 8
                value = None
                if pr_datasz >= 4 and data_off + 4 <= len(data):
                    (value,) = struct.unpack_from("<I", data, data_off)
                props.append(
                    {"type": pr_type, "datasz": pr_datasz,
                     "data_offset": data_off, "value": value}
                )
                p = data_off + _align(pr_datasz, 8)
        pos = desc_start + _align(descsz, 8)


def parse_elf(path: str | Path) -> dict:
    p = Path(path)
    if not p.is_file():
        raise PatcherError(f"arquivo não encontrado: {p}")
    data = p.read_bytes()
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise PatcherError(f"não é um binário ELF: {p}")
    if data[4] != 2:
        raise PatcherError(f"apenas ELF 64 bits é suportado (classe={data[4]}): {p}")
    if data[5] != 1:
        raise PatcherError(f"apenas ELF little-endian é suportado: {p}")
    e_type, machine = struct.unpack_from("<HH", data, 16)
    if machine != EM_X86_64:
        raise PatcherError(
            f"arquitetura não é x86-64 (e_machine={machine}); nada a patchear: {p}"
        )
    e_phoff, e_shoff = struct.unpack_from("<QQ", data, 32)
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 58)

    segments: list[dict] = []
    if e_phoff and e_phnum and e_phentsize >= 56:
        for i in range(e_phnum):
            off = e_phoff + i * e_phentsize
            if off + 56 > len(data):
                break
            p_type, p_flags, p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_align = \
                struct.unpack_from("<IIQQQQQQ", data, off)
            segments.append(
                {"index": i, "type": p_type, "flags": p_flags, "offset": p_offset,
                 "vaddr": p_vaddr, "paddr": p_paddr, "filesz": p_filesz,
                 "memsz": p_memsz, "align": p_align}
            )

    props: list[dict] = []
    sections: list[dict] = []
    note_sections: list[tuple[int, int]] = []

    def section_header(i: int) -> tuple[int, int, int]:
        off = e_shoff + i * e_shentsize
        _name, s_type, _flags, _addr, s_off, s_size = struct.unpack_from(
            "<IIQQQQ", data, off
        )
        return s_off, s_size, (s_type, _addr, _flags)

    if e_shoff and e_shnum and e_shstrndx < e_shnum:
        try:
            str_off, str_size, _ = section_header(e_shstrndx)
            strtab = data[str_off : str_off + str_size]
            for i in range(e_shnum):
                (s_name,) = struct.unpack_from("<I", data, e_shoff + i * e_shentsize)
                end = strtab.find(b"\x00", s_name)
                sname = strtab[s_name:end].decode(errors="ignore") if end >= 0 else ""
                s_off, s_size, (s_type, s_addr, s_flags) = section_header(i)
                sections.append(
                    {"name": sname, "type": s_type, "addr": s_addr,
                     "offset": s_off, "size": s_size, "flags": s_flags}
                )
                if sname == ".note.gnu.property":
                    note_sections.append((s_off, s_off + s_size))
        except (struct.error, IndexError):
            sections, note_sections = [], []
    if note_sections:
        for s, e in note_sections:
            _parse_notes(data, s, e, props)
    elif e_phoff and e_phnum:  # fallback: segmentos PT_NOTE
        for i in range(e_phnum):
            off = e_phoff + i * e_phentsize
            p_type = struct.unpack_from("<I", data, off)[0]
            p_offset = struct.unpack_from("<Q", data, off + 8)[0]
            p_filesz = struct.unpack_from("<Q", data, off + 32)[0]
            if p_type == 4:  # PT_NOTE
                _parse_notes(data, p_offset, p_offset + p_filesz, props)

    isa_needed = None
    for prop in props:
        if prop["type"] == GNU_PROPERTY_X86_ISA_1_NEEDED and prop["value"] is not None:
            isa_needed = prop
            break
    return {
        "path": str(p),
        "e_type": e_type,
        "machine": machine,
        "props": props,
        "sections": sections,
        "segments": segments,
        "e_phoff": e_phoff,
        "e_phentsize": e_phentsize or 56,
        "isa_needed": isa_needed,
        "isa_needed_mask": isa_needed["value"] if isa_needed else None,
        "isa_needed_level": mask_to_level(isa_needed["value"]) if isa_needed else None,
    }


def _vaddr_to_offset(sections: list[dict], addr: int) -> int | None:
    for s in sections:
        # SHF_EXECINSTR = 0x4; só interessa seção executável com endereço
        if s["addr"] and (s["flags"] & 0x4) and s["addr"] <= addr < s["addr"] + s["size"]:
            return s["offset"] + (addr - s["addr"])
    return None


# ---------- scan de instruções (objdump) ----------

_V2_MNEMONICS = {
    "popcnt", "crc32", "pcmpeqq", "packusdw", "pmuldq", "ptest",
    "pmovsxbw", "pmovsxbd", "pmovsxbq", "pmovsxwd", "pmovsxwq", "pmovsxdq",
    "pmovzxbw", "pmovzxbd", "pmovzxbq", "pmovzxwd", "pmovzxwq", "pmovzxdq",
    "pinsrb", "pinsrd", "pinsrq", "pextrb", "pextrd", "pextrq",
    "extractps", "insertps", "roundps", "roundpd", "roundss", "roundsd",
    "blendps", "blendpd", "blendvps", "blendvpd", "pblendw", "pblendvb",
    "dpps", "dppd", "mpsadbw", "phminposuw", "pcmpestri", "pcmpestrm",
    "pcmpistri", "pcmpistrm", "pcmpgtq", "movntdqa",
}
_V3_MNEMONICS = {
    "lzcnt", "movbe", "tzcnt", "bextr", "blsi", "blsr", "blsmsk",
    "bzhi", "mulx", "pdep", "pext", "rorx", "sarx", "shlx", "shrx", "andn",
    "vcvtph2ps", "vcvtps2ph",
}
_EXTRA_ABOVE_BASELINE = {
    "aesenc", "aesdec", "aesenclast", "aesdeclast", "aesimc", "aeskeygenassist",
    "pclmulqdq", "vpclmulqdq", "adcx", "adox", "rdpid", "rdrand", "rdseed",
    "sha1rnds4", "sha1nexte", "sha1msg1", "sha1msg2", "sha256rnds2",
    "sha256msg1", "sha256msg2",
}
_AVX_PREFIXES = (
    "vmov", "vadd", "vsub", "vmul", "vdiv", "vsqrt", "vcvt", "vperm",
    "vinsert", "vextract", "vbroadcast", "vshuffle", "vblend", "vround",
    "vdpps", "vdppd", "vmpsadbw", "vptest", "vpmovsx", "vpmovzx",
    "vpinsr", "vpextr", "vexpand", "vcompress", "vgather", "vfmadd",
    "vfmsub", "vfnmadd", "vfnmsub", "vrcp", "vrsq", "vxor",
    "vand", "vor", "vpcmpeq", "vpackus", "vpmuldq", "vpermil", "vpblend",
    "vzeroall", "vzeroupper",
)
_INSN_RE = re.compile(r"^\s*([0-9a-f]+):\s+(\S+)\s*(.*?)\s*$")
_VEX_EXEMPT = {"verr", "verw", "vmcall", "vmlaunch", "vmresume",
               "vmxoff", "vmxon", "vmmcall"}


def _required_level(mnemonic: str, operands: str) -> int:
    if "%zmm" in operands or re.search(r"%k\d", operands):
        return 4
    if mnemonic in _V3_MNEMONICS:
        return 3
    if mnemonic.startswith(_AVX_PREFIXES) or "%ymm" in operands:
        return 3
    if mnemonic in _V2_MNEMONICS or mnemonic in _EXTRA_ABOVE_BASELINE:
        return 2
    if mnemonic.startswith("v") and mnemonic not in _VEX_EXEMPT:
        return 3  # qualquer outra instrução VEX/EVEX é AVX+
    return 1


def _objdump_insns(path: str | Path) -> list[dict] | None:
    objdump = shutil.which("objdump")
    if not objdump:
        return None
    try:
        proc = subprocess.run(
            [objdump, "-d", "--no-show-raw-insn", str(path)],
            capture_output=True, text=True, timeout=180,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    insns = []
    for line in proc.stdout.splitlines():
        m = _INSN_RE.match(line)
        if m:
            insns.append(
                {"addr": int(m.group(1), 16), "mnemonic": m.group(2),
                 "operands": m.group(3), "text": line.strip()}
            )
    return insns


def scan_instructions(path: str | Path, host_level: int) -> dict:
    insns = _objdump_insns(path)
    if insns is None:
        return {"scanned": False, "unsupported": {}, "total": 0,
                "reason": "objdump não encontrado ou falhou"}
    unsupported: dict[str, list] = {}
    for insn in insns:
        need = _required_level(insn["mnemonic"], insn["operands"])
        if need > host_level:
            entry = unsupported.setdefault(insn["mnemonic"], [need, 0, insn["text"]])
            entry[1] += 1
    return {"scanned": True, "unsupported": unsupported,
            "total": len(insns), "reason": ""}


# ---------- tradução VEX (AVX) -> legado (SSE) ----------

_INT_SSE2_OPCODES = {
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A,
    0x6B, 0x6C, 0x6D, 0x74, 0x75, 0x76, 0x7C, 0x7D, 0xD1, 0xD2, 0xD3,
    0xD4, 0xD5, 0xD8, 0xD9, 0xDA, 0xDB, 0xDC, 0xDD, 0xDE, 0xDF, 0xE1,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE8, 0xE9, 0xEA, 0xEB, 0xEC, 0xED, 0xEE,
    0xEF, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF8, 0xF9, 0xFA, 0xFB,
    0xFC, 0xFD, 0xFE,
}
_0F38_TWO = {
    0x1C, 0x1D, 0x1E, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x2A,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35,
}
_0F38_THREE = {0x00, 0x08, 0x09, 0x0A, 0x28, 0x29, 0x2B, 0x37}
_IMM8_MAP1 = {0x70, 0x71, 0x72, 0x73, 0xC2, 0xC6}


def _vex_kind(map_id: int, opcode: int, pp: int) -> str | None:
    """'two' = vvvv não usado; 'three' = dest precisa ser igual ao src1
    (vvvv); 'mov_scalar' = vmovss/sd (two se vvvv não usado, senão three)."""
    if map_id == 1:
        if opcode in (0x10, 0x11):
            if pp in (0, 1):
                return "two"
            return "mov_scalar" if opcode == 0x10 else "two"
        if opcode in (0x28, 0x29) and pp in (0, 1):
            return "two"
        if opcode in (0x6F, 0x7F) and pp in (1, 2):
            return "two"
        if opcode == 0x6E and pp == 1:
            return "two"
        if opcode == 0x7E and pp in (0, 1, 2):
            return "two"  # movd/movq GPR<->xmm: encoding legado idêntico
        if opcode == 0x12 and pp in (2, 3):
            return "two"
        if opcode in (0x14, 0x15, 0x16) and pp in (0, 1):
            return "three"
        if opcode == 0x2A and pp in (2, 3):
            return "unary_scalar"
        if opcode in (0x2C, 0x2D) and pp in (2, 3):
            return "two"
        if opcode in (0x2E, 0x2F) and pp in (0, 1):
            return "two"
        if opcode == 0x50 and pp in (0, 1):
            return "two"
        if opcode in (0x51, 0x52, 0x53):
            return "two" if pp in (0, 1) else "unary_scalar"
        if opcode in (0x54, 0x55, 0x56, 0x57) and pp in (0, 1):
            return "three"
        if opcode in (0x58, 0x59, 0x5C, 0x5D, 0x5E, 0x5F):
            return "three"
        if opcode == 0x5A:
            return "two" if pp in (0, 1) else "unary_scalar"
        if opcode == 0x5B and pp in (0, 1, 2):
            return "two"
        if opcode == 0xC2:
            return "three"
        if opcode == 0xC6 and pp in (0, 1):
            return "three"
        if opcode == 0xE6 and pp in (1, 2, 3):
            return "two"
        if opcode == 0x70 and pp in (1, 2, 3):
            return "two"
        if opcode in (0x71, 0x72, 0x73) and pp == 1:
            return "two"
        if pp == 1 and opcode in _INT_SSE2_OPCODES:
            return "three"
    elif map_id == 2:
        if pp != 1:
            return None
        if opcode in _0F38_TWO:
            return "two"
        if opcode in _0F38_THREE:
            return "three"
    elif map_id == 3:
        if opcode in (0x08, 0x09, 0x0A, 0x0B, 0x0C) and pp in (0, 1):
            return "two" if opcode <= 0x0B else "three"
        if opcode in (0x0D, 0x0E, 0x0F, 0x40, 0x41, 0x42) and pp == 1:
            return "three"
        if opcode in (0x20, 0x22) and pp == 1:
            return "three"
        if opcode == 0x21 and pp == 0:
            return "three"
    return None


def _modrm_length(data: bytes, pos: int) -> tuple[int, int, int, int]:
    """(comprimento total a partir do ModRM, mod, reg, rm)"""
    modrm = data[pos]
    mod, reg, rm = (modrm >> 6) & 3, (modrm >> 3) & 7, modrm & 7
    length = 1
    sib = None
    if mod != 3 and rm == 4:
        sib = data[pos + 1]
        length += 1
    base_low = (sib & 7) if sib is not None else rm
    if mod == 0 and base_low == 5:
        length += 4
    elif mod == 1:
        length += 1
    elif mod == 2:
        length += 4
    return length, mod, reg, rm


def _decode_vex(data: bytes, off: int, mnemonic: str):
    """Decodifica UMA instrução VEX em `off`.

    Retorna (plano, motivo): plano tem os bytes legados (sem padding)
    quando traduzível; motivo explica quando não é.
    """
    # vzeroupper: C5 F8 77 — zera só bits 255:128, que não existem aqui.
    if data[off:off + 3] == b"\xc5\xf8\x77":
        return ({"legacy_bytes": b"", "legacy_mnemonic": "nop",
                 "orig_len": 3, "approximate": False, "kind": "vzeroupper"}, None)

    b0 = data[off]
    if b0 == 0xC5:  # VEX 2 bytes: mapa 0F implícito
        if off + 2 > len(data):
            return None, "VEX truncado"
        b1 = data[off + 1]
        rex_r = 1 - ((b1 >> 7) & 1)
        rex_x = rex_b = rex_w = 0
        vvvv_field = (b1 >> 3) & 0xF
        vec_len = (b1 >> 2) & 1
        pp = b1 & 3
        map_id = 1
        vex_len = 2
    elif b0 == 0xC4:  # VEX 3 bytes
        if off + 3 > len(data):
            return None, "VEX truncado"
        b1, b2 = data[off + 1], data[off + 2]
        rex_r = 1 - ((b1 >> 7) & 1)
        rex_x = 1 - ((b1 >> 6) & 1)
        rex_b = 1 - ((b1 >> 5) & 1)
        map_id = b1 & 0x1F
        rex_w = (b2 >> 7) & 1
        vvvv_field = (b2 >> 3) & 0xF
        vec_len = (b2 >> 2) & 1
        pp = b2 & 3
        vex_len = 3
    else:
        return None, "não é VEX"

    if vec_len:
        return None, "vetorial 256 bits (ymm) não tem equivalente legado"
    if map_id not in (1, 2, 3):
        return None, f"mapa VEX {map_id} não suportado"

    opcode_pos = off + vex_len
    opcode = data[opcode_pos]
    kind = _vex_kind(map_id, opcode, pp)
    if kind is None:
        return None, f"opcode {map_id:#x}/{opcode:#x} fora da lista de tradução"

    modrm_pos = opcode_pos + 1
    if modrm_pos >= len(data):
        return None, "ModRM truncado"
    modrm_len, mod, reg_field, rm_field = _modrm_length(data, modrm_pos)
    imm_len = 1 if (map_id == 3 or (map_id == 1 and opcode in _IMM8_MAP1)) else 0
    orig_len = vex_len + 1 + modrm_len + imm_len
    if off + orig_len > len(data):
        return None, "instrução truncada"

    src1 = (~vvvv_field) & 0xF
    dest = reg_field | (rex_r << 3)
    approximate = False
    if kind == "mov_scalar":
        if vvvv_field == 0xF:
            kind = "two"
        else:
            # vmovss/sd de 3 operandos: os bits baixos vêm só do src2;
            # o legado zera os altos em vez de mesclar o src1 (aproximado,
            # exato para uso escalar — o caso normal do código compilado).
            kind = "unary_scalar"
            approximate = True
    elif kind == "unary_scalar":
        # Conversões/ raiz escalar: resultado baixo depende só do src2;
        # o src1 só mescla bits altos, que o legado zera (aproximado).
        approximate = True
    elif kind == "two":
        if vvvv_field != 0xF:
            return None, f"{mnemonic}: forma de 3 operandos não suportada aqui"
        if opcode == 0x50 and mod != 3:
            return None, "movmsk só com registrador"
    elif kind == "three":
        if src1 != dest:
            return None, f"{mnemonic}: destino ≠ src1 (precisaria de mov extra)"
        if pp in (2, 3) and map_id == 1:
            approx_ops = {0x2A, 0x51, 0x52, 0x53, 0x58, 0x59, 0x5A, 0x5C,
                          0x5D, 0x5E, 0x5F, 0xC2}
            approximate = opcode in approx_ops

    prefix: list[int] = []
    if pp == 1:
        prefix.append(0x66)
    elif pp == 2:
        prefix.append(0xF3)
    elif pp == 3:
        prefix.append(0xF2)
    if rex_w or rex_r or rex_x or rex_b:
        prefix.append(0x40 | (rex_w << 3) | (rex_r << 2) | (rex_x << 1) | rex_b)
    escape = {1: [0x0F], 2: [0x0F, 0x38], 3: [0x0F, 0x3A]}[map_id]
    legacy = bytes(prefix + escape) + data[opcode_pos: opcode_pos + 1 + modrm_len + imm_len]
    if len(legacy) > orig_len:
        # vmovdqa reg,reg de 4B com registrador estendido: movaps (sem o
        # prefixo 66) copia os mesmos 128 bits e cabe no espaço.
        if mod == 3 and map_id == 1 and opcode in (0x6F, 0x7F) and pp == 1:
            alt_prefix = ([0x40 | (rex_w << 3) | (rex_r << 2) | (rex_x << 1) | rex_b]
                          if (rex_w or rex_r or rex_x or rex_b) else [])
            alt_opcode = 0x28 if opcode == 0x6F else 0x29
            alt = bytes(alt_prefix + [0x0F, alt_opcode]) + \
                data[opcode_pos + 1: opcode_pos + 1 + modrm_len + imm_len]
            if len(alt) <= orig_len:
                return ({"legacy_bytes": alt, "legacy_mnemonic": "movaps",
                         "orig_len": orig_len, "approximate": False,
                         "kind": "movaps_subst",
                         "legacy_disp_off": None, "legacy_rip_target_off": None}, None)
        return None, (f"{mnemonic}: forma legada ({len(legacy)}B) não cabe "
                      f"no espaço original ({orig_len}B)")
    legacy_mnemonic = mnemonic[1:] if mnemonic.startswith("v") else mnemonic
    disp_off = None
    rip_target_off = None
    if mod == 0 and rm_field == 5:
        disp_off = len(prefix) + len(escape) + 2
        (disp32,) = struct.unpack_from("<i", data, modrm_pos + 1)
        rip_target_off = off + orig_len + disp32
    return ({"legacy_bytes": legacy, "legacy_mnemonic": legacy_mnemonic,
             "orig_len": orig_len, "approximate": approximate, "kind": kind,
             "legacy_disp_off": disp_off,
             "legacy_rip_target_off": rip_target_off}, None)


def plan_translations(path: str | Path, host_level: int, elf: dict) -> dict:
    insns = _objdump_insns(path)
    if insns is None:
        return {"scanned": False, "eligible": [], "untranslatable": [], "cave": None}
    data = Path(path).read_bytes()
    sections = elf.get("sections") or []
    offsets = [_vaddr_to_offset(sections, i["addr"]) for i in insns]

    def expected_len(idx: int):
        if idx + 1 < len(insns) and offsets[idx] is not None and offsets[idx + 1] is not None:
            diff = offsets[idx + 1] - offsets[idx]
            if 0 < diff <= 15:
                return diff
        return None

    targets: set[int] = set()
    for insn in insns:
        mn = insn["mnemonic"]
        if mn.startswith("j") or mn in ("call", "loop", "loope", "loopne", "jecxz", "jrcxz"):
            m = re.match(r"^\s*([0-9a-f]+)\b", insn["operands"])
            if m:
                targets.add(int(m.group(1), 16))

    # primeira passada: o que precisa de tradução e o que já cabe no lugar
    required: list[dict] = []
    needs_tramp = False
    for idx, insn in enumerate(insns):
        if _required_level(insn["mnemonic"], insn["operands"]) <= host_level:
            continue
        off = offsets[idx]
        if off is None:
            required.append({"idx": idx, "insn": insn, "off": None, "expected": None,
                             "batch1": None, "reason": "endereço fora das seções ELF"})
            needs_tramp = True
            continue
        exp = expected_len(idx)
        bp, reason = _decode_vex(data, off, insn["mnemonic"])
        if bp is not None and exp is not None and bp["orig_len"] != exp:
            bp, reason = None, "decodificação não bate com o objdump"
        if bp is not None and not _host_has("sse4_1"):
            dec_tmp, _ = _decode_vex_full(data, off, insn["mnemonic"], insn["addr"])
            if dec_tmp is not None and dec_tmp.get("special") is None \
                    and _is_sse41_only(dec_tmp, insn["mnemonic"]):
                bp, reason = None, f"{insn['mnemonic']} é SSE4.1 (CPU sem SSE4.1)"
        if bp is None:
            needs_tramp = True
        required.append({"idx": idx, "insn": insn, "off": off, "expected": exp,
                         "batch1": bp, "reason": reason})

    def same_slot(req: dict) -> dict:
        bp = req["batch1"]
        new_bytes = bp["legacy_bytes"] + b"\x90" * (bp["orig_len"] - len(bp["legacy_bytes"]))
        return {
            "offset": req["off"], "addr": req["insn"]["addr"],
            "mnemonic": req["insn"]["mnemonic"],
            "legacy_mnemonic": bp["legacy_mnemonic"],
            "orig_len": bp["orig_len"], "bytes": new_bytes,
            "approximate": bp["approximate"], "kind": bp["kind"],
        }

    if not needs_tramp:
        return {"scanned": True,
                "eligible": [same_slot(r) for r in required],
                "untranslatable": [], "cave": None}

    layout, layout_reason = _compute_layout(elf, data)
    if layout is None:
        eligible = [same_slot(r) for r in required if r["batch1"] is not None]
        untrans = [
            {**r["insn"], "reason": f"{r['reason'] or 'sem tradução'}; trampolim indisponível: {layout_reason}"}
            for r in required if r["batch1"] is None
        ]
        return {"scanned": True, "eligible": eligible,
                "untranslatable": untrans, "cave": None}

    # modo trampolim: todas as traduções viram sequência na cave, com
    # manutenção das sombras dos 128 bits altos de cada registrador ymm.
    b = _CaveBuilder(layout["va"], layout["shadow_va"])
    eligible: list[dict] = []
    untranslatable: list[dict] = []
    consumed: set[int] = set()
    for req in required:
        idx, insn, off = req["idx"], req["insn"], req["off"]
        if idx in consumed:
            continue
        mnemonic = insn["mnemonic"]
        if off is None:
            untranslatable.append({**insn, "reason": req["reason"]})
            continue
        dec, dec_reason = _decode_vex_full(data, off, mnemonic, insn["addr"])
        if dec is None:
            untranslatable.append({**insn, "reason": dec_reason or "sem tradução"})
            continue
        if dec.get("special") == "vzeroupper":
            eligible.append({
                "offset": off, "addr": insn["addr"], "mnemonic": mnemonic,
                "legacy_mnemonic": "nop", "orig_len": 3, "bytes": b"\x90\x90\x90",
                "approximate": True, "kind": "vzeroupper",
            })
            continue
        cat = _tramp_category(dec, mnemonic)
        if cat is None:
            untranslatable.append({**insn, "reason":
                                   f"{mnemonic}: sem template de tradução "
                                   f"(mapa {dec['map']:#x} opcode {dec['opcode']:#x})"})
            continue
        snapshot = len(b.code)
        try:
            approx, desc = _TEMPLATES[cat](b, dec, mnemonic)
        except _TrampFail as exc:
            del b.code[snapshot:]
            untranslatable.append({**insn, "reason": str(exc)})
            continue
        tramp_va = b.base + snapshot
        site_len = dec["orig_len"]
        steal_idx = None
        if site_len < 5:
            bp, _r = _decode_vex(data, off, mnemonic)
            if bp is not None and bp.get("kind") == "movaps_subst":
                del b.code[snapshot:]
                new_bytes = bp["legacy_bytes"] + b"\x90" * (bp["orig_len"] - len(bp["legacy_bytes"]))
                eligible.append({
                    "offset": off, "addr": insn["addr"], "mnemonic": mnemonic,
                    "legacy_mnemonic": "movaps", "orig_len": bp["orig_len"],
                    "bytes": new_bytes, "approximate": True, "kind": "movaps_subst",
                })
                continue
            ok = False
            nxt_len = None
            if idx + 1 < len(insns) and (idx + 1) not in consumed:
                nins = insns[idx + 1]
                noff = offsets[idx + 1]
                nxt_len = expected_len(idx + 1)
                nmn = nins["mnemonic"]
                if (noff is not None and noff == off + dec["orig_len"] and nxt_len is not None
                        and nins["addr"] not in targets
                        and not (nmn.startswith("j") or nmn in
                                 ("call", "ret", "loop", "loope", "loopne", "syscall",
                                  "sysenter", "int", "int3", "iretq", "leave"))):
                    try:
                        _emit_copy_next(b, data, sections, noff, nxt_len, nmn)
                        ok = True
                    except _TrampFail:
                        ok = False
            if not ok:
                del b.code[snapshot:]
                untranslatable.append({**insn, "reason":
                                       f"{mnemonic}: instrução de {dec['orig_len']}B — "
                                       "jmp para o trampolim não cabe e o roubo da "
                                       "instrução seguinte falhou"})
                continue
            steal_idx = idx + 1
            site_len = dec["orig_len"] + nxt_len
        b.emit_jmp(insn["addr"] + site_len)
        site_bytes = b"\xe9" + struct.pack("<i", tramp_va - (insn["addr"] + 5)) \
            + b"\x90" * (site_len - 5)
        eligible.append({
            "offset": off, "addr": insn["addr"], "mnemonic": mnemonic,
            "legacy_mnemonic": desc, "orig_len": site_len, "bytes": site_bytes,
            "approximate": approx, "kind": "tramp_" + cat, "tramp_va": tramp_va,
        })
        if steal_idx is not None:
            consumed.add(steal_idx)

    cave = dict(layout)
    cave["bytes"] = bytes(b.code)
    return {"scanned": True, "eligible": eligible,
            "untranslatable": untranslatable, "cave": cave}


# ---------- trampolins: cave RX + sombras dos bits altos (ymm) ----------

class _TrampFail(Exception):
    pass


_SIGNMASK_PS = struct.pack("<4I", 0x80000000, 0x80000000, 0x80000000, 0x80000000)
_SIGNMASK_PD = struct.pack("<2Q", 0x8000000000000000, 0x8000000000000000)
_ALTMASK_PS = struct.pack("<4I", 0, 0x80000000, 0, 0x80000000)
_ALTMASK_PD = struct.pack("<2Q", 0, 0x8000000000000000)
_CONSTS = _SIGNMASK_PS + _SIGNMASK_PD + _ALTMASK_PS + _ALTMASK_PD  # 64 bytes
_SHADOW_SIZE = 352  # 16 registradores × 16B + temp/scratch


def _align_up(v: int, a: int) -> int:
    return (v + a - 1) & ~(a - 1)


def _compute_layout(elf: dict, data: bytes):
    """Aloca: sombras no fim do BSS (memsz maior) + cave RX no fim do
    arquivo, reaproveitando o cabeçalho PT_NOTE do build-id como
    PT_LOAD. Retorna (layout|None, motivo)."""
    segs = elf.get("segments") or []
    loads = [s for s in segs if s["type"] == 1]
    if not loads:
        return None, "sem segmento PT_LOAD"
    rw = [s for s in loads if s["flags"] & 2]
    if not rw:
        return None, "sem segmento RW para expandir o BSS (sombras)"
    rwseg = max(rw, key=lambda s: s["vaddr"])
    old_end = rwseg["vaddr"] + rwseg["memsz"]
    shadow = _align_up(old_end, 16)
    shadow_end = shadow + _SHADOW_SIZE
    nxt = min([s["vaddr"] for s in loads if s["vaddr"] > rwseg["vaddr"]], default=None)
    if nxt is not None and shadow_end > nxt:
        return None, "sem espaço para expandir o BSS (sombras)"
    rw_new_memsz = rwseg["memsz"] + (shadow_end - old_end)
    max_end = max([s["vaddr"] + s["memsz"] for s in loads] + [shadow_end])
    cave_va = _align_up(max_end, 0x1000)
    cave_off = _align_up(len(data), 0x1000)
    phdr_idx = None
    for s in segs:
        if s["type"] != 4:  # PT_NOTE
            continue
        off = s["offset"]
        if off + 12 <= len(data):
            _namesz, descsz, ntype = struct.unpack_from("<III", data, off)
            if ntype == 3 and descsz == 20:  # NT_GNU_BUILD_ID
                phdr_idx = s["index"]
                break
    if phdr_idx is None:
        return None, "sem PT_NOTE de build-id reaproveitável para a cave"
    return {
        "shadow_va": shadow, "shadow_size": _SHADOW_SIZE,
        "va": cave_va, "file_off": cave_off, "phdr_index": phdr_idx,
        "rw_index": rwseg["index"], "rw_new_memsz": rw_new_memsz,
    }, None


_IMM8_MAP1_FULL = {0x70, 0x71, 0x72, 0x73, 0xC2, 0xC4, 0xC5, 0xC6}


def _decode_vex_full(data: bytes, off: int, mnemonic: str, insn_va: int):
    """Decodifica uma instrução VEX sem julgar suporte (L=0 ou 1).

    Retorna (info, motivo). info traz mapa/opcode/pp/W/L, registradores
    e o operando rm descrito para remontagem em trampolim."""
    if data[off:off + 3] == b"\xc5\xf8\x77":
        return {"special": "vzeroupper", "orig_len": 3, "L": 0}, None
    b0 = data[off]
    if b0 == 0x62:  # EVEX (AVX-512)
        return None, (f"{mnemonic}: AVX-512/EVEX não suportado (o patcher "
                      "traduz apenas VEX 128-bit para SSE2/SSSE3)")
    if b0 == 0xC5:
        if off + 2 > len(data):
            return None, "VEX truncado"
        b1 = data[off + 1]
        rex_r, rex_x, rex_b, rex_w = 1 - ((b1 >> 7) & 1), 0, 0, 0
        vvvv_field = (b1 >> 3) & 0xF
        vec_len = (b1 >> 2) & 1
        pp = b1 & 3
        map_id = 1
        vex_len = 2
    elif b0 == 0xC4:
        if off + 3 > len(data):
            return None, "VEX truncado"
        b1, b2 = data[off + 1], data[off + 2]
        rex_r = 1 - ((b1 >> 7) & 1)
        rex_x = 1 - ((b1 >> 6) & 1)
        rex_b = 1 - ((b1 >> 5) & 1)
        map_id = b1 & 0x1F
        rex_w = (b2 >> 7) & 1
        vvvv_field = (b2 >> 3) & 0xF
        vec_len = (b2 >> 2) & 1
        pp = b2 & 3
        vex_len = 3
    else:
        return None, f"instrução incompatível não-VEX ({mnemonic}) sem tradução"
    if map_id not in (1, 2, 3):
        return None, f"mapa VEX {map_id} não suportado"
    opcode_pos = off + vex_len
    if opcode_pos >= len(data):
        return None, "opcode truncado"
    opcode = data[opcode_pos]
    modrm_pos = opcode_pos + 1
    if modrm_pos >= len(data):
        return None, "ModRM truncado"
    modrm_len, mod, reg_field, rm_field = _modrm_length(data, modrm_pos)
    sib = data[modrm_pos + 1] if (mod != 3 and rm_field == 4) else None
    base_low = (sib & 7) if sib is not None else rm_field
    if mod == 0 and base_low == 5:
        disp_size = 4
    elif mod == 1:
        disp_size = 1
    elif mod == 2:
        disp_size = 4
    else:
        disp_size = 0
    disp_pos = modrm_pos + 1 + (1 if sib is not None else 0)
    disp_val = 0
    if disp_size:
        disp_val = int.from_bytes(data[disp_pos:disp_pos + disp_size],
                                  "little", signed=True)
    imm_len = 1 if (map_id == 3 or (map_id == 1 and opcode in _IMM8_MAP1_FULL)) else 0
    orig_len = vex_len + 1 + modrm_len + imm_len
    if off + orig_len > len(data):
        return None, "instrução truncada"
    rip = (mod == 0 and rm_field == 5 and sib is None)
    if mod == 3:
        rm_desc = {"kind": "reg", "reg": rm_field | (rex_b << 3)}
    else:
        rm_desc = {
            "kind": "mem", "mod": mod, "rm": rm_field, "sib": sib,
            "disp": disp_val, "disp_size": disp_size, "rip": rip,
            "rip_target_va": (insn_va + orig_len + disp_val) if rip else None,
            "rex_x": rex_x, "rex_b": rex_b,
        }
    return {
        "map": map_id, "opcode": opcode, "pp": pp, "W": rex_w, "L": vec_len,
        "vvvv_field": vvvv_field, "src1": (~vvvv_field) & 0xF,
        "reg_field": reg_field, "dest": reg_field | (rex_r << 3),
        "rm": rm_desc,
        "imm": data[modrm_pos + modrm_len: modrm_pos + modrm_len + imm_len],
        "orig_len": orig_len, "vex_len": vex_len, "mod": mod,
    }, None


class _CaveBuilder:
    """Monta bytes de trampolim com RIP-relativos corrigidos."""

    def __init__(self, cave_va: int, shadow_va: int):
        self.base = cave_va
        self.shadow = shadow_va
        self.code = bytearray(_CONSTS)
        self.const_ps = cave_va
        self.const_pd = cave_va + 16
        self.const_altps = cave_va + 32
        self.const_altpd = cave_va + 48

    @property
    def va(self) -> int:
        return self.base + len(self.code)

    def shadow_va_reg(self, r: int) -> int:
        return self.shadow + r * 16

    def temp_va(self, off: int = 0) -> int:
        return self.shadow + 256 + off

    def pick(self, exclude: set[int]) -> int:
        for r in (15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0):
            if r not in exclude:
                return r
        raise _TrampFail("sem registrador livre para scratch")

    def emit(self, b: bytes) -> None:
        self.code += b

    def _encode_operand(self, reg_full: int, operand):
        """Retorna (rex_r, rex_x, rex_b, modrm_bytes_sem_disp_rip, rip_target|None)."""
        rex_r = (reg_full >> 3) & 1
        if operand[0] == "reg":
            src = operand[1]
            modrm = bytes([0xC0 | ((reg_full & 7) << 3) | (src & 7)])
            return rex_r, 0, (src >> 3) & 1, modrm, None
        if operand[0] == "rip":
            modrm = bytes([((reg_full & 7) << 3) | 0x05])
            return rex_r, 0, 0, modrm, operand[1]
        desc = operand[1]
        delta = operand[2] if len(operand) > 2 else 0
        if desc["rip"]:
            modrm = bytes([((reg_full & 7) << 3) | 0x05])
            return rex_r, 0, 0, modrm, desc["rip_target_va"] + delta
        mod, rm, sib = desc["mod"], desc["rm"], desc["sib"]
        ndisp = desc["disp"] + delta
        if desc["disp_size"] == 1 and -128 <= ndisp <= 127:
            newmod, dispb = mod, struct.pack("<b", ndisp)
        elif desc["disp_size"] == 1:
            newmod, dispb = 2, struct.pack("<i", ndisp)
        elif desc["disp_size"] == 4:
            newmod, dispb = mod, struct.pack("<i", ndisp)
        elif ndisp != 0:
            # formato [reg]/[reg+sib] sem displacement: vira mod=1 + disp8
            newmod, dispb = 1, struct.pack("<b", ndisp)
        else:
            newmod, dispb = mod, b""
        modrm = bytes([(newmod << 6) | ((reg_full & 7) << 3) | rm])
        if sib is not None:
            modrm += bytes([sib])
        modrm += dispb
        return rex_r, desc["rex_x"], desc["rex_b"], modrm, None

    def emit_op(self, pp: int, W: int, map_id: int, opcode: int,
                reg_full: int, operand, imm: bytes = b"") -> int:
        start = self.va
        rex_r, rex_x, rex_b, modrm_bytes, rip_target = \
            self._encode_operand(reg_full, operand)
        prefix = {0: b"", 1: b"\x66", 2: b"\xf3", 3: b"\xf2"}[pp]
        rex = b""
        if W or rex_r or rex_x or rex_b:
            rex = bytes([0x40 | (W << 3) | (rex_r << 2) | (rex_x << 1) | rex_b])
        esc = {1: b"\x0f", 2: b"\x0f\x38", 3: b"\x0f\x3a"}[map_id]
        head = prefix + rex + esc + bytes([opcode]) + modrm_bytes
        if rip_target is not None:
            total = len(head) + 4 + len(imm)
            disp = rip_target - (start + total)
            if not (-2**31 <= disp < 2**31):
                raise _TrampFail("deslocamento RIP fora do alcance na cave")
            body = head + struct.pack("<i", disp) + imm
        else:
            body = head + imm
        self.code += body
        return start

    def emit_rip_head(self, head: bytes, target: int, tail: bytes = b"") -> int:
        """Emite head + disp32 + tail, com disp RIP-relativo para target."""
        start = self.va
        total = len(head) + 4 + len(tail)
        disp = target - (start + total)
        if not (-2**31 <= disp < 2**31):
            raise _TrampFail("deslocamento RIP fora do alcance na cave")
        self.code += head + struct.pack("<i", disp) + tail
        return start

    def emit_jmp(self, target: int) -> None:
        start = self.va
        disp = target - (start + 5)
        if not (-2**31 <= disp < 2**31):
            raise _TrampFail("salto para a cave fora do alcance")
        self.code += b"\xe9" + struct.pack("<i", disp)


def _load_spec(kind: str, is_reg: bool) -> tuple[int, int]:
    if kind == "ps":
        return (0, 0x28) if is_reg else (0, 0x10)
    if kind == "pd":
        return (1, 0x28) if is_reg else (1, 0x10)
    if kind == "ss":
        return (2, 0x10)
    if kind == "sd":
        return (3, 0x10)
    return (0, 0x28) if is_reg else (2, 0x6F)  # int: movaps/movdqu


def _store_spec(kind: str, is_reg: bool) -> tuple[int, int]:
    if kind == "ps":
        return (0, 0x29) if is_reg else (0, 0x11)
    if kind == "pd":
        return (1, 0x29) if is_reg else (1, 0x11)
    if kind == "ss":
        return (2, 0x11)
    if kind == "sd":
        return (3, 0x11)
    return (0, 0x29) if is_reg else (2, 0x7F)


def _mov_load(b: _CaveBuilder, dest: int, operand, kind: str) -> None:
    pp, opcode = _load_spec(kind, operand[0] == "reg")
    b.emit_op(pp, 0, 1, opcode, dest, operand)


def _mov_store(b: _CaveBuilder, memop, src: int, kind: str) -> None:
    pp, opcode = _store_spec(kind, memop[0] == "reg")
    b.emit_op(pp, 0, 1, opcode, src, memop)


def _zero_shadow(b: _CaveBuilder, reg: int, exclude: set[int]) -> None:
    s = b.pick(set(exclude) | {reg})
    b.emit_op(1, 0, 1, 0xEF, s, ("reg", s))               # pxor s,s
    b.emit_op(0, 0, 1, 0x29, s, ("rip", b.shadow_va_reg(reg)))  # movaps [shadow],s


def _save_temp(b: _CaveBuilder, reg: int) -> None:
    b.emit_op(0, 0, 1, 0x29, reg, ("rip", b.temp_va(0)))


def _load_temp(b: _CaveBuilder, reg: int) -> None:
    b.emit_op(0, 0, 1, 0x28, reg, ("rip", b.temp_va(0)))


def _store_shadow(b: _CaveBuilder, reg: int) -> None:
    b.emit_op(0, 0, 1, 0x29, reg, ("rip", b.shadow_va_reg(reg)))


def _elem_kind(dec: dict, mnemonic: str) -> str:
    for suf in ("ps", "pd", "ss", "sd"):
        if mnemonic.endswith(suf):
            return suf
    return "int"


def _rm_low(rm: dict):
    return ("reg", rm["reg"]) if rm["kind"] == "reg" else ("mem", rm, 0)


def _rm_high(b: _CaveBuilder, rm: dict, delta: int = 16):
    if rm["kind"] == "reg":
        return ("rip", b.shadow_va_reg(rm["reg"]) + (delta - 16 if delta != 16 else 0))
    return ("mem", rm, delta)


def _reg_high(b: _CaveBuilder, r: int, delta: int = 0):
    return ("rip", b.shadow_va_reg(r) + delta)


def _rm_regs(rm: dict) -> set[int]:
    return {rm["reg"]} if rm["kind"] == "reg" else set()


# ---------- templates de trampolim ----------

_SHIFT_COUNT_MNEMONICS = {
    "vpsrlw", "vpsrld", "vpsrlq", "vpsraw", "vpsrad", "vpsllw", "vpslld",
    "vpsllq", "vsrav", "vsrlv", "vpsllv",
}
_GPR_CVT_MNEMONICS = {
    "vcvtss2si", "vcvtsd2si", "vcvttss2si", "vcvttsd2si",
}


def _t_move_load(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest = dec["dest"]
    rm = dec["rm"]
    if dec["opcode"] == 0x12 and dec["pp"] == 3:  # vmovddup
        b.emit_op(3, 0, 1, 0x12, dest, _rm_low(rm))
        if dec["L"]:
            _store_shadow(b, dest)
        else:
            _zero_shadow(b, dest, {dest} | _rm_regs(rm))
        return False, "movddup"
    kind = _elem_kind(dec, mnemonic) if dec["opcode"] in (0x10, 0x28) else "int"
    if dec["opcode"] in (0x10, 0x28):
        kind = {0: "ps", 1: "pd", 2: "ss", 3: "sd"}[dec["pp"]]
    if kind in ("ss", "sd") and dec["vvvv_field"] != 0xF:
        # vmovss/sd de 3 operandos: mescla os bits altos do src1 (merge exato)
        src1 = dec["src1"]
        if src1 != dest:
            _mov_load(b, dest, ("reg", src1), "ps")   # copia src1 inteiro
        _mov_load(b, dest, _rm_low(rm), kind)         # sobrescreve só o low
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
        return False, mnemonic[1:] + " (merge)"
    _mov_load(b, dest, _rm_low(rm), kind)
    if dec["L"]:
        scratch = b.pick({dest} | _rm_regs(rm))
        if rm["kind"] == "reg":
            _mov_load(b, scratch, _reg_high(b, rm["reg"]), kind)
        else:
            _mov_load(b, scratch, ("mem", rm, 16), kind)
        _mov_store(b, ("rip", b.shadow_va_reg(dest)), scratch, kind)
    else:
        _zero_shadow(b, dest, {dest} | _rm_regs(rm))
    return False, mnemonic[1:]


def _t_move_store(b: _CaveBuilder, dec: dict, mnemonic: str):
    src = dec["dest"]  # campo reg = registrador-fonte
    rm = dec["rm"]
    kind = "int"
    if dec["opcode"] in (0x11, 0x29):
        kind = {0: "ps", 1: "pd", 2: "ss", 3: "sd"}[dec["pp"]]
    if rm["kind"] == "reg":  # move reg,reg disfarçado de store
        dest = rm["reg"]
        _mov_load(b, dest, ("reg", src), kind)
        if dec["L"]:
            scratch = b.pick({dest, src})
            _mov_load(b, scratch, _reg_high(b, src), kind)
            _mov_store(b, ("rip", b.shadow_va_reg(dest)), scratch, kind)
        else:
            _zero_shadow(b, dest, {dest, src})
        return False, mnemonic[1:]
    _mov_store(b, ("mem", rm, 0), src, kind)
    if dec["L"]:
        scratch = b.pick({src})
        _mov_load(b, scratch, _reg_high(b, src), kind)
        _mov_store(b, ("mem", rm, 16), scratch, kind)
    return False, mnemonic[1:]


def _t_move_gpr_load(b: _CaveBuilder, dec: dict, mnemonic: str):
    # vmovd/vmovq xmm, r/m (0F6E) e vmovq xmm, r/m64 (F3 0F7E)
    dest = dec["dest"]
    opcode = 0x6E
    w = 1 if dec["opcode"] == 0x7E else dec["W"]  # F3 0F 7E = vmovq (sempre 64 bits)
    b.emit_op(1, w, 1, opcode, dest, _rm_low(dec["rm"]))
    _zero_shadow(b, dest, {dest} | _rm_regs(dec["rm"]))
    return False, "movd/movq"


def _t_move_gpr_store(b: _CaveBuilder, dec: dict, mnemonic: str):
    # vmovd/vmovq r/m, xmm (0F7E): campo reg = xmm-fonte
    b.emit_op(1, dec["W"], 1, 0x7E, dec["dest"], _rm_low(dec["rm"]))
    return False, "movd/movq"


_HOST_FLAGS: set[str] | None = None


def _host_has(flag: str) -> bool:
    global _HOST_FLAGS
    if _HOST_FLAGS is None:
        _HOST_FLAGS = cpu_flags()
    return flag in _HOST_FLAGS


def _is_sse41_only(dec: dict, mnemonic: str) -> bool:
    """Opcodes cuja forma legada é SSE4.1 (a E5300 não tem SSE4.1)."""
    if dec.get("map") == 2 and dec.get("opcode") in (
            0x29, 0x2B, 0x37, 0x17, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25,
            0x30, 0x31, 0x32, 0x33, 0x34, 0x35):
        return True
    if dec.get("map") == 3 and dec.get("opcode") in (
            0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x14, 0x16, 0x17, 0x21, 0x40, 0x41, 0x42):
        return True
    return False


def _emit_pinsr_insert(b: _CaveBuilder, dest: int, rm: dict, elem: int, byte_off: int) -> None:
    """Insere o elemento-fonte em dest[byte_off] via slot temporário."""
    _mov_store(b, ("rip", b.temp_va(0)), dest, "ps")  # movaps [temp],dest
    b.emit(b"\x50")  # push rax
    operand = _rm_low(rm)
    if rm["kind"] == "reg":
        g = rm["reg"]
        if g != 0:
            if elem == 8:
                b.emit(bytes([0x48 | ((g >> 3) & 1), 0x89, 0xC0 | (g & 7)]))  # mov rax,gpr64
            else:
                rex = b"\x41" if g >= 8 else b""
                b.emit(rex + bytes([0x89, 0xC0 | (g & 7)]))                  # mov eax,gpr32
    elif elem == 1:
        b.emit_op(0, 0, 1, 0xB6, 0, operand)  # movzx eax, byte [mem]
    else:
        rex_r, rex_x, rex_b, modrm_bytes, rip_target = b._encode_operand(0, operand)
        rex_w = 1 if elem == 8 else 0
        rex = bytes([0x40 | (rex_w << 3) | (rex_x << 1) | rex_b]) \
            if (rex_w or rex_x or rex_b) else b""
        head = rex + b"\x8b" + modrm_bytes
        if rip_target is not None:
            b.emit_rip_head(head, rip_target)
        else:
            b.emit(head)
    if elem == 1:
        b.emit_rip_head(b"\x88\x05", b.temp_va(0) + byte_off)       # mov [temp+off],al
    elif elem == 4:
        b.emit_rip_head(b"\x89\x05", b.temp_va(0) + byte_off)       # mov [temp+off],eax
    else:
        b.emit_rip_head(b"\x48\x89\x05", b.temp_va(0) + byte_off)   # mov [temp+off],rax
    b.emit(b"\x58")  # pop rax
    _mov_load(b, dest, ("rip", b.temp_va(0)), "ps")


def _pinsr_binary(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, src1, rm = dec["dest"], dec["src1"], dec["rm"]
    elem = {"vpinsrb": 1, "vpinsrw": 2, "vpinsrd": 4, "vpinsrq": 8}[mnemonic]
    if len(dec["imm"]) != 1:
        raise _TrampFail(f"{mnemonic} sem imm8")

    def do_insert() -> None:
        if elem == 2:
            b.emit_op(1, dec["W"], 1, 0xC4, dest, _rm_low(rm), dec["imm"])  # pinsrw (SSE2)
        else:
            _emit_pinsr_insert(b, dest, rm, elem, dec["imm"][0] * elem)

    _mov_load(b, dest, ("reg", src1), "int")
    do_insert()
    if dec["L"] == 0:
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
    else:
        _save_temp(b, dest)
        _mov_load(b, dest, ("rip", b.shadow_va_reg(src1)), "int")
        _store_shadow(b, dest)
        _load_temp(b, dest)
    return False, mnemonic[1:]


def _mul2_half(b: _CaveBuilder, dest: int, src1_op, src2_op, exclude: set[int], body) -> None:
    ex = set(exclude) | {dest}
    a = b.pick(ex); ex.add(a)
    c = b.pick(ex); ex.add(c)
    o = b.pick(ex); ex.add(o)
    _mov_load(b, a, src1_op, "int")
    _mov_load(b, c, src2_op, "int")
    body(b, dest, a, c, o)


def _pmuldq_half(b: _CaveBuilder, dest: int, src1_op, src2_op, exclude: set[int]) -> None:
    def body(b, dest, a, c, o):
        t2 = b.pick(set(exclude) | {dest, a, c, o})
        _mov_load(b, dest, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0x72, 4, ("reg", dest), b"\x1f")  # psrad dest,31
        b.emit_op(1, 0, 1, 0xDB, dest, ("reg", c))             # pand sign_a, c
        _mov_load(b, t2, ("reg", c), "int")
        b.emit_op(1, 0, 1, 0x72, 4, ("reg", t2), b"\x1f")    # psrad t2,31
        b.emit_op(1, 0, 1, 0xDB, t2, ("reg", a))              # pand sign_b, a
        b.emit_op(1, 0, 1, 0xFE, dest, ("reg", t2))           # paddd corr
        b.emit_op(1, 0, 1, 0x73, 6, ("reg", dest), b"\x20")  # psllq corr,32
        _mov_load(b, t2, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0xF4, t2, ("reg", c))              # pmuludq
        b.emit_op(1, 0, 1, 0xFB, t2, ("reg", dest))           # psubq prod, corr
        _mov_load(b, dest, ("reg", t2), "int")
    _mul2_half(b, dest, src1_op, src2_op, exclude, body)


def _mulld_half(b: _CaveBuilder, dest: int, src1_op, src2_op, exclude: set[int]) -> None:
    def body(b, dest, a, c, o):
        _mov_load(b, dest, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0xF4, dest, ("reg", c))            # pmuludq even
        _mov_load(b, o, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0x73, 2, ("reg", o), b"\x20")     # psrlq o,32
        b.emit_op(1, 0, 1, 0x73, 2, ("reg", c), b"\x20")     # psrlq c,32
        b.emit_op(1, 0, 1, 0xF4, o, ("reg", c))               # pmuludq odd
        b.emit_op(1, 0, 1, 0x70, dest, ("reg", dest), b"\x88")  # pshufd even
        b.emit_op(1, 0, 1, 0x70, o, ("reg", o), b"\x88")        # pshufd odd
        b.emit_op(1, 0, 1, 0x62, dest, ("reg", o))            # punpckldq
    _mul2_half(b, dest, src1_op, src2_op, exclude, body)


def _mulhrsw_half(b: _CaveBuilder, dest: int, src1_op, src2_op, exclude: set[int]) -> None:
    def body(b, dest, a, c, o):
        _mov_load(b, dest, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0xE5, dest, ("reg", c))            # pmulhw
        _mov_load(b, o, ("reg", a), "int")
        b.emit_op(1, 0, 1, 0xD5, o, ("reg", c))               # pmullw
        b.emit_op(1, 0, 1, 0x71, 6, ("reg", dest), b"\x02")  # psllw h,2
        b.emit_op(1, 0, 1, 0x71, 2, ("reg", o), b"\x0e")     # psrlw l,14
        b.emit_op(1, 0, 1, 0xEB, dest, ("reg", o))            # por
        b.emit_op(1, 0, 1, 0x75, o, ("reg", o))               # pcmpeqw o,o
        b.emit_op(1, 0, 1, 0x71, 2, ("reg", o), b"\x0f")     # psrlw o,15 -> 1
        b.emit_op(1, 0, 1, 0xFD, dest, ("reg", o))            # paddw
        b.emit_op(1, 0, 1, 0x71, 4, ("reg", dest), b"\x01")  # psraw 1
    _mul2_half(b, dest, src1_op, src2_op, exclude, body)


def _special_mul_binary(b: _CaveBuilder, dec: dict, mnemonic: str, half):
    dest, src1, rm = dec["dest"], dec["src1"], dec["rm"]
    excl = {dest, src1} | _rm_regs(rm)
    if dec["L"] == 0:
        half(b, dest, ("reg", src1), _rm_low(rm), excl)
        _zero_shadow(b, dest, excl)
    else:
        half(b, dest, ("reg", src1), _rm_low(rm), excl)
        _save_temp(b, dest)
        half(b, dest, ("rip", b.shadow_va_reg(src1)), _rm_high(b, rm), excl)
        _store_shadow(b, dest)
        _load_temp(b, dest)
    return False, mnemonic[1:] + " (emulado SSE2)"


def _pmuldq_binary(b: _CaveBuilder, dec: dict, mnemonic: str):
    return _special_mul_binary(b, dec, mnemonic, _pmuldq_half)


def _t_binary(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, src1, rm = dec["dest"], dec["src1"], dec["rm"]
    kind = _elem_kind(dec, mnemonic)
    imm = dec["imm"]
    if mnemonic in ("vpinsrb", "vpinsrw", "vpinsrd", "vpinsrq"):
        return _pinsr_binary(b, dec, mnemonic)
    if mnemonic == "vpmuldq" and not _host_has("sse4_1"):
        return _pmuldq_binary(b, dec, mnemonic)
    if mnemonic == "vpmulld":
        return _special_mul_binary(b, dec, mnemonic, _mulld_half)
    if mnemonic == "vpmulhrsw":
        return _special_mul_binary(b, dec, mnemonic, _mulhrsw_half)
    if _is_sse41_only(dec, mnemonic) and not _host_has("sse4_1"):
        raise _TrampFail(f"{mnemonic}: SSE4.1 sem equivalente SSE2 implementado (CPU sem SSE4.1)")
    if kind in ("ss", "sd"):
        if dec["L"]:
            raise _TrampFail("operação escalar com L=1")
        src2_op = _rm_low(rm)
        if rm["kind"] == "reg" and rm["reg"] == dest and dest != src1:
            scratch2 = b.pick({dest, src1})
            _mov_load(b, scratch2, ("reg", dest), "ps")     # salva src2 (=dest antigo)
            src2_op = ("reg", scratch2)
        if src1 != dest:
            _mov_load(b, dest, ("reg", src1), "ps")         # copia src1 inteiro
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, src2_op, imm)
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
        return False, mnemonic[1:]
    src2_low = _rm_low(rm)
    if src1 != dest and rm["kind"] == "reg" and rm["reg"] == dest:
        scratch2 = b.pick({dest, src1})
        _mov_load(b, scratch2, ("reg", dest), "ps")         # salva src2 (=dest antigo)
        src2_low = ("reg", scratch2)
    if dec["L"] == 0:
        if src1 != dest:
            _mov_load(b, dest, ("reg", src1), kind)
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, src2_low, imm)
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
    else:
        if src1 != dest:
            _mov_load(b, dest, ("reg", src1), kind)
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, src2_low, imm)
        _save_temp(b, dest)
        _mov_load(b, dest, _reg_high(b, src1), kind)
        high_op = _rm_low(rm) if mnemonic in _SHIFT_COUNT_MNEMONICS else _rm_high(b, rm)
        imm_hi = imm
        if mnemonic == "vshufpd" and imm:
            imm_hi = bytes([imm[0] >> 2])   # bits [3:2] = seletor da lane alta
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, high_op, imm_hi)
        _store_shadow(b, dest)
        _load_temp(b, dest)
    return False, mnemonic[1:]


def _spill256_to(b: _CaveBuilder, slot: int, rm: dict, hint: int | None = None,
                 avoid: set[int] | None = None) -> None:
    """Grava o valor de 256 bits (reg/mem) num slot de 32B."""
    ex = set(avoid or ())
    if rm["kind"] == "reg":
        r = rm["reg"]
        _mov_store(b, ("rip", slot), r, "ps")
        scratch = hint if (hint is not None and hint != r and hint not in ex) else b.pick(ex | {r})
        _mov_load(b, scratch, _reg_high(b, r), "ps")
        _mov_store(b, ("rip", slot + 16), scratch, "ps")
    else:
        scratch = hint if (hint is not None and hint not in ex) else b.pick(ex)
        _mov_load(b, scratch, ("mem", rm, 0), "ps")
        _mov_store(b, ("rip", slot), scratch, "ps")
        _mov_load(b, scratch, ("mem", rm, 16), "ps")
        _mov_store(b, ("rip", slot + 16), scratch, "ps")


def _spill_to_tempsrc(b: _CaveBuilder, rm: dict, hint: int | None = None) -> None:
    _spill256_to(b, b.temp_va(16), rm, hint)


def _t_unary(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, rm = dec["dest"], dec["rm"]
    kind = _elem_kind(dec, mnemonic)
    if _is_sse41_only(dec, mnemonic) and not _host_has("sse4_1"):
        raise _TrampFail(f"{mnemonic}: SSE4.1 sem equivalente SSE2 implementado (CPU sem SSE4.1)")
    # conversão escalar para GPR: destino é registrador geral, sem sombra
    if mnemonic in _GPR_CVT_MNEMONICS:
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, _rm_low(rm), dec["imm"])
        return False, mnemonic[1:]
    scalar3 = (dec["vvvv_field"] != 0xF and kind in ("ss", "sd"))
    if scalar3:
        src1 = dec["src1"]
        scratch = b.pick({dest, src1} | _rm_regs(rm))
        _mov_load(b, scratch, ("reg", src1), "ps")
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest, _rm_low(rm), dec["imm"])
        if kind == "ss":
            b.emit_op(0, 0, 1, 0x15, dest, ("reg", scratch))
        else:
            b.emit_op(1, 0, 1, 0x15, dest, ("reg", scratch))
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
        return False, mnemonic[1:]

    def legacy_op(dest_reg: int, operand) -> None:
        b.emit_op(dec["pp"], dec["W"], dec["map"], dec["opcode"], dest_reg, operand, dec["imm"])

    if dec["L"] == 0:
        legacy_op(dest, _rm_low(rm))
        _zero_shadow(b, dest, {dest} | _rm_regs(rm))
        return False, mnemonic[1:]

    # L=1: casos que cruzam as metades
    if mnemonic in ("vcvtps2pd", "vcvtdq2pd") or \
            (dec["map"] == 2 and dec["opcode"] in (0x20, 0x21, 0x22, 0x23, 0x24, 0x25,
                                                   0x30, 0x31, 0x32, 0x33, 0x34, 0x35)):
        # fonte de 128 bits -> destino de 256 (duas conversões de 64 bits)
        half_bytes = 8
        if dec["map"] == 2:
            half_bytes = {0x20: 8, 0x21: 4, 0x22: 2, 0x23: 8, 0x24: 4, 0x25: 8,
                          0x30: 8, 0x31: 4, 0x32: 2, 0x33: 8, 0x34: 4, 0x35: 8}[dec["opcode"]]
        _spill_to_tempsrc(b, rm) if rm["kind"] == "reg" else None
        low_op = ("rip", b.temp_va(16)) if rm["kind"] == "reg" else ("mem", rm, 0)
        high_op = ("rip", b.temp_va(16) + half_bytes) if rm["kind"] == "reg" else ("mem", rm, half_bytes)
        legacy_op(dest, low_op)
        _save_temp(b, dest)
        legacy_op(dest, high_op)
        _store_shadow(b, dest)
        _load_temp(b, dest)
        return False, mnemonic[1:] + " (2×64)"
    if mnemonic == "vcvtpd2ps" and dec["L"]:
        legacy_op(dest, _rm_low(rm))
        _save_temp(b, dest)
        legacy_op(dest, _rm_high(b, rm))
        tmp = b.temp_va(0)
        _mov_store(b, ("rip", tmp + 8), dest, "ps")
        _mov_load(b, dest, ("rip", tmp), "ps")
        _zero_shadow(b, dest, {dest} | _rm_regs(rm))
        return False, mnemonic[1:]
    # genérico mesmo-formato
    legacy_op(dest, _rm_low(rm))
    _save_temp(b, dest)
    legacy_op(dest, _rm_high(b, rm))
    _store_shadow(b, dest)
    _load_temp(b, dest)
    return False, mnemonic[1:]


def _t_permil_imm(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, rm = dec["dest"], dec["rm"]
    kind = "pd" if mnemonic.endswith("pd") else "ps"
    shuf_pp = 1 if kind == "pd" else 0

    def do_half(operand) -> None:
        _mov_load(b, dest, operand, kind)
        b.emit_op(shuf_pp, 0, 1, 0xC6, dest, ("reg", dest), dec["imm"])

    do_half(_rm_low(rm))
    if dec["L"]:
        _save_temp(b, dest)
        do_half(_rm_high(b, rm))
        _store_shadow(b, dest)
        _load_temp(b, dest)
    else:
        _zero_shadow(b, dest, {dest} | _rm_regs(rm))
    return False, ("shufps+movaps" if kind == "ps" else "shufpd+movapd")


def _t_broadcast(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, rm = dec["dest"], dec["rm"]
    if mnemonic == "vbroadcastss":
        _mov_load(b, dest, _rm_low(rm), "ss")
        b.emit_op(0, 0, 1, 0xC6, dest, ("reg", dest), b"\x00")  # shufps 0
    elif mnemonic == "vbroadcastsd":
        _mov_load(b, dest, _rm_low(rm), "sd")
        b.emit_op(1, 0, 1, 0xC6, dest, ("reg", dest), b"\x00")  # shufpd 0
    elif mnemonic == "vpbroadcastd":
        b.emit_op(1, dec["W"], 1, 0x6E, dest, _rm_low(rm))       # movd
        b.emit_op(1, 0, 1, 0x70, dest, ("reg", dest), b"\x00")   # pshufd 0
    elif mnemonic == "vpbroadcastq":
        b.emit_op(1, 1, 1, 0x6E, dest, _rm_low(rm))              # movq
        b.emit_op(1, 0, 1, 0x6C, dest, ("reg", dest))            # punpcklqdq dest,dest
    elif mnemonic == "vbroadcastf128":
        if rm["kind"] != "mem":
            raise _TrampFail("vbroadcastf128 só a partir de memória")
        _mov_load(b, dest, ("mem", rm, 0), "ps")
        _store_shadow(b, dest) if dec["L"] else _zero_shadow(b, dest, {dest})
        return False, "movaps+movaps"
    else:
        raise _TrampFail(f"{mnemonic} ainda sem tradução")
    if dec["L"]:
        _store_shadow(b, dest)
    else:
        _zero_shadow(b, dest, {dest} | _rm_regs(rm))
    return False, mnemonic[1:]


def _t_movmsk(b: _CaveBuilder, dec: dict, mnemonic: str):
    # VMOVMSKPS r32, ymm: ModRM.reg = GPR destino; rm = registrador-fonte.
    dest_gpr = dec["dest"]
    rm = dec["rm"]
    if rm["kind"] != "reg":
        raise _TrampFail("movmsk só com registrador-fonte")
    src = rm["reg"]
    pp = dec["pp"]
    opcode = 0xD7 if mnemonic == "vpmovmskb" else 0x50
    b.emit_op(pp, 0, 1, opcode, dest_gpr, ("reg", src))
    if dec["L"]:
        scratch_xmm = b.pick({src})
        scratch_gpr = next(r for r in (1, 2, 8, 9, 10, 11, 0) if r != dest_gpr)
        bits = 8 if mnemonic == "vpmovmskb" else 4
        _mov_load(b, scratch_xmm, _reg_high(b, src), "ps")
        b.emit(b"\x9c")  # pushfq (shl/or mexem nas flags)
        b.emit_op(pp, 0, 1, opcode, scratch_gpr, ("reg", scratch_xmm))
        rex_shl = bytes([0x40 | ((scratch_gpr >> 3) & 1)])
        b.emit(rex_shl + bytes([0xC1, 0xE0 | (scratch_gpr & 7), bits]))  # shl scratch, bits
        rex_or = bytes([0x40 | (((dest_gpr >> 3) & 1) << 2) | ((scratch_gpr >> 3) & 1)]) \
            if (dest_gpr >= 8 or scratch_gpr >= 8) else b""
        b.emit(rex_or + bytes([0x0B, 0xC0 | ((dest_gpr & 7) << 3) | (scratch_gpr & 7)]))  # or dest,scratch
        b.emit(b"\x9d")  # popfq
    return False, mnemonic[1:]


def _lane128_operand(b: _CaveBuilder, dec: dict, which: str):
    if which == "zero":
        return None
    if which == "src1_low":
        return ("reg", dec["src1"])
    if which == "src1_high":
        return ("rip", b.shadow_va_reg(dec["src1"]))
    if which == "src2_low":
        return _rm_low(dec["rm"])
    if which == "src2_high":
        return _rm_high(b, dec["rm"])
    raise _TrampFail(f"lane desconhecida: {which}")


def _emit_lane128(b: _CaveBuilder, dest: int, operand, kind: str) -> None:
    if operand is None:
        b.emit_op(1, 0, 1, 0xEF, dest, ("reg", dest))  # pxor dest,dest
    else:
        _mov_load(b, dest, operand, kind)


def _t_insert128(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest = dec["dest"]
    if len(dec["imm"]) != 1:
        raise _TrampFail("insert128 sem imm8")
    imm = dec["imm"][0]
    if mnemonic in ("vinsertf128", "vinserti128") and imm in (0, 1):
        src1, rm = dec["src1"], dec["rm"]
        if imm & 1:  # insere rm no high; low vem de src1
            if rm["kind"] == "reg" and rm["reg"] == dest:
                # src2 está no próprio destino (xmm N): precisa salvar antes
                _save_temp(b, dest)
                if src1 != dest:
                    _mov_load(b, dest, ("reg", src1), "ps")
                sc = b.pick({dest, src1})
                _load_temp(b, sc)
                _store_shadow(b, sc)
                # shadow de dest deve ser o src2 salvo:
                _mov_load(b, sc, ("rip", b.temp_va(0)), "ps")
                b.emit_op(0, 0, 1, 0x29, sc, ("rip", b.shadow_va_reg(dest)))
            else:
                _mov_load(b, dest, ("reg", src1), "ps")
                _save_temp(b, dest)
                _mov_load(b, dest, _rm_low(rm), "ps")
                _store_shadow(b, dest)
                _load_temp(b, dest)
        else:        # insere rm no low; high vem de src1
            _mov_load(b, dest, _rm_low(rm), "ps")
            _save_temp(b, dest)
            _mov_load(b, dest, ("rip", b.shadow_va_reg(src1)), "ps")
            _store_shadow(b, dest)
            _load_temp(b, dest)
        return False, mnemonic[1:]
    kind = _elem_kind(dec, mnemonic)
    lo_nib, hi_nib = imm & 0xF, (imm >> 4) & 0xF

    def which(nib: int, lane: int) -> str:
        if nib & 0x8 and nib in (0x8, 0x9, 0xA, 0xB):
            return "zero"
        if nib == 0:
            return "src1_low" if lane == 0 else "src1_high"
        if nib == 1:
            return "src2_low"
        return "src1_low" if lane == 0 else "src1_high"

    _emit_lane128(b, dest, _lane128_operand(b, dec, which(lo_nib, 0)), kind)
    _save_temp(b, dest)
    _emit_lane128(b, dest, _lane128_operand(b, dec, which(hi_nib, 1)), kind)
    _store_shadow(b, dest)
    _load_temp(b, dest)
    return False, "insert128 (2 lanes)"


def _t_extract128(b: _CaveBuilder, dec: dict, mnemonic: str):
    if len(dec["imm"]) != 1:
        raise _TrampFail("extract128 sem imm8")
    lane = dec["imm"][0] & 1
    src1 = dec["src1"]
    rm = dec["rm"]
    kind = _elem_kind(dec, mnemonic)
    src_op = ("reg", src1) if lane == 0 else ("rip", b.shadow_va_reg(src1))
    if rm["kind"] == "reg":
        dest = rm["reg"]
        _mov_load(b, dest, src_op, kind)
        _zero_shadow(b, dest, {dest, src1})
    else:
        if lane == 0:
            _mov_store(b, ("mem", rm, 0), src1, kind)
        else:
            scratch = b.pick({src1})
            _mov_load(b, scratch, src_op, kind)
            _mov_store(b, ("mem", rm, 0), scratch, kind)
    return False, "extract128"


def _t_perm2f128(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest = dec["dest"]
    if len(dec["imm"]) != 1:
        raise _TrampFail("perm2f128 sem imm8")
    imm = dec["imm"][0]
    kind = "ps" if mnemonic.endswith("ps") else "int"

    def which(nib: int) -> str:
        if nib & 0x8:
            return "zero"
        return ("src1_low", "src1_high", "src2_low", "src2_high")[nib & 3]

    _emit_lane128(b, dest, _lane128_operand(b, dec, which(imm & 0xF)), kind)
    _save_temp(b, dest)
    _emit_lane128(b, dest, _lane128_operand(b, dec, which((imm >> 4) & 0xF)), kind)
    _store_shadow(b, dest)
    _load_temp(b, dest)
    return False, "perm2f128 (2 lanes)"


def _t_perm4x64(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, rm = dec["dest"], dec["rm"]
    if len(dec["imm"]) != 1:
        raise _TrampFail("perm4x64 sem imm8")
    imm = dec["imm"][0]
    temp_src = b.temp_va(16)
    temp_dest = b.temp_va(80)
    _spill256_to(b, temp_src, rm, hint=dest)
    for lane in range(4):
        sel = (imm >> (2 * lane)) & 3
        b.emit_op(3, 0, 1, 0x10, dest, ("rip", temp_src + 8 * sel))       # movsd dest,[src lane]
        b.emit_op(3, 0, 1, 0x11, dest, ("rip", temp_dest + 8 * lane))     # movsd [dst lane],dest
    _mov_load(b, dest, ("rip", temp_dest), "ps")
    scratch = b.pick({dest})
    _mov_load(b, scratch, ("rip", temp_dest + 16), "ps")
    _mov_store(b, ("rip", b.shadow_va_reg(dest)), scratch, "ps")
    return False, "perm4x64 (monta em slot)"


def _t_permvar(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest = dec["dest"]
    is_pd = mnemonic.endswith("pd")
    elem, lanes, shift = (8, 4, 3) if is_pd else (4, 8, 2)
    if dec["L"] == 0:
        lanes = 2 if is_pd else 4
    mask = lanes - 1
    if mnemonic in ("vpermilps", "vpermilpd"):
        src_rm = {"kind": "reg", "reg": dec["src1"]}
        idx_rm = dec["rm"]
    else:  # vpermps / vpermd: índice no src1, fonte no rm
        src_rm = dec["rm"]
        idx_rm = {"kind": "reg", "reg": dec["src1"]}
    temp_src, temp_idx, temp_dest = b.temp_va(16), b.temp_va(48), b.temp_va(80)
    live = {dest}
    for op in (src_rm, idx_rm):
        if op.get("kind") == "reg":
            live.add(op["reg"])
    _spill256_to(b, temp_idx, idx_rm, avoid=live)
    _spill256_to(b, temp_src, src_rm, avoid=live)
    b.emit(b"\x50\x53")  # push rax; push rbx
    b.emit_rip_head(b"\x48\x8d\x1d", temp_src)  # lea rbx,[temp_src]
    prefix = 0xF2 if is_pd else 0xF3
    for lane in range(lanes):
        b.emit_rip_head(b"\x8b\x05", temp_idx + elem * lane)   # mov eax,[idx lane]
        if is_pd:
            # seletor por qword = bit 1 do índice; dentro da mesma lane 128
            b.emit(bytes([0xC1, 0xE8, 0x01]))                  # shr eax,1
            b.emit(bytes([0x83, 0xE0, 0x01]))                  # and eax,1
            if lane >= 2:
                b.emit(bytes([0x83, 0xC0, 0x02]))              # add eax,2
        else:
            b.emit(bytes([0x83, 0xE0, mask]))                  # and eax,mask
        b.emit(bytes([0xC1, 0xE0, shift]))                     # shl eax,shift
        rex = bytes([0x40 | (((dest >> 3) & 1) << 2)]) if dest >= 8 else b""
        sib = 3  # scale=1 (eax já foi deslocado), index=rax(0), base=rbx(3)
        modrm = (dest & 7) << 3 | 0x04
        b.emit(bytes([prefix]) + rex + bytes([0x0F, 0x10, modrm, sib]))  # movss/sd dest,[rbx+rax]
        b.emit_op(3 if is_pd else 2, 0, 1, 0x11, dest, ("rip", temp_dest + elem * lane))
    b.emit(b"\x5b\x58")  # pop rbx; pop rax
    _mov_load(b, dest, ("rip", temp_dest), "ps")
    if dec["L"]:
        scratch = b.pick({dest})
        _mov_load(b, scratch, ("rip", temp_dest + 16), "ps")
        _mov_store(b, ("rip", b.shadow_va_reg(dest)), scratch, "ps")
    else:
        _zero_shadow(b, dest, {dest})
    return False, "permvar (gather em slot)"


def _t_maskload(b: _CaveBuilder, dec: dict, mnemonic: str):
    dest, mask_reg, rm = dec["dest"], dec["src1"], dec["rm"]
    if rm["kind"] != "mem":
        raise _TrampFail("maskload só a partir de memória")
    if dec["map"] != 2 or dec["opcode"] not in (0x2C, 0x2D, 0x8C, 0x8D):
        raise _TrampFail(f"{mnemonic}: forma não-load (opcode {dec['opcode']:#x}) não suportada")
    if dec["opcode"] == 0x2C:
        kind, and_pp, and_op = "ps", 0, 0x54
    elif dec["opcode"] == 0x2D:
        kind, and_pp, and_op = "pd", 1, 0x54
    else:
        kind, and_pp, and_op = "int", 1, 0xDB
    is64 = dec["opcode"] in (0x2D, 0x8D) or (dec["opcode"] == 0x8C and dec["W"])

    def mask_ready(b, reg: int) -> None:
        b.emit_op(1, 0, 1, 0x72, 4, ("reg", reg), b"\x1f")       # psrad reg,31
        if is64:
            b.emit_op(1, 0, 1, 0x70, reg, ("reg", reg), b"\xf5")  # pshufd [d1,d1,d3,d3]

    scratch = b.pick({dest, mask_reg})
    if dec["L"] == 0:
        if mask_reg != dest:
            _mov_load(b, dest, ("reg", mask_reg), "ps")
        mask_ready(b, dest)
        _mov_load(b, scratch, ("mem", rm, 0), kind)
        b.emit_op(and_pp, 0, 1, and_op, scratch, ("reg", dest))
        _mov_load(b, dest, ("reg", scratch), "ps")
        _zero_shadow(b, dest, {dest, mask_reg})
        return False, "maskload"
    # 256 bits: low = mem, high = shadow do mascara
    _mov_load(b, dest, ("reg", mask_reg), "ps")
    mask_ready(b, dest)
    _mov_load(b, scratch, ("mem", rm, 0), kind)
    b.emit_op(and_pp, 0, 1, and_op, scratch, ("reg", dest))
    _mov_load(b, dest, ("reg", scratch), "ps")
    _save_temp(b, dest)
    _mov_load(b, dest, ("rip", b.shadow_va_reg(mask_reg)), "ps")
    mask_ready(b, dest)
    _mov_load(b, scratch, ("mem", rm, 16), kind)
    b.emit_op(and_pp, 0, 1, and_op, scratch, ("reg", dest))
    _mov_load(b, dest, ("reg", scratch), "ps")
    _store_shadow(b, dest)
    _load_temp(b, dest)
    return False, "maskload (2×128)"


_FMA_RE = re.compile(r"^v(fmadd|fmsub|fnmadd|fnmsub|fmaddsub|fmsubadd)(132|213|231)(ps|pd|ss|sd)$")


def _t_fma(b: _CaveBuilder, dec: dict, mnemonic: str):
    m = _FMA_RE.match(mnemonic)
    if not m:
        raise _TrampFail(f"{mnemonic}: nome FMA não reconhecido")
    opname, form, typ = m.groups()
    dest, src1, rm = dec["dest"], dec["src1"], dec["rm"]
    if form == "132":
        p_sym, q_sym, r_sym = "A", "C", "B"
    elif form == "213":
        p_sym, q_sym, r_sym = "B", "A", "C"
    else:
        p_sym, q_sym, r_sym = "B", "C", "A"
    mul_pp = {"ps": 0, "pd": 1, "ss": 2, "sd": 3}[typ]
    scalar = typ in ("ss", "sd")
    scratch_b = None

    def sym_op(sym: str, half: int):
        if sym == "C":
            return _rm_low(rm) if half == 0 else _rm_high(b, rm)
        r = dest if sym == "A" else src1
        return ("reg", r) if half == 0 else ("rip", b.shadow_va_reg(r))

    def extra_excludes() -> set[int]:
        ex = {dest, src1} | _rm_regs(rm)
        if scratch_b is not None:
            ex.add(scratch_b)
        return ex

    def compute_half(half: int) -> None:
        # Se o destino for lido como A (q ou r) mas o produto começa
        # sobrescrevendo-o (p != A), salva o A original num scratch.
        scratch_a = None
        need_save_a = p_sym != "A" and (
            "A" in (q_sym, r_sym)
            or (rm["kind"] == "reg" and rm["reg"] == dest and "C" in (q_sym, r_sym)))
        if need_save_a:
            scratch_a = b.pick(extra_excludes())
            _mov_load(b, scratch_a, ("reg", dest), "ps")

        def sop(sym: str, half_: int):
            if half_ == 0 and scratch_a is not None and (
                    sym == "A" or (sym == "C" and rm["kind"] == "reg" and rm["reg"] == dest)):
                return ("reg", scratch_a)
            return sym_op(sym, half_)

        excl = extra_excludes() | ({scratch_a} if scratch_a is not None else set())
        _mov_load(b, dest, sop(p_sym, half), typ)
        b.emit_op(mul_pp, 0, 1, 0x59, dest, sop(q_sym, half))  # mul*
        if opname == "fmadd":
            b.emit_op(mul_pp, 0, 1, 0x58, dest, sop(r_sym, half))
        elif opname == "fmsub":
            b.emit_op(mul_pp, 0, 1, 0x5C, dest, sop(r_sym, half))
        elif opname == "fmaddsub":
            pp = 3 if typ == "ps" else 1
            b.emit_op(pp, 0, 1, 0xD0, dest, sop(r_sym, half))
        elif opname == "fmsubadd":
            scratch = b.pick(excl)
            _mov_load(b, scratch, sop(r_sym, half), typ)
            b.emit_op(0, 0, 1, 0x57, scratch,
                      ("rip", b.const_altps if typ == "ps" else b.const_altpd))
            pp = 3 if typ == "ps" else 1
            b.emit_op(pp, 0, 1, 0xD0, dest, ("reg", scratch))
        elif opname == "fnmadd":
            scratch = b.pick(excl)
            _mov_load(b, scratch, sop(r_sym, half), typ)
            b.emit_op(mul_pp, 0, 1, 0x5C, scratch, ("reg", dest))  # r - prod
            _mov_load(b, dest, ("reg", scratch), typ)
        elif opname == "fnmsub":
            b.emit_op(mul_pp, 0, 1, 0x58, dest, sop(r_sym, half))
            const = b.const_ps if typ in ("ps", "ss") else b.const_pd
            b.emit_op(0, 0, 1, 0x57, dest, ("rip", const))  # xorps sinal

    if scalar:
        if dec["L"]:
            raise _TrampFail("FMA escalar com L=1")
        # FMA escalar preserva MAXVL:32 do destino original; movss/sd já faz isso
        excl = {dest, src1} | _rm_regs(rm)
        sa = None
        if p_sym != "A":
            sa = b.pick(excl)
            excl.add(sa)
            _mov_load(b, sa, ("reg", dest), "ps")
        rm_is_old_dest = rm["kind"] == "reg" and rm["reg"] == dest and p_sym != "A"

        def s(sym: str):
            if sym == "A":
                return ("reg", dest) if p_sym == "A" else ("reg", sa)
            if sym == "C":
                return ("reg", sa) if rm_is_old_dest else _rm_low(rm)
            return ("reg", src1)

        if p_sym != "A":
            _mov_load(b, dest, s(p_sym), typ)
        b.emit_op(mul_pp, 0, 1, 0x59, dest, s(q_sym))
        r_op = s(r_sym)
        if opname == "fmadd":
            b.emit_op(mul_pp, 0, 1, 0x58, dest, r_op)
        elif opname == "fmsub":
            b.emit_op(mul_pp, 0, 1, 0x5C, dest, r_op)
        elif opname == "fnmadd":
            t = b.pick(excl)
            _mov_load(b, t, r_op, typ)                      # t = r
            b.emit_op(mul_pp, 0, 1, 0x5C, t, ("reg", dest)) # t = r - prod
            _mov_load(b, dest, ("reg", t), typ)
        elif opname == "fnmsub":
            b.emit_op(mul_pp, 0, 1, 0x58, dest, r_op)       # prod + r
            z = b.pick(excl)
            b.emit_op(1, 0, 1, 0xEF, z, ("reg", z))
            b.emit_op(mul_pp, 0, 1, 0x5C, z, ("reg", dest)) # z = -low(dest)
            _mov_load(b, dest, ("reg", z), typ)
        else:
            raise _TrampFail(f"{mnemonic}: FMA escalar {opname} não suportada")
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
        return False, "mul+add/sub escalar"
    if dec["L"] == 0:
        compute_half(0)
        _zero_shadow(b, dest, {dest, src1} | _rm_regs(rm))
    else:
        compute_half(0)
        _save_temp(b, dest)
        compute_half(1)
        _store_shadow(b, dest)
        _load_temp(b, dest)
    return False, "mul+add/sub (2×128)" if dec["L"] else "mul+add/sub"


_BINARY_EXTRA = {
    "vphaddw", "vphaddd", "vphaddsw", "vphsubw", "vphsubd", "vphsubsw",
    "vhaddps", "vhaddpd", "vhsubps", "vhsubpd", "vaddsubps", "vaddsubpd",
    "vpmuludq", "vpshufb", "vpmaddwd", "vpmaddubsw", "vpmulld", "vpmulhrsw",
}


def _tramp_category(dec: dict, mnemonic: str) -> str | None:
    m = mnemonic
    if m == "vzeroupper":
        return "zeroupper"
    if _FMA_RE.match(m):
        return "fma"
    if m in ("vmaskmovps", "vmaskmovpd", "vpmaskmovd", "vpmaskmovq"):
        return "maskload"
    if m == "vmovntdqa":
        return "move_load"
    if m in ("vinsertf128", "vinserti128"):
        return "insert128"
    if m in ("vextractf128", "vextracti128"):
        return "extract128"
    if m in ("vperm2f128", "vperm2i128"):
        return "perm2f128"
    if m in ("vpermq", "vpermpd"):
        return "perm4x64"
    if m in ("vpermps", "vpermd", "vpermilps", "vpermilpd"):
        return "permil_imm" if dec["map"] == 3 else "permvar"
    if m in ("vbroadcastss", "vbroadcastsd", "vpbroadcastb", "vpbroadcastw",
             "vpbroadcastd", "vpbroadcastq", "vbroadcastf128"):
        return "broadcast"
    if m in ("vmovmskps", "vmovmskpd", "vpmovmskb"):
        return "movmsk"
    if dec["map"] == 1 and dec["opcode"] == 0x12 and dec["pp"] == 3:
        return "move_load"  # movddup (tratado em _t_move_load)
    if dec["map"] == 1 and dec["opcode"] in (0x10, 0x28, 0x6F):
        return "move_load"
    if dec["map"] == 1 and dec["opcode"] in (0x11, 0x29, 0x7F):
        return "move_store"
    if dec["map"] == 1 and dec["opcode"] == 0x6E:
        return "move_gpr_load"
    if dec["map"] == 1 and dec["opcode"] == 0x7E:
        return "move_gpr_load" if dec["pp"] == 2 else "move_gpr_store"
    if m in _BINARY_EXTRA or m.startswith("vpinsr"):
        return "binary"
    kind = _vex_kind(dec["map"], dec["opcode"], dec["pp"])
    if kind == "three":
        return "binary"
    if kind in ("two", "unary_scalar", "mov_scalar"):
        return "unary"
    return None


_TEMPLATES = {
    "move_load": _t_move_load,
    "move_store": _t_move_store,
    "move_gpr_load": _t_move_gpr_load,
    "move_gpr_store": _t_move_gpr_store,
    "binary": _t_binary,
    "unary": _t_unary,
    "permil_imm": _t_permil_imm,
    "broadcast": _t_broadcast,
    "movmsk": _t_movmsk,
    "insert128": _t_insert128,
    "extract128": _t_extract128,
    "perm2f128": _t_perm2f128,
    "perm4x64": _t_perm4x64,
    "permvar": _t_permvar,
    "maskload": _t_maskload,
    "fma": _t_fma,
}

_NO_MODRM_OPS = {
    0x06, 0x07, 0x0E, 0x16, 0x17, 0x1E, 0x27, 0x2F, 0x37, 0x3F, 0x60, 0x61,
    0x98, 0x99, 0x9C, 0x9D, 0x9E, 0x9F, 0xA4, 0xA5, 0xA6, 0xA7, 0xAA, 0xAB,
    0xAC, 0xAD, 0xAE, 0xAF, 0xC3, 0xC9, 0xCC, 0xCF, 0xEC, 0xED, 0xEE, 0xEF,
    0xF1, 0xF4, 0xF5, 0xF8, 0xF9, 0xFA, 0xFB, 0xFC, 0xFD,
}


def _offset_to_vaddr(sections: list[dict], off: int) -> int | None:
    for s in sections:
        if s["addr"] and s["offset"] <= off < s["offset"] + s["size"]:
            return s["addr"] + (off - s["offset"])
    return None


def _legacy_rip_info(raw: bytes, fileoff: int):
    """(offset_do_disp, alvo_fileoff) se a instrução legada usa [rip+disp32], senão None."""
    i = 0
    while i < len(raw) and raw[i] in (0xF0, 0xF2, 0xF3, 0x66, 0x67, 0x64, 0x65,
                                      0x2E, 0x36, 0x3E, 0x26):
        i += 1
    if i < len(raw) and 0x40 <= raw[i] <= 0x4F:
        i += 1
    if i >= len(raw):
        return None
    if raw[i] == 0x0F:
        i += 1
        if i < len(raw) and raw[i] in (0x38, 0x3A):
            i += 1
        if i >= len(raw):
            return None
        i += 1  # opcode
    else:
        opcode = raw[i]
        i += 1
        if opcode in _NO_MODRM_OPS or 0x50 <= opcode <= 0x5F or \
                0x90 <= opcode <= 0x97 or 0xB8 <= opcode <= 0xBF or opcode >= 0xC8:
            return None
    if i >= len(raw):
        return None
    modrm = raw[i]
    if (modrm >> 6) == 0 and (modrm & 7) == 5 and i + 5 <= len(raw):
        (disp32,) = struct.unpack_from("<i", raw, i + 1)
        return (i + 1, fileoff + len(raw) + disp32)
    return None


def _emit_copy_next(b: _CaveBuilder, data: bytes, sections: list[dict],
                    next_off: int, next_len: int, next_mnemonic: str) -> None:
    """Emite uma cópia (traduzida se VEX) da próxima instrução na cave."""
    raw = data[next_off:next_off + next_len]
    if raw and raw[0] in (0xC4, 0xC5):
        plan, reason = _decode_vex(data, next_off, next_mnemonic)
        if plan is None:
            # seguinte também precisa de trampolim: executa o template dela aqui
            insn_va = _offset_to_vaddr(sections, next_off)
            dec2, reason2 = _decode_vex_full(data, next_off, next_mnemonic, insn_va or 0)
            if dec2 is None:
                raise _TrampFail(f"instrução seguinte sem tradução p/ roubar: {reason2}")
            if dec2.get("special") == "vzeroupper":
                return
            cat2 = _tramp_category(dec2, next_mnemonic)
            if cat2 is None or cat2 == "zeroupper":
                raise _TrampFail(f"instrução seguinte ({next_mnemonic}) sem template p/ roubar")
            _TEMPLATES[cat2](b, dec2, next_mnemonic)
            return
        legacy = plan["legacy_bytes"]
        if plan.get("legacy_rip_target_off") is not None:
            target_va = _offset_to_vaddr(sections, plan["legacy_rip_target_off"])
            if target_va is None:
                raise _TrampFail("alvo RIP da instrução seguinte fora das seções")
            doff = plan["legacy_disp_off"]
            b.emit_rip_head(legacy[:doff], target_va, legacy[doff + 4:])
        else:
            b.emit(legacy)
        return
    info = _legacy_rip_info(raw, next_off)
    if info is None:
        b.emit(raw)
        return
    doff, target_off = info
    target_va = _offset_to_vaddr(sections, target_off)
    if target_va is None:
        raise _TrampFail("alvo RIP da instrução seguinte fora das seções")
    b.emit_rip_head(raw[:doff], target_va, raw[doff + 4:])


# ---------- análise e patch ----------


def analyze_file(path: str | Path, do_scan: bool = True, translate: bool = True) -> dict:
    elf = parse_elf(path)
    host = host_isa_level()
    needed = elf["isa_needed_level"]
    scan = (
        scan_instructions(path, host)
        if do_scan
        else {"scanned": False, "unsupported": {}, "total": 0, "reason": "scan pulado (--no-scan)"}
    )
    translations = {"scanned": True, "eligible": [], "untranslatable": []}
    if translate and scan["unsupported"]:
        translations = plan_translations(path, host, elf)
    if translate:
        blocked = bool(translations["untranslatable"])
    else:
        blocked = bool(scan["unsupported"])
    if blocked:
        status = "bloqueado"
    elif translations["eligible"]:
        status = "patchável"
    elif needed is None:
        status = "sem-definição"
    elif needed <= host:
        status = "compatível"
    else:
        status = "patchável"
    return {
        **elf,
        "host_level": host,
        "status": status,
        "scan": scan,
        "translations": translations,
        "translate": translate,
        "size": os.path.getsize(path),
    }


def _remaining(a: dict) -> list[dict]:
    """Instruções que continuariam incompatíveis após o plano."""
    if a.get("translate"):
        return a["translations"]["untranslatable"]
    return [{"mnemonic": m} for m in a["scan"]["unsupported"]]


def format_report(a: dict) -> str:
    lines = [f"Arquivo: {a['path']} ({a['size']} bytes)"]
    if a["isa_needed_mask"] is None:
        lines.append("  ISA exigido pelo binário : (a nota não define ISA needed)")
    else:
        lines.append(
            f"  ISA exigido pelo binário : {LEVEL_NAMES.get(a['isa_needed_level'], a['isa_needed_level'])}"
            f" (mask={a['isa_needed_mask']:#b})"
        )
    lines.append(f"  Nível da sua CPU         : {LEVEL_NAMES.get(a['host_level'], a['host_level'])}")
    scan = a["scan"]
    if scan["scanned"]:
        lines.append(f"  Instruções escaneadas    : {scan['total']}")
        if scan["unsupported"]:
            lines.append("  ⚠ Instruções acima do nível da sua CPU:")
            for mn, (need, count, _ex) in sorted(scan["unsupported"].items()):
                lines.append(
                    f"      {mn} ×{count}  (exige {LEVEL_NAMES.get(need, need)})"
                )
        else:
            lines.append("  Instruções incompatíveis : nenhuma")
    elif scan["reason"]:
        lines.append(f"  Scan de instruções       : não realizado ({scan['reason']})")

    tr = a.get("translations") or {}
    eligible = tr.get("eligible") or []
    if eligible:
        approx = sum(1 for p in eligible if p["approximate"])
        lines.append(
            f"  Traduções VEX→legado     : {len(eligible)} instruções"
            + (f" ({approx} aproximadas: zeram os bits altos do registrador)"
               if approx else "")
        )
        agg = Counter((p["mnemonic"], p["legacy_mnemonic"]) for p in eligible)
        for (orig, legacy), count in sorted(agg.items()):
            lines.append(f"      {orig} → {legacy} ×{count}")
    if tr.get("cave"):
        cave = tr["cave"]
        ntramp = sum(1 for p in eligible if str(p.get("kind", "")).startswith("tramp_"))
        lines.append(
            f"  Trampolins               : {ntramp} em cave RX "
            f"VA {cave['va']:#x} ({len(cave['bytes'])}B), sombras BSS VA {cave['shadow_va']:#x}"
        )
    untrans = tr.get("untranslatable") or []
    if untrans and a.get("translate"):
        lines.append(f"  Sem tradução segura      : {len(untrans)} instrução(ões)")
        agg = Counter(p["mnemonic"] for p in untrans)
        for mn, count in sorted(agg.items()):
            reason = next(p["reason"] for p in untrans if p["mnemonic"] == mn)
            lines.append(f"      {mn} ×{count}  ({reason})")
    elif untrans and not a.get("translate"):
        lines.append("  Tradução desligada (--no-translate)")
    lines.append(f"  Status                   : {a['status']}")
    return "\n".join(lines)


def default_output_path(src: str | Path) -> Path:
    p = Path(src)
    stem = p.stem if p.suffix else p.name
    for i in range(1, 100):
        suffix = "-cpu" if i == 1 else f"-cpu{i}"
        cand = p.with_name(f"{stem}{suffix}{p.suffix}")
        if not cand.exists():
            return cand
    raise PatcherError("não achei nome de saída disponível (-cpu, -cpu2, ...)")


def _backup_path(src: Path) -> Path:
    for i in range(1, 100):
        cand = src.with_name(src.name + ".bak" if i == 1 else f"{src.name}.bak{i}")
        if not cand.exists():
            return cand
    raise PatcherError("não achei nome de backup disponível")


def patch_file(
    src: str | Path,
    output: str | Path | None = None,
    inplace: bool = False,
    force: bool = False,
    do_scan: bool = True,
    translate: bool = True,
) -> dict:
    a = analyze_file(src, do_scan=do_scan, translate=translate)
    scan = a["scan"]
    eligible = a["translations"]["eligible"] if translate else []
    remaining = _remaining(a)
    needed = a["isa_needed_level"]

    if remaining and not force:
        bad = ", ".join(sorted({p["mnemonic"] for p in remaining}))
        raise RefusedError(
            "recusado: restariam instruções que sua CPU não tem "
            f"({bad}). Patchear assim causaria 'Illegal instruction'. "
            "O jeito certo é recompilar com -march=x86-64 (ou usar --force por sua conta e risco).",
            unsupported=sorted({p["mnemonic"] for p in remaining}),
        )
    if needed is not None and needed > a["host_level"] and not scan["scanned"] and do_scan and not force:
        raise RefusedError(
            f"recusado: não consegui escanear as instruções ({scan['reason']}). "
            "Instale o binutils (objdump) ou use --force / --no-scan por sua conta e risco."
        )
    if not eligible and (needed is None or needed <= a["host_level"]):
        if needed is None:
            return {**a, "result": "sem-definição", "output": None,
                    "message": "a nota não define ISA needed e nada a traduzir"}
        return {**a, "result": "compatível", "output": None,
                "message": "já roda na sua CPU; nenhuma alteração necessária"}

    src_p = Path(src)
    out = src_p if inplace else (Path(output) if output else default_output_path(src_p))
    if output and out.exists() and not force:
        raise PatcherError(f"saída já existe: {out} (use --force para sobrescrever)")

    data = bytearray(src_p.read_bytes())
    for plan in sorted(eligible, key=lambda p: p["offset"]):
        off, new_bytes = plan["offset"], plan["bytes"]
        assert len(new_bytes) == plan["orig_len"]
        data[off:off + plan["orig_len"]] = new_bytes
    if needed is not None and needed > a["host_level"]:
        struct.pack_into("<I", data, a["isa_needed"]["data_offset"],
                         level_to_mask(a["host_level"]))

    cave = a["translations"].get("cave") if translate else None
    if cave:
        if len(data) < cave["file_off"]:
            data.extend(b"\x00" * (cave["file_off"] - len(data)))
        if len(data) != cave["file_off"]:
            raise PatcherError("layout da cave incompatível com o tamanho do arquivo")
        data.extend(cave["bytes"])
        phoff = a["e_phoff"]
        phsz = a["e_phentsize"] or 56
        struct.pack_into("<IIQQQQQQ", data, phoff + cave["phdr_index"] * phsz,
                         1, 5, cave["file_off"], cave["va"], cave["va"],
                         len(cave["bytes"]), len(cave["bytes"]), 0x1000)
        struct.pack_into("<Q", data, phoff + cave["rw_index"] * phsz + 40,
                         cave["rw_new_memsz"])

    out.parent.mkdir(parents=True, exist_ok=True)
    extra: dict = {}
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            dir=str(out.parent), prefix=".rtpatcher-", delete=False
        ) as tf:
            tf.write(data)
            tmp_path = Path(tf.name)
        shutil.copystat(src_p, tmp_path)

        verify = analyze_file(tmp_path, do_scan=do_scan, translate=translate)
        still = _remaining(verify) if do_scan else []
        if still and not force:
            bad = ", ".join(sorted({p["mnemonic"] for p in still}))
            raise RefusedError(
                f"recusado na verificação: ainda restam instruções incompatíveis ({bad})",
                unsupported=sorted({p["mnemonic"] for p in still}),
            )

        if inplace:
            backup = _backup_path(src_p)
            shutil.copy2(src_p, backup)
            extra["backup"] = str(backup)
        os.replace(tmp_path, out)
        tmp_path = None
    finally:
        if tmp_path is not None and tmp_path.exists():
            tmp_path.unlink()

    applied = [{k: v for k, v in p.items() if k != "bytes"} for p in eligible]
    parts: list[str] = []
    if needed is not None and needed > a["host_level"]:
        parts.append(
            f"ISA needed {needed} → {a['host_level']} (mask {a['isa_needed_mask']} → {level_to_mask(a['host_level'])})"
        )
    if eligible:
        approx = sum(1 for p in eligible if p["approximate"])
        parts.append(f"traduzidas {len(eligible)} instruções VEX→legado"
                     + (f" ({approx} aproximadas)" if approx else ""))
    if cave:
        ntramp = sum(1 for p in eligible if str(p.get("kind", "")).startswith("tramp_"))
        parts.append(f"{ntramp} via trampolim (cave RX de {len(cave['bytes'])}B + sombras no BSS)")
    if remaining and force:
        parts.append(f"⚠ restam {len(remaining)} instruções sem tradução (forçado)")
    return {
        **a, **extra, "result": "patcheado", "output": str(out),
        "translations_applied": applied,
        "message": "; ".join(parts) if parts else "patch aplicado",
    }


# ---------- GUI (GTK4) ----------


def launch_gui(initial_files: list[str]) -> int:
    try:
        import gi

        gi.require_version("Gtk", "4.0")
        from gi.repository import GLib, Gtk
    except Exception as exc:  # pragma: no cover - depende do ambiente
        print(f"GUI indisponível (precisa de GTK4/PyGObject): {exc}", file=sys.stderr)
        print("Use a CLI: rt-patcher [--dry-run] arquivo", file=sys.stderr)
        return 1

    import threading

    app = Gtk.Application(application_id="br.rtpatcher")
    holder: dict = {}

    def build(app: Gtk.Application) -> None:
        win = Gtk.ApplicationWindow(application=app, title="RT Patcher — binários x86-64 na sua CPU")
        win.set_default_size(720, 520)
        host = host_isa_level()
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        root.set_margin_top(14); root.set_margin_bottom(14)
        root.set_margin_start(14); root.set_margin_end(14)
        win.set_child(root)

        info = Gtk.Label()
        info.set_xalign(0)
        info.set_text(
            f"Sua CPU: {LEVEL_NAMES.get(host, host)}  •  "
            "baixa a exigência da nota ELF para esse nível e traduz AVX→SSE quando possível, sem QEMU."
        )
        info.add_css_class("dim-label")
        root.append(info)

        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        root.append(row)
        entry = Gtk.Entry()
        entry.set_hexpand(True)
        entry.set_placeholder_text("Caminho do binário (ex.: ~/Downloads/rt-v14)")
        if initial_files:
            entry.set_text(initial_files[0])
        row.append(entry)

        def log(text: str) -> None:
            buf = view.get_buffer()
            buf.insert(buf.get_end_iter(), text + "\n")

        def pick(_btn: Gtk.Button) -> None:
            chooser = Gtk.FileChooserNative.new(
                "Escolher binário", win, Gtk.FileChooserAction.OPEN, "_Abrir", "_Cancelar"
            )
            if chooser.run() == Gtk.ResponseType.ACCEPT and chooser.get_file():
                entry.set_text(chooser.get_file().get_path() or "")

        browse = Gtk.Button(label="Escolher…")
        browse.connect("clicked", pick)
        row.append(browse)

        buttons = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        root.append(buttons)
        btn_analyze = Gtk.Button(label="Analisar")
        btn_patch = Gtk.Button(label="Patchar (criar cópia -cpu)")
        btn_patch.add_css_class("suggested-action")
        buttons.append(btn_analyze)
        buttons.append(btn_patch)
        chk_inplace = Gtk.CheckButton(label="Substituir o original (.bak)")
        buttons.append(chk_inplace)
        chk_translate = Gtk.CheckButton(label="Traduzir AVX→legado")
        chk_translate.set_active(True)
        buttons.append(chk_translate)

        status = Gtk.Label()
        status.set_xalign(0)
        root.append(status)

        scroll = Gtk.ScrolledWindow()
        scroll.set_vexpand(True)
        view = Gtk.TextView()
        view.set_editable(False)
        view.set_monospace(True)
        view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        scroll.set_child(view)
        root.append(scroll)
        log(f"Pronto. CPU detectada: {LEVEL_NAMES.get(host, host)}.")
        log("Escolha um binário e clique em Analisar, ou direto em Patchar.")

        def current_path() -> str:
            return os.path.expanduser(entry.get_text().strip())

        def on_analyze(_btn: Gtk.Button) -> None:
            path = current_path()
            if not path:
                status.set_text("Escolha um arquivo primeiro.")
                return
            try:
                a = analyze_file(path, translate=chk_translate.get_active())
                log(format_report(a))
                status.set_text(f"Status: {a['status']}")
            except PatcherError as exc:
                log(f"ERRO: {exc}")
                status.set_text("Erro na análise.")

        def finish(ok: bool, payload) -> bool:
            btn_patch.set_sensitive(True)
            btn_analyze.set_sensitive(True)
            if ok:
                log(format_report(payload))
                log(f"✔ {payload['message']}")
                if payload.get("output"):
                    log(f"Saída: {payload['output']}")
                if payload.get("backup"):
                    log(f"Backup: {payload['backup']}")
                status.set_text(f"Status: {payload['result']}")
            else:
                log(f"ERRO: {payload}")
                status.set_text("Erro ao patchar.")
            return False

        def worker(path: str, inplace: bool, translate: bool) -> None:
            try:
                result = patch_file(path, inplace=inplace, translate=translate)
                GLib.idle_add(finish, True, result)
            except Exception as exc:  # noqa: BLE001 - repassa para a tela
                GLib.idle_add(finish, False, str(exc))

        def on_patch(_btn: Gtk.Button) -> None:
            path = current_path()
            if not path:
                status.set_text("Escolha um arquivo primeiro.")
                return
            btn_patch.set_sensitive(False)
            btn_analyze.set_sensitive(False)
            log(f"Patchando {path} …")
            threading.Thread(
                target=worker,
                args=(path, chk_inplace.get_active(), chk_translate.get_active()),
                daemon=True,
            ).start()

        btn_analyze.connect("clicked", on_analyze)
        btn_patch.connect("clicked", on_patch)
        holder["win"] = win
        win.present()

    app.connect("activate", build)
    return app.run()


# ---------- CLI ----------


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="rt-patcher",
        description="Baixa a exigência de ISA (x86-64-v2/v3/v4) da nota ELF "
                    "para o nível da sua CPU, sem QEMU — traduzindo AVX→legado "
                    "quando possível, com scan de segurança.",
    )
    parser.add_argument("files", nargs="*", help="binário(s) ELF x86-64 para analisar/patchear")
    parser.add_argument("-o", "--output", help="arquivo de saída (só com um único arquivo de entrada)")
    parser.add_argument("--inplace", action="store_true", help="patchear no lugar, com backup .bak")
    parser.add_argument("--dry-run", "--analisar", action="store_true", dest="dry_run",
                        help="só analisa e mostra o status, não escreve nada")
    parser.add_argument("--no-scan", action="store_true", help="pular o scan de instruções (objdump)")
    parser.add_argument("--translate", action=argparse.BooleanOptionalAction, default=True,
                        help="traduzir instruções VEX→legado quando possível (padrão); use --no-translate para desligar")
    parser.add_argument("--force", action="store_true",
                        help="aplica o que der mesmo com scan sujo/indisponível, ou sobrescreve a saída")
    parser.add_argument("--gui", action="store_true", help="abrir a janela GTK4")
    parser.add_argument("--version", action="version", version=f"rt-patcher {__version__}")
    args = parser.parse_args(argv)

    if args.output and len(args.files) != 1:
        parser.error("-o/--output exige exatamente um arquivo de entrada")
    if args.output and args.inplace:
        parser.error("-o/--output e --inplace são incompatíveis")

    if args.gui:
        return launch_gui(args.files)

    if not args.files:
        # Sem argumentos e com sessão gráfica: abre a janela.
        if os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"):
            return launch_gui([])
        parser.print_help()
        return 1

    worst = 0
    for name in args.files:
        try:
            if args.dry_run:
                a = analyze_file(name, do_scan=not args.no_scan, translate=args.translate)
                print(format_report(a))
                if a["status"] == "bloqueado":
                    worst = max(worst, 2)
                continue
            result = patch_file(
                name,
                output=args.output,
                inplace=args.inplace,
                force=args.force,
                do_scan=not args.no_scan,
                translate=args.translate,
            )
            print(format_report(result))
            print(f"✔ {result['message']}")
            if result.get("output"):
                print(f"Saída: {result['output']}")
            if result.get("backup"):
                print(f"Backup: {result['backup']}")
        except RefusedError as exc:
            print(f"Arquivo: {name}")
            print(f"✘ {exc}")
            worst = max(worst, 2)
        except PatcherError as exc:
            print(f"Arquivo: {name}")
            print(f"✘ ERRO: {exc}", file=sys.stderr)
            worst = max(worst, 1)
    return worst


if __name__ == "__main__":
    raise SystemExit(main())
