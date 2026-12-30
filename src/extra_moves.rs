//! Baseline SSE2/x86-64 translations for scalar lane moves, duplicate moves
//! and unaligned/non-temporal loads.
//!
//! The emitted code uses only baseline x86-64, GPR and SSE2 instructions and
//! never modifies EFLAGS.

use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

const FRAME: i64 = 64;

#[derive(Clone, Copy)]
struct Mem {
    base: Option<u8>,
    index: Option<u8>,
    scale: u8,
    disp: i64,
    rip: Option<u64>,
    seg: Option<u8>,
}

#[derive(Clone, Copy)]
enum Rm {
    Reg(u8),
    Mem(Mem),
}

fn gpr_num(r: Register) -> Option<u8> {
    let r = r.full_register();
    ((r as usize) >= (Register::RAX as usize) && (r as usize) <= (Register::R15 as usize))
        .then(|| r.number() as u8)
}

fn xmm_num(r: Register) -> Option<u8> {
    let r = r.full_register();
    ((r as usize) >= (Register::ZMM0 as usize) && (r as usize) <= (Register::ZMM31 as usize))
        .then(|| r.number() as u8)
}

fn mem_of(i: &Instruction) -> Result<Mem, String> {
    let seg = match i.memory_segment() {
        Register::None => None,
        Register::ES => Some(0x26),
        Register::CS => Some(0x2e),
        Register::SS => Some(0x36),
        Register::DS => Some(0x3e),
        Register::FS => Some(0x64),
        Register::GS => Some(0x65),
        _ => return Err("segmento de memória inválido".to_string()),
    };
    let br = i.memory_base();
    if br == Register::RIP || br == Register::EIP {
        return Ok(Mem {
            base: None,
            index: None,
            scale: 1,
            disp: 0,
            rip: Some(i.ip_rel_memory_address()),
            seg,
        });
    }
    let base = if br == Register::None {
        None
    } else {
        Some(gpr_num(br).ok_or_else(|| "base de memória inválida".to_string())?)
    };
    let ir = i.memory_index();
    let index = if ir == Register::None {
        None
    } else {
        Some(gpr_num(ir).ok_or_else(|| "índice de memória inválido".to_string())?)
    };
    let scale = i.memory_index_scale() as u8;
    if !matches!(scale, 1 | 2 | 4 | 8) {
        return Err("escala de memória inválida".to_string());
    }
    Ok(Mem {
        base,
        index,
        scale,
        disp: i.memory_displacement64() as i64,
        rip: None,
        seg,
    })
}

fn stack_mem(off: i64) -> Rm {
    Rm::Mem(Mem {
        base: Some(4),
        index: None,
        scale: 1,
        disp: off,
        rip: None,
        seg: None,
    })
}

fn pick_temp(avoid: &[u8]) -> Option<u8> {
    const CANDIDATES: &[u8] = &[0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    CANDIDATES
        .iter()
        .copied()
        .find(|r| *r != 4 && !avoid.contains(r))
}

struct Enc {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
}

impl Enc {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            fixups: Vec::new(),
        }
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        prefixes: &[u8],
        w: bool,
        force_rex: bool,
        opcode: &[u8],
        reg: u8,
        rm: Rm,
        imm: &[u8],
        adjust_rsp: i64,
    ) {
        let (rex_x, rex_b) = match rm {
            Rm::Reg(r) => (0, (r >> 3) & 1),
            Rm::Mem(m) => {
                if m.rip.is_some() {
                    (0, 0)
                } else {
                    (
                        m.index.map(|x| (x >> 3) & 1).unwrap_or(0),
                        m.base.map(|b| (b >> 3) & 1).unwrap_or(0),
                    )
                }
            }
        };
        let rex = 0x40 | (u8::from(w) << 3) | (((reg >> 3) & 1) << 2) | (rex_x << 1) | rex_b;
        if let Rm::Mem(m) = rm {
            if let Some(seg) = m.seg {
                self.raw(&[seg]);
            }
        }
        self.raw(prefixes);
        if rex != 0x40 || force_rex {
            self.raw(&[rex]);
        }
        self.raw(opcode);
        let mut pending: Option<(usize, RipTarget)> = None;
        match rm {
            Rm::Reg(r) => {
                self.raw(&[0xc0 | ((reg & 7) << 3) | (r & 7)]);
            }
            Rm::Mem(mut m) => {
                if let Some(target) = m.rip {
                    self.raw(&[((reg & 7) << 3) | 5]);
                    let pos = self.code.len();
                    self.raw(&[0u8; 4]);
                    pending = Some((pos, RipTarget::Absolute(target)));
                } else {
                    if adjust_rsp != 0 && m.base == Some(4) && m.rip.is_none() {
                        m.disp = m.disp.wrapping_add(adjust_rsp);
                    }
                    let base = m.base;
                    let index = m.index;
                    let disp = m.disp;
                    match (base, index) {
                        (None, None) => {
                            self.raw(&[((reg & 7) << 3) | 4, 0x25]);
                            self.raw(&(disp as u32).to_le_bytes());
                        }
                        (Some(b), None) => {
                            let low = b & 7;
                            let need_sib = low == 4;
                            let mod_bits = if disp == 0 && low != 5 {
                                0
                            } else if (-128..=127).contains(&disp) {
                                1
                            } else {
                                2
                            };
                            self.raw(&[(mod_bits << 6) | ((reg & 7) << 3) | low]);
                            if need_sib {
                                self.raw(&[0x24]);
                            }
                            if mod_bits == 1 {
                                self.raw(&[disp as i8 as u8]);
                            } else if mod_bits == 2 {
                                self.raw(&(disp as u32).to_le_bytes());
                            }
                        }
                        (b_opt, Some(idx)) => {
                            let b = b_opt.unwrap_or(5);
                            let low_b = b & 7;
                            let low_i = idx & 7;
                            let scale_bits = match m.scale {
                                1 => 0,
                                2 => 1,
                                4 => 2,
                                _ => 3,
                            };
                            let no_base = b_opt.is_none();
                            let mod_bits = if no_base {
                                0
                            } else if disp == 0 && low_b != 5 {
                                0
                            } else if (-128..=127).contains(&disp) {
                                1
                            } else {
                                2
                            };
                            self.raw(&[(mod_bits << 6) | ((reg & 7) << 3) | 4]);
                            self.raw(&[(scale_bits << 6) | (low_i << 3) | low_b]);
                            if no_base {
                                self.raw(&(disp as u32).to_le_bytes());
                            } else if mod_bits == 1 {
                                self.raw(&[disp as i8 as u8]);
                            } else if mod_bits == 2 {
                                self.raw(&(disp as u32).to_le_bytes());
                            }
                        }
                    }
                }
            }
        }
        self.raw(imm);
        if let Some((disp_offset, target)) = pending {
            let next_ip_offset = self.code.len();
            self.fixups.push(BodyFixup {
                disp_offset,
                next_ip_offset,
                target,
            });
        }
    }

    fn frame(&mut self) {
        self.raw(&[0x48, 0x8d, 0xa4, 0x24]);
        self.raw(&(-FRAME as i32).to_le_bytes());
    }

    fn unframe(&mut self) {
        self.raw(&[0x48, 0x8d, 0xa4, 0x24]);
        self.raw(&(FRAME as i32).to_le_bytes());
    }

    fn save_gpr(&mut self, reg: u8, off: i64, load: bool) {
        self.emit(
            &[],
            true,
            false,
            &[if load { 0x8b } else { 0x89 }],
            reg,
            stack_mem(off),
            &[],
            0,
        );
    }

    fn lea_stack(&mut self, dst: u8, disp: i64) {
        self.emit(&[], true, false, &[0x8d], dst, stack_mem(disp), &[], 0);
    }

    fn mov_imm32(&mut self, dst: u8, value: u32) {
        self.emit(
            &[],
            false,
            false,
            &[0xc7],
            0,
            Rm::Reg(dst),
            &value.to_le_bytes(),
            0,
        );
    }

    fn xmm_store_mem(&mut self, reg: u8, mem: Rm, adjust: i64) {
        self.emit(&[0xf3], false, false, &[0x0f, 0x7f], reg, mem, &[], adjust);
    }

    fn xmm_load_mem(&mut self, reg: u8, mem: Rm, adjust: i64) {
        self.emit(&[0xf3], false, false, &[0x0f, 0x6f], reg, mem, &[], adjust);
    }

    fn load_stack(&mut self, width: usize, dst: u8, off: i64) {
        match width {
            1 => self.emit(&[], false, false, &[0x0f, 0xb6], dst, stack_mem(off), &[], 0),
            2 => self.emit(&[], false, false, &[0x0f, 0xb7], dst, stack_mem(off), &[], 0),
            4 => self.emit(&[], false, false, &[0x8b], dst, stack_mem(off), &[], 0),
            _ => self.emit(&[], true, false, &[0x8b], dst, stack_mem(off), &[], 0),
        }
    }

    fn store_stack(&mut self, width: usize, src: u8, off: i64) {
        match width {
            1 => self.emit(
                &[],
                false,
                src >= 4,
                &[0x88],
                src,
                stack_mem(off),
                &[],
                0,
            ),
            2 => self.emit(&[0x66], false, false, &[0x89], src, stack_mem(off), &[], 0),
            4 => self.emit(&[], false, false, &[0x89], src, stack_mem(off), &[], 0),
            _ => self.emit(&[], true, false, &[0x89], src, stack_mem(off), &[], 0),
        }
    }

    fn load_mem(&mut self, width: usize, dst: u8, mem: Mem) {
        match width {
            1 => self.emit(
                &[],
                false,
                false,
                &[0x0f, 0xb6],
                dst,
                Rm::Mem(mem),
                &[],
                FRAME,
            ),
            2 => self.emit(
                &[],
                false,
                false,
                &[0x0f, 0xb7],
                dst,
                Rm::Mem(mem),
                &[],
                FRAME,
            ),
            4 => self.emit(&[], false, false, &[0x8b], dst, Rm::Mem(mem), &[], FRAME),
            _ => self.emit(&[], true, false, &[0x8b], dst, Rm::Mem(mem), &[], FRAME),
        }
    }

    fn store_mem(&mut self, width: usize, src: u8, mem: Mem) {
        match width {
            1 => self.emit(
                &[],
                false,
                src >= 4,
                &[0x88],
                src,
                Rm::Mem(mem),
                &[],
                FRAME,
            ),
            2 => self.emit(
                &[0x66],
                false,
                false,
                &[0x89],
                src,
                Rm::Mem(mem),
                &[],
                FRAME,
            ),
            4 => self.emit(&[], false, false, &[0x89], src, Rm::Mem(mem), &[], FRAME),
            _ => self.emit(&[], true, false, &[0x89], src, Rm::Mem(mem), &[], FRAME),
        }
    }
}

fn make_trampoline(
    offset: usize,
    insn: &InsnRef<'_>,
    legacy: &str,
    enc: Enc,
) -> Translation {
    Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: legacy.to_string(),
        orig_len: insn.len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(enc.code),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: enc.fixups,
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }
}

fn mem_avoid(mem: &Mem) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(b) = mem.base {
        out.push(b);
    }
    if let Some(x) = mem.index {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

fn translate_pinsr(
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    let (sz, lane_mask) = match insn.mnemonic {
        "pinsrb" => (1usize, 0x0f),
        "pinsrw" => (2usize, 0x07),
        "pinsrd" => (4usize, 0x03),
        "pinsrq" => (8usize, 0x01),
        _ => return Ok(None),
    };
    if i.op_count() < 3 || i.op_kind(0) != OpKind::Register {
        return Ok(None);
    }
    let dest = match xmm_num(i.op_register(0)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let lane = (i.immediate8() as usize) & lane_mask;
    let lane_off = 16 + (lane * sz) as i64;
    let mut enc = Enc::new();
    enc.frame();

    match i.op_kind(1) {
        OpKind::Register => {
            let src = match gpr_num(i.op_register(1)) {
                Some(r) => r,
                None => return Ok(None),
            };
            enc.xmm_store_mem(dest, stack_mem(16), 0);
            if src == 4 {
                let temp = match pick_temp(&[4]) {
                    Some(r) => r,
                    None => return Ok(None),
                };
                enc.save_gpr(temp, 0, false);
                enc.lea_stack(temp, FRAME);
                enc.store_stack(sz, temp, lane_off);
                enc.save_gpr(temp, 0, true);
            } else {
                enc.store_stack(sz, src, lane_off);
            }
            enc.xmm_load_mem(dest, stack_mem(16), 0);
        }
        OpKind::Memory => {
            let mem = match mem_of(i) {
                Ok(m) => m,
                Err(_) => return Ok(None),
            };
            let avoid = mem_avoid(&mem);
            let temp = match pick_temp(&avoid) {
                Some(r) => r,
                None => return Ok(None),
            };
            enc.save_gpr(temp, 0, false);
            enc.xmm_store_mem(dest, stack_mem(16), 0);
            enc.load_mem(sz, temp, mem);
            enc.store_stack(sz, temp, lane_off);
            enc.xmm_load_mem(dest, stack_mem(16), 0);
            enc.save_gpr(temp, 0, true);
        }
        _ => return Ok(None),
    }
    enc.unframe();
    Ok(Some(make_trampoline(
        offset,
        insn,
        "SSE2 lane insert",
        enc,
    )))
}

fn translate_pextr(
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    let (sz, lane_mask) = match insn.mnemonic {
        "pextrb" => (1usize, 0x0f),
        "pextrw" => (2usize, 0x07),
        "pextrd" | "extractps" => (4usize, 0x03),
        "pextrq" => (8usize, 0x01),
        _ => return Ok(None),
    };
    if i.op_count() < 3 || i.op_kind(1) != OpKind::Register {
        return Ok(None);
    }
    let src = match xmm_num(i.op_register(1)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let lane = (i.immediate8() as usize) & lane_mask;
    let lane_off = 16 + (lane * sz) as i64;
    let mut enc = Enc::new();
    enc.frame();
    enc.xmm_store_mem(src, stack_mem(16), 0);

    match i.op_kind(0) {
        OpKind::Register => {
            let dest = match gpr_num(i.op_register(0)) {
                Some(r) if r != 4 => r,
                _ => return Ok(None),
            };
            enc.load_stack(sz, dest, lane_off);
        }
        OpKind::Memory => {
            let mem = match mem_of(i) {
                Ok(m) => m,
                Err(_) => return Ok(None),
            };
            let avoid = mem_avoid(&mem);
            let temp = match pick_temp(&avoid) {
                Some(r) => r,
                None => return Ok(None),
            };
            enc.save_gpr(temp, 0, false);
            enc.load_stack(sz, temp, lane_off);
            enc.store_mem(sz, temp, mem);
            enc.save_gpr(temp, 0, true);
        }
        _ => return Ok(None),
    }
    enc.unframe();
    Ok(Some(make_trampoline(
        offset,
        insn,
        "SSE2 lane extract",
        enc,
    )))
}

fn translate_insertps(
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    if i.op_count() < 3 || i.op_kind(0) != OpKind::Register {
        return Ok(None);
    }
    let dest = match xmm_num(i.op_register(0)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let imm = i.immediate8();
    let dst_lane = ((imm >> 6) & 3) as usize;
    let src_lane = ((imm >> 4) & 3) as usize;
    let zmask = imm & 0x0f;

    let mut enc = Enc::new();
    enc.frame();
    let temp = match match i.op_kind(1) {
        OpKind::Memory => mem_of(i).ok().and_then(|m| pick_temp(&mem_avoid(&m))),
        _ => pick_temp(&[]),
    } {
        Some(r) => r,
        None => return Ok(None),
    };
    enc.save_gpr(temp, 0, false);
    enc.xmm_store_mem(dest, stack_mem(16), 0);

    match i.op_kind(1) {
        OpKind::Register => {
            let src = match xmm_num(i.op_register(1)) {
                Some(r) if r < 16 => r,
                _ => return Ok(None),
            };
            enc.xmm_store_mem(src, stack_mem(32), 0);
            enc.load_stack(4, temp, 32 + (src_lane * 4) as i64);
        }
        OpKind::Memory => {
            let mem = match mem_of(i) {
                Ok(m) => m,
                Err(_) => return Ok(None),
            };
            enc.load_mem(4, temp, mem);
        }
        _ => return Ok(None),
    }
    enc.store_stack(4, temp, 16 + (dst_lane * 4) as i64);

    if zmask != 0 {
        enc.mov_imm32(temp, 0);
        for lane in 0..4usize {
            if zmask & (1u8 << lane) != 0 {
                enc.store_stack(4, temp, 16 + (lane * 4) as i64);
            }
        }
    }

    enc.xmm_load_mem(dest, stack_mem(16), 0);
    enc.save_gpr(temp, 0, true);
    enc.unframe();
    Ok(Some(make_trampoline(
        offset,
        insn,
        "SSE2 insertps",
        enc,
    )))
}

fn translate_dup(
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    if i.op_count() < 2 || i.op_kind(0) != OpKind::Register {
        return Ok(None);
    }
    let dest = match xmm_num(i.op_register(0)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let mut enc = Enc::new();
    enc.frame();
    if insn.mnemonic == "movddup" {
        match i.op_kind(1) {
            OpKind::Register => {
                let src = match xmm_num(i.op_register(1)) {
                    Some(r) if r < 16 => r,
                    _ => return Ok(None),
                };
                enc.emit(&[0x66], false, false, &[0x0f, 0x70], dest, Rm::Reg(src), &[0x44], 0);
            }
            OpKind::Memory => {
                let mem = match mem_of(i) {
                    Ok(m) => m,
                    Err(_) => return Ok(None),
                };
                enc.emit(
                    &[0xf3],
                    false,
                    false,
                    &[0x0f, 0x7e],
                    dest,
                    Rm::Mem(mem),
                    &[],
                    FRAME,
                );
                enc.emit(
                    &[0x66],
                    false,
                    false,
                    &[0x0f, 0x70],
                    dest,
                    Rm::Reg(dest),
                    &[0x44],
                    0,
                );
            }
            _ => return Ok(None),
        }
    } else {
        let imm = if insn.mnemonic == "movshdup" { 0xf5u8 } else { 0xa0u8 };
        match i.op_kind(1) {
            OpKind::Register => {
                let src = match xmm_num(i.op_register(1)) {
                    Some(r) if r < 16 => r,
                    _ => return Ok(None),
                };
                enc.emit(&[0x66], false, false, &[0x0f, 0x70], dest, Rm::Reg(src), &[imm], 0);
            }
            OpKind::Memory => {
                let mem = match mem_of(i) {
                    Ok(m) => m,
                    Err(_) => return Ok(None),
                };
                enc.emit(
                    &[0x66],
                    false,
                    false,
                    &[0x0f, 0x70],
                    dest,
                    Rm::Mem(mem),
                    &[imm],
                    FRAME,
                );
            }
            _ => return Ok(None),
        }
    }
    enc.unframe();
    Ok(Some(make_trampoline(
        offset,
        insn,
        "SSE2 duplicate shuffle",
        enc,
    )))
}

fn translate_lddqu(
    offset: usize,
    data: &[u8],
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    if i.op_count() < 2 || i.op_kind(0) != OpKind::Register {
        return Ok(None);
    }
    let dest = match xmm_num(i.op_register(0)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let mem = match mem_of(i) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    if i.op_kind(1) != OpKind::Memory {
        return Ok(None);
    }

    // Inline rewrite F2 0F F0 /r -> F3 0F 6F /r (movdqu), same byte length.
    let end = offset + insn.len;
    if end <= data.len() {
        let mut pos = offset;
        let mut f2_pos = None;
        while pos < end {
            match data[pos] {
                0x26 | 0x2e | 0x36 | 0x3e | 0x64 | 0x65 | 0x66 | 0x67 | 0xf0 | 0xf3 => {
                    pos += 1;
                }
                0xf2 => {
                    if f2_pos.is_none() {
                        f2_pos = Some(pos);
                    }
                    pos += 1;
                }
                _ => break,
            }
        }
        if pos < end && (0x40..=0x4f).contains(&data[pos]) {
            pos += 1;
        }
        if let Some(f2) = f2_pos {
            if pos + 1 < end && data[pos] == 0x0f && data[pos + 1] == 0xf0 {
                let mut bytes = data[offset..end].to_vec();
                bytes[f2 - offset] = 0xf3;
                bytes[pos - offset + 1] = 0x6f;
                return Ok(Some(Translation {
                    offset,
                    addr: insn.addr,
                    mnemonic: insn.mnemonic.to_string(),
                    legacy_mnemonic: "movdqu".to_string(),
                    orig_len: insn.len,
                    bytes: Some(bytes),
                    trampoline: None,
                    vex_sync: None,
                    vector_ext: false,
                    fallback_inline: None,
                }));
            }
        }
    }

    let mut enc = Enc::new();
    enc.frame();
    enc.xmm_load_mem(dest, Rm::Mem(mem), FRAME);
    enc.unframe();
    Ok(Some(make_trampoline(offset, insn, "movdqu", enc)))
}

fn translate_movntdqa(
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    if i.op_count() < 2 || i.op_kind(0) != OpKind::Register || i.op_kind(1) != OpKind::Memory {
        return Ok(None);
    }
    let dest = match xmm_num(i.op_register(0)) {
        Some(r) if r < 16 => r,
        _ => return Ok(None),
    };
    let mem = match mem_of(i) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    let mut enc = Enc::new();
    enc.frame();
    enc.xmm_load_mem(dest, Rm::Mem(mem), FRAME);
    enc.unframe();
    Ok(Some(make_trampoline(
        offset,
        insn,
        "movdqu (movntdqa)",
        enc,
    )))
}

pub fn translate(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    if !matches!(
        insn.mnemonic,
        "pinsrb"
            | "pinsrw"
            | "pinsrd"
            | "pinsrq"
            | "pextrb"
            | "pextrd"
            | "pextrq"
            | "pextrw"
            | "insertps"
            | "extractps"
            | "movddup"
            | "movshdup"
            | "movsldup"
            | "lddqu"
            | "movntdqa"
    ) {
        return Ok(None);
    }
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    if insn.len == 0 || insn.len > 15 {
        return Ok(None);
    }
    let Some(bytes) = data.get(offset..offset.saturating_add(insn.len)) else {
        return Ok(None);
    };
    let mut decoder = Decoder::with_ip(64, bytes, insn.addr, DecoderOptions::NONE);
    let i = decoder.decode();
    if i.code() == iced_x86::Code::INVALID || i.len() != insn.len {
        return Ok(None);
    }
    match insn.mnemonic {
        "pinsrb" | "pinsrw" | "pinsrd" | "pinsrq" => translate_pinsr(offset, insn, &i),
        "pextrb" | "pextrd" | "pextrq" | "pextrw" | "extractps" => {
            translate_pextr(offset, insn, &i)
        }
        "insertps" => translate_insertps(offset, insn, &i),
        "movddup" | "movshdup" | "movsldup" => translate_dup(offset, insn, &i),
        "lddqu" => translate_lddqu(offset, data, insn, &i),
        "movntdqa" => translate_movntdqa(offset, insn, &i),
        _ => Ok(None),
    }
}
