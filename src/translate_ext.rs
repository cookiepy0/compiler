//! Extended trampoline translations (AVX/AVX2/AVX-512, BMI1/BMI2, SSE4.1).
//! The emitted code uses only baseline x86-64/SSE2/GPR instructions.

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind, Register};
use std::collections::{HashMap, HashSet};

use crate::cave::{SHADOW_K_BASE, SHADOW_SIZE, SHADOW_VEC_BASE};
use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

const FRAME: i64 = 2048;
const XMM_SAVE_BASE: i64 = 0;
const GPR_SAVE_BASE: i64 = 256;
const TEMP_BASE: i64 = 512;

#[derive(Clone, Copy, Debug)]
struct MemSpec {
    base: Option<u8>,
    index: Option<u8>,
    scale: u8,
    disp: i64,
    rip_target: Option<u64>,
    segment: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
enum Rm {
    Reg(u8),
    Mem(MemSpec),
    Shadow(usize),
}

struct Emit {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
    saved_xmm: Vec<u8>,
    busy_xmm: Vec<u8>,
    used_gpr: Vec<u8>,
    next_temp: i64,
    xmm_avoid: Vec<u8>,
    saved_flags: Option<u8>,
}

fn reg_vector_num(r: Register) -> Option<u8> {
    let full = r.full_register();
    ((full as usize) >= (Register::ZMM0 as usize) && (full as usize) <= (Register::ZMM31 as usize))
        .then(|| r.number() as u8)
}

fn reg_is_k(r: Register) -> bool {
    (r as usize) >= (Register::K0 as usize) && (r as usize) <= (Register::K7 as usize)
}

fn reg_k_num(r: Register) -> Option<u8> {
    reg_is_k(r).then(|| r.number() as u8)
}

fn gpr_num(r: Register) -> Option<u8> {
    let full = r.full_register();
    ((full as usize) >= (Register::RAX as usize) && (full as usize) <= (Register::R15 as usize))
        .then(|| full.number() as u8)
}

fn decode_at(data: &[u8], offset: usize, addr: u64) -> Option<Instruction> {
    let bytes = data.get(offset..)?;
    let mut decoder = Decoder::with_ip(64, bytes, addr, DecoderOptions::NONE);
    let instr = decoder.decode();
    if instr.code() == iced_x86::Code::INVALID || instr.len() == 0 {
        None
    } else {
        Some(instr)
    }
}

fn mem_spec(instr: &Instruction) -> Result<MemSpec, String> {
    let segment = match instr.memory_segment() {
        Register::None => None,
        Register::ES => Some(0x26),
        Register::CS => Some(0x2e),
        Register::SS => Some(0x36),
        Register::DS => Some(0x3e),
        Register::FS => Some(0x64),
        Register::GS => Some(0x65),
        _ => return Err("segmento de memória inválido".to_string()),
    };
    let base_reg = instr.memory_base();
    if base_reg == Register::RIP || base_reg == Register::EIP {
        return Ok(MemSpec {
            base: None,
            index: None,
            scale: 1,
            disp: 0,
            rip_target: Some(instr.ip_rel_memory_address()),
            segment,
        });
    }
    let base = if base_reg == Register::None {
        None
    } else {
        Some(gpr_num(base_reg).ok_or_else(|| "base de memória não é GPR".to_string())?)
    };
    let index_reg = instr.memory_index();
    let index = if index_reg == Register::None {
        None
    } else {
        Some(gpr_num(index_reg).ok_or_else(|| "índice de memória não é GPR".to_string())?)
    };
    let scale = instr.memory_index_scale() as u8;
    if !matches!(scale, 1 | 2 | 4 | 8) {
        return Err("escala de memória inválida".to_string());
    }
    Ok(MemSpec {
        base,
        index,
        scale,
        disp: instr.memory_displacement64() as i64,
        rip_target: None,
        segment,
    })
}

fn mem_plus(mut mem: MemSpec, delta: i64) -> MemSpec {
    if let Some(target) = mem.rip_target {
        mem.rip_target = Some(target.wrapping_add(delta as u64));
    } else {
        mem.disp = mem.disp.wrapping_add(delta);
    }
    mem
}

fn shadow_vec_off(reg: u8, chunk: usize) -> usize {
    SHADOW_VEC_BASE + (reg as usize) * 64 + chunk * 16
}

fn shadow_k_off(k: u8) -> usize {
    SHADOW_K_BASE + (k as usize) * 8
}

fn stack_mem(off: i64) -> MemSpec {
    MemSpec {
        base: Some(4),
        index: None,
        scale: 1,
        disp: off,
        rip_target: None,
        segment: None,
    }
}

impl Emit {
    fn new() -> Self {
        let mut out = Self {
            code: Vec::new(),
            fixups: Vec::new(),
            saved_xmm: Vec::new(),
            busy_xmm: Vec::new(),
            used_gpr: Vec::new(),
            next_temp: TEMP_BASE,
            xmm_avoid: Vec::new(),
            saved_flags: None,
        };
        // lea rsp, [rsp - FRAME] (does not touch flags)
        out.raw_bytes(&[0x48, 0x8d, 0xa4, 0x24]);
        out.raw_u32((-FRAME) as u32);
        out
    }

    fn raw_u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }
    fn raw_u8(&mut self, v: u8) {
        self.code.push(v);
    }
    fn raw_bytes(&mut self, b: &[u8]) {
        self.code.extend_from_slice(b);
    }

    fn alloc_temp(&mut self, size: i64) -> i64 {
        let off = (self.next_temp + 15) & !15;
        self.next_temp = off + size;
        off
    }

    fn alloc_xmm(&mut self, avoid: &[u8]) -> Result<u8, String> {
        let reg = (0u8..16)
            .find(|r| {
                !self.busy_xmm.contains(r) && !avoid.contains(r) && !self.xmm_avoid.contains(r)
            })
            .ok_or_else(|| "sem registrador XMM temporário livre".to_string())?;
        if !self.saved_xmm.contains(&reg) {
            let slot = XMM_SAVE_BASE + (self.saved_xmm.len() as i64) * 16;
            self.saved_xmm.push(reg);
            self.emit_simd_mem_fixed(&[0xf3], &[0x0f, 0x7f], reg, stack_mem(slot))?;
        }
        self.busy_xmm.push(reg);
        Ok(reg)
    }

    fn free_xmm(&mut self, reg: u8) {
        self.busy_xmm.retain(|r| *r != reg);
    }

    fn reserve_flags_reg(&mut self, avoid: &[u8]) -> Result<(), String> {
        let reg = self.alloc_gpr(avoid)?;
        self.save_flags_to(reg);
        self.saved_flags = Some(reg);
        Ok(())
    }

    fn alloc_gpr(&mut self, avoid: &[u8]) -> Result<u8, String> {
        const CANDIDATES: &[u8] = &[1, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let reg = CANDIDATES
            .iter()
            .copied()
            .find(|r| !self.used_gpr.contains(r) && !avoid.contains(r))
            .ok_or_else(|| "sem registrador GPR temporário livre".to_string())?;
        let slot = GPR_SAVE_BASE + (self.used_gpr.len() as i64) * 8;
        self.used_gpr.push(reg);
        self.emit_gpr_mem_fixed(&[], true, &[0x89], reg, stack_mem(slot))?;
        Ok(reg)
    }

    fn alloc_low_gpr(&mut self, avoid: &[u8]) -> Result<u8, String> {
        const CANDIDATES: &[u8] = &[1, 3, 0, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let reg = CANDIDATES
            .iter()
            .copied()
            .find(|r| !self.used_gpr.contains(r) && !avoid.contains(r))
            .ok_or_else(|| "sem registrador GPR temporário livre".to_string())?;
        let slot = GPR_SAVE_BASE + (self.used_gpr.len() as i64) * 8;
        self.used_gpr.push(reg);
        self.emit_gpr_mem_fixed(&[], true, &[0x89], reg, stack_mem(slot))?;
        Ok(reg)
    }

    fn emit_xmm_stack(&mut self, reg: u8, slot: i64, load: bool) -> Result<(), String> {
        let opcode = [0x0f, if load { 0x6f } else { 0x7f }];
        self.emit_simd_mem_fixed(&[0xf3], &opcode, reg, stack_mem(slot))
    }

    fn emit_simd_mem_fixed(
        &mut self,
        prefix: &[u8],
        opcode: &[u8],
        reg: u8,
        mem: MemSpec,
    ) -> Result<(), String> {
        self.emit_insn(
            prefix,
            false,
            false,
            opcode,
            reg,
            Rm::Mem(mem),
            &[],
            0,
            false,
        )
    }

    fn emit_gpr_mem_fixed(
        &mut self,
        prefix: &[u8],
        rex_w: bool,
        opcode: &[u8],
        reg: u8,
        mem: MemSpec,
    ) -> Result<(), String> {
        self.emit_insn(
            prefix,
            rex_w,
            false,
            opcode,
            reg,
            Rm::Mem(mem),
            &[],
            0,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_insn(
        &mut self,
        prefixes: &[u8],
        rex_w: bool,
        force_rex: bool,
        opcode: &[u8],
        reg_field: u8,
        rm: Rm,
        imm: &[u8],
        adjust_rsp_delta: i64,
        adjust_rsp: bool,
    ) -> Result<(), String> {
        let rex_r = (reg_field >> 3) & 1;
        let (rex_x, rex_b) = match rm {
            Rm::Reg(r) => (0, (r >> 3) & 1),
            Rm::Mem(mem) => {
                if mem.rip_target.is_some() {
                    (0, 0)
                } else {
                    (
                        mem.index.map(|i| (i >> 3) & 1).unwrap_or(0),
                        mem.base.map(|b| (b >> 3) & 1).unwrap_or(0),
                    )
                }
            }
            Rm::Shadow(_) => (0, 0),
        };
        let rex = 0x40 | (u8::from(rex_w) << 3) | (rex_r << 2) | (rex_x << 1) | rex_b;
        if let Rm::Mem(mem) = rm {
            if let Some(segment) = mem.segment {
                self.raw_u8(segment);
            }
        }
        self.raw_bytes(prefixes);
        if rex != 0x40 || force_rex {
            self.raw_u8(rex);
        }
        self.raw_bytes(opcode);
        let mut pending: Option<(usize, RipTarget)> = None;
        match rm {
            Rm::Reg(r) => {
                self.raw_u8(0xc0 | ((reg_field & 7) << 3) | (r & 7));
            }
            Rm::Mem(mut mem) => {
                if let Some(target) = mem.rip_target {
                    self.raw_u8(((reg_field & 7) << 3) | 5);
                    let pos = self.code.len();
                    self.raw_u32(0);
                    pending = Some((pos, RipTarget::Absolute(target)));
                } else {
                    if adjust_rsp && mem.base == Some(4) {
                        mem.disp = mem.disp.wrapping_add(adjust_rsp_delta);
                    }
                    let base = mem.base;
                    let index = mem.index;
                    let disp = mem.disp;
                    match (base, index) {
                        (None, None) => {
                            self.raw_u8(((reg_field & 7) << 3) | 4);
                            self.raw_u8(0x25);
                            self.raw_u32(disp as u32);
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
                            self.raw_u8((mod_bits << 6) | ((reg_field & 7) << 3) | low);
                            if need_sib {
                                self.raw_u8(0x24);
                            }
                            if mod_bits == 1 {
                                self.raw_u8(disp as i8 as u8);
                            } else if mod_bits == 2 {
                                self.raw_u32(disp as u32);
                            }
                        }
                        (b_opt, Some(idx)) => {
                            let b = b_opt.unwrap_or(5);
                            let low_b = b & 7;
                            let low_i = idx & 7;
                            let scale_bits = match mem.scale {
                                1 => 0,
                                2 => 1,
                                4 => 2,
                                8 => 3,
                                _ => 0,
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
                            self.raw_u8((mod_bits << 6) | ((reg_field & 7) << 3) | 4);
                            self.raw_u8((scale_bits << 6) | (low_i << 3) | low_b);
                            if no_base {
                                self.raw_u32(disp as u32);
                            } else if mod_bits == 1 {
                                self.raw_u8(disp as i8 as u8);
                            } else if mod_bits == 2 {
                                self.raw_u32(disp as u32);
                            }
                        }
                    }
                }
            }
            Rm::Shadow(offset) => {
                if offset >= SHADOW_SIZE {
                    return Err("acesso a shadow fora da área reservada".to_string());
                }
                self.raw_u8(((reg_field & 7) << 3) | 5);
                let pos = self.code.len();
                self.raw_u32(0);
                pending = Some((pos, RipTarget::Shadow(offset)));
            }
        }
        self.raw_bytes(imm);
        if let Some((disp_offset, target)) = pending {
            let next_ip_offset = self.code.len();
            self.fixups.push(BodyFixup {
                disp_offset,
                next_ip_offset,
                target,
            });
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(Vec<u8>, Vec<BodyFixup>), String> {
        if let Some(reg) = self.saved_flags {
            self.restore_flags_from(reg);
        }
        for idx in (0..self.used_gpr.len()).rev() {
            let reg = self.used_gpr[idx];
            let slot = GPR_SAVE_BASE + (idx as i64) * 8;
            self.emit_insn(
                &[],
                true,
                false,
                &[0x8b],
                reg,
                Rm::Mem(stack_mem(slot)),
                &[],
                0,
                false,
            )?;
        }
        for idx in (0..self.saved_xmm.len()).rev() {
            let reg = self.saved_xmm[idx];
            let slot = XMM_SAVE_BASE + (idx as i64) * 16;
            self.emit_xmm_stack(reg, slot, true)?;
        }
        self.raw_bytes(&[0x48, 0x8d, 0xa4, 0x24]);
        self.raw_u32(FRAME as u32);
        Ok((self.code, self.fixups))
    }

    // --- generic encoders ---
    fn alu_reg_reg(
        &mut self,
        width: u32,
        opcode: u8,
        dst_or_rm: u8,
        reg: u8,
    ) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[opcode],
            reg,
            Rm::Reg(dst_or_rm),
            &[],
            0,
            false,
        )
    }
    fn mov_rr(&mut self, width: u32, dst: u8, src: u8) -> Result<(), String> {
        // MOV r/m, r
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0x89],
            src,
            Rm::Reg(dst),
            &[],
            0,
            false,
        )
    }
    fn load_rr(&mut self, width: u32, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0x8b],
            dst,
            Rm::Reg(src),
            &[],
            0,
            false,
        )
    }
    fn load_mem(&mut self, width: u32, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0x8b],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn lea_mem(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[],
            true,
            false,
            &[0x8d],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn store_mem(&mut self, width: u32, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0x89],
            src,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn load_byte_mem(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        let force = (4..=7).contains(&dst);
        self.emit_insn(
            &[],
            false,
            force,
            &[0x0f, 0xb6],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn load_sbyte_mem(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        let force = (4..=7).contains(&dst);
        self.emit_insn(
            &[],
            false,
            force,
            &[0x0f, 0xbe],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn store_byte_mem(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        let force = (4..=7).contains(&src);
        self.emit_insn(
            &[],
            false,
            force,
            &[0x88],
            src,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn store_word_mem(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x89],
            src,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn mov_imm(&mut self, width: u32, dst: u8, value: i32) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0xc7],
            0,
            Rm::Reg(dst),
            &value.to_le_bytes(),
            0,
            false,
        )
    }
    fn alu_imm(
        &mut self,
        width: u32,
        digit: u8,
        dst: u8,
        imm: i32,
        imm8: bool,
    ) -> Result<(), String> {
        if imm8 && (-128..=127).contains(&imm) {
            self.emit_insn(
                &[],
                width == 64,
                false,
                &[0x83],
                digit,
                Rm::Reg(dst),
                &[imm as u8],
                0,
                false,
            )
        } else {
            self.emit_insn(
                &[],
                width == 64,
                false,
                &[0x81],
                digit,
                Rm::Reg(dst),
                &imm.to_le_bytes(),
                0,
                false,
            )
        }
    }
    fn reg_op_unary(&mut self, width: u32, digit: u8, dst: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0xf7],
            digit,
            Rm::Reg(dst),
            &[],
            0,
            false,
        )
    }
    fn reg_inc(&mut self, width: u32, reg: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0xff],
            0,
            Rm::Reg(reg),
            &[],
            0,
            false,
        )
    }
    fn reg_dec(&mut self, width: u32, reg: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0xff],
            1,
            Rm::Reg(reg),
            &[],
            0,
            false,
        )
    }
    fn test_rr(&mut self, width: u32, a: u8, b: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0x85],
            b,
            Rm::Reg(a),
            &[],
            0,
            false,
        )
    }
    fn setcc(&mut self, cc: u8, reg: u8) -> Result<(), String> {
        let force = (4..=7).contains(&reg);
        self.emit_insn(
            &[],
            false,
            force,
            &[0x0f, 0x90 | cc],
            0,
            Rm::Reg(reg),
            &[],
            0,
            false,
        )
    }
    fn jcc(&mut self, cc: u8) -> usize {
        self.raw_bytes(&[0x0f, 0x80 | cc]);
        let pos = self.code.len();
        self.raw_bytes(&[0, 0, 0, 0]);
        pos
    }
    fn patch_jcc(&mut self, pos: usize) {
        let rel = (self.code.len() as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn jmp(&mut self) -> usize {
        self.raw_u8(0xe9);
        let pos = self.code.len();
        self.raw_bytes(&[0, 0, 0, 0]);
        pos
    }
    fn patch_jmp(&mut self, pos: usize, target: usize) {
        let rel = (target as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn patch_jcc_to(&mut self, pos: usize, target: usize) {
        let rel = (target as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn shift_imm(&mut self, width: u32, digit: u8, reg: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            width == 64,
            false,
            &[0xc1],
            digit,
            Rm::Reg(reg),
            &[imm],
            0,
            false,
        )
    }
    fn shr_imm(&mut self, width: u32, reg: u8, imm: u8) -> Result<(), String> {
        self.shift_imm(width, 5, reg, imm)
    }
    fn patch_here(&mut self, pos: usize) {
        let here = self.code.len();
        self.patch_jmp(pos, here);
    }
    fn patch_jcc_here(&mut self, pos: usize) {
        let here = self.code.len();
        let rel = (here as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn emit_pop_raw(&mut self, reg: u8) {
        if reg >= 8 {
            self.raw_u8(0x41);
        }
        self.raw_u8(0x58 | (reg & 7));
    }
    fn emit_push_raw(&mut self, reg: u8) {
        if reg >= 8 {
            self.raw_u8(0x41);
        }
        self.raw_u8(0x50 | (reg & 7));
    }
    fn save_flags_to(&mut self, reg: u8) {
        self.raw_u8(0x9c);
        self.emit_pop_raw(reg);
    }
    fn restore_flags_from(&mut self, reg: u8) {
        self.emit_push_raw(reg);
        self.raw_u8(0x9d);
    }

    // --- vector / shadow helpers ---
    fn movdqu_reg(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x6f],
            dst,
            Rm::Reg(src),
            &[],
            0,
            false,
        )
    }
    fn movdqu_load_mem(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x6f],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn movdqu_store_mem(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x7f],
            src,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }
    fn load_shadow_vec(&mut self, dst: u8, off: usize) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x6f],
            dst,
            Rm::Shadow(off),
            &[],
            0,
            false,
        )
    }
    fn store_shadow_vec(&mut self, src: u8, off: usize) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x7f],
            src,
            Rm::Shadow(off),
            &[],
            0,
            false,
        )
    }
    fn pxor(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, 0xef],
            dst,
            Rm::Reg(src),
            &[],
            0,
            false,
        )
    }
    fn simd_reg(
        &mut self,
        prefix: &[u8],
        opcode: &[u8],
        dst: u8,
        src: u8,
        imm: &[u8],
    ) -> Result<(), String> {
        self.emit_insn(
            prefix,
            false,
            false,
            opcode,
            dst,
            Rm::Reg(src),
            imm,
            0,
            false,
        )
    }
    fn simd_mem_prog(
        &mut self,
        prefix: &[u8],
        opcode: &[u8],
        reg: u8,
        mem: MemSpec,
        imm: &[u8],
    ) -> Result<(), String> {
        self.emit_insn(
            prefix,
            false,
            false,
            opcode,
            reg,
            Rm::Mem(mem),
            imm,
            FRAME,
            true,
        )
    }

    fn load_chunk(&mut self, reg: u8, chunk: usize, avoid: &[u8]) -> Result<u8, String> {
        let dst = self.alloc_xmm(avoid)?;
        if reg < 16 && chunk == 0 {
            self.movdqu_reg(dst, reg)?;
        } else {
            self.load_shadow_vec(dst, shadow_vec_off(reg, chunk))?;
        }
        Ok(dst)
    }

    fn write_chunk(&mut self, reg: u8, chunk: usize, src: u8) -> Result<(), String> {
        if reg < 16 && chunk == 0 {
            self.movdqu_reg(reg, src)
        } else {
            self.store_shadow_vec(src, shadow_vec_off(reg, chunk))
        }
    }

    fn write_vec(&mut self, dest: u8, chunks: &[u8]) -> Result<(), String> {
        let mut zero: Option<u8> = None;
        for chunk in 0..4 {
            let src = if chunk < chunks.len() {
                chunks[chunk]
            } else {
                if zero.is_none() {
                    let z = self.alloc_xmm(chunks)?;
                    self.pxor(z, z)?;
                    zero = Some(z);
                }
                zero.unwrap()
            };
            self.write_chunk(dest, chunk, src)?;
        }
        Ok(())
    }

    fn load_k_to_gpr(&mut self, k: u8, avoid: &[u8]) -> Result<u8, String> {
        let reg = self.alloc_gpr(avoid)?;
        self.emit_insn(
            &[],
            true,
            false,
            &[0x8b],
            reg,
            Rm::Shadow(shadow_k_off(k)),
            &[],
            0,
            false,
        )?;
        Ok(reg)
    }
    fn store_gpr_to_k(&mut self, k: u8, reg: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            true,
            false,
            &[0x89],
            reg,
            Rm::Shadow(shadow_k_off(k)),
            &[],
            0,
            false,
        )
    }
}

fn make_translation(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
    emit: Emit,
    legacy: &str,
) -> Result<Option<Translation>, String> {
    let orig_len = insn.len;
    let (body, fixups) = emit.finish()?;
    if offset + orig_len > data.len() {
        return Err("instrução além do ELF".to_string());
    }
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: legacy.to_string(),
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(body),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: fixups,
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

fn operand_reg(instr: &Instruction, idx: u32) -> Option<Register> {
    (idx < instr.op_count() && instr.op_kind(idx) == OpKind::Register)
        .then(|| instr.op_register(idx))
}
fn is_mem_op(instr: &Instruction, idx: u32) -> bool {
    idx < instr.op_count() && instr.op_kind(idx) == OpKind::Memory
}
fn gpr_avoid(instr: &Instruction) -> Vec<u8> {
    let mut out = Vec::new();
    if instr.memory_base() != Register::None {
        if let Some(b) = gpr_num(instr.memory_base()) {
            if !out.contains(&b) {
                out.push(b);
            }
        }
    }
    if instr.memory_index() != Register::None {
        if let Some(x) = gpr_num(instr.memory_index()) {
            if !out.contains(&x) {
                out.push(x);
            }
        }
    }
    for i in 0..instr.op_count() {
        if let Some(r) = operand_reg(instr, i) {
            if let Some(n) = gpr_num(r) {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

fn load_gpr_operand(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: u32,
    avoid: &[u8],
) -> Result<u8, String> {
    let dst = emit.alloc_gpr(avoid)?;
    if let Some(r) = operand_reg(instr, idx).and_then(gpr_num) {
        emit.mov_rr(width, dst, r)?;
    } else if is_mem_op(instr, idx) {
        let mem = mem_spec(instr)?;
        emit.load_mem(width, dst, mem, true)?;
    } else {
        return Err("operando GPR inválido".to_string());
    }
    Ok(dst)
}

// ---------------- BMI1 / BMI2 ----------------

fn translate_bmi(
    data: &[u8],
    offset: usize,
    instr: &Instruction,
    insn: &InsnRef<'_>,
    mn: &str,
) -> Option<Result<Option<Translation>, String>> {
    if !matches!(
        mn,
        "andn" | "blsi" | "bzhi" | "mulx" | "pdep" | "pext" | "tzcnt"
    ) {
        return None;
    }
    Some(
        translate_bmi_inner(data, offset, instr, insn, mn)
            .and_then(|emit| make_translation(data, offset, insn, emit, "GPR sequence")),
    )
}

fn translate_bmi_inner(
    _data: &[u8],
    _offset: usize,
    instr: &Instruction,
    _insn: &InsnRef<'_>,
    mn: &str,
) -> Result<Emit, String> {
    let mut emit = Emit::new();
    let avoid = gpr_avoid(instr);
    let width = if operand_reg(instr, 0)
        .map(|r| r.size() == 8)
        .unwrap_or(false)
    {
        64u32
    } else {
        32u32
    };
    match mn {
        "tzcnt" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("tzcnt sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            let src = load_gpr_operand(&mut emit, instr, 1, width, &avoid_dest)?;
            emit.test_rr(width, src, src)?;
            let jz = emit.jcc(0x4); // jz
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0x0f, 0xbc],
                dest,
                Rm::Reg(src),
                &[],
                0,
                false,
            )?;
            emit.test_rr(width, dest, dest)?;
            let jmp_done = emit.jmp();
            emit.patch_jcc_here(jz);
            emit.mov_imm(width, dest, width as i32)?;
            emit.test_rr(width, dest, dest)?;
            emit.raw_u8(0xf9); // stc
            emit.patch_here(jmp_done);
        }
        "andn" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("andn sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            let t = emit.alloc_gpr(&avoid_dest)?;
            let s1 = operand_reg(instr, 1)
                .and_then(gpr_num)
                .ok_or("andn sem fonte 1")?;
            emit.mov_rr(width, t, s1)?;
            emit.reg_op_unary(width, 2, t)?; // not
            if let Some(s2) = operand_reg(instr, 2).and_then(gpr_num) {
                emit.alu_reg_reg(width, 0x21, t, s2)?; // and t, s2
            } else if is_mem_op(instr, 2) {
                let mem = mem_spec(instr)?;
                emit.emit_insn(
                    &[],
                    width == 64,
                    false,
                    &[0x23],
                    t,
                    Rm::Mem(mem),
                    &[],
                    FRAME,
                    true,
                )?;
            } else {
                return Err("andn sem fonte 2".to_string());
            }
            emit.mov_rr(width, dest, t)?;
        }
        "blsi" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("blsi sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            let src = load_gpr_operand(&mut emit, instr, 1, width, &avoid_dest)?;
            let res = emit.alloc_gpr(&[avoid_dest.clone(), vec![src]].concat())?;
            let flag = emit.alloc_gpr(&[avoid_dest.clone(), vec![src, res]].concat())?;
            let status = emit.alloc_gpr(&[avoid_dest, vec![src, res, flag]].concat())?;
            emit.mov_rr(width, res, src)?;
            emit.mov_imm(32, flag, 0)?;
            emit.reg_op_unary(width, 3, res)?; // neg res, CF = src != 0
            emit.setcc(0x2, flag)?; // setc flag (0/1)
            emit.alu_reg_reg(width, 0x21, res, src)?; // and res, src (ZF/SF/PF/OF from result, CF=0)
            emit.save_flags_to(status);
            emit.alu_reg_reg(64, 0x09, status, flag)?; // status |= flag (CF)
            emit.restore_flags_from(status);
            emit.mov_rr(width, dest, res)?;
        }
        "bzhi" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("bzhi sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            let mut avoid_alloc = avoid_dest.clone();
            avoid_alloc.push(1); // RCX é usado como contagem de deslocamento
            let ts = load_gpr_operand(&mut emit, instr, 1, width, &avoid_alloc)?;
            let ti = emit.alloc_gpr(&[avoid_alloc.clone(), vec![ts]].concat())?;
            if let Some(s2) = operand_reg(instr, 2).and_then(gpr_num) {
                emit.mov_rr(32, ti, s2)?;
            } else if is_mem_op(instr, 2) {
                let mem = mem_spec(instr)?;
                emit.load_mem(32, ti, mem, true)?;
            } else {
                return Err("bzhi sem índice".to_string());
            }
            emit.alu_imm(32, 4, ti, 0xff, false)?; // and ti, 0xff
            let tm = emit.alloc_gpr(&[avoid_alloc, vec![ts, ti]].concat())?;
            emit.alu_imm(32, 7, ti, width as i32, true)?; // cmp ti, width
            let jae = emit.jcc(0x3);
            // save RCX manually (shift count must be cl)
            let rcx_slot = emit.alloc_temp(8);
            emit.store_mem(64, 1, stack_mem(rcx_slot), false)?;
            emit.mov_rr(32, 1, ti)?;
            emit.mov_imm(width, tm, 1)?;
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0xd3],
                4,
                Rm::Reg(tm),
                &[],
                0,
                false,
            )?;
            emit.reg_dec(width, tm)?;
            emit.alu_reg_reg(width, 0x21, tm, ts)?; // and tm, ts -> flags CF=0
            let jdone = emit.jmp();
            emit.patch_jcc_here(jae);
            emit.mov_rr(width, tm, ts)?;
            emit.test_rr(width, tm, tm)?;
            emit.raw_u8(0xf9); // stc, CF=1
            emit.patch_here(jdone);
            if dest != 1 {
                emit.load_mem(64, 1, stack_mem(rcx_slot), false)?;
            }
            emit.mov_rr(width, dest, tm)?;
        }
        "mulx" => {
            let dest_hi = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("mulx sem destino 1")?;
            let dest_lo = operand_reg(instr, 1)
                .and_then(gpr_num)
                .ok_or("mulx sem destino 2")?;
            let rf = emit.alloc_gpr(&avoid)?;
            let ts = load_gpr_operand(
                &mut emit,
                instr,
                2,
                width,
                &[avoid.clone(), vec![rf]].concat(),
            )?;
            let tlo = emit.alloc_gpr(&[avoid.clone(), vec![rf, ts]].concat())?;
            let thi = emit.alloc_gpr(&[avoid.clone(), vec![rf, ts, tlo]].concat())?;
            emit.save_flags_to(rf);
            let srax = emit.alloc_temp(8);
            let srdx = emit.alloc_temp(8);
            emit.store_mem(64, 0, stack_mem(srax), false)?;
            emit.store_mem(64, 2, stack_mem(srdx), false)?;
            emit.mov_rr(64, 0, 2)?; // rax = rdx
            emit.reg_op_unary(width, 4, ts)?; // mul ts -> rdx:rax
            emit.mov_rr(width, tlo, 0)?;
            emit.mov_rr(width, thi, 2)?;
            emit.load_mem(64, 0, stack_mem(srax), false)?;
            emit.load_mem(64, 2, stack_mem(srdx), false)?;
            emit.mov_rr(width, dest_hi, thi)?;
            emit.mov_rr(width, dest_lo, tlo)?;
            emit.restore_flags_from(rf);
        }
        "pdep" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("pdep sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            emit.reserve_flags_reg(&avoid_dest)?;
            let src = load_gpr_operand(&mut emit, instr, 1, width, &avoid_dest)?;
            let mask = load_gpr_operand(
                &mut emit,
                instr,
                2,
                width,
                &[avoid_dest.clone(), vec![src]].concat(),
            )?;
            let res = emit.alloc_gpr(&[avoid_dest.clone(), vec![src, mask]].concat())?;
            let bitpos = emit.alloc_gpr(&[avoid_dest, vec![src, mask, res]].concat())?;
            emit.mov_imm(width, res, 0)?;
            let top = emit.code.len();
            emit.test_rr(width, mask, mask)?;
            let jdone_zero = emit.jcc(0x4);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0x0f, 0xbc],
                bitpos,
                Rm::Reg(mask),
                &[],
                0,
                false,
            )?; // bsf
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0xd1],
                5,
                Rm::Reg(src),
                &[],
                0,
                false,
            )?; // shr src,1
            let jnc = emit.jcc(0x3);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0x0f, 0xab],
                bitpos,
                Rm::Reg(res),
                &[],
                0,
                false,
            )?; // bts res, bitpos
            emit.patch_jcc_here(jnc);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0x0f, 0xb3],
                bitpos,
                Rm::Reg(mask),
                &[],
                0,
                false,
            )?; // btr mask, bitpos
            let jtop = emit.jmp();
            emit.patch_jmp(jtop, top);
            emit.patch_jcc_here(jdone_zero);
            emit.mov_rr(width, dest, res)?;
        }
        "pext" => {
            let dest = operand_reg(instr, 0)
                .and_then(gpr_num)
                .ok_or("pext sem destino")?;
            let mut avoid_dest = avoid.clone();
            avoid_dest.push(dest);
            emit.reserve_flags_reg(&avoid_dest)?;
            let src = load_gpr_operand(&mut emit, instr, 1, width, &avoid_dest)?;
            let mask = load_gpr_operand(
                &mut emit,
                instr,
                2,
                width,
                &[avoid_dest.clone(), vec![src]].concat(),
            )?;
            let res = emit.alloc_gpr(&[avoid_dest.clone(), vec![src, mask]].concat())?;
            let outpos = emit.alloc_gpr(&[avoid_dest, vec![src, mask, res]].concat())?;
            emit.mov_imm(width, res, 0)?;
            emit.mov_imm(width, outpos, 0)?;
            let top = emit.code.len();
            emit.test_rr(width, mask, mask)?;
            let jdone_zero = emit.jcc(0x4);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0xd1],
                5,
                Rm::Reg(mask),
                &[],
                0,
                false,
            )?; // shr mask,1
            let jskip = emit.jcc(0x3);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0xd1],
                5,
                Rm::Reg(src),
                &[],
                0,
                false,
            )?; // shr src,1
            let jnobit = emit.jcc(0x3);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0x0f, 0xab],
                outpos,
                Rm::Reg(res),
                &[],
                0,
                false,
            )?; // bts res,outpos
            emit.patch_jcc_here(jnobit);
            emit.reg_inc(width, outpos)?;
            let jtop1 = emit.jmp();
            emit.patch_jmp(jtop1, top);
            emit.patch_jcc_here(jskip);
            emit.emit_insn(
                &[],
                width == 64,
                false,
                &[0xd1],
                5,
                Rm::Reg(src),
                &[],
                0,
                false,
            )?; // shr src,1
            let jtop2 = emit.jmp();
            emit.patch_jmp(jtop2, top);
            emit.patch_jcc_here(jdone_zero);
            emit.mov_rr(width, dest, res)?;
        }
        _ => return Err(format!("BMI não suportado: {mn}")),
    }
    Ok(emit)
}

// ---------------- SSE4.1 extra ----------------

fn vector_operand_regs(instr: &Instruction, extra: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..instr.op_count() {
        if let Some(r) = operand_reg(instr, i) {
            if let Some(n) = reg_vector_num(r) {
                if n < 16 && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    for e in extra {
        if !out.contains(e) {
            out.push(*e);
        }
    }
    out
}

fn load_xmm_reg_or_mem(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    avoid: &[u8],
) -> Result<u8, String> {
    let dst = emit.alloc_xmm(avoid)?;
    if let Some(r) = operand_reg(instr, idx) {
        let n = reg_vector_num(r).ok_or_else(|| "operando não é vetorial".to_string())?;
        if n < 16 {
            emit.movdqu_reg(dst, n)?;
        } else {
            emit.load_shadow_vec(dst, shadow_vec_off(n, 0))?;
        }
    } else if is_mem_op(instr, idx) {
        let mem = mem_spec(instr)?;
        emit.movdqu_load_mem(dst, mem, true)?;
    } else {
        return Err("operando XMM inválido".to_string());
    }
    Ok(dst)
}

fn xmm_op(emit: &mut Emit, prefix: &[u8], opcode: &[u8], dst: u8, src: u8) -> Result<(), String> {
    emit.simd_reg(prefix, opcode, dst, src, &[])
}

fn xmm_shift_imm(emit: &mut Emit, opcode: u8, digit: u8, reg: u8, imm: u8) -> Result<(), String> {
    emit.emit_insn(
        &[0x66],
        false,
        false,
        &[0x0f, opcode],
        digit,
        Rm::Reg(reg),
        &[imm],
        0,
        false,
    )
}

fn write_legacy_xmm(emit: &mut Emit, dest: u8, src: u8) -> Result<(), String> {
    // Legacy SSE writes the low 128 bits and preserves the upper YMM shadow.
    emit.write_chunk(dest, 0, src)
}

fn translate_sse_extra(
    data: &[u8],
    offset: usize,
    instr: &Instruction,
    insn: &InsnRef<'_>,
    mn: &str,
) -> Option<Result<Option<Translation>, String>> {
    if !matches!(mn, "pmulld" | "ptest" | "pblendvb") {
        return None;
    }
    Some(
        translate_sse_inner(data, offset, instr, insn, mn)
            .and_then(|e| make_translation(data, offset, insn, e, "SSE2 sequence")),
    )
}

fn translate_sse_inner(
    _data: &[u8],
    _offset: usize,
    instr: &Instruction,
    _insn: &InsnRef<'_>,
    mn: &str,
) -> Result<Emit, String> {
    let mut emit = Emit::new();
    let avoid = vector_operand_regs(instr, if mn == "pblendvb" { &[0] } else { &[] });
    emit.xmm_avoid = avoid.clone();
    match mn {
        "pmulld" => {
            let dest_reg = operand_reg(instr, 0)
                .and_then(reg_vector_num)
                .ok_or("pmulld sem destino")?;
            let a = load_xmm_reg_or_mem(&mut emit, instr, 0, &avoid)?;
            let b = load_xmm_reg_or_mem(&mut emit, instr, 1, &avoid)?;
            let even = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(even, a)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xf4], even, b)?; // pmuludq
            let oa = emit.alloc_xmm(&avoid)?;
            let ob = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(oa, a)?;
            emit.movdqu_reg(ob, b)?;
            xmm_shift_imm(&mut emit, 0x73, 2, oa, 32)?; // psrlq oa, 32
            xmm_shift_imm(&mut emit, 0x73, 2, ob, 32)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xf4], oa, ob)?; // pmuludq odd
            for reg in [even, oa] {
                xmm_shift_imm(&mut emit, 0x73, 6, reg, 32)?; // psllq 32
                xmm_shift_imm(&mut emit, 0x73, 2, reg, 32)?; // psrlq 32
            }
            xmm_shift_imm(&mut emit, 0x73, 6, oa, 32)?; // put odd results in odd dwords
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xeb], even, oa)?; // por
            write_legacy_xmm(&mut emit, dest_reg, even)?;
        }
        "pblendvb" => {
            let dest_reg = operand_reg(instr, 0)
                .and_then(reg_vector_num)
                .ok_or("pblendvb sem destino")?;
            let d = load_xmm_reg_or_mem(&mut emit, instr, 0, &avoid)?;
            let s = load_xmm_reg_or_mem(&mut emit, instr, 1, &avoid)?;
            let m = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(m, 0)?; // mask is implicitly XMM0
            let zero = emit.alloc_xmm(&avoid)?;
            emit.pxor(zero, zero)?;
            // mask bytes 0xff where MSB set
            let t = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(t, zero)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0x64], t, m)?; // pcmpgtb t, m (0 > signed m)
                                                              // s_selected = s & t ; d_selected = (~t) & d
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xdb], s, t)?; // pand s, t
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xdf], t, d)?; // pandn t, d -> ~t & d
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xeb], s, t)?; // por
            write_legacy_xmm(&mut emit, dest_reg, s)?;
        }
        "ptest" => {
            let a = load_xmm_reg_or_mem(&mut emit, instr, 0, &avoid)?;
            let b = load_xmm_reg_or_mem(&mut emit, instr, 1, &avoid)?;
            let t1 = emit.alloc_xmm(&avoid)?;
            let t2 = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(t1, a)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xdb], t1, b)?; // a & b
            emit.movdqu_reg(t2, a)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0xdf], t2, b)?; // (~a) & b
            let zero = emit.alloc_xmm(&avoid)?;
            emit.pxor(zero, zero)?;
            // build gpr masks: pmovmskb after pcmpeqd with zero
            let zav = emit.alloc_xmm(&avoid)?;
            let zbv = emit.alloc_xmm(&avoid)?;
            emit.movdqu_reg(zav, t1)?;
            emit.movdqu_reg(zbv, t2)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0x76], zav, zero)?;
            xmm_op(&mut emit, &[0x66], &[0x0f, 0x76], zbv, zero)?;
            let gavoid = gpr_avoid(instr);
            let g1 = emit.alloc_gpr(&gavoid)?;
            let g2 = emit.alloc_gpr(&gavoid)?;
            let flags = emit.alloc_gpr(&gavoid)?;
            let cf = emit.alloc_gpr(&gavoid)?;
            emit.emit_insn(
                &[0x66],
                false,
                false,
                &[0x0f, 0xd7],
                g1,
                Rm::Reg(zav),
                &[],
                0,
                false,
            )?;
            emit.emit_insn(
                &[0x66],
                false,
                false,
                &[0x0f, 0xd7],
                g2,
                Rm::Reg(zbv),
                &[],
                0,
                false,
            )?;
            emit.mov_imm(32, flags, 0)?;
            emit.alu_imm(32, 7, g1, 0xffff, false)?; // cmp g1, 0xffff
            emit.mov_imm(32, cf, 0)?;
            emit.setcc(0x4, cf)?; // sete
            emit.emit_insn(&[], false, false, &[0xc1], 4, Rm::Reg(cf), &[6], 0, false)?; // shl cf,6
            emit.alu_reg_reg(32, 0x09, flags, cf)?; // or flags, cf (ZF)
            emit.alu_imm(32, 7, g2, 0xffff, false)?;
            emit.mov_imm(32, cf, 0)?;
            emit.setcc(0x4, cf)?;
            emit.alu_reg_reg(32, 0x09, flags, cf)?; // CF
            emit.alu_imm(32, 1, flags, 2, true)?; // or flags, 2 (reserved bit1)
            emit.emit_push_raw(flags);
            emit.raw_u8(0x9d); // popfq
        }
        _ => return Err(format!("SSE4.1 não suportado: {mn}")),
    }
    Ok(emit)
}

fn reg_vec_bytes(r: Register) -> usize {
    let v = r as usize;
    if v >= Register::ZMM0 as usize && v <= Register::ZMM31 as usize {
        64
    } else if v >= Register::YMM0 as usize && v <= Register::YMM31 as usize {
        32
    } else {
        16
    }
}

fn first_vec_operand_bytes(instr: &Instruction) -> Result<usize, String> {
    for i in 0..instr.op_count() {
        if let Some(r) = operand_reg(instr, i) {
            if reg_vector_num(r).is_some() {
                return Ok(reg_vec_bytes(r));
            }
        }
    }
    Err("sem operando vetorial para determinar largura".to_string())
}

fn op_mask_info(instr: &Instruction) -> Option<(u8, bool)> {
    let k = instr.op_mask();
    if k == Register::None {
        return None;
    }
    let n = reg_k_num(k)?;
    if n == 0 {
        None
    } else {
        Some((n, instr.zeroing_masking()))
    }
}

fn spill_reg_chunks(emit: &mut Emit, reg: u8, width: usize, avoid: &[u8]) -> Result<i64, String> {
    let buf = emit.alloc_temp(width as i64);
    for chunk in 0..width / 16 {
        let t = emit.alloc_xmm(avoid)?;
        if reg < 16 && chunk == 0 {
            emit.movdqu_reg(t, reg)?;
        } else {
            emit.load_shadow_vec(t, shadow_vec_off(reg, chunk))?;
        }
        emit.movdqu_store_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
        emit.free_xmm(t);
    }
    Ok(buf)
}

fn spill_mem_chunks(
    emit: &mut Emit,
    mem: MemSpec,
    width: usize,
    avoid: &[u8],
) -> Result<i64, String> {
    let buf = emit.alloc_temp(width as i64);
    for chunk in 0..width / 16 {
        let t = emit.alloc_xmm(avoid)?;
        emit.movdqu_load_mem(t, mem_plus(mem, (chunk as i64) * 16), true)?;
        emit.movdqu_store_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
        emit.free_xmm(t);
    }
    Ok(buf)
}

fn spill_mem_chunks_masked(
    emit: &mut Emit,
    mem: MemSpec,
    width: usize,
    esize: u32,
    k: u8,
    gavoid: &[u8],
) -> Result<i64, String> {
    let buf = emit.alloc_temp(width as i64);
    let kval = emit.load_k_to_gpr(k, gavoid)?;
    let tmp = emit.alloc_gpr(gavoid)?;
    let lanes = width / esize as usize;
    for lane in 0..lanes {
        emit.emit_insn(
            &[],
            true,
            false,
            &[0x0f, 0xba],
            4,
            Rm::Reg(kval),
            &[lane as u8],
            0,
            false,
        )?; // bt kval, lane
        let jskip = emit.jcc(0x3); // jnc
        let off = (lane as i64) * esize as i64;
        let src = mem_plus(mem, off);
        match esize {
            1 => {
                emit.load_byte_mem(tmp, src, true)?;
                emit.store_byte_mem(tmp, stack_mem(buf + off), false)?;
            }
            2 => {
                emit.emit_insn(
                    &[],
                    false,
                    false,
                    &[0x0f, 0xb7],
                    tmp,
                    Rm::Mem(src),
                    &[],
                    FRAME,
                    true,
                )?;
                emit.store_word_mem(tmp, stack_mem(buf + off), false)?;
            }
            4 => {
                emit.load_mem(32, tmp, src, true)?;
                emit.store_mem(32, tmp, stack_mem(buf + off), false)?;
            }
            8 => {
                emit.load_mem(64, tmp, src, true)?;
                emit.store_mem(64, tmp, stack_mem(buf + off), false)?;
            }
            _ => return Err("tamanho de elemento inválido".to_string()),
        }
        emit.patch_jcc_here(jskip);
    }
    Ok(buf)
}

fn write_mem_result_buffer_masked(
    emit: &mut Emit,
    mem: MemSpec,
    src_buf: i64,
    width: usize,
    k: u8,
    esize: u32,
    gavoid: &[u8],
) -> Result<(), String> {
    let kval = emit.load_k_to_gpr(k, gavoid)?;
    let tmp = emit.alloc_gpr(gavoid)?;
    let lanes = width / esize as usize;
    for lane in 0..lanes {
        emit.emit_insn(
            &[],
            true,
            false,
            &[0x0f, 0xba],
            4,
            Rm::Reg(kval),
            &[lane as u8],
            0,
            false,
        )?; // bt
        let jskip = emit.jcc(0x3);
        let off = (lane as i64) * esize as i64;
        let dst = mem_plus(mem, off);
        match esize {
            1 => {
                emit.load_byte_mem(tmp, stack_mem(src_buf + off), false)?;
                emit.store_byte_mem(tmp, dst, true)?;
            }
            2 => {
                emit.emit_insn(
                    &[],
                    false,
                    false,
                    &[0x0f, 0xb7],
                    tmp,
                    Rm::Mem(stack_mem(src_buf + off)),
                    &[],
                    FRAME,
                    false,
                )?;
                emit.store_word_mem(tmp, dst, true)?;
            }
            4 => {
                emit.load_mem(32, tmp, stack_mem(src_buf + off), false)?;
                emit.store_mem(32, tmp, dst, true)?;
            }
            8 => {
                emit.load_mem(64, tmp, stack_mem(src_buf + off), false)?;
                emit.store_mem(64, tmp, dst, true)?;
            }
            _ => return Err("tamanho de elemento inválido".to_string()),
        }
        emit.patch_jcc_here(jskip);
    }
    Ok(())
}

fn spill_operand_chunks(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: usize,
    avoid: &[u8],
) -> Result<i64, String> {
    if let Some(r) = operand_reg(instr, idx) {
        let n = reg_vector_num(r).ok_or_else(|| "operando não vetorial".to_string())?;
        spill_reg_chunks(emit, n, width, avoid)
    } else if is_mem_op(instr, idx) {
        let mem = mem_spec(instr)?;
        spill_mem_chunks(emit, mem, width, avoid)
    } else {
        Err("operando vetorial inválido".to_string())
    }
}

fn spill_operand_chunks_masked(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: usize,
    esize: u32,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    if let Some(r) = operand_reg(instr, idx) {
        let n = reg_vector_num(r).ok_or_else(|| "operando não vetorial".to_string())?;
        spill_reg_chunks(emit, n, width, avoid)
    } else if is_mem_op(instr, idx) {
        let mem = mem_spec(instr)?;
        if let Some((k, _)) = op_mask_info(instr) {
            spill_mem_chunks_masked(emit, mem, width, esize, k, gavoid)
        } else {
            spill_mem_chunks(emit, mem, width, avoid)
        }
    } else {
        Err("operando vetorial inválido".to_string())
    }
}

fn spill_operand_chunks_skip_if_mask_zero(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: usize,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    if let Some(r) = operand_reg(instr, idx) {
        let n = reg_vector_num(r).ok_or_else(|| "operando não vetorial".to_string())?;
        return spill_reg_chunks(emit, n, width, avoid);
    }
    if !is_mem_op(instr, idx) {
        return Err("operando vetorial inválido".to_string());
    }
    let mem = mem_spec(instr)?;
    if let Some((k, _)) = op_mask_info(instr) {
        let buf = emit.alloc_temp(width as i64);
        let kval = emit.load_k_to_gpr(k, gavoid)?;
        emit.test_rr(64, kval, kval)?;
        let jskip = emit.jcc(0x4); // jz
        for chunk in 0..width / 16 {
            let t = emit.alloc_xmm(avoid)?;
            emit.movdqu_load_mem(t, mem_plus(mem, (chunk as i64) * 16), true)?;
            emit.movdqu_store_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
            emit.free_xmm(t);
        }
        emit.patch_jcc_here(jskip);
        Ok(buf)
    } else {
        spill_mem_chunks(emit, mem, width, avoid)
    }
}

fn spill_broadcast_chunk_masked(
    emit: &mut Emit,
    instr: &Instruction,
    elem: u8,
    source_reg: Option<u8>,
    mem: Option<MemSpec>,
    width: usize,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    let mem = match mem {
        Some(m) if op_mask_info(instr).is_some() => m,
        other => return spill_broadcast_chunk(emit, elem, source_reg, other, width, avoid, gavoid),
    };
    let (k, _) = op_mask_info(instr).unwrap();
    let buf = emit.alloc_temp(width as i64);
    let kval = emit.load_k_to_gpr(k, gavoid)?;
    let lanes = width / elem as usize;
    let checked = if lanes >= 32 {
        kval
    } else {
        let t = emit.alloc_gpr(gavoid)?;
        emit.mov_rr(64, t, kval)?;
        emit.alu_imm(64, 4, t, ((1u64 << lanes) - 1) as i32, false)?;
        t
    };
    emit.test_rr(64, checked, checked)?;
    let jskip = emit.jcc(0x4); // jz: all lanes masked off, skip the memory read
    let inner = spill_broadcast_chunk(emit, elem, source_reg, Some(mem), width, avoid, gavoid)?;
    for chunk in 0..width / 16 {
        let t = emit.alloc_xmm(avoid)?;
        emit.movdqu_load_mem(t, stack_mem(inner + (chunk as i64) * 16), false)?;
        emit.movdqu_store_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
        emit.free_xmm(t);
    }
    emit.patch_jcc_here(jskip);
    Ok(buf)
}

fn load_buf_chunk(emit: &mut Emit, buf: i64, chunk: usize, avoid: &[u8]) -> Result<u8, String> {
    let t = emit.alloc_xmm(avoid)?;
    emit.movdqu_load_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
    Ok(t)
}

fn store_buf_chunk(emit: &mut Emit, buf: i64, chunk: usize, src: u8) -> Result<(), String> {
    emit.movdqu_store_mem(src, stack_mem(buf + (chunk as i64) * 16), false)
}

fn spill_broadcast_chunk(
    emit: &mut Emit,
    elem: u8,
    source_reg: Option<u8>,
    mem: Option<MemSpec>,
    width: usize,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    // elem is 4 or 8 bytes. Build one 16-byte chunk in stack buffer repeated width/16 times.
    let buf = emit.alloc_temp(width as i64);
    let x = emit.alloc_xmm(avoid)?;
    match elem {
        4 => {
            if let Some(r) = source_reg {
                let src = emit.alloc_xmm(avoid)?;
                emit.movdqu_reg(src, r)?;
                // pshufd x, src, 0
                emit.simd_reg(&[0x66], &[0x0f, 0x70], x, src, &[0])?;
                emit.free_xmm(src);
            } else if let Some(m) = mem {
                let g = emit.alloc_gpr(gavoid)?;
                emit.load_mem(32, g, m, true)?;
                emit.emit_insn(
                    &[0x66],
                    false,
                    false,
                    &[0x0f, 0x6e],
                    x,
                    Rm::Reg(g),
                    &[],
                    0,
                    false,
                )?;
                emit.simd_reg(&[0x66], &[0x0f, 0x70], x, x, &[0])?;
                // free g? leave, GPR temp persists
                let _ = g;
            } else {
                return Err("broadcast sem fonte".to_string());
            }
        }
        8 => {
            if let Some(r) = source_reg {
                let src = emit.alloc_xmm(avoid)?;
                emit.movdqu_reg(src, r)?;
                emit.simd_reg(&[0x66], &[0x0f, 0x70], x, src, &[0x44])?;
                emit.free_xmm(src);
            } else if let Some(m) = mem {
                let g = emit.alloc_gpr(gavoid)?;
                emit.load_mem(64, g, m, true)?;
                emit.emit_insn(
                    &[0x66],
                    true,
                    false,
                    &[0x0f, 0x6e],
                    x,
                    Rm::Reg(g),
                    &[],
                    0,
                    false,
                )?;
                emit.simd_reg(&[0x66], &[0x0f, 0x70], x, x, &[0x44])?;
                let _ = g;
            } else {
                return Err("broadcast sem fonte".to_string());
            }
        }
        _ => return Err("broadcast de elemento não suportado".to_string()),
    }
    for chunk in 0..width / 16 {
        emit.movdqu_store_mem(x, stack_mem(buf + (chunk as i64) * 16), false)?;
    }
    emit.free_xmm(x);
    Ok(buf)
}

fn gpr_avoid_dummy() -> Vec<u8> {
    Vec::new()
}

fn build_mask_chunk_xmm(
    emit: &mut Emit,
    kval: u8,
    gtmp: u8,
    scratch: i64,
    chunk: usize,
    esize: u32,
    avoid: &[u8],
) -> Result<u8, String> {
    let lanes = 16 / esize as usize;
    let base_bit = chunk * lanes;
    for lane in 0..lanes {
        let bit = base_bit + lane;
        emit.mov_rr(64, gtmp, kval)?;
        if bit > 0 {
            emit.emit_insn(
                &[],
                true,
                false,
                &[0xc1],
                5,
                Rm::Reg(gtmp),
                &[bit as u8],
                0,
                false,
            )?; // shr gtmp, imm8
        }
        emit.alu_imm(64, 4, gtmp, 1, true)?;
        emit.reg_op_unary(if esize == 8 { 64 } else { 32 }, 3, gtmp)?; // neg
        let off = scratch + (lane as i64) * esize as i64;
        match esize {
            1 => emit.store_byte_mem(gtmp, stack_mem(off), false)?,
            2 => emit.store_word_mem(gtmp, stack_mem(off), false)?,
            4 => emit.store_mem(32, gtmp, stack_mem(off), false)?,
            8 => emit.store_mem(64, gtmp, stack_mem(off), false)?,
            _ => return Err("tamanho de elemento inválido".to_string()),
        }
    }
    let t = emit.alloc_xmm(avoid)?;
    emit.movdqu_load_mem(t, stack_mem(scratch), false)?;
    Ok(t)
}

fn write_reg_result_buffer(
    emit: &mut Emit,
    dest: u8,
    src_buf: i64,
    width: usize,
    mask: Option<(u8, bool)>,
    esize: u32,
    gavoid: &[u8],
    xavoid: &[u8],
) -> Result<(), String> {
    let nchunks = width / 16;
    let mut mask_ctx = None;
    if let Some((k, zeroing)) = mask {
        let kval = emit.load_k_to_gpr(k, gavoid)?;
        let gtmp = emit.alloc_gpr(gavoid)?;
        let scratch = emit.alloc_temp(16);
        mask_ctx = Some((kval, gtmp, scratch, zeroing));
    }
    for chunk in 0..nchunks {
        let r = load_buf_chunk(emit, src_buf, chunk, xavoid)?;
        if let Some((kval, gtmp, scratch, zeroing)) = mask_ctx {
            let m = build_mask_chunk_xmm(emit, kval, gtmp, scratch, chunk, esize, xavoid)?;
            if zeroing {
                emit.simd_reg(&[0x66], &[0x0f, 0xdb], r, m, &[])?; // pand r,m
            } else {
                let old = emit.load_chunk(dest, chunk, xavoid)?;
                emit.simd_reg(&[0x66], &[0x0f, 0xdb], r, m, &[])?; // r &= m
                emit.simd_reg(&[0x66], &[0x0f, 0xdf], m, old, &[])?; // m = ~m & old
                emit.simd_reg(&[0x66], &[0x0f, 0xeb], r, m, &[])?; // r |= m
                emit.free_xmm(old);
            }
            emit.free_xmm(m);
        }
        emit.write_chunk(dest, chunk, r)?;
        emit.free_xmm(r);
    }
    if nchunks < 4 {
        let z = emit.alloc_xmm(xavoid)?;
        emit.pxor(z, z)?;
        for chunk in nchunks..4 {
            emit.write_chunk(dest, chunk, z)?;
        }
        emit.free_xmm(z);
    }
    Ok(())
}

fn write_mem_result_buffer(
    emit: &mut Emit,
    mem: MemSpec,
    src_buf: i64,
    width: usize,
    xavoid: &[u8],
) -> Result<(), String> {
    for chunk in 0..width / 16 {
        let t = load_buf_chunk(emit, src_buf, chunk, xavoid)?;
        emit.movdqu_store_mem(t, mem_plus(mem, (chunk as i64) * 16), true)?;
        emit.free_xmm(t);
    }
    Ok(())
}

fn spill_from_src_buf(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: usize,
    avoid: &[u8],
) -> Result<i64, String> {
    if instr.is_broadcast() && is_mem_op(instr, idx) {
        // memory broadcast element; size from mnemonic element passed via width? handled by caller
        return Err("broadcast tratado pelo chamador".to_string());
    }
    spill_operand_chunks(emit, instr, idx, width, avoid)
}

// ---------------- vector translations ----------------

fn translate_vector(
    data: &[u8],
    offset: usize,
    instr: &Instruction,
    insn: &InsnRef<'_>,
    mn: &str,
) -> Option<Result<Option<Translation>, String>> {
    if !matches!(
        mn,
        "vmovdqa"
            | "vmovdqa64"
            | "vmovdqu"
            | "vmovaps"
            | "vpaddd"
            | "vpaddq"
            | "vpand"
            | "vpcmpeqb"
            | "vpbroadcastd"
            | "vpalignr"
            | "vpermb"
            | "vaddss"
            | "vblendvpd"
            | "vminps"
            | "vextracti128"
            | "vextracti32x4"
            | "vperm2i128"
            | "vpabsw"
            | "valignd"
            | "vpcompressd"
            | "vpdpbusd"
    ) {
        return None;
    }
    Some(
        translate_vector_inner(data, offset, instr, insn, mn).and_then(|e| {
            make_translation(data, offset, insn, e, "baseline SSE2/GPR sequence").map(|plan| {
                plan.map(|mut p| {
                    p.vector_ext = true;
                    p
                })
            })
        }),
    )
}

fn gpr_avoid_for(instr: &Instruction) -> Vec<u8> {
    gpr_avoid(instr)
}

fn translate_vector_inner(
    _data: &[u8],
    _offset: usize,
    instr: &Instruction,
    _insn: &InsnRef<'_>,
    mn: &str,
) -> Result<Emit, String> {
    let mut emit = Emit::new();
    let avoid = vector_operand_regs(instr, &[]);
    emit.xmm_avoid = avoid.clone();
    let gavoid = gpr_avoid_for(instr);
    let imm8 = || -> u32 { (instr.immediate(3) & 0xff) as u32 };
    match mn {
        "vmovdqa" | "vmovdqa64" | "vmovdqu" | "vmovaps" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dest = operand_reg(instr, 0);
            let dest_is_mem = is_mem_op(instr, 0);
            let esize: u32 = if mn == "vmovdqa64" {
                8
            } else if mn == "vmovdqa" || mn == "vmovaps" {
                4
            } else {
                1
            };
            if let Some(dr) = dest {
                let dn = reg_vector_num(dr).ok_or("vmov sem destino vetorial")?;
                let width = reg_vec_bytes(dr);
                let src_buf = if let Some(sr) = operand_reg(instr, 1) {
                    let sn = reg_vector_num(sr).ok_or("vmov fonte inválida")?;
                    spill_reg_chunks(&mut emit, sn, width, &avoid)?
                } else if is_mem_op(instr, 1) {
                    let mem = mem_spec(instr)?;
                    if let Some((k, _)) = op_mask_info(instr) {
                        spill_mem_chunks_masked(&mut emit, mem, width, esize, k, &gavoid)?
                    } else {
                        spill_mem_chunks(&mut emit, mem, width, &avoid)?
                    }
                } else {
                    return Err(format!("{mn}: fonte inválida"));
                };
                write_reg_result_buffer(
                    &mut emit,
                    dn,
                    src_buf,
                    width,
                    op_mask_info(instr),
                    esize,
                    &gavoid,
                    &avoid,
                )?;
            } else if dest_is_mem {
                let width = if let Some(sr) = operand_reg(instr, 1) {
                    reg_vec_bytes(sr)
                } else {
                    return Err("vmov store sem registrador fonte".to_string());
                };
                let sr = operand_reg(instr, 1)
                    .and_then(reg_vector_num)
                    .ok_or("vmov store fonte inválida")?;
                let src_buf = spill_reg_chunks(&mut emit, sr, width, &avoid)?;
                let mem = mem_spec(instr)?;
                if let Some((k, _)) = op_mask_info(instr) {
                    write_mem_result_buffer_masked(
                        &mut emit, mem, src_buf, width, k, esize, &gavoid,
                    )?;
                } else {
                    write_mem_result_buffer(&mut emit, mem, src_buf, width, &avoid)?;
                }
            } else {
                return Err(format!("{mn}: operandos inválidos"));
            }
        }
        "vpaddd" | "vpaddq" | "vpand" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vpadd sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vpadd destino inválido")?;
            let width = reg_vec_bytes(dr);
            let elem = if mn == "vpaddq" { 8u32 } else { 4u32 };
            let s1_buf =
                spill_operand_chunks_masked(&mut emit, instr, 1, width, elem, &avoid, &gavoid)?;
            let s2_buf = if instr.is_broadcast() && is_mem_op(instr, 2) {
                let mem = mem_spec(instr)?;
                spill_broadcast_chunk_masked(
                    &mut emit,
                    instr,
                    elem as u8,
                    None,
                    Some(mem),
                    width,
                    &avoid,
                    &gavoid,
                )?
            } else {
                spill_operand_chunks_masked(&mut emit, instr, 2, width, elem, &avoid, &gavoid)?
            };
            let res_buf = emit.alloc_temp(width as i64);
            let op: &[u8] = match mn {
                "vpaddd" => &[0x0f, 0xfe],
                "vpaddq" => &[0x0f, 0xd4],
                _ => &[0x0f, 0xdb],
            };
            for chunk in 0..width / 16 {
                let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                emit.simd_reg(&[0x66], op, a, b, &[])?;
                store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                emit.free_xmm(a);
                emit.free_xmm(b);
            }
            write_reg_result_buffer(
                &mut emit,
                dn,
                res_buf,
                width,
                op_mask_info(instr),
                elem,
                &gavoid,
                &avoid,
            )?;
        }
        "vpabsw" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vpabsw sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vpabsw destino inválido")?;
            let width = reg_vec_bytes(dr);
            let src_buf =
                spill_operand_chunks_masked(&mut emit, instr, 1, width, 2, &avoid, &gavoid)?;
            let res_buf = emit.alloc_temp(width as i64);
            for chunk in 0..width / 16 {
                let a = load_buf_chunk(&mut emit, src_buf, chunk, &avoid)?;
                let z = emit.alloc_xmm(&avoid)?;
                emit.pxor(z, z)?;
                emit.simd_reg(&[0x66], &[0x0f, 0xf9], z, a, &[])?; // psubw z,a = -a
                emit.simd_reg(&[0x66], &[0x0f, 0xee], a, z, &[])?; // pmaxsw a,z
                store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                emit.free_xmm(a);
                emit.free_xmm(z);
            }
            write_reg_result_buffer(
                &mut emit,
                dn,
                res_buf,
                width,
                op_mask_info(instr),
                2,
                &gavoid,
                &avoid,
            )?;
        }
        "vpalignr" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vpalignr sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vpalignr destino inválido")?;
            let width = reg_vec_bytes(dr);
            let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
            let imm = imm8() as u8;
            let s2_buf = if is_mem_op(instr, 2) && op_mask_info(instr).is_some() {
                spill_palignr_mem_masked(&mut emit, instr, width, imm, &avoid, &gavoid)?
            } else {
                spill_operand_chunks(&mut emit, instr, 2, width, &avoid)?
            };
            let res_buf = emit.alloc_temp(width as i64);
            for chunk in 0..width / 16 {
                if imm >= 32 {
                    let z = emit.alloc_xmm(&avoid)?;
                    emit.pxor(z, z)?;
                    store_buf_chunk(&mut emit, res_buf, chunk, z)?;
                    emit.free_xmm(z);
                } else if imm == 0 {
                    let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                    store_buf_chunk(&mut emit, res_buf, chunk, b)?;
                    emit.free_xmm(b);
                } else if imm >= 16 {
                    let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                    xmm_shift_imm(&mut emit, 0x73, 3, a, imm - 16)?; // psrldq s1, imm-16
                    store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                    emit.free_xmm(a);
                } else {
                    let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                    let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                    xmm_shift_imm(&mut emit, 0x73, 7, a, 16 - imm)?; // pslldq a, 16-imm
                    xmm_shift_imm(&mut emit, 0x73, 3, b, imm)?; // psrldq b, imm
                    emit.simd_reg(&[0x66], &[0x0f, 0xeb], a, b, &[])?; // por a,b
                    store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                    emit.free_xmm(a);
                    emit.free_xmm(b);
                }
            }
            write_reg_result_buffer(
                &mut emit,
                dn,
                res_buf,
                width,
                op_mask_info(instr),
                1,
                &gavoid,
                &avoid,
            )?;
        }
        "vpbroadcastd" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vpbroadcastd sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vpbroadcastd destino inválido")?;
            let width = reg_vec_bytes(dr);
            let res_buf = emit.alloc_temp(width as i64);
            let x = emit.alloc_xmm(&avoid)?;
            let src_reg = operand_reg(instr, 1);
            if let Some(sr) = src_reg {
                if reg_vector_num(sr).is_some() {
                    let sn = reg_vector_num(sr).unwrap();
                    let t = emit.alloc_xmm(&avoid)?;
                    if sn < 16 {
                        emit.movdqu_reg(t, sn)?;
                    } else {
                        emit.load_shadow_vec(t, shadow_vec_off(sn, 0))?;
                    }
                    emit.simd_reg(&[0x66], &[0x0f, 0x70], x, t, &[0])?;
                    emit.free_xmm(t);
                } else if let Some(g) = gpr_num(sr) {
                    emit.emit_insn(
                        &[0x66],
                        false,
                        false,
                        &[0x0f, 0x6e],
                        x,
                        Rm::Reg(g),
                        &[],
                        0,
                        false,
                    )?;
                    emit.simd_reg(&[0x66], &[0x0f, 0x70], x, x, &[0])?;
                } else {
                    return Err("vpbroadcastd fonte inválida".to_string());
                }
            } else if is_mem_op(instr, 1) {
                let mem = mem_spec(instr)?;
                let mut skip_load = None;
                if let Some((k, _)) = op_mask_info(instr) {
                    let kval = emit.load_k_to_gpr(k, &gavoid)?;
                    let lanes = width / 4;
                    let checked = if lanes >= 32 {
                        kval
                    } else {
                        let t = emit.alloc_gpr(&gavoid)?;
                        emit.mov_rr(64, t, kval)?;
                        emit.alu_imm(64, 4, t, ((1u64 << lanes) - 1) as i32, false)?;
                        t
                    };
                    emit.test_rr(64, checked, checked)?;
                    skip_load = Some(emit.jcc(0x4)); // jz: no active lanes
                }
                emit.emit_insn(
                    &[0x66],
                    false,
                    false,
                    &[0x0f, 0x6e],
                    x,
                    Rm::Mem(mem),
                    &[],
                    FRAME,
                    true,
                )?;
                emit.simd_reg(&[0x66], &[0x0f, 0x70], x, x, &[0])?;
                if let Some(pos) = skip_load {
                    emit.patch_jcc_here(pos);
                }
            } else {
                return Err("vpbroadcastd sem fonte".to_string());
            }
            for chunk in 0..width / 16 {
                store_buf_chunk(&mut emit, res_buf, chunk, x)?;
            }
            emit.free_xmm(x);
            write_reg_result_buffer(
                &mut emit,
                dn,
                res_buf,
                width,
                op_mask_info(instr),
                4,
                &gavoid,
                &avoid,
            )?;
        }
        "vaddss" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vaddss sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vaddss destino inválido")?;
            let s1 = operand_reg(instr, 1)
                .and_then(reg_vector_num)
                .ok_or("vaddss sem fonte 1")?;
            let result = emit.alloc_xmm(&avoid)?;
            if s1 < 16 {
                emit.movdqu_reg(result, s1)?;
            } else {
                emit.load_shadow_vec(result, shadow_vec_off(s1, 0))?;
            }
            let mask_info = op_mask_info(instr);
            let mut skip_add = None;
            if let Some((k, _)) = mask_info {
                let kval = emit.load_k_to_gpr(k, &gavoid)?;
                let tmp = emit.alloc_gpr(&gavoid)?;
                emit.mov_rr(64, tmp, kval)?;
                emit.alu_imm(32, 4, tmp, 1, true)?; // and tmp, 1
                emit.test_rr(32, tmp, tmp)?;
                skip_add = Some(emit.jcc(0x4)); // jz: bit 0 masked off, avoid memory read
            }
            if let Some(s2) = operand_reg(instr, 2).and_then(reg_vector_num) {
                let b = emit.alloc_xmm(&avoid)?;
                if s2 < 16 {
                    emit.movdqu_reg(b, s2)?;
                } else {
                    emit.load_shadow_vec(b, shadow_vec_off(s2, 0))?;
                }
                emit.emit_insn(
                    &[0xf3],
                    false,
                    false,
                    &[0x0f, 0x58],
                    result,
                    Rm::Reg(b),
                    &[],
                    0,
                    false,
                )?;
                emit.free_xmm(b);
            } else if is_mem_op(instr, 2) {
                let mem = mem_spec(instr)?;
                emit.emit_insn(
                    &[0xf3],
                    false,
                    false,
                    &[0x0f, 0x58],
                    result,
                    Rm::Mem(mem),
                    &[],
                    FRAME,
                    true,
                )?;
            } else {
                return Err("vaddss fonte 2 inválida".to_string());
            }
            if let Some(pos) = skip_add {
                emit.patch_jcc_here(pos);
            }
            if let Some((k, zeroing)) = mask_info {
                let buf = emit.alloc_temp(16);
                emit.movdqu_store_mem(result, stack_mem(buf), false)?;
                let kval = emit.load_k_to_gpr(k, &gavoid)?;
                let tmp = emit.alloc_gpr(&gavoid)?;
                emit.mov_rr(64, tmp, kval)?;
                emit.alu_imm(32, 4, tmp, 1, true)?;
                emit.test_rr(32, tmp, tmp)?;
                let jset = emit.jcc(0x5); // jnz: mask bit 0 set
                if zeroing {
                    let z = emit.alloc_gpr(&gavoid)?;
                    emit.mov_imm(32, z, 0)?;
                    emit.store_mem(32, z, stack_mem(buf), false)?;
                } else {
                    let old = emit.load_chunk(dn, 0, &avoid)?;
                    let oldg = emit.alloc_gpr(&gavoid)?;
                    emit.emit_insn(
                        &[0x66],
                        false,
                        false,
                        &[0x0f, 0x7e],
                        old,
                        Rm::Reg(oldg),
                        &[],
                        0,
                        false,
                    )?;
                    emit.store_mem(32, oldg, stack_mem(buf), false)?;
                    emit.free_xmm(old);
                }
                emit.patch_jcc_here(jset);
                let out = emit.alloc_xmm(&avoid)?;
                emit.movdqu_load_mem(out, stack_mem(buf), false)?;
                emit.write_vec(dn, &[out])?;
                emit.free_xmm(out);
            } else {
                emit.write_vec(dn, &[result])?;
            }
            emit.free_xmm(result);
        }
        "vextracti128" | "vextracti32x4" => {
            emit.reserve_flags_reg(&gavoid)?;
            let src = operand_reg(instr, 1)
                .and_then(reg_vector_num)
                .ok_or("vextract sem fonte")?;
            let src_width = operand_reg(instr, 1).map(reg_vec_bytes).unwrap_or(32);
            let nchunks = src_width / 16;
            let mut idx = instr.immediate(2) as usize;
            if mn == "vextracti128" {
                idx &= 1;
            } else {
                idx &= 3;
            }
            idx %= nchunks.max(1);
            let t = emit.alloc_xmm(&avoid)?;
            if src < 16 && idx == 0 {
                emit.movdqu_reg(t, src)?;
            } else {
                emit.load_shadow_vec(t, shadow_vec_off(src, idx))?;
            }
            if let Some(dr) = operand_reg(instr, 0).and_then(reg_vector_num) {
                if let Some(mask) = op_mask_info(instr) {
                    let buf = emit.alloc_temp(16);
                    emit.movdqu_store_mem(t, stack_mem(buf), false)?;
                    write_reg_result_buffer(
                        &mut emit,
                        dr,
                        buf,
                        16,
                        Some(mask),
                        4,
                        &gavoid,
                        &avoid,
                    )?;
                } else {
                    emit.write_vec(dr, &[t])?;
                }
            } else if is_mem_op(instr, 0) {
                let mem = mem_spec(instr)?;
                if let Some((k, _)) = op_mask_info(instr) {
                    let buf = emit.alloc_temp(16);
                    emit.movdqu_store_mem(t, stack_mem(buf), false)?;
                    write_mem_result_buffer_masked(&mut emit, mem, buf, 16, k, 4, &gavoid)?;
                } else {
                    emit.movdqu_store_mem(t, mem, true)?;
                }
            } else {
                return Err("vextract destino inválido".to_string());
            }
            emit.free_xmm(t);
        }
        "vperm2i128" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vperm2i128 sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vperm2i128 destino inválido")?;
            let width = 32usize;
            let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
            let s2_buf = spill_operand_chunks(&mut emit, instr, 2, width, &avoid)?;
            let res_buf = emit.alloc_temp(width as i64);
            let imm = imm8();
            let sel_low = imm & 3;
            let zero_low = (imm & 8) != 0;
            let sel_high = (imm >> 4) & 3;
            let zero_high = (imm & 0x80) != 0;
            for lane in 0..2usize {
                let (sel, zero) = if lane == 0 {
                    (sel_low, zero_low)
                } else {
                    (sel_high, zero_high)
                };
                let t = emit.alloc_xmm(&avoid)?;
                if zero {
                    emit.pxor(t, t)?;
                } else {
                    let (buf, src_lane) = if sel < 2 {
                        (s1_buf, sel as usize)
                    } else {
                        (s2_buf, (sel - 2) as usize)
                    };
                    emit.movdqu_load_mem(t, stack_mem(buf + (src_lane as i64) * 16), false)?;
                }
                store_buf_chunk(&mut emit, res_buf, lane, t)?;
                emit.free_xmm(t);
            }
            write_reg_result_buffer(&mut emit, dn, res_buf, width, None, 1, &gavoid, &avoid)?;
        }
        "vblendvpd" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vblendvpd sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vblendvpd destino inválido")?;
            let width = reg_vec_bytes(dr);
            let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
            let s2_buf = spill_operand_chunks(&mut emit, instr, 2, width, &avoid)?;
            let mk_buf = spill_operand_chunks(&mut emit, instr, 3, width, &avoid)?;
            let res_buf = emit.alloc_temp(width as i64);
            for chunk in 0..width / 16 {
                let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                let m = load_buf_chunk(&mut emit, mk_buf, chunk, &avoid)?;
                let md = emit.alloc_xmm(&avoid)?;
                emit.simd_reg(&[0x66], &[0x0f, 0x70], md, m, &[0xf5])?; // duplicate high dwords
                let z = emit.alloc_xmm(&avoid)?;
                emit.pxor(z, z)?;
                emit.simd_reg(&[0x66], &[0x0f, 0x66], z, md, &[])?; // pcmpgtd z, md => qword mask in z
                                                                    // DEST = mask ? src2 : src1
                emit.simd_reg(&[0x66], &[0x0f, 0xdb], b, z, &[])?; // b &= mask
                emit.simd_reg(&[0x66], &[0x0f, 0xdf], z, a, &[])?; // z = ~mask & src1
                emit.simd_reg(&[0x66], &[0x0f, 0xeb], b, z, &[])?; // b |= z
                store_buf_chunk(&mut emit, res_buf, chunk, b)?;
                emit.free_xmm(a);
                emit.free_xmm(b);
                emit.free_xmm(m);
                emit.free_xmm(md);
                emit.free_xmm(z);
            }
            write_reg_result_buffer(&mut emit, dn, res_buf, width, None, 8, &gavoid, &avoid)?;
        }
        "vminps" => {
            emit.reserve_flags_reg(&gavoid)?;
            let dr = operand_reg(instr, 0).ok_or("vminps sem destino")?;
            let dn = reg_vector_num(dr).ok_or("vminps destino inválido")?;
            let width = reg_vec_bytes(dr);
            let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
            let s2_buf = if instr.is_broadcast() && is_mem_op(instr, 2) {
                let mem = mem_spec(instr)?;
                spill_broadcast_chunk_masked(
                    &mut emit,
                    instr,
                    4,
                    None,
                    Some(mem),
                    width,
                    &avoid,
                    &gavoid,
                )?
            } else {
                spill_operand_chunks_masked(&mut emit, instr, 2, width, 4, &avoid, &gavoid)?
            };
            let res_buf = emit.alloc_temp(width as i64);
            for chunk in 0..width / 16 {
                let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                emit.simd_reg(&[], &[0x0f, 0x5d], a, b, &[])?; // minps a,b
                store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                emit.free_xmm(a);
                emit.free_xmm(b);
            }
            write_reg_result_buffer(
                &mut emit,
                dn,
                res_buf,
                width,
                op_mask_info(instr),
                4,
                &gavoid,
                &avoid,
            )?;
        }
        "vpcmpeqb" => {
            emit.reserve_flags_reg(&gavoid)?;
            if let Some(kr) = operand_reg(instr, 0).and_then(reg_k_num) {
                let src_operand = if operand_reg(instr, 1).and_then(reg_vector_num).is_some() {
                    operand_reg(instr, 1).unwrap()
                } else if operand_reg(instr, 2).and_then(reg_vector_num).is_some() {
                    operand_reg(instr, 2).unwrap()
                } else {
                    return Err("vpcmpeqb k sem vetor para largura".to_string());
                };
                let width = reg_vec_bytes(src_operand);
                let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
                let s2_buf =
                    spill_operand_chunks_masked(&mut emit, instr, 2, width, 1, &avoid, &gavoid)?;
                let acc = emit.alloc_gpr(&gavoid)?;
                let g16 = emit.alloc_gpr(&gavoid)?;
                emit.mov_imm(64, acc, 0)?;
                for chunk in 0..width / 16 {
                    let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                    let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                    emit.simd_reg(&[0x66], &[0x0f, 0x74], a, b, &[])?; // pcmpeqb
                    emit.emit_insn(
                        &[0x66],
                        false,
                        false,
                        &[0x0f, 0xd7],
                        g16,
                        Rm::Reg(a),
                        &[],
                        0,
                        false,
                    )?;
                    if chunk > 0 {
                        emit.emit_insn(
                            &[],
                            true,
                            false,
                            &[0xc1],
                            4,
                            Rm::Reg(g16),
                            &[(chunk * 16) as u8],
                            0,
                            false,
                        )?;
                    }
                    emit.emit_insn(&[], true, false, &[0x09], g16, Rm::Reg(acc), &[], 0, false)?; // or acc,g16
                    emit.free_xmm(a);
                    emit.free_xmm(b);
                }
                if let Some((mk, _)) = op_mask_info(instr) {
                    // Mask destination compare uses zero-masking semantics only:
                    // bits with k2[j] == 0 are cleared (old k1 bits are not merged).
                    let km = emit.load_k_to_gpr(mk, &gavoid)?;
                    emit.alu_reg_reg(64, 0x21, acc, km)?;
                }
                if width < 64 {
                    let valid_bits = emit.alloc_gpr(&gavoid)?;
                    match width {
                        16 => emit.mov_imm(32, valid_bits, 0xffff)?,
                        _ => emit.mov_imm(32, valid_bits, -1)?,
                    }
                    emit.alu_reg_reg(64, 0x21, acc, valid_bits)?;
                }
                emit.store_gpr_to_k(kr, acc)?;
            } else {
                let dr = operand_reg(instr, 0).ok_or("vpcmpeqb sem destino")?;
                let dn = reg_vector_num(dr).ok_or("vpcmpeqb destino inválido")?;
                let width = reg_vec_bytes(dr);
                let s1_buf = spill_operand_chunks(&mut emit, instr, 1, width, &avoid)?;
                let s2_buf =
                    spill_operand_chunks_masked(&mut emit, instr, 2, width, 1, &avoid, &gavoid)?;
                let res_buf = emit.alloc_temp(width as i64);
                for chunk in 0..width / 16 {
                    let a = load_buf_chunk(&mut emit, s1_buf, chunk, &avoid)?;
                    let b = load_buf_chunk(&mut emit, s2_buf, chunk, &avoid)?;
                    emit.simd_reg(&[0x66], &[0x0f, 0x74], a, b, &[])?;
                    store_buf_chunk(&mut emit, res_buf, chunk, a)?;
                    emit.free_xmm(a);
                    emit.free_xmm(b);
                }
                write_reg_result_buffer(
                    &mut emit,
                    dn,
                    res_buf,
                    width,
                    op_mask_info(instr),
                    1,
                    &gavoid,
                    &avoid,
                )?;
            }
        }
        "valignd" | "vpermb" | "vpcompressd" | "vpdpbusd" => {
            translate_vector_complex(&mut emit, instr, mn, &avoid, &gavoid)?;
        }
        _ => return Err(format!("instrução vetorial não suportada: {mn}")),
    }
    Ok(emit)
}

fn base_mem(reg: u8) -> MemSpec {
    MemSpec {
        base: Some(reg),
        index: None,
        scale: 1,
        disp: 0,
        rip_target: None,
        segment: None,
    }
}

fn translate_vector_complex(
    emit: &mut Emit,
    instr: &Instruction,
    mn: &str,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<(), String> {
    match mn {
        "valignd" => translate_valignd(emit, instr, avoid, gavoid),
        "vpermb" => translate_vpermb(emit, instr, avoid, gavoid),
        "vpcompressd" => translate_vpcompressd(emit, instr, avoid, gavoid),
        "vpdpbusd" => translate_vpdpbusd(emit, instr, avoid, gavoid),
        _ => Err(format!("{mn} ainda não implementado")),
    }
}

fn load_stream_chunk(
    emit: &mut Emit,
    s1_buf: i64,
    s2_buf: i64,
    nchunks: usize,
    idx: usize,
    avoid: &[u8],
) -> Result<Option<u8>, String> {
    if idx < nchunks {
        Ok(Some(load_buf_chunk(emit, s2_buf, idx, avoid)?))
    } else if idx < nchunks * 2 {
        Ok(Some(load_buf_chunk(emit, s1_buf, idx - nchunks, avoid)?))
    } else {
        Ok(None)
    }
}

fn spill_valignd_src2(
    emit: &mut Emit,
    instr: &Instruction,
    width: usize,
    shift: usize,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    if let Some(r) = operand_reg(instr, 2) {
        let n = reg_vector_num(r).ok_or_else(|| "valignd fonte 2 inválida".to_string())?;
        return spill_reg_chunks(emit, n, width, avoid);
    }
    if !is_mem_op(instr, 2) {
        return Err("valignd fonte 2 inválida".to_string());
    }
    let mem = mem_spec(instr)?;
    let lanes = width / 4;
    let used_lanes = lanes.saturating_sub(shift);
    if instr.is_broadcast() {
        if op_mask_info(instr).is_none() {
            return spill_broadcast_chunk(emit, 4, None, Some(mem), width, avoid, gavoid);
        }
        let (k, _) = op_mask_info(instr).unwrap();
        let buf = emit.alloc_temp(width as i64);
        if used_lanes == 0 {
            return Ok(buf);
        }
        let kval = emit.load_k_to_gpr(k, gavoid)?;
        let used_mask = ((1u64 << used_lanes) - 1) as i32;
        let tmp = emit.alloc_gpr(gavoid)?;
        emit.mov_rr(64, tmp, kval)?;
        let mreg = emit.alloc_gpr(gavoid)?;
        emit.mov_imm(64, mreg, used_mask)?;
        emit.alu_reg_reg(64, 0x21, tmp, mreg)?;
        emit.test_rr(64, tmp, tmp)?;
        let jskip = emit.jcc(0x4);
        let inner = spill_broadcast_chunk(emit, 4, None, Some(mem), width, avoid, gavoid)?;
        for chunk in 0..width / 16 {
            let t = emit.alloc_xmm(avoid)?;
            emit.movdqu_load_mem(t, stack_mem(inner + (chunk as i64) * 16), false)?;
            emit.movdqu_store_mem(t, stack_mem(buf + (chunk as i64) * 16), false)?;
            emit.free_xmm(t);
        }
        emit.patch_jcc_here(jskip);
        return Ok(buf);
    }
    let Some((k, _)) = op_mask_info(instr) else {
        return spill_mem_chunks(emit, mem, width, avoid);
    };
    let buf = emit.alloc_temp(width as i64);
    if used_lanes == 0 {
        return Ok(buf);
    }
    let kval = emit.load_k_to_gpr(k, gavoid)?;
    {
        let tmp = emit.alloc_gpr(gavoid)?;
        for i in 0..used_lanes {
            emit.emit_insn(
                &[],
                true,
                false,
                &[0x0f, 0xba],
                4,
                Rm::Reg(kval),
                &[i as u8],
                0,
                false,
            )?; // bt kval, i
            let jskip = emit.jcc(0x3); // jnc skip masked-off lane
            let lane = i + shift;
            let off = (lane as i64) * 4;
            emit.load_mem(32, tmp, mem_plus(mem, off), true)?;
            emit.store_mem(32, tmp, stack_mem(buf + off), false)?;
            emit.patch_jcc_here(jskip);
        }
    }
    Ok(buf)
}

fn spill_palignr_mem_masked(
    emit: &mut Emit,
    instr: &Instruction,
    width: usize,
    imm: u8,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<i64, String> {
    let _ = avoid;
    let mem = mem_spec(instr)?;
    let buf = emit.alloc_temp(width as i64);
    if imm >= 16 {
        return Ok(buf);
    }
    let (k, _) = op_mask_info(instr).unwrap();
    let kval = emit.load_k_to_gpr(k, gavoid)?;
    let tmp = emit.alloc_gpr(gavoid)?;
    let needed = 16 - imm as usize;
    for chunk in 0..width / 16 {
        for byte in 0..needed {
            let out_byte = chunk * 16 + byte;
            emit.emit_insn(
                &[],
                true,
                false,
                &[0x0f, 0xba],
                4,
                Rm::Reg(kval),
                &[out_byte as u8],
                0,
                false,
            )?; // bt kval, out_byte
            let jskip = emit.jcc(0x3); // jnc skip inactive output byte
            let src_off = chunk * 16 + byte + imm as usize;
            emit.load_byte_mem(tmp, mem_plus(mem, src_off as i64), true)?;
            emit.store_byte_mem(tmp, stack_mem(buf + src_off as i64), false)?;
            emit.patch_jcc_here(jskip);
        }
    }
    Ok(buf)
}

fn translate_valignd(
    emit: &mut Emit,
    instr: &Instruction,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<(), String> {
    emit.reserve_flags_reg(gavoid)?;
    let dr = operand_reg(instr, 0).ok_or("valignd sem destino")?;
    let dn = reg_vector_num(dr).ok_or("valignd destino inválido")?;
    let width = reg_vec_bytes(dr);
    let nchunks = width / 16;
    let imm = (instr.immediate(3) & 0xff) as usize;
    let lanes = width / 4;
    let shift = imm & (lanes - 1);
    let s1_buf = spill_operand_chunks(emit, instr, 1, width, avoid)?;
    let s2_buf = spill_valignd_src2(emit, instr, width, shift, avoid, gavoid)?;
    let res_buf = emit.alloc_temp(width as i64);
    let q = shift / 4;
    let r = shift % 4;
    for chunk in 0..nchunks {
        let idx = chunk + q;
        if r == 0 {
            let t = load_stream_chunk(emit, s1_buf, s2_buf, nchunks, idx, avoid)?
                .ok_or("valignd índice fora do fluxo")?;
            store_buf_chunk(emit, res_buf, chunk, t)?;
            emit.free_xmm(t);
        } else {
            let lo = load_stream_chunk(emit, s1_buf, s2_buf, nchunks, idx, avoid)?
                .ok_or("valignd índice baixo fora do fluxo")?;
            let hi = load_stream_chunk(emit, s1_buf, s2_buf, nchunks, idx + 1, avoid)?
                .ok_or("valignd índice alto fora do fluxo")?;
            xmm_shift_imm(emit, 0x73, 3, lo, (r * 4) as u8)?;
            xmm_shift_imm(emit, 0x73, 7, hi, (16 - r * 4) as u8)?;
            emit.simd_reg(&[0x66], &[0x0f, 0xeb], lo, hi, &[])?;
            emit.free_xmm(hi);
            store_buf_chunk(emit, res_buf, chunk, lo)?;
            emit.free_xmm(lo);
        }
    }
    write_reg_result_buffer(
        emit,
        dn,
        res_buf,
        width,
        op_mask_info(instr),
        4,
        gavoid,
        avoid,
    )
}

fn translate_vpermb(
    emit: &mut Emit,
    instr: &Instruction,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<(), String> {
    emit.reserve_flags_reg(gavoid)?;
    let dr = operand_reg(instr, 0).ok_or("vpermb sem destino")?;
    let dn = reg_vector_num(dr).ok_or("vpermb destino inválido")?;
    let width = reg_vec_bytes(dr);
    let idx_buf = spill_operand_chunks(emit, instr, 1, width, avoid)?;
    let mask_info = op_mask_info(instr);
    if is_mem_op(instr, 2) && mask_info.is_some() {
        // Fault-suppressing path: only read table bytes referenced by active
        // destination lanes.
        let mem = mem_spec(instr)?;
        let (k, _) = mask_info.unwrap();
        let out_buf = emit.alloc_temp(width as i64);
        let kval = emit.load_k_to_gpr(k, gavoid)?;
        let bits = emit.alloc_gpr(gavoid)?;
        emit.mov_rr(64, bits, kval)?;
        let pidx = emit.alloc_gpr(gavoid)?;
        emit.lea_mem(pidx, stack_mem(idx_buf), false)?;
        let pout = emit.alloc_gpr(gavoid)?;
        emit.lea_mem(pout, stack_mem(out_buf), false)?;
        let ptab = emit.alloc_gpr(gavoid)?;
        let mut lea_base = mem;
        lea_base.segment = None;
        emit.lea_mem(ptab, lea_base, true)?;
        let val = emit.alloc_gpr(gavoid)?;
        let cnt = emit.alloc_gpr(gavoid)?;
        emit.mov_imm(32, cnt, width as i32)?;
        let top = emit.code.len();
        emit.shift_imm(64, 5, bits, 1)?; // shr bits,1 -> CF = old bit 0
        let jskip = emit.jcc(0x3); // jnc skip inactive lane
        emit.load_byte_mem(val, base_mem(pidx), false)?;
        emit.alu_imm(32, 4, val, (width - 1) as i32, true)?;
        let table_mem = MemSpec {
            base: Some(ptab),
            index: Some(val),
            scale: 1,
            disp: 0,
            rip_target: None,
            segment: mem.segment,
        };
        emit.load_byte_mem(val, table_mem, false)?;
        emit.store_byte_mem(val, base_mem(pout), false)?;
        emit.patch_jcc_here(jskip);
        emit.alu_imm(64, 0, pidx, 1, true)?;
        emit.alu_imm(64, 0, pout, 1, true)?;
        emit.reg_dec(64, cnt)?;
        let jnz = emit.jcc(0x5);
        emit.patch_jcc_to(jnz, top);
        return write_reg_result_buffer(emit, dn, out_buf, width, mask_info, 1, gavoid, avoid);
    }
    let table_buf = spill_operand_chunks(emit, instr, 2, width, avoid)?;
    let out_buf = emit.alloc_temp(width as i64);

    let pidx = emit.alloc_gpr(gavoid)?;
    emit.lea_mem(pidx, stack_mem(idx_buf), false)?;
    let ptab = emit.alloc_gpr(gavoid)?;
    emit.lea_mem(ptab, stack_mem(table_buf), false)?;
    let pout = emit.alloc_gpr(gavoid)?;
    emit.lea_mem(pout, stack_mem(out_buf), false)?;
    let cnt = emit.alloc_gpr(gavoid)?;
    emit.mov_imm(32, cnt, width as i32)?;
    let val = emit.alloc_gpr(gavoid)?;
    let addr = emit.alloc_gpr(gavoid)?;

    let top = emit.code.len();
    emit.load_byte_mem(val, base_mem(pidx), false)?;
    emit.alu_imm(32, 4, val, (width - 1) as i32, true)?;
    emit.mov_rr(64, addr, ptab)?;
    emit.alu_reg_reg(64, 0x01, addr, val)?;
    emit.load_byte_mem(val, base_mem(addr), false)?;
    emit.store_byte_mem(val, base_mem(pout), false)?;
    emit.alu_imm(64, 0, pidx, 1, true)?;
    emit.alu_imm(64, 0, pout, 1, true)?;
    emit.reg_dec(64, cnt)?;
    let jnz = emit.jcc(0x5);
    emit.patch_jcc_to(jnz, top);

    write_reg_result_buffer(
        emit,
        dn,
        out_buf,
        width,
        op_mask_info(instr),
        1,
        gavoid,
        avoid,
    )
}

fn translate_vpcompressd(
    emit: &mut Emit,
    instr: &Instruction,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<(), String> {
    emit.reserve_flags_reg(gavoid)?;
    let src_reg = operand_reg(instr, 1).ok_or("vpcompressd sem fonte")?;
    let src = reg_vector_num(src_reg).ok_or("vpcompressd fonte inválida")?;
    let width = reg_vec_bytes(src_reg);
    let lanes = width / 4;
    let src_buf = spill_reg_chunks(emit, src, width, avoid)?;
    let maskreg = match reg_k_num(instr.op_mask()).filter(|n| *n != 0) {
        Some(k) => emit.load_k_to_gpr(k, gavoid)?,
        None => {
            let reg = emit.alloc_gpr(gavoid)?;
            emit.mov_imm(64, reg, -1)?;
            reg
        }
    };
    let tmp = emit.alloc_gpr(gavoid)?;
    let srcp = emit.alloc_gpr(gavoid)?;
    emit.lea_mem(srcp, stack_mem(src_buf), false)?;
    let dstp = emit.alloc_gpr(gavoid)?;
    let cnt = emit.alloc_gpr(gavoid)?;
    emit.mov_imm(32, cnt, lanes as i32)?;

    let dest_is_mem = is_mem_op(instr, 0);
    let mut reg_dest: Option<(u8, i64)> = None;
    let mut mem_dest: Option<MemSpec> = None;
    if dest_is_mem {
        let mem = mem_spec(instr)?;
        let mut lea_base = mem;
        lea_base.segment = None;
        emit.lea_mem(dstp, lea_base, true)?;
        mem_dest = Some(mem);
    } else {
        let dn = operand_reg(instr, 0)
            .and_then(reg_vector_num)
            .ok_or("vpcompressd destino inválido")?;
        let out_buf = emit.alloc_temp(width as i64);
        let zeroing = instr.zeroing_masking();
        for chunk in 0..width / 16 {
            let t = if zeroing {
                let z = emit.alloc_xmm(avoid)?;
                emit.pxor(z, z)?;
                z
            } else {
                emit.load_chunk(dn, chunk, avoid)?
            };
            store_buf_chunk(emit, out_buf, chunk, t)?;
            emit.free_xmm(t);
        }
        emit.lea_mem(dstp, stack_mem(out_buf), false)?;
        reg_dest = Some((dn, out_buf));
    }

    let store_base = {
        let mut m = base_mem(dstp);
        if let Some(dm) = mem_dest {
            m.segment = dm.segment;
        }
        m
    };
    let top = emit.code.len();
    emit.shift_imm(64, 5, maskreg, 1)?;
    let jskip = emit.jcc(0x3);
    emit.load_mem(32, tmp, base_mem(srcp), false)?;
    emit.store_mem(32, tmp, store_base, false)?;
    emit.alu_imm(64, 0, dstp, 4, true)?;
    emit.patch_jcc_here(jskip);
    emit.alu_imm(64, 0, srcp, 4, true)?;
    emit.reg_dec(64, cnt)?;
    let jnz = emit.jcc(0x5);
    emit.patch_jcc_to(jnz, top);

    if let Some((dn, out_buf)) = reg_dest {
        write_reg_result_buffer(emit, dn, out_buf, width, None, 4, gavoid, avoid)?;
    }
    Ok(())
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn translate_vpdpbusd(
    emit: &mut Emit,
    instr: &Instruction,
    avoid: &[u8],
    gavoid: &[u8],
) -> Result<(), String> {
    emit.reserve_flags_reg(gavoid)?;
    let dr = operand_reg(instr, 0).ok_or("vpdpbusd sem destino")?;
    let dn = reg_vector_num(dr).ok_or("vpdpbusd destino inválido")?;
    let width = reg_vec_bytes(dr);
    let a_buf = spill_operand_chunks_masked(emit, instr, 1, width, 4, avoid, gavoid)?;
    let b_buf = if instr.is_broadcast() && is_mem_op(instr, 2) {
        let mem = mem_spec(instr)?;
        spill_broadcast_chunk_masked(emit, instr, 4, None, Some(mem), width, avoid, gavoid)?
    } else {
        spill_operand_chunks_masked(emit, instr, 2, width, 4, avoid, gavoid)?
    };
    let res_buf = emit.alloc_temp(width as i64);
    for chunk in 0..width / 16 {
        let a = load_buf_chunk(emit, a_buf, chunk, avoid)?;
        let b = load_buf_chunk(emit, b_buf, chunk, avoid)?;
        let zero = emit.alloc_xmm(avoid)?;
        emit.pxor(zero, zero)?;
        let t = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(t, zero)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x64], t, b, &[])?; // t = 0 > b signed (0xff if negative)
        let al = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(al, a)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x60], al, zero, &[])?; // punpcklbw
        let ah = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(ah, a)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x68], ah, zero, &[])?; // punpckhbw
        let bl = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(bl, b)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x60], bl, zero, &[])?;
        let bh = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(bh, b)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x68], bh, zero, &[])?;
        let sl = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(sl, t)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x60], sl, zero, &[])?;
        xmm_shift_imm(emit, 0x71, 6, sl, 8)?; // psllw 8
        emit.simd_reg(&[0x66], &[0x0f, 0xfd], bl, sl, &[])?; // paddw bl, sl
        let sh = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(sh, t)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x68], sh, zero, &[])?;
        xmm_shift_imm(emit, 0x71, 6, sh, 8)?;
        emit.simd_reg(&[0x66], &[0x0f, 0xfd], bh, sh, &[])?;
        emit.free_xmm(sl);
        emit.free_xmm(sh);
        emit.simd_reg(&[0x66], &[0x0f, 0xf5], al, bl, &[])?; // pmaddwd al, bl
        emit.simd_reg(&[0x66], &[0x0f, 0xf5], ah, bh, &[])?; // pmaddwd ah, bh
        emit.free_xmm(bl);
        emit.free_xmm(bh);
        emit.free_xmm(zero);
        emit.free_xmm(t);
        emit.free_xmm(a);
        emit.free_xmm(b);
        let sw1 = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(sw1, al)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x70], sw1, sw1, &[0xb1])?; // pshufd
        emit.simd_reg(&[0x66], &[0x0f, 0xfe], al, sw1, &[])?; // paddd
        emit.free_xmm(sw1);
        let sw2 = emit.alloc_xmm(avoid)?;
        emit.movdqu_reg(sw2, ah)?;
        emit.simd_reg(&[0x66], &[0x0f, 0x70], sw2, sw2, &[0xb1])?;
        emit.simd_reg(&[0x66], &[0x0f, 0xfe], ah, sw2, &[])?;
        emit.free_xmm(sw2);
        emit.emit_insn(
            &[],
            false,
            false,
            &[0x0f, 0xc6],
            al,
            Rm::Reg(ah),
            &[0x88],
            0,
            false,
        )?;
        emit.free_xmm(ah);
        let d = emit.load_chunk(dn, chunk, avoid)?;
        emit.simd_reg(&[0x66], &[0x0f, 0xfe], d, al, &[])?;
        emit.free_xmm(al);
        store_buf_chunk(emit, res_buf, chunk, d)?;
        emit.free_xmm(d);
    }
    write_reg_result_buffer(
        emit,
        dn,
        res_buf,
        width,
        op_mask_info(instr),
        4,
        gavoid,
        avoid,
    )
}

fn materialize_legacy_trampoline(tr: &Trampoline) -> Result<(Vec<u8>, Vec<BodyFixup>), String> {
    let mut body = Vec::new();
    let mut fixups = Vec::new();
    match (tr.dest, tr.src1) {
        (Some(dest), Some(src1)) => {
            let rex = 0x40 | (((dest >> 3) & 1) << 2) | ((src1 >> 3) & 1);
            if rex != 0x40 {
                body.push(rex);
            }
            body.extend_from_slice(&[0x0f, 0x28, 0xc0 | ((dest & 7) << 3) | (src1 & 7)]);
        }
        (None, None) => {}
        _ => return Err("registradores de cópia incompletos no trampolim".to_string()),
    }
    let op_start = body.len();
    body.extend_from_slice(&tr.op_bytes);
    if let (Some(target), Some(disp_off)) = (tr.rip_target, tr.rip_disp_offset) {
        if disp_off
            .checked_add(4)
            .is_none_or(|end| end > tr.op_bytes.len())
        {
            return Err("deslocamento RIP fora da instrução do trampolim".to_string());
        }
        fixups.push(BodyFixup {
            disp_offset: op_start + disp_off,
            next_ip_offset: op_start + tr.op_bytes.len(),
            target: RipTarget::Absolute(target),
        });
    } else if tr.rip_target.is_some() || tr.rip_disp_offset.is_some() {
        return Err("fixup RIP incompleto no trampolim".to_string());
    }
    Ok((body, fixups))
}

/// Extends short trampoline sites (<5 bytes) by relocating neighboring
/// instructions into the same trampoline body so a 5-byte rel32 jump fits at
/// the original site. Forward stealing is tried first; if the following
/// instruction is a branch target (common for `vzeroupper; ret` at function
/// end), safe instructions immediately before the site are stolen instead and
/// execution resumes at the original byte after the site.
pub fn merge_short_sites(
    data: &[u8],
    elf: &ElfInfo,
    translations: &mut Vec<Translation>,
) -> Result<(), String> {
    translations.sort_by_key(|p| p.addr);
    let interested: HashSet<u64> = translations
        .iter()
        .filter(|p| p.trampoline.is_some() && p.bytes.is_none() && p.orig_len < 5)
        .map(|p| p.addr)
        .collect();
    let (targets, previous) = crate::scan::collect_code_flow(data, elf, &interested)?;
    let mut items: Vec<Option<Translation>> = translations.drain(..).map(Some).collect();
    let mut by_addr: HashMap<u64, usize> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        if let Some(p) = item {
            by_addr.insert(p.addr, idx);
        }
    }
    let mut out = Vec::new();
    let mut covered_end = 0u64;
    for i in 0..items.len() {
        let Some(mut cur) = items[i].take() else {
            continue;
        };
        let needs_steal = cur.trampoline.is_some() && cur.bytes.is_none() && cur.orig_len < 5;
        if !needs_steal {
            covered_end = covered_end.max(cur.addr + cur.orig_len as u64);
            out.push(cur);
            continue;
        }
        let start_addr = cur.addr;
        let orig_len = cur.orig_len;
        let (orig_body, orig_fixups) = match cur.trampoline.as_ref() {
            Some(tr) => match &tr.body {
                Some(body) => (body.clone(), tr.body_fixups.clone()),
                None => materialize_legacy_trampoline(tr)?,
            },
            None => return Err("site curto sem trampolim".to_string()),
        };

        // Attempt forward stealing without mutating the pending plans.
        let mut total = orig_len;
        let mut body = orig_body.clone();
        let mut fixups = orig_fixups.clone();
        let mut consumed: Vec<usize> = Vec::new();
        let mut failed: Option<String> = None;
        let mut ended_with_return = false;
        while total < 5 {
            let next_addr = start_addr + total as u64;
            if targets.contains(&next_addr) {
                failed = Some(format!(
                    "instrução seguinte em {next_addr:#x} é alvo de salto"
                ));
                break;
            }
            if let Some(&j) = by_addr.get(&next_addr) {
                if ended_with_return {
                    failed = Some(format!(
                        "byte após retorno em {next_addr:#x} pertence a tradução; roubo inseguro"
                    ));
                    break;
                }
                let Some(plan) = items[j].as_ref() else {
                    failed = Some(format!("plano seguinte em {next_addr:#x} já foi consumido"));
                    break;
                };
                if plan.addr != next_addr {
                    failed = Some("plano seguinte não contíguo".to_string());
                    break;
                }
                if let Some(bytes) = &plan.bytes {
                    if plan.orig_len == bytes.len() && plan.orig_len > 0 {
                        let cur_base = body.len();
                        let mut dec = Decoder::with_ip(64, bytes, plan.addr, DecoderOptions::NONE);
                        let ins = dec.decode();
                        let is_return = ins.mnemonic() == Mnemonic::Ret;
                        if ins.code() == iced_x86::Code::INVALID
                            || ins.len() == 0
                            || (ins.flow_control() != FlowControl::Next && !is_return)
                            || !crate::scan::instruction_fits_level1(&ins)
                        {
                            failed = Some(format!(
                                "tradução inline seguinte em {next_addr:#x} não é segura para roubo"
                            ));
                            break;
                        }
                        if ins.memory_base() == Register::RIP || ins.memory_base() == Register::EIP
                        {
                            let co = dec.get_constant_offsets(&ins);
                            fixups.push(BodyFixup {
                                disp_offset: cur_base + co.displacement_offset(),
                                next_ip_offset: cur_base + ins.len(),
                                target: RipTarget::Absolute(ins.ip_rel_memory_address()),
                            });
                        }
                        body.extend_from_slice(bytes);
                        total += plan.orig_len;
                        consumed.push(j);
                        if is_return {
                            ended_with_return = true;
                        }
                    } else {
                        failed = Some("tradução inline inválida".to_string());
                        break;
                    }
                } else if let Some(tr) = &plan.trampoline {
                    let cur_base = body.len();
                    let (raw_body, raw_fixups) = match &tr.body {
                        Some(b) => (b.clone(), tr.body_fixups.clone()),
                        None => match materialize_legacy_trampoline(tr) {
                            Ok(pair) => pair,
                            Err(e) => {
                                failed = Some(e);
                                break;
                            }
                        },
                    };
                    for f in raw_fixups {
                        fixups.push(BodyFixup {
                            disp_offset: f.disp_offset + cur_base,
                            next_ip_offset: f.next_ip_offset + cur_base,
                            target: f.target,
                        });
                    }
                    body.extend_from_slice(&raw_body);
                    total += plan.orig_len;
                    consumed.push(j);
                } else {
                    failed = Some("plano seguinte sem bytes nem trampolim".to_string());
                    break;
                }
                continue;
            }
            let Some(off) = elf.vaddr_to_offset(next_addr) else {
                failed = Some("instrução seguinte fora de seção executável".to_string());
                break;
            };
            let bytes = data
                .get(off..off.saturating_add(15).min(data.len()))
                .ok_or("instrução seguinte truncada")?;
            let mut dec = Decoder::with_ip(64, bytes, next_addr, DecoderOptions::NONE);
            let ins = dec.decode();
            if ins.code() == iced_x86::Code::INVALID || ins.len() == 0 {
                failed = Some(format!("instrução seguinte inválida em {next_addr:#x}"));
                break;
            }
            let raw = &bytes[..ins.len()];
            if ended_with_return {
                let padding = ins.mnemonic() == Mnemonic::Nop || (raw.len() == 1 && raw[0] == 0xcc);
                if !padding {
                    failed = Some(format!(
                        "instrução após retorno em {next_addr:#x} não é padding seguro"
                    ));
                    break;
                }
            } else {
                let is_return = ins.mnemonic() == Mnemonic::Ret;
                if (ins.flow_control() != FlowControl::Next && !is_return)
                    || !crate::scan::instruction_fits_level1(&ins)
                {
                    failed = Some(format!(
                        "não é possível roubar a instrução seguinte em {next_addr:#x}"
                    ));
                    break;
                }
                if is_return {
                    ended_with_return = true;
                }
            }
            let cur_base = body.len();
            body.extend_from_slice(raw);
            if ins.memory_base() == Register::RIP || ins.memory_base() == Register::EIP {
                let co = dec.get_constant_offsets(&ins);
                fixups.push(BodyFixup {
                    disp_offset: cur_base + co.displacement_offset(),
                    next_ip_offset: cur_base + ins.len(),
                    target: RipTarget::Absolute(ins.ip_rel_memory_address()),
                });
            }
            total += ins.len();
        }

        if total >= 5 {
            for j in consumed {
                items[j] = None;
            }
            let added = total - orig_len;
            cur.orig_len = total;
            if let Some(tr) = cur.trampoline.as_mut() {
                tr.body = Some(body);
                tr.body_fixups = fixups;
            }
            cur.legacy_mnemonic = format!("{} + {} bytes roubados", cur.legacy_mnemonic, added);
            covered_end = covered_end.max(cur.addr + cur.orig_len as u64);
            out.push(cur);
            continue;
        }

        // Forward stealing was impossible. Try stealing safe instructions that
        // immediately precede this site instead.
        let forward_reason = failed.unwrap_or_else(|| "site curto".to_string());
        let mut back_error = String::new();
        let mut chosen_rev: Vec<(u64, Vec<u8>, Instruction)> = Vec::new();
        let mut expected_end = start_addr;
        let mut back_len = 0usize;
        if targets.contains(&start_addr) {
            back_error = format!("o próprio site em {start_addr:#x} é alvo de salto");
        } else if let Some(prev) = previous.get(&start_addr) {
            for (paddr, pbytes) in prev.iter().rev() {
                if *paddr + pbytes.len() as u64 != expected_end {
                    back_error = "instruções anteriores não contíguas".to_string();
                    break;
                }
                if *paddr < covered_end {
                    back_error =
                        format!("instrução anterior em {paddr:#x} já pertence a outra tradução");
                    break;
                }
                if targets.contains(paddr) {
                    back_error = format!("instrução anterior em {paddr:#x} é alvo de salto");
                    break;
                }
                let mut dec = Decoder::with_ip(64, pbytes, *paddr, DecoderOptions::NONE);
                let ins = dec.decode();
                if ins.code() == iced_x86::Code::INVALID
                    || ins.len() != pbytes.len()
                    || ins.flow_control() != FlowControl::Next
                    || !crate::scan::instruction_fits_level1(&ins)
                {
                    back_error =
                        format!("instrução anterior em {paddr:#x} não é segura para roubo");
                    break;
                }
                chosen_rev.push((*paddr, pbytes.clone(), ins));
                back_len += pbytes.len();
                expected_end = *paddr;
                if orig_len + back_len >= 5 {
                    break;
                }
            }
            if back_error.is_empty() && orig_len + back_len < 5 {
                back_error = "bytes anteriores insuficientes para alcançar 5 bytes".to_string();
            }
        } else {
            back_error = "sem instruções anteriores decodificadas".to_string();
        }
        if !back_error.is_empty() {
            // If the immediately preceding translation already occupies the bytes
            // before this short site (and nothing jumps directly to the site), fold
            // this site into that translation's trampoline and extend its original
            // slot to cover the short bytes as well.
            let can_append = !targets.contains(&start_addr)
                && out.last().is_some_and(|prev| {
                    prev.trampoline.is_some()
                        && prev.addr.checked_add(prev.orig_len as u64) == Some(start_addr)
                });
            if can_append {
                let prev = out.last_mut().unwrap();
                let tr = prev.trampoline.as_mut().unwrap();
                let (base_body, base_fixups) = match &tr.body {
                    Some(body) => (body.clone(), tr.body_fixups.clone()),
                    None => materialize_legacy_trampoline(tr)?,
                };
                let base_len = base_body.len();
                let mut new_body = base_body;
                new_body.extend_from_slice(&orig_body);
                let mut new_fixups = base_fixups;
                for f in orig_fixups {
                    new_fixups.push(BodyFixup {
                        disp_offset: f.disp_offset + base_len,
                        next_ip_offset: f.next_ip_offset + base_len,
                        target: f.target,
                    });
                }
                tr.body = Some(new_body);
                tr.body_fixups = new_fixups;
                prev.orig_len += orig_len;
                prev.legacy_mnemonic = format!("{} + site curto anexado", prev.legacy_mnemonic);
                covered_end = covered_end.max(prev.addr + prev.orig_len as u64);
                continue;
            }
            if let Some(inline) = cur.fallback_inline.take() {
                if inline.len() == orig_len {
                    cur.bytes = Some(inline);
                    cur.trampoline = None;
                    cur.vex_sync = None;
                    covered_end = covered_end.max(cur.addr + cur.orig_len as u64);
                    out.push(cur);
                    continue;
                }
            }
            if std::env::var_os("RT_DEBUG_TRANSLATE").is_some() {
                eprintln!(
                    "SHORT DROP {start_addr:#x} {} len={orig_len}: frente: {forward_reason}; trás: {back_error}",
                    cur.mnemonic
                );
            }
            continue;
        }
        chosen_rev.reverse();
        let mut new_body = Vec::new();
        let mut new_fixups = Vec::new();
        for (paddr, pbytes, ins) in chosen_rev.iter() {
            let cur_base = new_body.len();
            new_body.extend_from_slice(pbytes);
            if ins.memory_base() == Register::RIP || ins.memory_base() == Register::EIP {
                let mut dec = Decoder::with_ip(64, pbytes, *paddr, DecoderOptions::NONE);
                let decoded = dec.decode();
                let co = dec.get_constant_offsets(&decoded);
                new_fixups.push(BodyFixup {
                    disp_offset: cur_base + co.displacement_offset(),
                    next_ip_offset: cur_base + decoded.len(),
                    target: RipTarget::Absolute(decoded.ip_rel_memory_address()),
                });
            }
        }
        let base = new_body.len();
        new_body.extend_from_slice(&orig_body);
        for f in orig_fixups {
            new_fixups.push(BodyFixup {
                disp_offset: f.disp_offset + base,
                next_ip_offset: f.next_ip_offset + base,
                target: f.target,
            });
        }
        let new_addr = chosen_rev[0].0;
        let new_offset = elf
            .vaddr_to_offset(new_addr)
            .ok_or("endereço anterior fora do arquivo")?;
        let total = orig_len + back_len;
        cur.offset = new_offset;
        cur.addr = new_addr;
        cur.orig_len = total;
        if let Some(tr) = cur.trampoline.as_mut() {
            tr.body = Some(new_body);
            tr.body_fixups = new_fixups;
        }
        cur.legacy_mnemonic = format!(
            "{} + {} bytes anteriores roubados",
            cur.legacy_mnemonic, back_len
        );
        covered_end = covered_end.max(cur.addr + cur.orig_len as u64);
        out.push(cur);
    }
    *translations = out;
    Ok(())
}

// ---------------- entry point ----------------

pub fn translate_extended(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    let Some(instr) = decode_at(data, offset, insn.addr) else {
        return Ok(None);
    };
    if instr.len() != insn.len {
        return Ok(None);
    }
    let mn = insn.mnemonic;
    if let Some(result) = translate_bmi(data, offset, &instr, insn, mn) {
        return result;
    }
    if let Some(result) = translate_sse_extra(data, offset, &instr, insn, mn) {
        return result;
    }
    if let Some(result) = translate_vector(data, offset, &instr, insn, mn) {
        return result;
    }
    Ok(None)
}
