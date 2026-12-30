//! Detecção do nível de ISA do processador atual.

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicU8, Ordering};

/// Nível forçado por `--level` / `RT_PATCHER_LEVEL` (255 = usar a CPU real).
static FORCED_LEVEL: AtomicU8 = AtomicU8::new(0xFF);

pub fn set_forced_level(level: Option<u8>) {
    FORCED_LEVEL.store(level.unwrap_or(0xFF), Ordering::Relaxed);
}

pub fn forced_level() -> Option<u8> {
    let v = FORCED_LEVEL.load(Ordering::Relaxed);
    if v == 0xFF {
        None
    } else {
        Some(v)
    }
}

fn level_flags(level: u8) -> &'static [&'static str] {
    match level {
        1 => &[
            "cmov", "cx8", "fpu", "fxsr", "mmx", "sse", "sse2", "syscall",
        ],
        2 => &[
            "cx16", "lahf_lm", "popcnt", "pni", "ssse3", "sse4_1", "sse4_2",
        ],
        3 => &[
            "avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "lzcnt", "movbe",
        ],
        4 => &["avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl"],
        _ => &[],
    }
}

pub fn cpu_flags() -> HashSet<String> {
    let mut flags = HashSet::new();
    let text = match fs::read_to_string("/proc/cpuinfo") {
        Ok(t) => t,
        Err(_) => return flags,
    };
    for line in text.lines() {
        if line.starts_with("flags") {
            if let Some((_, values)) = line.split_once(':') {
                for f in values.split_whitespace() {
                    flags.insert(f.to_string());
                }
            }
            return flags;
        }
    }
    flags
}

pub fn supported_flags() -> HashSet<String> {
    if let Some(level) = forced_level() {
        return (1..=level)
            .flat_map(level_flags)
            .map(|flag| (*flag).to_string())
            .collect();
    }
    cpu_flags()
}

pub fn host_isa_level_with(flags: &HashSet<String>) -> u8 {
    let mut level = 0u8;
    for lvl in 1..=4u8 {
        if lvl == 3 && !(flags.contains("osxsave") || flags.contains("xsave")) {
            break;
        }
        let need = level_flags(lvl);
        if need.iter().all(|f| flags.contains(*f)) {
            level = lvl;
        } else {
            break;
        }
    }
    level
}

pub fn host_isa_level() -> u8 {
    match forced_level() {
        Some(l) => l,
        None => host_isa_level_with(&cpu_flags()),
    }
}

pub fn host_has(flag: &str) -> bool {
    supported_flags().contains(flag)
}
