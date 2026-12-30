//! Scan de instruções x86-64 com o decoder iced-x86.

use std::collections::{BTreeMap, HashMap, HashSet};

use iced_x86::{CpuidFeature, Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic};

use crate::cpu;
use crate::elf::{ElfInfo, Segment};

#[derive(Clone, Copy, Debug)]
pub struct InsnRef<'a> {
    pub addr: u64,
    pub len: usize,
    pub mnemonic: &'a str,
    pub operands: &'a str,
    pub text: &'a str,
}

#[derive(Clone, Debug, Default)]
pub struct Unsupported {
    pub need: u8,
    pub feature: Option<String>,
    pub count: usize,
    pub example: String,
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub scanned: bool,
    pub unsupported: BTreeMap<String, Unsupported>,
    pub total: usize,
    pub reason: String,
}

const V2_MNEMONICS: &[&str] = &[
    "popcnt",
    "addsubpd",
    "addsubps",
    "haddpd",
    "haddps",
    "hsubpd",
    "hsubps",
    "lddqu",
    "movddup",
    "movshdup",
    "movsldup",
    "crc32",
    "cmpxchg16b",
    "lahf",
    "sahf",
    "pabsb",
    "pabsd",
    "pabsw",
    "palignr",
    "pmaxsb",
    "pmaxsd",
    "pmaxud",
    "pmaxuw",
    "pminsb",
    "pminsd",
    "pminud",
    "pminuw",
    "pmaddubsw",
    "pmulhrsw",
    "phaddd",
    "phaddsw",
    "phaddw",
    "phsubd",
    "phsubsw",
    "phsubw",
    "pshufb",
    "psignb",
    "psignd",
    "psignw",
    "pcmpeqq",
    "packusdw",
    "pmuldq",
    "pmulld",
    "ptest",
    "pmovsxbw",
    "pmovsxbd",
    "pmovsxbq",
    "pmovsxwd",
    "pmovsxwq",
    "pmovsxdq",
    "pmovzxbw",
    "pmovzxbd",
    "pmovzxbq",
    "pmovzxwd",
    "pmovzxwq",
    "pmovzxdq",
    "pinsrb",
    "pinsrd",
    "pinsrq",
    "pextrb",
    "pextrd",
    "pextrq",
    "extractps",
    "insertps",
    "roundps",
    "roundpd",
    "roundss",
    "roundsd",
    "blendps",
    "blendpd",
    "blendvps",
    "blendvpd",
    "pblendw",
    "pblendvb",
    "dpps",
    "dppd",
    "mpsadbw",
    "phminposuw",
    "pcmpestri",
    "pcmpestrm",
    "pcmpistri",
    "pcmpistrm",
    "pcmpgtq",
    "movntdqa",
];

const V3_MNEMONICS: &[&str] = &[
    "lzcnt",
    "movbe",
    "tzcnt",
    "bextr",
    "blsi",
    "blsr",
    "blsmsk",
    "bzhi",
    "mulx",
    "pdep",
    "pext",
    "rorx",
    "sarx",
    "shlx",
    "shrx",
    "andn",
    "vcvtph2ps",
    "vcvtps2ph",
];

const EXTRA_ABOVE_BASELINE: &[&str] = &[
    "aesenc",
    "aesdec",
    "aesenclast",
    "aesdeclast",
    "aesimc",
    "aeskeygenassist",
    "pclmulqdq",
    "vpclmulqdq",
    "adcx",
    "adox",
    "rdpid",
    "rdrand",
    "rdseed",
    "sha1rnds4",
    "sha1nexte",
    "sha1msg1",
    "sha1msg2",
    "sha256rnds2",
    "sha256msg1",
    "sha256msg2",
];

pub fn required_feature(mnemonic: &str) -> Option<&'static str> {
    match mnemonic {
        "aesenc" | "aesdec" | "aesenclast" | "aesdeclast" | "aesimc" | "aeskeygenassist" => {
            Some("aes")
        }
        "pclmulqdq" => Some("pclmulqdq"),
        "vpclmulqdq" => Some("vpclmulqdq"),
        "adcx" | "adox" => Some("adx"),
        "rdpid" => Some("rdpid"),
        "rdrand" => Some("rdrand"),
        "rdseed" => Some("rdseed"),
        "sha1rnds4" | "sha1nexte" | "sha1msg1" | "sha1msg2" | "sha256rnds2" | "sha256msg1"
        | "sha256msg2" => Some("sha_ni"),
        _ => None,
    }
}

fn cpuid_feature_flag(feature: CpuidFeature) -> Option<&'static str> {
    match feature {
        CpuidFeature::ADX => Some("adx"),
        CpuidFeature::AES => Some("aes"),
        CpuidFeature::AVX => Some("avx"),
        CpuidFeature::AVX2 => Some("avx2"),
        CpuidFeature::AVX512_4FMAPS => Some("avx512_4fmaps"),
        CpuidFeature::AVX512_4VNNIW => Some("avx512_4vnniw"),
        CpuidFeature::AVX512_BF16 => Some("avx512_bf16"),
        CpuidFeature::AVX512_BITALG => Some("avx512_bitalg"),
        CpuidFeature::AVX512_IFMA => Some("avx512_ifma"),
        CpuidFeature::AVX512_VBMI => Some("avx512_vbmi"),
        CpuidFeature::AVX512_VBMI2 => Some("avx512_vbmi2"),
        CpuidFeature::AVX512_VNNI => Some("avx512_vnni"),
        CpuidFeature::AVX512_VP2INTERSECT => Some("avx512_vp2intersect"),
        CpuidFeature::AVX512_VPOPCNTDQ => Some("avx512_vpopcntdq"),
        CpuidFeature::AVX512BW => Some("avx512bw"),
        CpuidFeature::AVX512CD => Some("avx512cd"),
        CpuidFeature::AVX512DQ => Some("avx512dq"),
        CpuidFeature::AVX512ER => Some("avx512er"),
        CpuidFeature::AVX512F => Some("avx512f"),
        CpuidFeature::AVX512PF => Some("avx512pf"),
        CpuidFeature::AVX512VL => Some("avx512vl"),
        CpuidFeature::BMI1 => Some("bmi1"),
        CpuidFeature::BMI2 => Some("bmi2"),
        CpuidFeature::CET_IBT => Some("ibt"),
        CpuidFeature::CET_SS => Some("shstk"),
        CpuidFeature::CLDEMOTE => Some("cldemote"),
        CpuidFeature::CLFLUSHOPT => Some("clflushopt"),
        CpuidFeature::CLFSH => Some("clflush"),
        CpuidFeature::CLWB => Some("clwb"),
        CpuidFeature::CLZERO => Some("clzero"),
        CpuidFeature::CMOV => Some("cmov"),
        CpuidFeature::CMPXCHG16B => Some("cx16"),
        CpuidFeature::CX8 => Some("cx8"),
        CpuidFeature::D3NOW => Some("3dnow"),
        CpuidFeature::D3NOWEXT => Some("3dnowext"),
        CpuidFeature::ENQCMD => Some("enqcmd"),
        CpuidFeature::F16C => Some("f16c"),
        CpuidFeature::FMA => Some("fma"),
        CpuidFeature::FMA4 => Some("fma4"),
        CpuidFeature::FPU | CpuidFeature::FPU287 | CpuidFeature::FPU387 => Some("fpu"),
        CpuidFeature::FSGSBASE => Some("fsgsbase"),
        CpuidFeature::FXSR => Some("fxsr"),
        CpuidFeature::GFNI => Some("gfni"),
        CpuidFeature::HLE => Some("hle"),
        CpuidFeature::INVPCID => Some("invpcid"),
        CpuidFeature::LZCNT => Some("lzcnt"),
        CpuidFeature::MMX => Some("mmx"),
        CpuidFeature::MONITOR => Some("monitor"),
        CpuidFeature::MONITORX => Some("monitorx"),
        CpuidFeature::MOVBE => Some("movbe"),
        CpuidFeature::MOVDIR64B => Some("movdir64b"),
        CpuidFeature::MOVDIRI => Some("movdiri"),
        CpuidFeature::MPX => Some("mpx"),
        CpuidFeature::PCLMULQDQ => Some("pclmulqdq"),
        CpuidFeature::PCONFIG => Some("pconfig"),
        CpuidFeature::PKU => Some("pku"),
        CpuidFeature::PADLOCK_ACE => Some("ace"),
        CpuidFeature::PADLOCK_PHE => Some("phe"),
        CpuidFeature::PADLOCK_PMM => Some("pmm"),
        CpuidFeature::PADLOCK_RNG => Some("rng"),
        CpuidFeature::POPCNT => Some("popcnt"),
        CpuidFeature::PREFETCHW => Some("prefetchw"),
        CpuidFeature::PREFETCHWT1 => Some("prefetchwt1"),
        CpuidFeature::PTWRITE => Some("ptwrite"),
        CpuidFeature::RDPID => Some("rdpid"),
        CpuidFeature::RDPRU => Some("rdpru"),
        CpuidFeature::RDRAND => Some("rdrand"),
        CpuidFeature::RDSEED => Some("rdseed"),
        CpuidFeature::RDTSCP => Some("rdtscp"),
        CpuidFeature::RTM => Some("rtm"),
        CpuidFeature::SEP => Some("sep"),
        CpuidFeature::SHA => Some("sha_ni"),
        CpuidFeature::SMAP => Some("smap"),
        CpuidFeature::SMX => Some("smx"),
        CpuidFeature::SSE => Some("sse"),
        CpuidFeature::SSE2 => Some("sse2"),
        CpuidFeature::SSE3 => Some("pni"),
        CpuidFeature::SSE4_1 => Some("sse4_1"),
        CpuidFeature::SSE4_2 => Some("sse4_2"),
        CpuidFeature::SSE4A => Some("sse4a"),
        CpuidFeature::SSSE3 => Some("ssse3"),
        CpuidFeature::SVM => Some("svm"),
        CpuidFeature::SYSCALL => Some("syscall"),
        CpuidFeature::TBM => Some("tbm"),
        CpuidFeature::TSC => Some("tsc"),
        CpuidFeature::VAES => Some("vaes"),
        CpuidFeature::VPCLMULQDQ => Some("vpclmulqdq"),
        CpuidFeature::WAITPKG => Some("waitpkg"),
        CpuidFeature::WBNOINVD => Some("wbnoinvd"),
        CpuidFeature::XOP => Some("xop"),
        CpuidFeature::XSAVE => Some("xsave"),
        CpuidFeature::XSAVEC => Some("xsavec"),
        CpuidFeature::XSAVEOPT => Some("xsaveopt"),
        CpuidFeature::XSAVES => Some("xsaves"),
        CpuidFeature::AVX_VNNI => Some("avx_vnni"),
        CpuidFeature::AVX512_FP16 => Some("avx512_fp16"),
        CpuidFeature::AMX_BF16 => Some("amx_bf16"),
        CpuidFeature::AMX_TILE => Some("amx_tile"),
        CpuidFeature::AMX_INT8 => Some("amx_int8"),
        CpuidFeature::UINTR => Some("uintr"),
        CpuidFeature::AVX_IFMA => Some("avx_ifma"),
        CpuidFeature::AVX_NE_CONVERT => Some("avx_ne_convert"),
        CpuidFeature::AVX_VNNI_INT8 => Some("avx_vnni_int8"),
        CpuidFeature::AMX_FP16 => Some("amx_fp16"),
        CpuidFeature::CMPCCXADD => Some("cmpccxadd"),
        CpuidFeature::AMX_COMPLEX => Some("amx_complex"),
        CpuidFeature::SHA512 => Some("sha512"),
        CpuidFeature::SM3 => Some("sm3"),
        CpuidFeature::SM4 => Some("sm4"),
        CpuidFeature::TSE => Some("tse"),
        CpuidFeature::AVX_VNNI_INT16 => Some("avx_vnni_int16"),
        _ => None,
    }
}

fn cpuid_feature_supported(feature: CpuidFeature, flags: &HashSet<String>) -> bool {
    if let Some(flag) = cpuid_feature_flag(feature) {
        return flags.contains(flag) || (feature == CpuidFeature::LZCNT && flags.contains("abm"));
    }
    match feature {
        CpuidFeature::INTEL8086
        | CpuidFeature::INTEL8086_ONLY
        | CpuidFeature::INTEL186
        | CpuidFeature::INTEL286
        | CpuidFeature::INTEL286_ONLY
        | CpuidFeature::INTEL386
        | CpuidFeature::INTEL386_ONLY
        | CpuidFeature::INTEL386_A0_ONLY
        | CpuidFeature::INTEL486
        | CpuidFeature::INTEL486_A_ONLY
        | CpuidFeature::X64
        | CpuidFeature::CPUID
        | CpuidFeature::MULTIBYTENOP
        | CpuidFeature::PAUSE
        | CpuidFeature::RDPMC => true,
        CpuidFeature::HLE_or_RTM => flags.contains("hle") || flags.contains("rtm"),
        CpuidFeature::SKINIT_or_SVM => flags.contains("skinit") || flags.contains("svm"),
        _ => {
            let name = format!("{feature:?}").to_ascii_lowercase();
            flags.contains(&name)
        }
    }
}

fn cpuid_feature_name(feature: CpuidFeature) -> String {
    cpuid_feature_flag(feature)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{feature:?}").to_ascii_lowercase())
}

const AVX_PREFIXES: &[&str] = &[
    "vmov",
    "vadd",
    "vsub",
    "vmul",
    "vdiv",
    "vsqrt",
    "vcvt",
    "vperm",
    "vinsert",
    "vextract",
    "vbroadcast",
    "vshuffle",
    "vblend",
    "vround",
    "vdpps",
    "vdppd",
    "vmpsadbw",
    "vptest",
    "vpmovsx",
    "vpmovzx",
    "vpinsr",
    "vpextr",
    "vexpand",
    "vcompress",
    "vgather",
    "vfmadd",
    "vfmsub",
    "vfnmadd",
    "vfnmsub",
    "vrcp",
    "vrsq",
    "vxor",
    "vand",
    "vor",
    "vpcmpeq",
    "vpackus",
    "vpmuldq",
    "vpermil",
    "vpblend",
    "vzeroall",
    "vzeroupper",
];

const VEX_EXEMPT: &[&str] = &[
    "verr", "verw", "vmcall", "vmlaunch", "vmresume", "vmxoff", "vmxon", "vmmcall",
];

fn has_k_mask(operands: &str) -> bool {
    let bytes = operands.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%' && bytes.get(i + 1) == Some(&b'k') {
            if let Some(c) = bytes.get(i + 2) {
                if c.is_ascii_digit() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn required_level(mnemonic: &str, operands: &str) -> u8 {
    if operands.contains("%zmm") || has_k_mask(operands) {
        return 4;
    }
    if V3_MNEMONICS.contains(&mnemonic) {
        return 3;
    }
    if AVX_PREFIXES.iter().any(|p| mnemonic.starts_with(p)) || operands.contains("%ymm") {
        return 3;
    }
    if V2_MNEMONICS.contains(&mnemonic) {
        return 2;
    }
    if EXTRA_ABOVE_BASELINE.contains(&mnemonic) {
        return 1;
    }
    if mnemonic.starts_with('v') && !VEX_EXEMPT.contains(&mnemonic) {
        return 3;
    }
    1
}

/// Quebra uma linha do objdump: "  401000:\tvmovsd %xmm0,%xmm1\t# ..."
#[cfg(test)]
fn parse_line(line: &str) -> Option<InsnRef<'_>> {
    let trimmed = line.trim_start();
    let (addr_text, rest) = trimmed.split_once(':')?;
    let addr = u64::from_str_radix(addr_text.trim(), 16).ok()?;
    let rest = rest.trim();
    let (mnemonic, operands) = match rest.split_once(char::is_whitespace) {
        Some((m, o)) => (m.trim(), o.trim()),
        None => (rest, ""),
    };
    if mnemonic.is_empty()
        || mnemonic.starts_with('<')
        || !mnemonic.as_bytes()[0].is_ascii_alphabetic()
    {
        return None;
    }
    Some(InsnRef {
        addr,
        len: 0,
        mnemonic,
        operands,
        text: trimmed,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use iced_x86::{CpuidFeature, Decoder, DecoderOptions};

    use crate::elf::{ElfInfo, Section, Segment};

    use super::{executable_ranges, missing_cpuid_feature, parse_line, required_level};

    #[test]
    fn recognizes_sse41_and_sse42_instruction_families_as_v2() {
        for mnemonic in [
            "pblendw",
            "pmulld",
            "pmovzxbd",
            "crc32",
            "pcmpestri",
            "pcmpgtq",
            "phaddd",
            "sahf",
            "cmpxchg16b",
        ] {
            assert_eq!(required_level(mnemonic, ""), 2, "{mnemonic}");
        }
    }

    #[test]
    fn ignores_symbol_headers_as_instructions() {
        assert!(parse_line("  401000 <entry_point>:").is_none());
        assert!(parse_line("  401000:\tcrc32 %eax,%eax").is_some());
    }

    #[test]
    fn treats_optional_instruction_sets_separately_from_x86_64_levels() {
        assert_eq!(required_level("aesenc", ""), 1);
        assert_eq!(super::required_feature("aesenc"), Some("aes"));
        assert_eq!(required_level("pminud", ""), 2);
    }

    #[test]
    fn scans_executable_sections_and_appended_cave_without_decoding_segment_padding() {
        let data = vec![0u8; 0x203];
        let elf = ElfInfo {
            sections: vec![
                Section {
                    stype: 1,
                    offset: 0x100,
                    addr: 0x1000,
                    size: 4,
                    flags: 0x6,
                    ..Default::default()
                },
                Section {
                    stype: 1,
                    offset: 0x180,
                    addr: 0x2080,
                    size: 8,
                    flags: 0x2,
                    ..Default::default()
                },
            ],
            segments: vec![
                Segment {
                    index: 0,
                    ptype: 1,
                    flags: 5,
                    offset: 0x100,
                    vaddr: 0x1000,
                    filesz: 0x80,
                    memsz: 0x80,
                    ..Default::default()
                },
                Segment {
                    index: 1,
                    ptype: 1,
                    flags: 4,
                    offset: 0x180,
                    vaddr: 0x2000,
                    filesz: 0x40,
                    memsz: 0x40,
                    ..Default::default()
                },
                Segment {
                    index: 2,
                    ptype: 1,
                    flags: 5,
                    offset: 0x200,
                    vaddr: 0x3000,
                    filesz: 3,
                    memsz: 3,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let ranges = executable_ranges(&data, &elf).unwrap();
        assert_eq!(ranges.len(), 2);
        assert_eq!((ranges[0].offset, ranges[0].size), (0x100, 4));
        assert_eq!((ranges[1].offset, ranges[1].size), (0x200, 3));
    }

    #[test]
    fn endbr_is_safe_without_ibt_support() {
        let mut decoder = Decoder::with_ip(64, &[0xf3, 0x0f, 0x1e, 0xfa], 0, DecoderOptions::NONE);
        let instruction = decoder.decode();
        assert_eq!(missing_cpuid_feature(&instruction, &HashSet::new()), None);
    }

    #[test]
    fn vendor_specific_features_require_a_matching_host_flag() {
        assert!(!super::cpuid_feature_supported(
            CpuidFeature::PADLOCK_ACE,
            &HashSet::new()
        ));
        assert!(super::cpuid_feature_supported(
            CpuidFeature::PADLOCK_ACE,
            &HashSet::from(["ace".to_string()])
        ));
    }
}

#[derive(Clone, Copy)]
struct CodeRange {
    offset: usize,
    size: usize,
    addr: u64,
}

fn executable_ranges(data: &[u8], elf: &ElfInfo) -> Result<Vec<CodeRange>, String> {
    let mut ranges = Vec::new();
    for section in &elf.sections {
        if section.flags & 0x4 == 0 || section.size == 0 {
            continue;
        }
        let offset = usize::try_from(section.offset)
            .map_err(|_| "offset de seção executável não cabe no host")?;
        let size = usize::try_from(section.size)
            .map_err(|_| "seção executável grande demais para o host")?;
        let end = offset
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or("seção executável excede o arquivo ELF")?;
        ranges.push(CodeRange {
            offset,
            size: end - offset,
            addr: section.addr,
        });
    }
    ranges.sort_by_key(|range| range.offset);
    for pair in ranges.windows(2) {
        let left_end = pair[0]
            .offset
            .checked_add(pair[0].size)
            .ok_or("range de seção executável inválido")?;
        if left_end > pair[1].offset {
            return Err("seções executáveis ELF se sobrepõem".to_string());
        }
    }

    let max_section_end = elf
        .sections
        .iter()
        .filter(|section| section.stype != 8)
        .filter_map(|section| section.offset.checked_add(section.size))
        .max()
        .unwrap_or(0);
    let loads: Vec<&Segment> = elf
        .segments
        .iter()
        .filter(|segment| segment.ptype == 1)
        .collect();
    for segment in loads.iter().copied().filter(|segment| {
        segment.flags & 1 != 0 && segment.filesz != 0 && segment.offset > max_section_end
    }) {
        let is_appended_load = loads
            .iter()
            .copied()
            .filter(|other| other.index != segment.index)
            .all(|other| {
                segment.offset >= other.offset.saturating_add(other.filesz)
                    && segment.vaddr >= other.vaddr.saturating_add(other.memsz)
            });
        if !is_appended_load {
            continue;
        }
        let offset = usize::try_from(segment.offset)
            .map_err(|_| "offset de segmento executável não cabe no host")?;
        let size = usize::try_from(segment.filesz)
            .map_err(|_| "segmento executável grande demais para o host")?;
        let end = offset
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or("segmento executável excede o arquivo ELF")?;
        ranges.push(CodeRange {
            offset,
            size: end - offset,
            addr: segment.vaddr,
        });
    }
    ranges.sort_by_key(|range| range.addr);
    if ranges.is_empty() {
        return Err("ELF não possui ranges de código executável para decodificar".to_string());
    }
    Ok(ranges)
}

fn instruction_name(mnemonic: Mnemonic) -> String {
    format!("{mnemonic:?}").to_ascii_lowercase()
}

fn missing_cpuid_feature(instruction: &Instruction, flags: &HashSet<String>) -> Option<String> {
    if matches!(
        instruction.mnemonic(),
        Mnemonic::Endbr32 | Mnemonic::Endbr64
    ) {
        return None;
    }
    instruction
        .cpuid_features()
        .iter()
        .copied()
        .find(|feature| !cpuid_feature_supported(*feature, flags))
        .map(cpuid_feature_name)
}

pub fn scan_elf_with<F>(data: &[u8], elf: &ElfInfo, host_level: u8, mut translate: F) -> Scan
where
    F: FnMut(&InsnRef<'_>) -> bool,
{
    let ranges = match executable_ranges(data, elf) {
        Ok(ranges) => ranges,
        Err(reason) => {
            return Scan {
                reason,
                ..Default::default()
            }
        }
    };
    let flags = cpu::supported_flags();
    let mut unsupported: BTreeMap<String, Unsupported> = BTreeMap::new();
    let mut total = 0usize;
    for range in ranges {
        let Some(end) = range.offset.checked_add(range.size) else {
            return Scan {
                reason: "range de código executável inválido".to_string(),
                ..Default::default()
            };
        };
        let Some(bytes) = data.get(range.offset..end) else {
            return Scan {
                reason: "range de código executável excede o ELF".to_string(),
                ..Default::default()
            };
        };
        let mut decoder = Decoder::with_ip(64, bytes, range.addr, DecoderOptions::NONE);
        while decoder.can_decode() {
            let instruction = decoder.decode();
            let length = instruction.len();
            if length == 0 || length > 15 {
                return Scan {
                    reason: format!(
                        "decoder retornou tamanho inválido em {:#x}",
                        instruction.ip()
                    ),
                    ..Default::default()
                };
            }
            total += 1;
            let addr = instruction.ip();
            if instruction.code() == iced_x86::Code::INVALID {
                let entry = unsupported
                    .entry("invalid-encoding".to_string())
                    .or_insert_with(|| Unsupported {
                        need: 4,
                        feature: Some("encoding x86 inválido".to_string()),
                        count: 0,
                        example: format!("{addr:#x}: bytes inválidos"),
                    });
                entry.count += 1;
                continue;
            }

            let missing_feature = missing_cpuid_feature(&instruction, &flags);
            let name = if missing_feature.is_some() || instruction.cpuid_features().is_empty() {
                Some(instruction_name(instruction.mnemonic()))
            } else {
                None
            };
            let need = name
                .as_deref()
                .map(|name| required_level(name, ""))
                .unwrap_or(1);
            let missing_level = instruction.cpuid_features().is_empty() && need > host_level;
            if missing_feature.is_none() && !missing_level {
                continue;
            }
            let mnemonic = name.unwrap_or_else(|| instruction_name(instruction.mnemonic()));
            let text = format!("{addr:#x}: {mnemonic}");
            let insn = InsnRef {
                addr,
                len: length,
                mnemonic: &mnemonic,
                operands: "",
                text: &text,
            };
            if translate(&insn) {
                continue;
            }
            let entry = unsupported
                .entry(mnemonic.clone())
                .or_insert_with(|| Unsupported {
                    need,
                    feature: missing_feature,
                    count: 0,
                    example: text,
                });
            entry.count += 1;
        }
    }
    Scan {
        scanned: true,
        unsupported,
        total,
        reason: String::new(),
    }
}

pub fn scan_elf(data: &[u8], elf: &ElfInfo, host_level: u8) -> Scan {
    scan_elf_with(data, elf, host_level, |_| false)
}

/// Direct branch/call targets plus decoded instruction bytes immediately
/// preceding each requested address (oldest first, at most 16 bytes).
pub fn collect_code_flow(
    data: &[u8],
    elf: &ElfInfo,
    interested: &HashSet<u64>,
) -> Result<(HashSet<u64>, HashMap<u64, Vec<(u64, Vec<u8>)>>), String> {
    let ranges = executable_ranges(data, elf)?;
    let mut targets = HashSet::new();
    let mut previous: HashMap<u64, Vec<(u64, Vec<u8>)>> = HashMap::new();
    for range in ranges {
        let end = range
            .offset
            .checked_add(range.size)
            .ok_or("range executável inválido")?;
        let bytes = data
            .get(range.offset..end)
            .ok_or("range executável excede o ELF")?;
        let mut decoder = Decoder::with_ip(64, bytes, range.addr, DecoderOptions::NONE);
        let mut history: Vec<(u64, usize)> = Vec::new();
        while decoder.can_decode() {
            let instr = decoder.decode();
            if instr.code() == iced_x86::Code::INVALID {
                continue;
            }
            let addr = instr.ip();
            let length = instr.len();
            if interested.contains(&addr) {
                let mut chosen = Vec::new();
                let mut total_back = 0usize;
                for (paddr, plen) in history.iter().rev() {
                    let start = (paddr - range.addr) as usize;
                    let Some(raw) = bytes.get(start..start + plen) else {
                        break;
                    };
                    chosen.push((*paddr, raw.to_vec()));
                    total_back += *plen;
                    if total_back >= 16 {
                        break;
                    }
                }
                chosen.reverse();
                previous.insert(addr, chosen);
            }
            history.push((addr, length));
            if history.len() > 32 {
                history.remove(0);
            }
            if matches!(
                instr.flow_control(),
                FlowControl::UnconditionalBranch
                    | FlowControl::IndirectBranch
                    | FlowControl::ConditionalBranch
                    | FlowControl::Call
                    | FlowControl::IndirectCall
            ) {
                let target = instr.near_branch_target();
                if target != 0 {
                    targets.insert(target);
                }
            }
        }
    }
    Ok((targets, previous))
}

/// Collects direct branch/call targets from all executable ranges.
pub fn collect_branch_targets(data: &[u8], elf: &ElfInfo) -> Result<HashSet<u64>, String> {
    let ranges = executable_ranges(data, elf)?;
    let mut targets = HashSet::new();
    for range in ranges {
        let end = range
            .offset
            .checked_add(range.size)
            .ok_or("range executável inválido")?;
        let bytes = data
            .get(range.offset..end)
            .ok_or("range executável excede o ELF")?;
        let mut decoder = Decoder::with_ip(64, bytes, range.addr, DecoderOptions::NONE);
        while decoder.can_decode() {
            let instr = decoder.decode();
            if instr.code() == iced_x86::Code::INVALID {
                continue;
            }
            if matches!(
                instr.flow_control(),
                FlowControl::UnconditionalBranch
                    | FlowControl::IndirectBranch
                    | FlowControl::ConditionalBranch
                    | FlowControl::Call
                    | FlowControl::IndirectCall
            ) {
                let target = instr.near_branch_target();
                if target != 0 {
                    targets.insert(target);
                }
            }
        }
    }
    Ok(targets)
}

/// True when the instruction is already valid on the baseline target level.
pub fn instruction_fits_level1(instr: &Instruction) -> bool {
    let flags = cpu::supported_flags();
    if missing_cpuid_feature(instr, &flags).is_some() {
        return false;
    }
    let name = instruction_name(instr.mnemonic());
    !instr.cpuid_features().is_empty() || required_level(&name, "") <= 1
}
