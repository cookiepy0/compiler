//! Pequenos utilitários compartilhados.

use std::collections::HashSet;

pub fn align(value: usize, alignment: usize) -> usize {
    (value + alignment - 1) & !(alignment - 1)
}

pub fn align_up(value: u64, alignment: u64) -> u64 {
    (value + alignment - 1) & !(alignment - 1)
}

pub fn mask_to_level(mask: u32) -> u8 {
    let mut lvl = 0u8;
    for i in 0..4 {
        if mask & (1 << i) != 0 {
            lvl = i + 1;
        }
    }
    lvl
}

pub fn level_to_mask(level: u8) -> u32 {
    if level > 0 {
        (1u32 << level) - 1
    } else {
        0
    }
}

pub fn level_name(level: u8) -> String {
    match level {
        0 => "abaixo de x86-64 baseline".to_string(),
        1 => "x86-64 baseline (v1)".to_string(),
        2 => "x86-64-v2".to_string(),
        3 => "x86-64-v3".to_string(),
        4 => "x86-64-v4".to_string(),
        other => other.to_string(),
    }
}

pub fn set(items: &[u8]) -> HashSet<u8> {
    items.iter().copied().collect()
}

pub fn rd16(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?))
}

pub fn rd32(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

pub fn rd64(data: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(off..off + 8)?.try_into().ok()?))
}

pub fn wr32(data: &mut [u8], off: usize, value: u32) {
    if off + 4 <= data.len() {
        data[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }
}

pub fn wr64(data: &mut [u8], off: usize, value: u64) {
    if off + 8 <= data.len() {
        data[off..off + 8].copy_from_slice(&value.to_le_bytes());
    }
}
