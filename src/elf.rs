//! Leitura do ELF: seções, segmentos e a nota `.note.gnu.property`.

use crate::util::*;

pub const GNU_PROPERTY_X86_ISA_1_NEEDED: u32 = 0xC000_8002;
pub const EM_X86_64: u16 = 62;

#[derive(Clone, Default, Debug)]
pub struct Section {
    pub name: String,
    pub stype: u32,
    pub addr: u64,
    pub offset: u64,
    pub size: u64,
    pub flags: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Segment {
    pub index: usize,
    pub ptype: u32,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Prop {
    pub ptype: u32,
    pub datasz: u32,
    pub data_offset: usize,
    pub value: Option<u32>,
}

#[derive(Clone, Default, Debug)]
pub struct ElfInfo {
    pub e_phoff: u64,
    pub e_phentsize: u16,
    pub sections: Vec<Section>,
    pub segments: Vec<Segment>,
    pub isa_needed: Option<Prop>,
}

impl ElfInfo {
    pub fn isa_needed_mask(&self) -> Option<u32> {
        self.isa_needed.as_ref().and_then(|p| p.value)
    }

    pub fn isa_needed_level(&self) -> Option<u8> {
        self.isa_needed_mask().map(mask_to_level)
    }

    pub fn vaddr_to_offset(&self, addr: u64) -> Option<usize> {
        for s in &self.sections {
            let end = s.addr.checked_add(s.size)?;
            if s.addr != 0 && (s.flags & 0x4) != 0 && s.addr <= addr && addr < end {
                return usize::try_from(s.offset.checked_add(addr - s.addr)?).ok();
            }
        }
        None
    }

    pub fn offset_to_vaddr(&self, off: u64) -> Option<u64> {
        for s in &self.sections {
            let end = s.offset.checked_add(s.size)?;
            if s.addr != 0 && s.offset <= off && off < end {
                return s.addr.checked_add(off - s.offset);
            }
        }
        None
    }
}

fn parse_notes(data: &[u8], start: usize, end: usize, props: &mut Vec<Prop>) {
    let mut pos = start;
    let end = end.min(data.len());
    while pos
        .checked_add(12)
        .is_some_and(|header_end| header_end <= end)
    {
        let namesz = rd32(data, pos).unwrap_or(0) as usize;
        let descsz = rd32(data, pos + 4).unwrap_or(0) as usize;
        let ntype = rd32(data, pos + 8).unwrap_or(0);
        let Some(name_start) = pos.checked_add(12) else {
            break;
        };
        let Some(name_end) = name_start.checked_add(namesz) else {
            break;
        };
        let Some(desc_start) = name_start.checked_add(align(namesz, 4)) else {
            break;
        };
        let Some(desc_end) = desc_start.checked_add(descsz) else {
            break;
        };
        if desc_end > end || name_end > end || namesz == 0 {
            break;
        }
        let Some(name) = data.get(name_start..name_end) else {
            break;
        };
        let name = name
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect::<Vec<u8>>();
        if ntype == 5 && name == b"GNU" {
            let mut p = desc_start;
            while p
                .checked_add(8)
                .is_some_and(|header_end| header_end <= desc_end)
            {
                let pr_type = rd32(data, p).unwrap_or(0);
                let pr_datasz = rd32(data, p + 4).unwrap_or(0) as usize;
                let Some(data_off) = p.checked_add(8) else {
                    break;
                };
                let Some(payload_end) = data_off.checked_add(pr_datasz) else {
                    break;
                };
                if payload_end > desc_end {
                    break;
                }
                let mut value = None;
                if pr_datasz >= 4
                    && data_off
                        .checked_add(4)
                        .is_some_and(|value_end| value_end <= desc_end)
                {
                    value = rd32(data, data_off);
                }
                props.push(Prop {
                    ptype: pr_type,
                    datasz: pr_datasz as u32,
                    data_offset: data_off,
                    value,
                });
                let Some(next) = data_off.checked_add(align(pr_datasz, 8)) else {
                    break;
                };
                if next <= p || next > desc_end {
                    break;
                }
                p = next;
            }
        }
        let Some(next) = desc_start.checked_add(align(descsz, 8)) else {
            break;
        };
        if next <= pos {
            break;
        }
        pos = next;
    }
}

pub fn parse_elf(data: &[u8], path: &str) -> Result<ElfInfo, String> {
    if data.len() < 64 || &data[..4] != b"\x7fELF" {
        return Err(format!("não é um binário ELF: {path}"));
    }
    if data[4] != 2 {
        return Err(format!(
            "apenas ELF 64 bits é suportado (classe={}): {path}",
            data[4]
        ));
    }
    if data[5] != 1 {
        return Err(format!("apenas ELF little-endian é suportado: {path}"));
    }
    let machine = rd16(data, 18).unwrap_or(0);
    if machine != EM_X86_64 {
        return Err(format!(
            "arquitetura não é x86-64 (e_machine={machine}); nada a patchear: {path}"
        ));
    }
    let e_phoff = rd64(data, 32).unwrap_or(0);
    let e_shoff = rd64(data, 40).unwrap_or(0);
    let e_phentsize = rd16(data, 54).unwrap_or(0);
    let e_phnum = rd16(data, 56).unwrap_or(0);
    let e_shentsize = rd16(data, 58).unwrap_or(0);
    let e_shnum = rd16(data, 60).unwrap_or(0);
    let e_shstrndx = rd16(data, 62).unwrap_or(0);

    let mut segments: Vec<Segment> = Vec::new();
    if e_phoff != 0 && e_phnum != 0 && e_phentsize >= 56 {
        let Ok(phoff) = usize::try_from(e_phoff) else {
            return Err(format!("tabela de segmentos ELF inválida: {path}"));
        };
        for i in 0..e_phnum as usize {
            let Some(off) = i
                .checked_mul(e_phentsize as usize)
                .and_then(|delta| phoff.checked_add(delta))
            else {
                return Err(format!("tabela de segmentos ELF inválida: {path}"));
            };
            if !off
                .checked_add(56)
                .is_some_and(|header_end| header_end <= data.len())
            {
                return Err(format!("tabela de segmentos ELF truncada: {path}"));
            }
            segments.push(Segment {
                index: i,
                ptype: rd32(data, off).unwrap_or(0),
                flags: rd32(data, off + 4).unwrap_or(0),
                offset: rd64(data, off + 8).unwrap_or(0),
                vaddr: rd64(data, off + 16).unwrap_or(0),
                filesz: rd64(data, off + 32).unwrap_or(0),
                memsz: rd64(data, off + 40).unwrap_or(0),
                align: rd64(data, off + 48).unwrap_or(0),
            });
        }
    }

    let mut props: Vec<Prop> = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    let mut note_sections: Vec<(usize, usize)> = Vec::new();

    let section_header = |i: usize| -> Option<(u64, u64, u32, u64, u64)> {
        let base = usize::try_from(e_shoff).ok()?;
        let off = i
            .checked_mul(e_shentsize as usize)
            .and_then(|delta| base.checked_add(delta))?;
        if e_shentsize < 64
            || !off
                .checked_add(64)
                .is_some_and(|header_end| header_end <= data.len())
        {
            return None;
        }
        Some((
            rd64(data, off + 24)?,
            rd64(data, off + 32)?,
            rd32(data, off + 4)?,
            rd64(data, off + 16)?,
            rd64(data, off + 8)?,
        ))
    };

    if e_shoff != 0 && e_shnum != 0 && e_shstrndx < e_shnum {
        if let Some((str_off, str_size, _, _, _)) = section_header(e_shstrndx as usize) {
            let strtab = usize::try_from(str_off)
                .ok()
                .zip(usize::try_from(str_size).ok())
                .and_then(|(start, size)| start.checked_add(size).map(|end| start..end))
                .and_then(|range| data.get(range))
                .unwrap_or(&[]);
            for i in 0..e_shnum as usize {
                let name_off = usize::try_from(e_shoff)
                    .ok()
                    .and_then(|base| {
                        i.checked_mul(e_shentsize as usize)
                            .and_then(|delta| base.checked_add(delta))
                    })
                    .and_then(|off| rd32(data, off))
                    .unwrap_or(0) as usize;
                let sname = if name_off < strtab.len() {
                    let end = strtab[name_off..]
                        .iter()
                        .position(|b| *b == 0)
                        .map(|p| p + name_off)
                        .unwrap_or(strtab.len());
                    String::from_utf8_lossy(&strtab[name_off..end]).to_string()
                } else {
                    String::new()
                };
                if let Some((s_off, s_size, s_type, s_addr, s_flags)) = section_header(i) {
                    sections.push(Section {
                        name: sname.clone(),
                        stype: s_type,
                        addr: s_addr,
                        offset: s_off,
                        size: s_size,
                        flags: s_flags,
                    });
                    if sname == ".note.gnu.property" {
                        if let Some(end) = s_off.checked_add(s_size) {
                            if let (Ok(start), Ok(end)) =
                                (usize::try_from(s_off), usize::try_from(end))
                            {
                                note_sections.push((start, end));
                            }
                        }
                    }
                }
            }
        }
    }
    if !note_sections.is_empty() {
        for (s, e) in note_sections {
            parse_notes(data, s, e, &mut props);
        }
    } else if e_phoff != 0 && e_phnum != 0 {
        for seg in &segments {
            if seg.ptype == 4 {
                if let Some(end) = seg.offset.checked_add(seg.filesz) {
                    if let (Ok(start), Ok(end)) =
                        (usize::try_from(seg.offset), usize::try_from(end))
                    {
                        parse_notes(data, start, end, &mut props);
                    }
                }
            }
        }
    }

    let isa_needed = props
        .iter()
        .find(|p| p.ptype == GNU_PROPERTY_X86_ISA_1_NEEDED && p.value.is_some())
        .cloned();

    Ok(ElfInfo {
        e_phoff,
        e_phentsize,
        sections,
        segments,
        isa_needed,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_elf;

    #[test]
    fn malformed_segment_offsets_are_rejected_without_panicking() {
        let mut data = vec![0u8; 64];
        data[..4].copy_from_slice(b"\x7fELF");
        data[4] = 2;
        data[5] = 1;
        data[18..20].copy_from_slice(&62u16.to_le_bytes());
        data[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        data[54..56].copy_from_slice(&56u16.to_le_bytes());
        data[56..58].copy_from_slice(&1u16.to_le_bytes());

        assert!(parse_elf(&data, "malformed").is_err());
    }
}
