//! Same-slot translation of VEX.128 instructions to legacy SSE encodings.

use crate::elf::ElfInfo;
use crate::scan::InsnRef;

const INT_SSE2_OPCODES: &[u8] = &[
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x74, 0x75,
    0x76, 0x7c, 0x7d, 0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xdf,
    0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe8, 0xe9, 0xea, 0xeb, 0xec, 0xed, 0xee, 0xef, 0xf1, 0xf2, 0xf3,
    0xf4, 0xf5, 0xf6, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe,
];
const MAP_0F38_TWO: &[u8] = &[
    0x1c, 0x1d, 0x1e, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x2a, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35,
];
const MAP_0F38_THREE: &[u8] = &[0x00, 0x08, 0x09, 0x0a, 0x28, 0x29, 0x2b, 0x37];
const MAP_1_IMM8: &[u8] = &[0x70, 0x71, 0x72, 0x73, 0xc2, 0xc6];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Two,
    Three,
    ScalarMove,
    ScalarUnary,
}

#[derive(Clone, Copy)]
struct ModRm {
    length: usize,
    mode: u8,
    reg: u8,
    rm: u8,
    sib: Option<u8>,
    displacement_offset: usize,
    displacement_size: usize,
}

#[derive(Debug)]
pub enum VexSync {
    Reg {
        dest: u8,
        src1: u8,
        needs_copy: bool,
        op_bytes: Vec<u8>,
        rip_target: Option<u64>,
        rip_disp_offset: Option<usize>,
    },
    ZeroUpper,
}

#[derive(Debug)]
pub struct Translation {
    pub offset: usize,
    pub addr: u64,
    pub mnemonic: String,
    pub legacy_mnemonic: String,
    pub orig_len: usize,
    pub bytes: Option<Vec<u8>>,
    pub trampoline: Option<Trampoline>,
    pub vex_sync: Option<VexSync>,
    pub vector_ext: bool,
    pub fallback_inline: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy)]
pub enum RipTarget {
    Absolute(u64),
    Shadow(usize),
}

#[derive(Debug, Clone, Copy)]
pub struct BodyFixup {
    pub disp_offset: usize,
    pub next_ip_offset: usize,
    pub target: RipTarget,
}

#[derive(Debug)]
pub struct Trampoline {
    pub dest: Option<u8>,
    pub src1: Option<u8>,
    pub op_bytes: Vec<u8>,
    pub body: Option<Vec<u8>>,
    pub rip_target: Option<u64>,
    pub rip_disp_offset: Option<usize>,
    pub body_fixups: Vec<BodyFixup>,
}

fn vex_form(map: u8, opcode: u8, pp: u8) -> Option<Form> {
    if map == 1 {
        if matches!(opcode, 0x10 | 0x11) {
            return match (opcode, pp) {
                (_, 0 | 1) => Some(Form::Two),
                (0x10, 2 | 3) => Some(Form::ScalarMove),
                _ => None,
            };
        }
        if matches!(opcode, 0x28 | 0x29) && matches!(pp, 0 | 1) {
            return Some(Form::Two);
        }
        if matches!(opcode, 0x6f | 0x7f) && matches!(pp, 1 | 2) {
            return Some(Form::Two);
        }
        if opcode == 0x6e && pp == 1 {
            return Some(Form::Two);
        }
        if opcode == 0x7e && matches!(pp, 0 | 1 | 2) {
            return Some(Form::Two);
        }
        if opcode == 0x12 && matches!(pp, 2 | 3) {
            return Some(Form::Two);
        }
        if matches!(opcode, 0x14 | 0x15 | 0x16) && matches!(pp, 0 | 1) {
            return Some(Form::Three);
        }
        if opcode == 0x2a && matches!(pp, 2 | 3) {
            return Some(Form::ScalarUnary);
        }
        if matches!(opcode, 0x2c | 0x2d) && matches!(pp, 2 | 3) {
            return Some(Form::Two);
        }
        if matches!(opcode, 0x2e | 0x2f) && matches!(pp, 0 | 1) {
            return Some(Form::Two);
        }
        if opcode == 0x50 && matches!(pp, 0 | 1) {
            return Some(Form::Two);
        }
        if matches!(opcode, 0x51 | 0x52 | 0x53) {
            return Some(if matches!(pp, 0 | 1) {
                Form::Two
            } else {
                Form::ScalarUnary
            });
        }
        if matches!(opcode, 0x54 | 0x55 | 0x56 | 0x57) && matches!(pp, 0 | 1) {
            return Some(Form::Three);
        }
        if matches!(opcode, 0x58 | 0x59 | 0x5c | 0x5d | 0x5e | 0x5f) {
            return Some(Form::Three);
        }
        if opcode == 0x5a {
            return Some(if matches!(pp, 0 | 1) {
                Form::Two
            } else {
                Form::ScalarUnary
            });
        }
        if opcode == 0x5b && matches!(pp, 0 | 1 | 2) {
            return Some(Form::Two);
        }
        if opcode == 0xc2 {
            return Some(Form::Three);
        }
        if opcode == 0xc6 && matches!(pp, 0 | 1) {
            return Some(Form::Three);
        }
        if opcode == 0xe6 && matches!(pp, 1 | 2 | 3) {
            return Some(Form::Two);
        }
        if opcode == 0x70 && matches!(pp, 1 | 2 | 3) {
            return Some(Form::Two);
        }
        if matches!(opcode, 0x71 | 0x72 | 0x73) && pp == 1 {
            return Some(Form::Two);
        }
        if pp == 1 && INT_SSE2_OPCODES.contains(&opcode) {
            return Some(Form::Three);
        }
    } else if map == 2 {
        if pp == 1 && MAP_0F38_TWO.contains(&opcode) {
            return Some(Form::Two);
        }
        if pp == 1 && MAP_0F38_THREE.contains(&opcode) {
            return Some(Form::Three);
        }
    } else if map == 3 {
        if matches!(opcode, 0x08 | 0x09 | 0x0a | 0x0b) && matches!(pp, 0 | 1) {
            return Some(Form::Two);
        }
        if opcode == 0x0c && matches!(pp, 0 | 1) {
            return Some(Form::Three);
        }
        if matches!(opcode, 0x0d | 0x0e | 0x0f | 0x40 | 0x41 | 0x42) && pp == 1 {
            return Some(Form::Three);
        }
        if matches!(opcode, 0x20 | 0x22) && pp == 1 {
            return Some(Form::Three);
        }
        if opcode == 0x21 && pp == 0 {
            return Some(Form::Three);
        }
    }
    None
}

fn decode_modrm(data: &[u8], pos: usize) -> Option<ModRm> {
    let byte = *data.get(pos)?;
    let mode = byte >> 6;
    let reg = (byte >> 3) & 7;
    let rm = byte & 7;
    let sib = if mode != 3 && rm == 4 {
        Some(*data.get(pos.checked_add(1)?)?)
    } else {
        None
    };
    let base = sib.map(|value| value & 7).unwrap_or(rm);
    let displacement_size = match (mode, base) {
        (0, 5) => 4,
        (1, _) => 1,
        (2, _) => 4,
        _ => 0,
    };
    let displacement_offset = 1usize.checked_add(usize::from(sib.is_some()))?;
    let length = 1usize
        .checked_add(usize::from(sib.is_some()))?
        .checked_add(displacement_size)?;
    pos.checked_add(length).filter(|end| *end <= data.len())?;
    Some(ModRm {
        length,
        mode,
        reg,
        rm,
        sib,
        displacement_offset,
        displacement_size,
    })
}

fn relative_rip_operand(mode: u8, rm: u8, sib: Option<u8>) -> bool {
    mode == 0 && rm == 5 && sib.is_none()
}

pub fn translate_vex128(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    if insn.mnemonic == "vzeroupper" {
        if data.get(offset..offset.saturating_add(3)) != Some(&[0xc5, 0xf8, 0x77]) {
            return Err("encoding vzeroupper não bate com o disassembly".to_string());
        }
        return Ok(Some(Translation {
            offset,
            addr: insn.addr,
            mnemonic: insn.mnemonic.to_string(),
            legacy_mnemonic: "nop".to_string(),
            orig_len: 3,
            bytes: Some(vec![0x90; 3]),
            trampoline: None,
            vex_sync: Some(VexSync::ZeroUpper),
            vector_ext: false,
            fallback_inline: None,
        }));
    }

    let first = *data.get(offset).ok_or("offset de instrução fora do ELF")?;
    let (vex_len, map, pp, vector_len, w, vvvv, r, x, b) = match first {
        0xc5 => {
            let second = *data
                .get(offset.checked_add(1).ok_or("offset inválido")?)
                .ok_or("prefixo VEX truncado")?;
            (
                2,
                1,
                second & 3,
                (second >> 2) & 1,
                0,
                (second >> 3) & 0xf,
                1 - ((second >> 7) & 1),
                0,
                0,
            )
        }
        0xc4 => {
            let second = *data
                .get(offset.checked_add(1).ok_or("offset inválido")?)
                .ok_or("prefixo VEX truncado")?;
            let third = *data
                .get(offset.checked_add(2).ok_or("offset inválido")?)
                .ok_or("prefixo VEX truncado")?;
            (
                3,
                second & 0x1f,
                third & 3,
                (third >> 2) & 1,
                third >> 7,
                (third >> 3) & 0xf,
                1 - ((second >> 7) & 1),
                1 - ((second >> 6) & 1),
                1 - ((second >> 5) & 1),
            )
        }
        0x62 => return Err("EVEX/AVX-512 ainda não é traduzido".to_string()),
        _ => return Ok(None),
    };
    if vector_len != 0 {
        return Err("VEX.256 (YMM) exige trampolim e ainda não é traduzido".to_string());
    }
    if !(1..=3).contains(&map) {
        return Err(format!("mapa VEX {map} não suportado"));
    }

    let opcode_pos = offset.checked_add(vex_len).ok_or("offset inválido")?;
    let opcode = *data.get(opcode_pos).ok_or("opcode VEX truncado")?;
    let form = vex_form(map, opcode, pp)
        .ok_or_else(|| format!("opcode VEX {map:#x}/{opcode:#x} fora da lista segura"))?;
    let modrm_pos = opcode_pos.checked_add(1).ok_or("offset inválido")?;
    let modrm = decode_modrm(data, modrm_pos).ok_or("ModRM VEX truncado")?;
    let immediate_len = usize::from(map == 3 || (map == 1 && MAP_1_IMM8.contains(&opcode)));
    let orig_len = vex_len
        .checked_add(1)
        .and_then(|len| len.checked_add(modrm.length))
        .and_then(|len| len.checked_add(immediate_len))
        .ok_or("tamanho de instrução inválido")?;
    if orig_len > 15
        || offset
            .checked_add(orig_len)
            .is_none_or(|end| end > data.len())
    {
        return Err("instrução VEX truncada ou maior que 15 bytes".to_string());
    }
    let dest = modrm.reg | (r << 3);
    let src1 = (!vvvv) & 0xf;
    let uses_vvvv = match form {
        Form::Two => {
            if vvvv != 0xf {
                return Err("forma VEX de dois operandos usa vvvv".to_string());
            }
            false
        }
        Form::ScalarMove => vvvv != 0xf,
        Form::Three | Form::ScalarUnary => true,
    };
    if opcode == 0x50 && modrm.mode != 3 {
        return Err("movmsk requer operando de registrador".to_string());
    }
    if form == Form::ScalarMove && vvvv != 0xf && modrm.mode != 3 {
        return Err(
            "vmovss com merge e operando de memória não tem forma SSE equivalente".to_string(),
        );
    }
    let needs_copy = uses_vvvv && dest != src1;

    let mut prefix = Vec::with_capacity(2);
    match pp {
        1 => prefix.push(0x66),
        2 => prefix.push(0xf3),
        3 => prefix.push(0xf2),
        _ => {}
    }
    let rex = 0x40 | (w << 3) | (r << 2) | (x << 1) | b;
    if rex != 0x40 {
        prefix.push(rex);
    }
    let escape: &[u8] = match map {
        1 => &[0x0f],
        2 => &[0x0f, 0x38],
        3 => &[0x0f, 0x3a],
        _ => unreachable!(),
    };
    let tail_start = opcode_pos;
    let tail_end = opcode_pos
        .checked_add(1)
        .and_then(|end| end.checked_add(modrm.length))
        .and_then(|end| end.checked_add(immediate_len))
        .ok_or("tamanho de instrução inválido")?;
    let mut legacy = prefix.clone();
    legacy.extend_from_slice(escape);
    legacy.extend_from_slice(&data[tail_start..tail_end]);
    let mut legacy_mnemonic = insn
        .mnemonic
        .strip_prefix('v')
        .unwrap_or(insn.mnemonic)
        .to_string();

    if legacy.len() > orig_len
        && modrm.mode == 3
        && map == 1
        && pp == 1
        && matches!(opcode, 0x6f | 0x7f)
    {
        let mut alternative = Vec::with_capacity(orig_len);
        if rex != 0x40 {
            alternative.push(rex);
        }
        alternative.extend_from_slice(&[0x0f, if opcode == 0x6f { 0x28 } else { 0x29 }]);
        let rest_start = modrm_pos;
        alternative.extend_from_slice(&data[rest_start..tail_end]);
        if alternative.len() <= orig_len {
            legacy = alternative;
            legacy_mnemonic = "movaps".to_string();
        }
    }

    let rip_relative = relative_rip_operand(modrm.mode, modrm.rm, modrm.sib);
    let mut rip_target = None;
    let mut rip_disp_offset = None;
    if rip_relative {
        if modrm.displacement_size != 4 {
            return Err("deslocamento RIP-relative inválido".to_string());
        }
        let original_disp_offset = modrm.displacement_offset;
        let original_disp = i32::from_le_bytes(
            data[modrm_pos + original_disp_offset..modrm_pos + original_disp_offset + 4]
                .try_into()
                .map_err(|_| "deslocamento RIP-relative truncado")?,
        );
        rip_target = Some(
            insn.addr
                .checked_add(orig_len as u64)
                .and_then(|end| end.checked_add_signed(i64::from(original_disp)))
                .ok_or("endereço RIP-relative inválido")?,
        );
        rip_disp_offset = Some(prefix.len() + escape.len() + 2);
    }
    let op_bytes_for_sync = legacy.clone();
    let can_inline = !needs_copy && legacy.len() <= orig_len;
    let (bytes, trampoline) = if can_inline {
        if let (Some(target), Some(disp_offset)) = (rip_target, rip_disp_offset) {
            let next_rip = insn
                .addr
                .checked_add(legacy.len() as u64)
                .ok_or("endereço legado inválido")?;
            let displacement = i64::try_from(target as i128 - next_rip as i128)
                .map_err(|_| "deslocamento RIP-relative fora do alcance")?;
            let displacement = i32::try_from(displacement)
                .map_err(|_| "deslocamento RIP-relative excede 32 bits")?;
            legacy[disp_offset..disp_offset + 4].copy_from_slice(&displacement.to_le_bytes());
        }
        legacy.resize(orig_len, 0x90);
        (Some(legacy), None)
    } else {
        if orig_len < 5 {
            return Err(format!(
                "instrução de {orig_len} bytes não comporta jump para trampolim"
            ));
        }
        (
            None,
            Some(Trampoline {
                dest: needs_copy.then_some(dest),
                src1: needs_copy.then_some(src1),
                op_bytes: legacy,
                body: None,
                rip_target,
                rip_disp_offset,
                body_fixups: Vec::new(),
            }),
        )
    };
    let writes_vec_dest = {
        let slice = data
            .get(offset..offset + orig_len)
            .ok_or("instrução VEX truncada")?;
        let mut dec =
            iced_x86::Decoder::with_ip(64, slice, insn.addr, iced_x86::DecoderOptions::NONE);
        let decoded = dec.decode();
        decoded.op_count() > 0 && decoded.op_kind(0) == iced_x86::OpKind::Register && {
            let reg = decoded.op_register(0).full_register() as usize;
            reg >= iced_x86::Register::XMM0 as usize && reg <= iced_x86::Register::ZMM31 as usize
        }
    };
    let vex_sync = writes_vec_dest.then(|| VexSync::Reg {
        dest,
        src1,
        needs_copy,
        op_bytes: op_bytes_for_sync,
        rip_target,
        rip_disp_offset,
    });
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic,
        orig_len,
        bytes,
        trampoline,
        vex_sync,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn encode_movaps_local(dest: u8, src: u8) -> Vec<u8> {
    let rex_r = (dest >> 3) & 1;
    let rex_b = (src >> 3) & 1;
    let rex = 0x40 | (rex_r << 2) | rex_b;
    let mut bytes = Vec::with_capacity(4);
    if rex != 0x40 {
        bytes.push(rex);
    }
    bytes.extend_from_slice(&[0x0f, 0x28, 0xc0 | ((dest & 7) << 3) | (src & 7)]);
    bytes
}

fn encode_movdqu_mem_xmm(scratch: u8, stack_load: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(6);
    out.push(0xf3);
    if scratch >= 8 {
        out.push(0x44);
    }
    out.extend_from_slice(&[
        0x0f,
        if stack_load { 0x6f } else { 0x7f },
        0x04 | ((scratch & 7) << 3),
        0x24,
    ]);
    out
}

fn build_old_vex_sync_body(sync: &VexSync) -> Result<(Vec<u8>, Vec<BodyFixup>), String> {
    let mut body = Vec::new();
    let mut fixups = Vec::new();
    match sync {
        VexSync::Reg {
            dest,
            src1,
            needs_copy,
            op_bytes,
            rip_target,
            rip_disp_offset,
        } => {
            if *needs_copy {
                body.extend_from_slice(&encode_movaps_local(*dest, *src1));
            }
            let op_start = body.len();
            body.extend_from_slice(op_bytes);
            if let (Some(target), Some(disp_off)) = (rip_target, rip_disp_offset) {
                if disp_off
                    .checked_add(4)
                    .is_none_or(|end| end > op_bytes.len())
                {
                    return Err("fixup RIP-relative fora do corpo VEX antigo".to_string());
                }
                fixups.push(BodyFixup {
                    disp_offset: op_start + disp_off,
                    next_ip_offset: op_start + op_bytes.len(),
                    target: RipTarget::Absolute(*target),
                });
            }
            let scratch = if *dest != 0 { 0 } else { 1 };
            // lea rsp, [rsp - 16]
            body.extend_from_slice(&[0x48, 0x8d, 0x64, 0x24, 0xf0]);
            body.extend_from_slice(&encode_movdqu_mem_xmm(scratch, false));
            // pxor xmm_scratch, xmm_scratch
            let mut pxor = vec![0x66];
            if scratch >= 8 {
                pxor.push(0x45);
            }
            pxor.extend_from_slice(&[0x0f, 0xef, 0xc0 | ((scratch & 7) << 3) | (scratch & 7)]);
            body.extend_from_slice(&pxor);
            for chunk in 1..4usize {
                body.push(0xf3);
                if scratch >= 8 {
                    body.push(0x44);
                }
                body.extend_from_slice(&[0x0f, 0x7f, ((scratch & 7) << 3) | 5]);
                let disp_off = body.len();
                body.extend_from_slice(&[0u8; 4]);
                fixups.push(BodyFixup {
                    disp_offset: disp_off,
                    next_ip_offset: disp_off + 4,
                    target: RipTarget::Shadow(
                        crate::cave::SHADOW_VEC_BASE + (*dest as usize) * 64 + chunk * 16,
                    ),
                });
            }
            body.extend_from_slice(&encode_movdqu_mem_xmm(scratch, true));
            // lea rsp, [rsp + 16]
            body.extend_from_slice(&[0x48, 0x8d, 0x64, 0x24, 0x10]);
        }
        VexSync::ZeroUpper => {
            body.push(0x9c); // pushfq
            body.push(0x50); // push rax
            body.push(0x51); // push rcx
            body.extend_from_slice(&[0x48, 0x83, 0xec, 0x10]); // sub rsp, 16
            body.extend_from_slice(&[0xf3, 0x0f, 0x7f, 0x04, 0x24]); // movdqu [rsp], xmm0
            body.extend_from_slice(&[0x66, 0x0f, 0xef, 0xc0]); // pxor xmm0, xmm0
            body.extend_from_slice(&[0x48, 0x8d, 0x05]); // lea rax, [rip+disp32]
            let disp_off = body.len();
            body.extend_from_slice(&[0u8; 4]);
            let next_ip_offset = body.len();
            fixups.push(BodyFixup {
                disp_offset: disp_off,
                next_ip_offset,
                target: RipTarget::Shadow(crate::cave::SHADOW_VEC_BASE + 16),
            });
            body.extend_from_slice(&[0xb9, 16, 0, 0, 0]); // mov ecx, 16
            let loop_start = body.len();
            body.extend_from_slice(&[0xf3, 0x0f, 0x7f, 0x00]); // movdqu [rax], xmm0
            body.extend_from_slice(&[0xf3, 0x0f, 0x7f, 0x40, 0x10]); // [rax+16]
            body.extend_from_slice(&[0xf3, 0x0f, 0x7f, 0x40, 0x20]); // [rax+32]
            body.extend_from_slice(&[0x48, 0x83, 0xc0, 0x40]); // add rax, 64
            body.extend_from_slice(&[0xff, 0xc9]); // dec ecx
            let jnz_pos = body.len();
            body.push(0x75);
            let rel = loop_start as isize - (jnz_pos as isize + 2);
            if !(-128..=127).contains(&rel) {
                return Err("loop de vzeroupper fora do alcance rel8".to_string());
            }
            body.push(rel as i8 as u8);
            body.extend_from_slice(&[0xf3, 0x0f, 0x6f, 0x04, 0x24]); // movdqu xmm0, [rsp]
            body.extend_from_slice(&[0x48, 0x83, 0xc4, 0x10]); // add rsp, 16
            body.push(0x59); // pop rcx
            body.push(0x58); // pop rax
            body.push(0x9d); // popfq
        }
    }
    Ok((body, fixups))
}

/// Converts old VEX.128 plans that write vector registers (and vzeroupper)
/// into trampolines that also zero chunks 1..3 of the register's shadow state.
pub fn sync_old_vex_translations(translations: &mut [Translation]) -> Result<(), String> {
    for plan in translations.iter_mut() {
        let Some(sync) = plan.vex_sync.as_ref() else {
            continue;
        };
        let (body, fixups) = build_old_vex_sync_body(sync)?;
        if plan.fallback_inline.is_none() {
            plan.fallback_inline = plan.bytes.take();
        } else {
            plan.bytes = None;
        }
        plan.trampoline = Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(body),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: fixups,
        });
    }
    Ok(())
}

fn sse41_extension(mnemonic: &str) -> Option<(u8, bool, u8, u8)> {
    let (opcode, signed, from, to) = match mnemonic {
        "pmovsxbw" => (0x20, true, 8, 16),
        "pmovsxbd" => (0x21, true, 8, 32),
        "pmovsxbq" => (0x22, true, 8, 64),
        "pmovsxwd" => (0x23, true, 16, 32),
        "pmovsxwq" => (0x24, true, 16, 64),
        "pmovsxdq" => (0x25, true, 32, 64),
        "pmovzxbw" => (0x30, false, 8, 16),
        "pmovzxbd" => (0x31, false, 8, 32),
        "pmovzxbq" => (0x32, false, 8, 64),
        "pmovzxwd" => (0x33, false, 16, 32),
        "pmovzxwq" => (0x34, false, 16, 64),
        "pmovzxdq" => (0x35, false, 32, 64),
        _ => return None,
    };
    Some((opcode, signed, from, to))
}

fn emit_xmm_op(out: &mut Vec<u8>, opcode: u8, dest: u8, src: u8) {
    out.push(0x66);
    let rex = 0x40 | (((dest >> 3) & 1) << 2) | ((src >> 3) & 1);
    if rex != 0x40 {
        out.push(rex);
    }
    out.extend_from_slice(&[0x0f, opcode, 0xc0 | ((dest & 7) << 3) | (src & 7)]);
}

fn emit_xmm_copy(out: &mut Vec<u8>, dest: u8, src: u8) {
    let rex = 0x40 | (((dest >> 3) & 1) << 2) | ((src >> 3) & 1);
    if rex != 0x40 {
        out.push(rex);
    }
    out.extend_from_slice(&[0x0f, 0x28, 0xc0 | ((dest & 7) << 3) | (src & 7)]);
}

fn emit_stack_xmm(out: &mut Vec<u8>, register: u8, displacement: u8, load: bool) {
    out.push(0xf3);
    let rex = 0x40 | (((register >> 3) & 1) << 2);
    if rex != 0x40 {
        out.push(rex);
    }
    out.extend_from_slice(&[
        0x0f,
        if load { 0x6f } else { 0x7f },
        0x44 | ((register & 7) << 3),
        0x24,
        displacement,
    ]);
}

fn unpack_opcode(width: u8) -> u8 {
    match width {
        8 => 0x60,
        16 => 0x61,
        32 => 0x62,
        _ => unreachable!(),
    }
}

fn compare_opcode(width: u8) -> u8 {
    match width {
        8 => 0x64,
        16 => 0x65,
        32 => 0x66,
        _ => unreachable!(),
    }
}

fn emit_sse41_extension(dest: u8, src: u8, scratch: u8, signed: bool, from: u8, to: u8) -> Vec<u8> {
    const STACK_FRAME: i32 = 192;
    let mut code = vec![0x48, 0x8d, 0xa4, 0x24];
    code.extend_from_slice(&(-STACK_FRAME).to_le_bytes());
    emit_stack_xmm(&mut code, scratch, 0, false);

    let source = if src == dest {
        emit_xmm_copy(&mut code, scratch, src);
        scratch
    } else {
        src
    };

    let mut width = from;
    if signed && source == scratch && src == dest {
        emit_xmm_op(&mut code, 0xef, dest, dest);
        emit_xmm_op(&mut code, compare_opcode(width), dest, source);
        emit_xmm_op(&mut code, unpack_opcode(width), source, dest);
        emit_xmm_copy(&mut code, dest, source);
    } else if signed {
        emit_xmm_copy(&mut code, dest, source);
        emit_xmm_op(&mut code, 0xef, scratch, scratch);
        emit_xmm_op(&mut code, compare_opcode(width), scratch, dest);
        emit_xmm_op(&mut code, unpack_opcode(width), dest, scratch);
    } else {
        emit_xmm_copy(&mut code, dest, source);
        emit_xmm_op(&mut code, 0xef, scratch, scratch);
        emit_xmm_op(&mut code, unpack_opcode(width), dest, scratch);
    }
    width *= 2;

    while width < to {
        emit_xmm_op(&mut code, 0xef, scratch, scratch);
        if signed {
            emit_xmm_op(&mut code, compare_opcode(width), scratch, dest);
        }
        emit_xmm_op(
            &mut code,
            if width == 32 {
                0x62
            } else {
                unpack_opcode(width)
            },
            dest,
            scratch,
        );
        width *= 2;
    }

    emit_stack_xmm(&mut code, scratch, 0, true);
    code.extend_from_slice(&[0x48, 0x8d, 0xa4, 0x24]);
    code.extend_from_slice(&STACK_FRAME.to_le_bytes());
    code
}

fn translate_sse41_extension(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let Some((expected_opcode, signed, from, to)) = sse41_extension(insn.mnemonic) else {
        return Ok(None);
    };
    let mut pos = offset;
    if data.get(pos) != Some(&0x66) {
        return Err("prefixo obrigatório da instrução SSE4.1 ausente".to_string());
    }
    pos += 1;
    let rex = match data.get(pos).copied() {
        Some(byte @ 0x40..=0x4f) => {
            pos += 1;
            byte
        }
        _ => 0x40,
    };
    if rex & 0x0a != 0 {
        return Err("prefixo REX.W/X inesperado em instrução SSE4.1".to_string());
    }
    if data.get(pos..pos + 2) != Some(&[0x0f, 0x38]) {
        return Err("encoding SSE4.1 não corresponde ao mnemonic".to_string());
    }
    let opcode = *data.get(pos + 2).ok_or("opcode SSE4.1 truncado")?;
    if opcode != expected_opcode {
        return Err("opcode SSE4.1 não corresponde ao mnemonic".to_string());
    }
    let modrm_pos = pos + 3;
    let modrm = decode_modrm(data, modrm_pos).ok_or("ModRM SSE4.1 truncado")?;
    if modrm.mode != 3 || modrm.sib.is_some() || modrm.displacement_size != 0 {
        return Err("redução SSE4.1 implementada apenas para operandos XMM".to_string());
    }
    let orig_len = modrm_pos + modrm.length - offset;
    if orig_len < 5 || orig_len > 15 {
        return Err("instrução SSE4.1 não comporta o desvio do trampolim".to_string());
    }
    let dest = modrm.reg | (((rex >> 2) & 1) << 3);
    let src = modrm.rm | ((rex & 1) << 3);
    let scratch = (0..16)
        .find(|register| *register != dest && (src == dest || *register != src))
        .ok_or("não há registrador XMM temporário disponível")?;
    let body = emit_sse41_extension(dest, src, scratch, signed, from, to);
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 sequence".to_string(),
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(body),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: Vec::new(),
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn emit_xmm_op_imm(out: &mut Vec<u8>, opcode: u8, dest: u8, src: u8, immediate: u8) {
    out.push(0x66);
    let rex = 0x40 | (((dest >> 3) & 1) << 2) | ((src >> 3) & 1);
    if rex != 0x40 {
        out.push(rex);
    }
    out.extend_from_slice(&[
        0x0f,
        opcode,
        0xc0 | ((dest & 7) << 3) | (src & 7),
        immediate,
    ]);
}

fn emit_psrlq_32(out: &mut Vec<u8>, register: u8) {
    out.push(0x66);
    if register >= 8 {
        out.push(0x41);
    }
    out.extend_from_slice(&[0x0f, 0x73, 0xd0 | (register & 7), 32]);
}

fn translate_sse41_register(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let opcode = match insn.mnemonic {
        "pblendvb" => 0x10,
        "pmulld" => 0x40,
        _ => return Ok(None),
    };
    if data.get(offset) != Some(&0x66) {
        return Err("prefixo obrigatório da instrução SSE4.1 ausente".to_string());
    }
    let mut pos = offset + 1;
    let rex = match data.get(pos).copied() {
        Some(byte @ 0x40..=0x4f) => {
            pos += 1;
            byte
        }
        _ => 0x40,
    };
    if rex & 0x0a != 0 {
        return Err("prefixo REX.W/X inesperado em instrução SSE4.1".to_string());
    }
    if data.get(pos..pos + 3) != Some(&[0x0f, 0x38, opcode]) {
        return Err("encoding SSE4.1 não corresponde ao mnemonic".to_string());
    }
    let modrm_pos = pos + 3;
    let modrm = decode_modrm(data, modrm_pos).ok_or("ModRM SSE4.1 truncado")?;
    if modrm.mode != 3 || modrm.sib.is_some() || modrm.displacement_size != 0 {
        return Err("tradução SSE4.1 implementada apenas para operandos XMM".to_string());
    }
    let orig_len = modrm_pos + modrm.length - offset;
    if orig_len < 5 || orig_len > 15 {
        return Err("instrução SSE4.1 não comporta o desvio do trampolim".to_string());
    }
    let dest = modrm.reg | (((rex >> 2) & 1) << 3);
    let src = modrm.rm | ((rex & 1) << 3);
    let mut body = vec![0x48, 0x8d, 0xa4, 0x24];
    body.extend_from_slice(&(-192i32).to_le_bytes());

    match insn.mnemonic {
        "pblendvb" => {
            let mut scratches =
                (0..16).filter(|register| *register != 0 && *register != dest && *register != src);
            let mask = scratches
                .next()
                .ok_or("não há registrador XMM temporário para pblendvb")?;
            let kept = scratches
                .next()
                .ok_or("não há segundo registrador XMM temporário para pblendvb")?;
            emit_stack_xmm(&mut body, mask, 0, false);
            emit_stack_xmm(&mut body, kept, 16, false);
            emit_xmm_op(&mut body, 0xef, mask, mask);
            emit_xmm_op(&mut body, 0x64, mask, 0);
            emit_xmm_copy(&mut body, kept, mask);
            emit_xmm_op(&mut body, 0xdf, kept, dest);
            emit_xmm_copy(&mut body, dest, src);
            emit_xmm_op(&mut body, 0xdb, dest, mask);
            emit_xmm_op(&mut body, 0xeb, dest, kept);
            emit_stack_xmm(&mut body, kept, 16, true);
            emit_stack_xmm(&mut body, mask, 0, true);
        }
        "pmulld" => {
            let mut scratches = (0..16).filter(|register| *register != dest && *register != src);
            let even = scratches
                .next()
                .ok_or("não há registrador XMM temporário para pmulld")?;
            let odd = scratches
                .next()
                .ok_or("não há segundo registrador XMM temporário para pmulld")?;
            emit_stack_xmm(&mut body, even, 0, false);
            emit_stack_xmm(&mut body, odd, 16, false);
            emit_xmm_copy(&mut body, even, dest);
            emit_xmm_copy(&mut body, odd, src);
            emit_xmm_op(&mut body, 0xf4, dest, src);
            emit_psrlq_32(&mut body, even);
            emit_psrlq_32(&mut body, odd);
            emit_xmm_op(&mut body, 0xf4, even, odd);
            emit_xmm_op_imm(&mut body, 0x70, dest, dest, 0x88);
            emit_xmm_op_imm(&mut body, 0x70, even, even, 0x88);
            emit_xmm_op(&mut body, 0x62, dest, even);
            emit_stack_xmm(&mut body, odd, 16, true);
            emit_stack_xmm(&mut body, even, 0, true);
        }
        _ => unreachable!(),
    }
    body.extend_from_slice(&[0x48, 0x8d, 0xa4, 0x24]);
    body.extend_from_slice(&192i32.to_le_bytes());
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 sequence".to_string(),
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(body),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: Vec::new(),
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn translate_sse41_simple(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let Some((expected_opcode, kind)) = (match insn.mnemonic {
        "pextrd" | "pextrq" => Some((0x16, "extract-gpr")),
        "extractps" => Some((0x17, "extract-gpr")),
        "insertps" => Some((0x21, "insert-scalar")),
        "blendps" => Some((0x0c, "blend-ps")),
        "blendpd" => Some((0x0d, "blend-pd")),
        "pblendw" => Some((0x0e, "blend-words")),
        _ => None,
    }) else {
        return Ok(None);
    };

    let mut pos = offset;
    if data.get(pos) != Some(&0x66) {
        return Err("prefixo obrigatório da instrução SSE4.1 ausente".to_string());
    }
    pos += 1;
    let rex = match data.get(pos).copied() {
        Some(byte @ 0x40..=0x4f) => {
            pos += 1;
            byte
        }
        _ => 0x40,
    };
    if rex & 0x02 != 0 {
        return Err("prefixo REX.X inesperado em instrução SSE4.1".to_string());
    }
    if data.get(pos..pos + 3) != Some(&[0x0f, 0x3a, expected_opcode]) {
        return Err("encoding SSE4.1 não corresponde ao mnemonic".to_string());
    }
    let modrm_pos = pos + 3;
    let modrm = decode_modrm(data, modrm_pos).ok_or("ModRM SSE4.1 truncado")?;
    let immediate_pos = modrm_pos
        .checked_add(modrm.length)
        .ok_or("offset SSE4.1 inválido")?;
    let immediate = *data.get(immediate_pos).ok_or("imediato SSE4.1 truncado")?;
    let orig_len = immediate_pos + 1 - offset;
    if modrm.mode != 3 {
        return Err("redução SSE4.1 implementada apenas para operandos XMM".to_string());
    }
    let mut bytes = match kind {
        "extract-gpr" => {
            let valid_rex = match insn.mnemonic {
                "pextrq" => rex & 0x08 != 0,
                _ => rex & 0x08 == 0,
            };
            if !valid_rex || immediate != 0 {
                return Err("extração SSE4.1 suportada somente para lane zero".to_string());
            }
            let mut result = vec![0x66];
            if rex != 0x40 {
                result.push(rex);
            }
            result.extend_from_slice(&[0x0f, 0x7e, data[modrm_pos]]);
            result
        }
        "insert-scalar" => {
            if rex & 0x08 != 0 || immediate != 0 {
                return Err("insertps suportado somente para lane zero sem zeramento".to_string());
            }
            vec![0xf3, 0x0f, 0x10, data[modrm_pos]]
        }
        "blend-ps" | "blend-pd" | "blend-words" => {
            if rex & 0x08 != 0 {
                return Err("REX.W inesperado em blend SSE4.1".to_string());
            }
            let mask = match kind {
                "blend-ps" => 0x0f,
                "blend-pd" => 0x03,
                _ => 0xff,
            };
            if immediate & mask == 0 {
                vec![0x90; orig_len]
            } else if immediate & mask == mask {
                let mut result = Vec::new();
                if kind != "blend-ps" {
                    result.push(0x66);
                }
                if rex != 0x40 {
                    result.push(rex);
                }
                if kind == "blend-words" {
                    result.extend_from_slice(&[0x0f, 0x6f, data[modrm_pos]]);
                } else {
                    result.extend_from_slice(&[0x0f, 0x28, data[modrm_pos]]);
                }
                result
            } else {
                return Err("máscara blend SSE4.1 requer sequência não implementada".to_string());
            }
        }
        _ => unreachable!(),
    };
    if bytes.len() > orig_len {
        return Err("slot de instrução SSE4.1 pequeno demais para a redução".to_string());
    }
    bytes.resize(orig_len, 0x90);
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 equivalent".to_string(),
        orig_len,
        bytes: Some(bytes),
        trampoline: None,
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn emit_gpr_rex(out: &mut Vec<u8>, wide: bool, reg: u8, rm: u8, force: bool) {
    let rex = 0x40 | (u8::from(wide) << 3) | (((reg >> 3) & 1) << 2) | ((rm >> 3) & 1);
    if rex != 0x40 || force {
        out.push(rex);
    }
}

fn emit_gpr_xor(out: &mut Vec<u8>, dest: u8, src: u8) {
    emit_gpr_rex(out, false, src, dest, false);
    out.extend_from_slice(&[0x31, 0xc0 | ((src & 7) << 3) | (dest & 7)]);
}

fn emit_gpr_movzx(out: &mut Vec<u8>, dest: u8, src: u8, width: u8, force_rex: bool) {
    emit_gpr_rex(out, false, dest, src, force_rex);
    out.extend_from_slice(&[
        0x0f,
        if width == 8 { 0xb6 } else { 0xb7 },
        0xc0 | ((dest & 7) << 3) | (src & 7),
    ]);
}

fn emit_gpr_mov64(out: &mut Vec<u8>, dest: u8, src: u8) {
    emit_gpr_rex(out, true, src, dest, false);
    out.extend_from_slice(&[0x89, 0xc0 | ((src & 7) << 3) | (dest & 7)]);
}

fn emit_gpr_stack(out: &mut Vec<u8>, register: u8, displacement: u8, load: bool) {
    out.push(0x48 | (((register >> 3) & 1) << 2));
    out.extend_from_slice(&[
        if load { 0x8b } else { 0x89 },
        0x44 | ((register & 7) << 3),
        0x24,
        displacement,
    ]);
}

fn emit_crc_rounds(out: &mut Vec<u8>, dest: u8, counter: u8, bits: u8) {
    out.push(if counter >= 8 { 0x41 } else { 0x40 });
    out.push(0xb8 | (counter & 7));
    out.extend_from_slice(&u32::from(bits).to_le_bytes());
    let loop_start = out.len();

    if dest >= 8 {
        out.push(0x41);
    }
    out.extend_from_slice(&[0xd1, 0xe8 | (dest & 7)]);
    let jnc = out.len();
    out.extend_from_slice(&[0x73, 0]);

    if dest >= 8 {
        out.push(0x41);
    }
    out.extend_from_slice(&[0x81, 0xf0 | (dest & 7)]);
    out.extend_from_slice(&0x82f6_3b78u32.to_le_bytes());
    out[jnc + 1] = (out.len() - (jnc + 2)) as i8 as u8;

    if counter >= 8 {
        out.push(0x41);
    }
    out.extend_from_slice(&[0xff, 0xc8 | (counter & 7)]);
    let jnz = out.len();
    out.extend_from_slice(&[0x75, 0]);
    out[jnz + 1] = (loop_start as isize - (jnz + 2) as isize) as i8 as u8;
}

fn emit_crc32_body(dest: u8, src: u8, width: u8, scratches: &[u8], byte_rex: bool) -> Vec<u8> {
    const STACK_FRAME: i32 = 192;
    let mut code = vec![0x48, 0x8d, 0xa4, 0x24];
    code.extend_from_slice(&(-STACK_FRAME).to_le_bytes());
    code.push(0x9c);
    for (index, register) in scratches.iter().enumerate() {
        emit_gpr_stack(&mut code, *register, 8 + (index as u8 * 8), false);
    }

    let counter = *scratches.last().expect("CRC32 requires a loop counter");
    match width {
        8 | 16 => {
            let value = scratches[0];
            emit_gpr_movzx(
                &mut code,
                value,
                src,
                width,
                width == 8 && byte_rex && src >= 4,
            );
            emit_gpr_xor(&mut code, dest, value);
            emit_crc_rounds(&mut code, dest, counter, width);
        }
        32 => {
            emit_gpr_xor(&mut code, dest, src);
            emit_crc_rounds(&mut code, dest, counter, 32);
        }
        64 => {
            let value = scratches[0];
            emit_gpr_mov64(&mut code, value, src);
            emit_gpr_xor(&mut code, dest, value);
            emit_crc_rounds(&mut code, dest, counter, 32);
            code.push(0x48 | ((value >> 3) & 1));
            code.extend_from_slice(&[0xc1, 0xe8 | (value & 7), 32]);
            emit_gpr_xor(&mut code, dest, value);
            emit_crc_rounds(&mut code, dest, counter, 32);
        }
        _ => unreachable!(),
    }

    for (index, register) in scratches.iter().enumerate().rev() {
        emit_gpr_stack(&mut code, *register, 8 + (index as u8 * 8), true);
    }
    code.push(0x9d);
    code.extend_from_slice(&[0x48, 0x8d, 0xa4, 0x24]);
    code.extend_from_slice(&STACK_FRAME.to_le_bytes());
    code
}

fn translate_sse42_crc32(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    if insn.mnemonic != "crc32" {
        return Ok(None);
    }

    let mut pos = offset;
    let mut has_f2 = false;
    let mut has_66 = false;
    loop {
        match data.get(pos).copied() {
            Some(0xf2) if !has_f2 => {
                has_f2 = true;
                pos += 1;
            }
            Some(0x66) if !has_66 => {
                has_66 = true;
                pos += 1;
            }
            _ => break,
        }
    }
    if !has_f2 {
        return Err("prefixo F2 da instrução CRC32 ausente".to_string());
    }
    let (rex, has_rex) = match data.get(pos).copied() {
        Some(byte @ 0x40..=0x4f) => {
            pos += 1;
            (byte, true)
        }
        _ => (0x40, false),
    };
    if rex & 0x02 != 0 {
        return Err("prefixo REX.X inesperado em instrução CRC32".to_string());
    }
    if data.get(pos..pos + 2) != Some(&[0x0f, 0x38]) {
        return Err("encoding CRC32 não corresponde ao mnemonic".to_string());
    }
    let opcode = *data.get(pos + 2).ok_or("opcode CRC32 truncado")?;
    let width = match (opcode, has_66, rex & 0x08 != 0) {
        (0xf0, false, false) => 8,
        (0xf1, true, false) => 16,
        (0xf1, false, false) => 32,
        (0xf1, false, true) => 64,
        _ => return Err("forma CRC32 não suportada".to_string()),
    };
    let modrm_pos = pos + 3;
    let modrm = decode_modrm(data, modrm_pos).ok_or("ModRM CRC32 truncado")?;
    if modrm.mode != 3 || modrm.sib.is_some() || modrm.displacement_size != 0 {
        return Err("redução CRC32 implementada apenas para operandos GPR".to_string());
    }
    let orig_len = modrm_pos + modrm.length - offset;
    if orig_len < 5 || orig_len > 15 {
        return Err("instrução CRC32 não comporta o desvio do trampolim".to_string());
    }
    let dest = modrm.reg | (((rex >> 2) & 1) << 3);
    let src = modrm.rm | ((rex & 1) << 3);
    if dest == 4 || (src == 4 && !(width == 8 && !has_rex)) {
        return Err("CRC32 com operando RSP não pode ser redirecionada com segurança".to_string());
    }
    if width == 8 && has_rex && src == 4 {
        return Err("CRC32B com SPL como origem não pode usar trampolim".to_string());
    }
    let needs_value = matches!(width, 8 | 16 | 64);
    let mut scratches = Vec::new();
    for register in 0..16 {
        if register == 4 || register == dest || register == src {
            continue;
        }
        if width == 8 && !has_rex && src >= 4 && register >= 4 {
            continue;
        }
        scratches.push(register);
        if scratches.len() == usize::from(needs_value) + 1 {
            break;
        }
    }
    if scratches.len() != usize::from(needs_value) + 1 {
        return Err("não há registradores GPR temporários para CRC32".to_string());
    }
    let body = emit_crc32_body(dest, src, width, &scratches, has_rex);
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "software CRC32C".to_string(),
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(body),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: Vec::new(),
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn skip_extra(name: &str) -> bool {
    use std::sync::OnceLock;
    static SET: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    let set = SET.get_or_init(|| {
        std::env::var("RT_SKIP_EXTRA")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    });
    set.contains(name)
}

fn translate_extra(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    if !skip_extra("quick") {
        if let Some(plan) = crate::extra_quick::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    if !skip_extra("moves") {
        if let Some(plan) = crate::extra_moves::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    if !skip_extra("blend") {
        if let Some(plan) = crate::extra_blend::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    if !skip_extra("int") {
        if let Some(plan) = crate::extra_int::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    if !skip_extra("gpr") {
        if let Some(plan) = crate::extra_gpr::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    if !skip_extra("crypto") {
        if let Some(plan) = crate::extra_crypto::translate(data, elf, insn)? {
            return Ok(Some(plan));
        }
    }
    translate_system_fallback(data, elf, insn)
}

fn translate_system_fallback(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    match insn.mnemonic {
        "xgetbv" if insn.len == 3 => Ok(Some(Translation {
            offset,
            addr: insn.addr,
            mnemonic: insn.mnemonic.to_string(),
            legacy_mnemonic: "XCR0=SSE (sem AVX)".to_string(),
            orig_len: insn.len,
            bytes: None,
            trampoline: Some(Trampoline {
                dest: None,
                src1: None,
                op_bytes: Vec::new(),
                // xor edx,edx; mov eax,3 (x87+SSE, sem bits de AVX)
                body: Some(vec![0x31, 0xd2, 0xb8, 0x03, 0x00, 0x00, 0x00]),
                rip_target: None,
                rip_disp_offset: None,
                body_fixups: Vec::new(),
            }),
            vex_sync: None,
            vector_ext: false,
            fallback_inline: None,
        })),
        "rdsspq" | "incsspq" if insn.len >= 3 => {
            let mut bytes = vec![0x90; insn.len];
            if insn.mnemonic == "rdsspq" {
                let slice = data
                    .get(offset..offset + insn.len)
                    .ok_or("instrução truncada")?;
                let mut dec = iced_x86::Decoder::with_ip(
                    64,
                    slice,
                    insn.addr,
                    iced_x86::DecoderOptions::NONE,
                );
                let instr = dec.decode();
                if instr.op_count() > 0 {
                    let full = instr.op0_register().full_register();
                    if let Some(reg) = (((full as usize) >= (iced_x86::Register::RAX as usize)
                        && (full as usize) <= (iced_x86::Register::R15 as usize))
                        .then(|| full.number() as u8))
                    {
                        let mut code = Vec::new();
                        if reg >= 8 {
                            code.push(0x41);
                        }
                        // xor r32, r32 (zera o registro 64-bit)
                        code.extend_from_slice(&[0x31, 0xc0 | ((reg & 7) << 3) | (reg & 7)]);
                        let n = code.len().min(bytes.len());
                        bytes[..n].copy_from_slice(&code[..n]);
                    }
                }
            }
            Ok(Some(Translation {
                offset,
                addr: insn.addr,
                mnemonic: insn.mnemonic.to_string(),
                legacy_mnemonic: "noop/zero (sem CET SHSTK)".to_string(),
                orig_len: insn.len,
                bytes: Some(bytes),
                trampoline: None,
                vex_sync: None,
                vector_ext: false,
                fallback_inline: None,
            }))
        }
        _ => Ok(None),
    }
}

pub fn plan_one(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Err("endereço da instrução não pertence a seção executável".to_string());
    };
    let plan = match crate::translate_ext::translate_extended(data, elf, insn)? {
        Some(plan) => Some(plan),
        None => match translate_extra(data, elf, insn)? {
            Some(plan) => Some(plan),
            None => match translate_vex128(data, offset, insn)? {
                Some(plan) => Some(plan),
                None => translate_sse41_extension(data, offset, insn)?
                    .or(translate_sse41_register(data, offset, insn)?)
                    .or(translate_sse41_simple(data, offset, insn)?)
                    .or(translate_sse42_crc32(data, offset, insn)?),
            },
        },
    };
    if plan
        .as_ref()
        .is_some_and(|translation| translation.orig_len != insn.len)
    {
        return Err("tamanho traduzido difere do decoder formal".to_string());
    }
    if plan
        .as_ref()
        .is_some_and(|translation| translation.trampoline.is_some())
        && !has_reusable_build_id(elf, data)
    {
        return Err(
            "tradução exige trampolim, mas não há PT_NOTE de build-id reaproveitável".to_string(),
        );
    }
    Ok(plan)
}

fn has_reusable_build_id(elf: &ElfInfo, data: &[u8]) -> bool {
    crate::cave::has_gnu_build_id_note(data, &elf.segments)
}

#[cfg(test)]
mod tests {
    use super::translate_vex128;
    use crate::scan::InsnRef;

    fn insn(mnemonic: &str, addr: u64) -> InsnRef<'_> {
        InsnRef {
            addr,
            len: 0,
            mnemonic,
            operands: "",
            text: "",
        }
    }

    #[test]
    fn translates_in_place_avx_arithmetic_to_sse() {
        let translated = translate_vex128(&[0xc5, 0xf8, 0x58, 0xc1], 0, &insn("vaddps", 0x1000))
            .unwrap()
            .unwrap();
        assert_eq!(translated.bytes.unwrap(), [0x0f, 0x58, 0xc1, 0x90]);
        assert_eq!(translated.legacy_mnemonic, "addps");
    }

    #[test]
    fn fixes_rip_relative_operands_when_the_prefix_shrinks() {
        let code = [0xc5, 0xf8, 0x58, 0x05, 0x10, 0, 0, 0];
        let translated = translate_vex128(&code, 0, &insn("vaddps", 0x1000))
            .unwrap()
            .unwrap();
        assert_eq!(
            translated.bytes.unwrap(),
            [0x0f, 0x58, 0x05, 0x11, 0, 0, 0, 0x90]
        );
    }

    #[test]
    fn uses_same_length_movaps_alias_for_extended_registers() {
        let translated = translate_vex128(&[0xc5, 0x79, 0x6f, 0xc0], 0, &insn("vmovdqa", 0))
            .unwrap()
            .unwrap();
        assert_eq!(translated.bytes.unwrap(), [0x44, 0x0f, 0x28, 0xc0]);
        assert_eq!(translated.legacy_mnemonic, "movaps");
    }

    #[test]
    fn creates_a_trampoline_for_a_long_three_operand_instruction() {
        let translated = translate_vex128(
            &[0xc5, 0xf0, 0x58, 0x44, 0x24, 0x10],
            0,
            &insn("vaddps", 0x1000),
        )
        .unwrap()
        .unwrap();
        assert!(translated.bytes.is_none());
        let trampoline = translated.trampoline.unwrap();
        assert_eq!(trampoline.dest, Some(0));
        assert_eq!(trampoline.src1, Some(1));
        assert_eq!(trampoline.op_bytes, [0x0f, 0x58, 0x44, 0x24, 0x10]);
    }

    #[test]
    fn rejects_ymm_and_truncated_instructions() {
        assert!(translate_vex128(&[0xc5, 0xfc, 0x58, 0xc1], 0, &insn("vaddps", 0)).is_err());
        assert!(translate_vex128(&[0xc5, 0xf0, 0x58, 0xc2], 0, &insn("vaddps", 0)).is_err());
    }
}
