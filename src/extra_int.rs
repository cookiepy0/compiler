//! Baseline SSE2/GPR translations for SSSE3/SSE4.1 integer packed instructions.
//! The emitted trampoline bodies never use SSSE3, SSE4.1, SSE4.2 or AVX instructions.

use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

const FRAME: i64 = 1024;
const XMM_SAVE_BASE: i64 = 0;
const GPR_SAVE_BASE: i64 = 256;
const TEMP_BASE: i64 = 512;

const SUPPORTED: &[&str] = &[
    "pabsb",
    "pabsw",
    "pabsd",
    "packusdw",
    "pcmpeqq",
    "pcmpgtq",
    "pmaxsd",
    "pmaxud",
    "pmaxuw",
    "pmaxsb",
    "pmaxsw",
    "pminsd",
    "pminud",
    "pminuw",
    "pminsb",
    "pmulld",
    "pmuldq",
    "pmovsxbq",
    "pmovsxdq",
    "pmovsxwd",
    "pmovsxwq",
    "pmovsxbw",
    "pmovsxbd",
    "pmovzxbd",
    "pmovzxbq",
    "pmovzxdq",
    "pmovzxwd",
    "pmovzxwq",
    "pmovzxbw",
    "palignr",
    "pshufb",
    "pmaddubsw",
    "pmulhrsw",
    "psignw",
    "psignb",
    "psignd",
];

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
}

struct Emit {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
    saved_xmm: Vec<u8>,
    busy_xmm: Vec<u8>,
    used_gpr: Vec<u8>,
    next_temp: i64,
    saved_flags: Option<u8>,
}

fn reg_vector_num(r: Register) -> Option<u8> {
    let full = r.full_register();
    ((full as usize) >= (Register::ZMM0 as usize) && (full as usize) <= (Register::ZMM31 as usize))
        .then(|| r.number() as u8)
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

fn rsp_index_mem(index: u8, disp: i64) -> MemSpec {
    MemSpec {
        base: Some(4),
        index: Some(index),
        scale: 1,
        disp,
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
            saved_flags: None,
        };
        // lea rsp, [rsp - FRAME]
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
            .find(|r| !self.busy_xmm.contains(r) && !avoid.contains(r))
            .ok_or_else(|| "sem registrador XMM temporário livre".to_string())?;
        if !self.saved_xmm.contains(&reg) {
            let slot = XMM_SAVE_BASE + (self.saved_xmm.len() as i64) * 16;
            self.saved_xmm.push(reg);
            self.emit_xmm_stack(reg, slot, false)?;
        }
        self.busy_xmm.push(reg);
        Ok(reg)
    }

    fn free_xmm(&mut self, reg: u8) {
        self.busy_xmm.retain(|r| *r != reg);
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
        self.emit_insn(
            &[],
            true,
            false,
            &[0x89],
            reg,
            Rm::Mem(stack_mem(slot)),
            &[],
            0,
            false,
        )?;
        Ok(reg)
    }

    fn reserve_flags(&mut self, avoid: &[u8]) -> Result<(), String> {
        let reg = self.alloc_gpr(avoid)?;
        self.save_flags_to(reg);
        self.saved_flags = Some(reg);
        Ok(())
    }

    fn save_flags_to(&mut self, reg: u8) {
        self.raw_u8(0x9c); // pushfq
        self.emit_pop_raw(reg);
    }

    fn restore_flags_from(&mut self, reg: u8) {
        self.emit_push_raw(reg);
        self.raw_u8(0x9d); // popfq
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

    fn emit_xmm_stack(&mut self, reg: u8, slot: i64, load: bool) -> Result<(), String> {
        let op = if load { 0x6f } else { 0x7f };
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, op],
            reg,
            Rm::Mem(stack_mem(slot)),
            &[],
            0,
            false,
        )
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

    // --- SIMD helpers (all baseline SSE2) ---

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

    fn movd_xmm_gpr(&mut self, dst_xmm: u8, src_gpr: u8) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, 0x6e],
            dst_xmm,
            Rm::Reg(src_gpr),
            &[],
            0,
            false,
        )
    }

    fn movd_xmm_mem(&mut self, dst: u8, mem: MemSpec) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, 0x6e],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            true,
        )
    }

    fn movq_xmm_mem(&mut self, dst: u8, mem: MemSpec) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x7e],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            true,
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

    fn xmm_op(&mut self, dst: u8, opcode: u8, src: u8) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, opcode],
            dst,
            Rm::Reg(src),
            &[],
            0,
            false,
        )
    }

    fn xmm_op_imm(&mut self, dst: u8, opcode: u8, src: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, opcode],
            dst,
            Rm::Reg(src),
            &[imm],
            0,
            false,
        )
    }

    fn xmm_shift_imm(&mut self, opcode: u8, digit: u8, reg: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(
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

    // --- GPR helpers ---

    fn gpr_mov_imm32(&mut self, dst: u8, value: i32) -> Result<(), String> {
        self.emit_insn(
            &[],
            false,
            false,
            &[0xc7],
            0,
            Rm::Reg(dst),
            &value.to_le_bytes(),
            0,
            false,
        )
    }

    fn gpr_alu_imm32(&mut self, digit: u8, dst: u8, value: i32, imm8: bool) -> Result<(), String> {
        if imm8 && (-128..=127).contains(&value) {
            self.emit_insn(
                &[],
                false,
                false,
                &[0x83],
                digit,
                Rm::Reg(dst),
                &[value as u8],
                0,
                false,
            )
        } else {
            self.emit_insn(
                &[],
                false,
                false,
                &[0x81],
                digit,
                Rm::Reg(dst),
                &value.to_le_bytes(),
                0,
                false,
            )
        }
    }

    fn gpr_inc32(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0xff], 0, Rm::Reg(reg), &[], 0, false)
    }

    fn gpr_load_byte(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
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

    fn gpr_load_word(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        let force = (4..=7).contains(&dst);
        self.emit_insn(
            &[],
            false,
            force,
            &[0x0f, 0xb7],
            dst,
            Rm::Mem(mem),
            &[],
            FRAME,
            adjust,
        )
    }

    fn gpr_store_byte(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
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

    fn jcc(&mut self, cc: u8) -> usize {
        self.raw_bytes(&[0x0f, 0x80 | cc]);
        let pos = self.code.len();
        self.raw_bytes(&[0, 0, 0, 0]);
        pos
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

    fn patch_here(&mut self, pos: usize) {
        let here = self.code.len();
        self.patch_jmp(pos, here);
    }

    fn patch_jcc_here(&mut self, pos: usize) {
        let here = self.code.len();
        let rel = (here as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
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

fn dest_reg(instr: &Instruction) -> Result<u8, String> {
    let r = operand_reg(instr, 0).ok_or_else(|| "instrução sem destino XMM".to_string())?;
    let n = reg_vector_num(r).ok_or_else(|| "destino não é registrador XMM".to_string())?;
    if n >= 16 {
        return Err("destino XMM fora de XMM0-15".to_string());
    }
    Ok(n)
}

fn xmm_avoid(instr: &Instruction) -> Vec<u8> {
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
    out
}

fn load_dest_copy(emit: &mut Emit, dest: u8, avoid: &[u8]) -> Result<u8, String> {
    let a = emit.alloc_xmm(avoid)?;
    emit.movdqu_reg(a, dest)?;
    Ok(a)
}

fn load_src_16(emit: &mut Emit, instr: &Instruction, avoid: &[u8]) -> Result<u8, String> {
    let dst = emit.alloc_xmm(avoid)?;
    if let Some(r) = operand_reg(instr, 1) {
        let n = reg_vector_num(r).ok_or_else(|| "fonte não é vetorial".to_string())?;
        if n >= 16 {
            return Err("fonte XMM fora de XMM0-15".to_string());
        }
        emit.movdqu_reg(dst, n)?;
    } else if is_mem_op(instr, 1) {
        let mem = mem_spec(instr)?;
        emit.movdqu_load_mem(dst, mem, true)?;
    } else {
        return Err("operando fonte inválido".to_string());
    }
    Ok(dst)
}

fn imm8_operand(instr: &Instruction) -> Result<u8, String> {
    for i in 0..instr.op_count() {
        if !matches!(instr.op_kind(i), OpKind::Register | OpKind::Memory) {
            return Ok(instr.immediate(i) as u8);
        }
    }
    Err("immediate8 ausente".to_string())
}

fn gen_dword_sign(emit: &mut Emit, reg: u8) -> Result<(), String> {
    emit.xmm_op(reg, 0x76, reg)?; // pcmpeqd reg, reg
    emit.xmm_shift_imm(0x72, 2, reg, 31)?; // psrld reg, 31 -> 1
    emit.xmm_shift_imm(0x72, 6, reg, 31)?; // pslld reg, 31 -> 0x80000000
    Ok(())
}

// ---------------- individual translations ----------------

fn translate_pabs(instr: &Instruction, mn: &str) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let x = load_src_16(&mut e, instr, &avoid)?;
    let m = e.alloc_xmm(&avoid)?;
    e.pxor(m, m)?;
    let (cmp, sub) = match mn {
        "pabsb" => (0x64, 0xf8),
        "pabsw" => (0x65, 0xf9),
        "pabsd" => (0x66, 0xfa),
        _ => return Err(format!("pabs não suportado: {mn}")),
    };
    e.xmm_op(m, cmp, x)?; // m = 0 > x (signed)
    e.pxor(x, m)?;
    e.xmm_op(x, sub, m)?;
    e.movdqu_reg(dest, x)?;
    Ok(e)
}

fn emit_clamp_s32_u16(e: &mut Emit, v: u8, z: u8, c: u8, avoid: &[u8]) -> Result<(), String> {
    let m1 = e.alloc_xmm(avoid)?;
    let m2 = e.alloc_xmm(avoid)?;
    // m1 = max(v, 0): pcmpgtd(0, v) gives negative mask; pandn(mask, v)
    e.movdqu_reg(m1, z)?;
    e.xmm_op(m1, 0x66, v)?;
    e.xmm_op(m1, 0xdf, v)?; // pandn m1, v => (~neg)&v
                            // m2 = mask(v > 65535)
    e.movdqu_reg(m2, m1)?;
    e.xmm_op(m2, 0x66, c)?; // pcmpgtd m2, c
                            // v = c & m2
    e.movdqu_reg(v, c)?;
    e.xmm_op(v, 0xdb, m2)?; // pand v, m2
                            // m2 = m1 & ~m2
    e.xmm_op(m2, 0xdf, m1)?; // pandn m2, m1
    e.xmm_op(m2, 0xeb, v)?; // por m2, v
    e.movdqu_reg(v, m2)?;
    e.free_xmm(m1);
    e.free_xmm(m2);
    Ok(())
}

fn translate_packusdw(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let z = e.alloc_xmm(&avoid)?;
    e.pxor(z, z)?;
    let c = e.alloc_xmm(&avoid)?;
    e.xmm_op(c, 0x76, c)?; // pcmpeqd c,c
    e.xmm_shift_imm(0x72, 2, c, 16)?; // psrld c,16 -> 0x0000ffff
    emit_clamp_s32_u16(&mut e, a, z, c, &avoid)?;
    emit_clamp_s32_u16(&mut e, b, z, c, &avoid)?;

    let d8 = e.alloc_xmm(&avoid)?;
    e.xmm_op(d8, 0x76, d8)?;
    e.xmm_shift_imm(0x72, 2, d8, 31)?;
    e.xmm_shift_imm(0x72, 6, d8, 15)?; // 0x00008000 dwords
    e.xmm_op(a, 0xfa, d8)?; // psubd a,d8
    e.xmm_op(b, 0xfa, d8)?; // psubd b,d8
    e.xmm_op(a, 0x6b, b)?; // packssdw a,b
    let w8 = e.alloc_xmm(&avoid)?;
    e.xmm_op(w8, 0x76, w8)?;
    e.xmm_shift_imm(0x71, 6, w8, 15)?; // psllw w8,15 -> 0x8000 words
    e.xmm_op(a, 0xef, w8)?; // pxor a,w8
    e.movdqu_reg(dest, a)?;
    Ok(e)
}

fn translate_pcmpeqq(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let t = e.alloc_xmm(&avoid)?;
    let u = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(t, a)?;
    e.xmm_op(t, 0x76, b)?; // pcmpeqd t,b
    e.movdqu_reg(u, t)?;
    e.xmm_op_imm(u, 0x70, t, 0xb1)?; // pshufd u,t,0xb1 swap dwords in qwords
    e.xmm_op(t, 0xdb, u)?; // pand t,u
    e.movdqu_reg(dest, t)?;
    Ok(e)
}

fn translate_pcmpgtq(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let ah = e.alloc_xmm(&avoid)?;
    let bh = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(ah, a)?;
    e.xmm_op_imm(ah, 0x70, ah, 0xf5)?; // broadcast high dwords
    e.movdqu_reg(bh, b)?;
    e.xmm_op_imm(bh, 0x70, bh, 0xf5)?;
    let eq = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(eq, ah)?;
    e.xmm_op(eq, 0x76, bh)?; // pcmpeqd eq,bh
    e.xmm_op(ah, 0x66, bh)?; // pcmpgtd ah,bh (high >)

    let s = e.alloc_xmm(&avoid)?;
    gen_dword_sign(&mut e, s)?;
    let al = e.alloc_xmm(&avoid)?;
    let bl = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(al, a)?;
    e.pxor(al, s)?;
    e.movdqu_reg(bl, b)?;
    e.pxor(bl, s)?;
    e.xmm_op(al, 0x66, bl)?; // pcmpgtd on unsigned-shifted low dwords
    e.xmm_op_imm(al, 0x70, al, 0xa0)?; // broadcast low dword of each qword
    e.xmm_op(eq, 0xdb, al)?; // eq &= low gt
    e.xmm_op(ah, 0xeb, eq)?; // result = hgt | (eq & lgt)
    e.movdqu_reg(dest, ah)?;
    Ok(e)
}

fn translate_pmulld(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let even = e.alloc_xmm(&avoid)?;
    let oa = e.alloc_xmm(&avoid)?;
    let ob = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(even, a)?;
    e.xmm_op(even, 0xf4, b)?; // pmuludq even
    e.movdqu_reg(oa, a)?;
    e.xmm_shift_imm(0x73, 2, oa, 32)?; // psrlq 32
    e.movdqu_reg(ob, b)?;
    e.xmm_shift_imm(0x73, 2, ob, 32)?;
    e.xmm_op(oa, 0xf4, ob)?; // pmuludq odd
    for reg in [even, oa] {
        e.xmm_shift_imm(0x73, 6, reg, 32)?;
        e.xmm_shift_imm(0x73, 2, reg, 32)?;
    }
    e.xmm_shift_imm(0x73, 6, oa, 32)?;
    e.xmm_op(even, 0xeb, oa)?; // por
    e.movdqu_reg(dest, even)?;
    Ok(e)
}

fn translate_pmuldq(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let sa = e.alloc_xmm(&avoid)?;
    let sb = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(sa, a)?;
    e.xmm_shift_imm(0x72, 4, sa, 31)?; // psrad sa,31
    e.movdqu_reg(sb, b)?;
    e.xmm_shift_imm(0x72, 4, sb, 31)?;
    e.xmm_op(sa, 0xdb, b)?; // pand sa,b
    e.xmm_op(sb, 0xdb, a)?; // pand sb,a
    e.xmm_op(sa, 0xfe, sb)?; // paddd sa,sb (correction dwords)
    e.xmm_shift_imm(0x73, 6, sa, 32)?; // psllq sa,32 -> high dword
    e.xmm_op(a, 0xf4, b)?; // pmuludq a,b
    e.xmm_op(a, 0xfa, sa)?; // psubd a,sa
    e.movdqu_reg(dest, a)?;
    Ok(e)
}

fn emit_select(
    e: &mut Emit,
    a: u8,
    b: u8,
    cmp_op: u8,
    is_max: bool,
    avoid: &[u8],
) -> Result<(), String> {
    let m = e.alloc_xmm(avoid)?;
    if is_max {
        e.movdqu_reg(m, a)?;
        e.xmm_op(m, cmp_op, b)?; // mask = a > b
    } else {
        e.movdqu_reg(m, b)?;
        e.xmm_op(m, cmp_op, a)?; // mask = b > a (a < b)
    }
    e.xmm_op(a, 0xdb, m)?; // a & mask
    e.xmm_op(m, 0xdf, b)?; // (~mask) & b
    e.xmm_op(a, 0xeb, m)?; // or
    e.free_xmm(m);
    Ok(())
}

fn translate_minmax(instr: &Instruction, mn: &str) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    match mn {
        "pmaxsw" => {
            e.xmm_op(a, 0xee, b)?;
        }
        "pmaxuw" | "pminuw" => {
            let s = e.alloc_xmm(&avoid)?;
            e.xmm_op(s, 0x76, s)?;
            e.xmm_shift_imm(0x71, 6, s, 15)?; // 0x8000 words
            e.pxor(a, s)?;
            e.pxor(b, s)?;
            if mn == "pmaxuw" {
                e.xmm_op(a, 0xee, b)?; // pmaxsw
            } else {
                e.xmm_op(a, 0xea, b)?; // pminsw
            }
            e.pxor(a, s)?;
        }
        "pmaxud" | "pminud" => {
            let s = e.alloc_xmm(&avoid)?;
            gen_dword_sign(&mut e, s)?;
            e.pxor(a, s)?;
            e.pxor(b, s)?;
            emit_select(&mut e, a, b, 0x66, mn == "pmaxud", &avoid)?;
            e.pxor(a, s)?;
        }
        "pmaxsb" | "pminsb" => {
            emit_select(&mut e, a, b, 0x64, mn == "pmaxsb", &avoid)?;
        }
        "pmaxsd" | "pminsd" => {
            emit_select(&mut e, a, b, 0x66, mn == "pmaxsd", &avoid)?;
        }
        _ => return Err(format!("minmax não suportado: {mn}")),
    }
    e.movdqu_reg(dest, a)?;
    Ok(e)
}

fn translate_palignr(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let imm = imm8_operand(instr)?;
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    if imm >= 16 {
        let z = e.alloc_xmm(&avoid)?;
        e.pxor(z, z)?;
        e.movdqu_reg(dest, z)?;
    } else if imm == 0 {
        e.movdqu_reg(dest, b)?;
    } else {
        e.xmm_shift_imm(0x73, 3, b, imm)?; // psrldq b, imm
        e.xmm_shift_imm(0x73, 7, a, 16 - imm)?; // pslldq a, 16-imm
        e.xmm_op(b, 0xeb, a)?; // por b,a
        e.movdqu_reg(dest, b)?;
    }
    Ok(e)
}

fn translate_pshufb(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let ctrl = load_src_16(&mut e, instr, &avoid)?;
    let a_off = e.alloc_temp(16);
    let c_off = e.alloc_temp(16);
    let out_off = e.alloc_temp(16);
    e.movdqu_store_mem(a, stack_mem(a_off), false)?;
    e.movdqu_store_mem(ctrl, stack_mem(c_off), false)?;

    let gavoid = gpr_avoid(instr);
    e.reserve_flags(&gavoid)?;
    let idx = e.alloc_gpr(&gavoid)?;
    let c = e.alloc_gpr(&gavoid)?;
    let val = e.alloc_gpr(&gavoid)?;
    e.gpr_mov_imm32(idx, 0)?;
    let top = e.code.len();
    e.gpr_alu_imm32(7, idx, 16, true)?; // cmp idx,16
    let j_done = e.jcc(0x3); // jae
    e.gpr_load_byte(c, rsp_index_mem(idx, c_off), false)?;
    e.gpr_alu_imm32(7, c, 128, true)?; // cmp c,128
    let j_zero = e.jcc(0x3); // jae
    e.gpr_alu_imm32(4, c, 15, true)?; // and c,15
    e.gpr_load_byte(val, rsp_index_mem(c, a_off), false)?;
    let j_store = e.jmp();
    e.patch_jcc_here(j_zero);
    e.gpr_mov_imm32(val, 0)?;
    e.patch_here(j_store);
    e.gpr_store_byte(val, rsp_index_mem(idx, out_off), false)?;
    e.gpr_inc32(idx)?;
    let j_back = e.jmp();
    e.patch_jmp(j_back, top);
    e.patch_jcc_here(j_done);
    e.movdqu_load_mem(a, stack_mem(out_off), false)?;
    e.movdqu_reg(dest, a)?;
    Ok(e)
}

fn translate_pmaddubsw(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let z = e.alloc_xmm(&avoid)?;
    e.pxor(z, z)?;
    let m = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(m, z)?;
    e.xmm_op(m, 0x64, b)?; // pcmpgtb m,b = negative mask of signed b
    let alo = e.alloc_xmm(&avoid)?;
    let ahi = e.alloc_xmm(&avoid)?;
    let blo = e.alloc_xmm(&avoid)?;
    let bhi = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(alo, a)?;
    e.xmm_op(alo, 0x60, z)?; // punpcklbw alo,z (unsigned bytes)
    e.movdqu_reg(ahi, a)?;
    e.xmm_op(ahi, 0x68, z)?; // punpckhbw ahi,z
    e.movdqu_reg(blo, b)?;
    e.xmm_op(blo, 0x60, m)?; // punpcklbw blo,m (signed bytes)
    e.movdqu_reg(bhi, b)?;
    e.xmm_op(bhi, 0x68, m)?;
    e.xmm_op(alo, 0xd5, blo)?; // pmullw
    e.xmm_op(ahi, 0xd5, bhi)?;
    let ones = e.alloc_xmm(&avoid)?;
    e.xmm_op(ones, 0x76, ones)?;
    e.xmm_shift_imm(0x71, 2, ones, 15)?; // 0x0001 words
    e.xmm_op(alo, 0xf5, ones)?; // pmaddwd
    e.xmm_op(ahi, 0xf5, ones)?;
    e.xmm_op(alo, 0x6b, ahi)?; // packssdw
    e.movdqu_reg(dest, alo)?;
    Ok(e)
}

fn translate_pmulhrsw(instr: &Instruction) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let hi = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(hi, a)?;
    e.xmm_op(hi, 0xe5, b)?; // pmulhw
    e.xmm_op(a, 0xd5, b)?; // pmullw -> lo
    let ones = e.alloc_xmm(&avoid)?;
    e.xmm_op(ones, 0x76, ones)?;
    e.xmm_shift_imm(0x71, 2, ones, 15)?; // 0x0001 words
    e.xmm_shift_imm(0x71, 2, a, 14)?; // lo >> 14
    e.xmm_op(a, 0xfd, ones)?; // paddw a,ones
    e.xmm_shift_imm(0x71, 2, a, 1)?; // >> 1
    e.xmm_shift_imm(0x71, 6, hi, 1)?; // hi << 1
    e.xmm_op(hi, 0xfd, a)?; // paddw
    e.movdqu_reg(dest, hi)?;
    Ok(e)
}

fn translate_psign(instr: &Instruction, mn: &str) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let mut e = Emit::new();
    let a = load_dest_copy(&mut e, dest, &avoid)?;
    let b = load_src_16(&mut e, instr, &avoid)?;
    let (cmp, sub) = match mn {
        "psignb" => (0x64, 0xf8),
        "psignw" => (0x65, 0xf9),
        "psignd" => (0x66, 0xfa),
        _ => return Err(format!("psign não suportado: {mn}")),
    };
    let z = e.alloc_xmm(&avoid)?;
    e.pxor(z, z)?;
    let neg = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(neg, z)?;
    e.xmm_op(neg, cmp, b)?; // b < 0 mask
    let pos = e.alloc_xmm(&avoid)?;
    e.movdqu_reg(pos, b)?;
    e.xmm_op(pos, cmp, z)?; // b > 0 mask
    e.pxor(a, neg)?;
    e.xmm_op(a, sub, neg)?; // a = neg ? -a : a
    e.xmm_op(neg, 0xeb, pos)?; // nonzero mask
    e.xmm_op(a, 0xdb, neg)?; // zero lanes where b == 0
    e.movdqu_reg(dest, a)?;
    Ok(e)
}

fn pmov_info(mn: &str) -> Option<(bool, u8, u8)> {
    Some(match mn {
        "pmovsxbw" => (true, 8, 16),
        "pmovsxbd" => (true, 8, 32),
        "pmovsxbq" => (true, 8, 64),
        "pmovsxwd" => (true, 16, 32),
        "pmovsxwq" => (true, 16, 64),
        "pmovsxdq" => (true, 32, 64),
        "pmovzxbw" => (false, 8, 16),
        "pmovzxbd" => (false, 8, 32),
        "pmovzxbq" => (false, 8, 64),
        "pmovzxwd" => (false, 16, 32),
        "pmovzxwq" => (false, 16, 64),
        "pmovzxdq" => (false, 32, 64),
        _ => return None,
    })
}

fn load_pmov_source(
    e: &mut Emit,
    instr: &Instruction,
    avoid: &[u8],
    src_bytes: usize,
) -> Result<u8, String> {
    let dst = e.alloc_xmm(avoid)?;
    if let Some(r) = operand_reg(instr, 1) {
        let n = reg_vector_num(r).ok_or_else(|| "fonte não é vetorial".to_string())?;
        if n >= 16 {
            return Err("fonte XMM fora de XMM0-15".to_string());
        }
        e.movdqu_reg(dst, n)?;
    } else if is_mem_op(instr, 1) {
        let mem = mem_spec(instr)?;
        match src_bytes {
            8 => e.movq_xmm_mem(dst, mem)?,
            4 => e.movd_xmm_mem(dst, mem)?,
            2 => {
                let gavoid = gpr_avoid(instr);
                let g = e.alloc_gpr(&gavoid)?;
                e.gpr_load_word(g, mem, true)?;
                e.movd_xmm_gpr(dst, g)?;
            }
            _ => return Err("largura de memória pmov inválida".to_string()),
        }
    } else {
        return Err("operando fonte inválido".to_string());
    }
    Ok(dst)
}

fn translate_pmov(instr: &Instruction, mn: &str) -> Result<Emit, String> {
    let dest = dest_reg(instr)?;
    let avoid = xmm_avoid(instr);
    let (signed, from, to) = pmov_info(mn).ok_or_else(|| format!("pmov não suportado: {mn}"))?;
    let src_bytes = (128 / to as usize) * (from as usize / 8);
    let mut e = Emit::new();
    let x = load_pmov_source(&mut e, instr, &avoid, src_bytes)?;
    let t = e.alloc_xmm(&avoid)?;
    let mut width = from;
    while width < to {
        e.pxor(t, t)?;
        if signed {
            let cmp_op = match width {
                8 => 0x64,
                16 => 0x65,
                32 => 0x66,
                _ => return Err("largura pmov inválida".to_string()),
            };
            e.xmm_op(t, cmp_op, x)?; // sign mask at current width
        }
        let unp_op = match width {
            8 => 0x60,
            16 => 0x61,
            32 => 0x62,
            _ => return Err("largura pmov inválida".to_string()),
        };
        e.xmm_op(x, unp_op, t)?; // unpack low half with zero/sign mask
        width *= 2;
    }
    e.movdqu_reg(dest, x)?;
    Ok(e)
}

fn translate_inner(instr: &Instruction, mn: &str) -> Result<Emit, String> {
    match mn {
        "pabsb" | "pabsw" | "pabsd" => translate_pabs(instr, mn),
        "packusdw" => translate_packusdw(instr),
        "pcmpeqq" => translate_pcmpeqq(instr),
        "pcmpgtq" => translate_pcmpgtq(instr),
        "pmulld" => translate_pmulld(instr),
        "pmuldq" => translate_pmuldq(instr),
        "pmaxsd" | "pmaxud" | "pmaxuw" | "pmaxsb" | "pmaxsw" | "pminsd" | "pminud" | "pminuw"
        | "pminsb" => translate_minmax(instr, mn),
        "palignr" => translate_palignr(instr),
        "pshufb" => translate_pshufb(instr),
        "pmaddubsw" => translate_pmaddubsw(instr),
        "pmulhrsw" => translate_pmulhrsw(instr),
        "psignw" | "psignb" | "psignd" => translate_psign(instr, mn),
        _ => {
            if pmov_info(mn).is_some() {
                translate_pmov(instr, mn)
            } else {
                Err(format!("instrução não suportada: {mn}"))
            }
        }
    }
}

fn make_translation(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
    emit: Emit,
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
            body_fixups: fixups,
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

pub fn translate(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let mn = insn.mnemonic;
    if !SUPPORTED.contains(&mn) {
        return Ok(None);
    }
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    let Some(instr) = decode_at(data, offset, insn.addr) else {
        return Ok(None);
    };
    if instr.len() != insn.len {
        return Ok(None);
    }
    let emit = translate_inner(&instr, mn)?;
    make_translation(data, offset, insn, emit)
}
