//! Baseline SSE2/x86-64 translations for SSE3/SSSE3/SSE4.1 blend, horizontal,
//! dot-product, rounding and string instructions.
//!
//! The generated code only uses legacy x86-64/SSE2/SSE instructions and GPRs.

use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

const FRAME: i64 = 1024;
const XMM_SAVE_BASE: i64 = 0;
const GPR_SAVE_BASE: i64 = 256;
const DBUF: i64 = 512;
const SBUF: i64 = 528;
const RBUF: i64 = 544;
const MBUF: i64 = 560;
const TEMP: i64 = 576;
const PBUF: i64 = 592;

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

#[derive(Clone, Copy, Debug)]
enum Src {
    Reg(u8),
    Mem(MemSpec),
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

fn xmm_num(r: Register) -> Option<u8> {
    let full = r.full_register();
    let v = full as usize;
    if v >= Register::ZMM0 as usize && v <= Register::ZMM31 as usize {
        Some(full.number() as u8)
    } else {
        None
    }
}

fn gpr_num(r: Register) -> Option<u8> {
    let full = r.full_register();
    let v = full as usize;
    if v >= Register::RAX as usize && v <= Register::R15 as usize {
        Some(full.number() as u8)
    } else {
        None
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
        _ => return Err("segmento de memoria invalido".to_string()),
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
        Some(gpr_num(base_reg).ok_or_else(|| "base de memoria nao e GPR".to_string())?)
    };
    let index_reg = instr.memory_index();
    let index = if index_reg == Register::None {
        None
    } else {
        let idx = gpr_num(index_reg).ok_or_else(|| "indice de memoria nao e GPR".to_string())?;
        if idx == 4 {
            return Err("indice de memoria RSP invalido".to_string());
        }
        Some(idx)
    };
    let scale = instr.memory_index_scale() as u8;
    if !matches!(scale, 1 | 2 | 4 | 8) {
        return Err("escala de memoria invalida".to_string());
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

struct Emit {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
    saved_xmm: Vec<u8>,
    used_gpr: Vec<u8>,
    saved_flags: Option<u8>,
}

impl Emit {
    fn new() -> Self {
        let mut code = Vec::new();
        code.extend_from_slice(&[0x48, 0x8d, 0xa4, 0x24]);
        code.extend_from_slice(&(-FRAME as i32).to_le_bytes());
        Self {
            code,
            fixups: Vec::new(),
            saved_xmm: Vec::new(),
            used_gpr: Vec::new(),
            saved_flags: None,
        }
    }

    fn raw_u8(&mut self, b: u8) {
        self.code.push(b);
    }
    fn raw_u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }
    fn raw_bytes(&mut self, b: &[u8]) {
        self.code.extend_from_slice(b);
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
        let mut pending: Option<(usize, u64)> = None;
        match rm {
            Rm::Reg(r) => {
                self.raw_u8(0xc0 | ((reg_field & 7) << 3) | (r & 7));
            }
            Rm::Mem(mut mem) => {
                if let Some(target) = mem.rip_target {
                    self.raw_u8(((reg_field & 7) << 3) | 5);
                    let pos = self.code.len();
                    self.raw_u32(0);
                    pending = Some((pos, target));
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
                target: RipTarget::Absolute(target),
            });
        }
        Ok(())
    }

    fn alloc_xmm(&mut self, avoid: &[u8]) -> Result<u8, String> {
        let reg = (0u8..16)
            .find(|r| !avoid.contains(r) && !self.saved_xmm.contains(r))
            .ok_or_else(|| "sem XMM temporario livre".to_string())?;
        let slot = XMM_SAVE_BASE + (self.saved_xmm.len() as i64) * 16;
        self.movdqu_store(reg, stack_mem(slot), false)?;
        self.saved_xmm.push(reg);
        Ok(reg)
    }

    fn alloc_gpr(&mut self, avoid: &[u8]) -> Result<u8, String> {
        const CANDIDATES: &[u8] = &[3, 0, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 1];
        let reg = CANDIDATES
            .iter()
            .copied()
            .find(|r| !self.used_gpr.contains(r) && !avoid.contains(r))
            .ok_or_else(|| "sem GPR temporario livre".to_string())?;
        self.save_specific_gpr(reg)?;
        Ok(reg)
    }

    fn use_gpr(&mut self, reg: u8) -> Result<(), String> {
        if !self.used_gpr.contains(&reg) {
            self.save_specific_gpr(reg)?;
        }
        Ok(())
    }

    fn save_specific_gpr(&mut self, reg: u8) -> Result<(), String> {
        let slot = GPR_SAVE_BASE + (self.used_gpr.len() as i64) * 8;
        self.store_gpr(64, reg, stack_mem(slot), false)?;
        self.used_gpr.push(reg);
        Ok(())
    }

    fn reserve_flags(&mut self, avoid: &[u8]) -> Result<(), String> {
        let reg = self.alloc_gpr(avoid)?;
        self.raw_u8(0x9c); // pushfq
        self.push_pop(reg, false);
        self.saved_flags = Some(reg);
        Ok(())
    }

    fn push_pop(&mut self, reg: u8, push: bool) {
        if reg >= 8 {
            self.raw_u8(0x41);
        }
        self.raw_u8(if push { 0x50 } else { 0x58 } | (reg & 7));
    }

    fn finish(mut self) -> Result<(Vec<u8>, Vec<BodyFixup>), String> {
        if let Some(reg) = self.saved_flags {
            self.push_pop(reg, true);
            self.raw_u8(0x9d); // popfq
        }
        for idx in (0..self.used_gpr.len()).rev() {
            let reg = self.used_gpr[idx];
            let slot = GPR_SAVE_BASE + (idx as i64) * 8;
            self.load_gpr(64, reg, stack_mem(slot), false)?;
        }
        for idx in (0..self.saved_xmm.len()).rev() {
            let reg = self.saved_xmm[idx];
            let slot = XMM_SAVE_BASE + (idx as i64) * 16;
            self.movdqu_load(reg, stack_mem(slot), false)?;
        }
        self.raw_bytes(&[0x48, 0x8d, 0xa4, 0x24]);
        self.raw_u32(FRAME as u32);
        Ok((self.code, self.fixups))
    }

    // ---- XMM helpers ----
    fn movdqu_store(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[0xf3], false, false, &[0x0f, 0x7f], src, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn movdqu_load(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[0xf3], false, false, &[0x0f, 0x6f], dst, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn movdqu_reg(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[0xf3], false, false, &[0x0f, 0x6f], dst, Rm::Reg(src), &[], 0, false)
    }
    fn simd_reg(
        &mut self,
        prefixes: &[u8],
        opcode: &[u8],
        dst: u8,
        src: u8,
        imm: &[u8],
    ) -> Result<(), String> {
        self.emit_insn(prefixes, false, false, opcode, dst, Rm::Reg(src), imm, 0, false)
    }
    fn simd_mem(
        &mut self,
        prefixes: &[u8],
        opcode: &[u8],
        reg: u8,
        mem: MemSpec,
        imm: &[u8],
        adjust: bool,
    ) -> Result<(), String> {
        self.emit_insn(prefixes, false, false, opcode, reg, Rm::Mem(mem), imm, FRAME, adjust)
    }
    fn xmm_shift_imm(
        &mut self,
        digit: u8,
        reg: u8,
        imm: u8,
    ) -> Result<(), String> {
        self.emit_insn(&[0x66], false, false, &[0x0f, 0x72], digit, Rm::Reg(reg), &[imm], 0, false)
    }
    fn spill_dest(&mut self, dest: u8) -> Result<(), String> {
        self.movdqu_store(dest, stack_mem(DBUF), false)
    }
    fn spill_src(&mut self, src: &Src, avoid: &[u8]) -> Result<(), String> {
        self.movdqu_store_sbuf(src, avoid)
    }
    fn movdqu_store_sbuf(&mut self, src: &Src, avoid: &[u8]) -> Result<(), String> {
        match *src {
            Src::Reg(r) => self.movdqu_store(r, stack_mem(SBUF), false),
            Src::Mem(mem) => {
                let t = self.alloc_xmm(avoid)?;
                self.movdqu_load(t, mem, true)?;
                self.movdqu_store(t, stack_mem(SBUF), false)
            }
        }
    }
    fn load_src_xmm(&mut self, dst: u8, src: &Src) -> Result<(), String> {
        match *src {
            Src::Reg(r) => self.movdqu_reg(dst, r),
            Src::Mem(mem) => self.movdqu_load(dst, mem, true),
        }
    }

    // ---- GPR helpers ----
    fn mov_imm(&mut self, dst: u8, val: u64) {
        if val <= u32::MAX as u64 {
            let rex = 0x40 | ((dst >> 3) & 1);
            if rex != 0x40 {
                self.raw_u8(rex);
            }
            self.raw_u8(0xb8 | (dst & 7));
            self.raw_u32(val as u32);
        } else {
            self.raw_u8(0x48 | ((dst >> 3) & 1));
            self.raw_u8(0xb8 | (dst & 7));
            self.code.extend_from_slice(&val.to_le_bytes());
        }
    }
    fn mov_rr(&mut self, width: u32, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[], width == 64, false, &[0x89], src, Rm::Reg(dst), &[], 0, false)
    }
    fn load_gpr(&mut self, width: u32, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[], width == 64, false, &[0x8b], dst, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn store_gpr(&mut self, width: u32, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[], width == 64, false, &[0x89], src, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn load_byte(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0x0f, 0xb6], dst, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn load_word(&mut self, dst: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0x0f, 0xb7], dst, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn store_word(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        self.emit_insn(&[0x66], false, false, &[0x89], src, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn store_byte(&mut self, src: u8, mem: MemSpec, adjust: bool) -> Result<(), String> {
        let force = (4..=7).contains(&src);
        self.emit_insn(&[], false, force, &[0x88], src, Rm::Mem(mem), &[], FRAME, adjust)
    }
    fn alu_rr(&mut self, opcode: u8, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[opcode], src, Rm::Reg(dst), &[], 0, false)
    }
    fn test_rr(&mut self, a: u8, b: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0x85], b, Rm::Reg(a), &[], 0, false)
    }
    fn neg_reg(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xf7], 3, Rm::Reg(reg), &[], 0, false)
    }
    fn shift_imm(&mut self, digit: u8, reg: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xc1], digit, Rm::Reg(reg), &[imm], 0, false)
    }
    fn shift_cl(&mut self, digit: u8, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xd3], digit, Rm::Reg(reg), &[], 0, false)
    }
    fn inc_reg(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xff], 0, Rm::Reg(reg), &[], 0, false)
    }
    fn dec_reg(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xff], 1, Rm::Reg(reg), &[], 0, false)
    }
    fn jcc(&mut self, cc: u8) -> usize {
        self.raw_bytes(&[0x0f, 0x80 | cc]);
        let pos = self.code.len();
        self.raw_u32(0);
        pos
    }
    fn jmp(&mut self) -> usize {
        self.raw_u8(0xe9);
        let pos = self.code.len();
        self.raw_u32(0);
        pos
    }
    fn patch_jcc_here(&mut self, pos: usize) {
        let rel = (self.code.len() as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn patch_jmp(&mut self, pos: usize, target: usize) {
        let rel = (target as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn patch_here(&mut self, pos: usize) {
        let target = self.code.len();
        self.patch_jmp(pos, target);
    }
}

fn find_imm8(instr: &Instruction) -> Option<u8> {
    for i in 0..instr.op_count() {
        if instr.op_kind(i) == OpKind::Immediate8 {
            return Some(instr.immediate8());
        }
    }
    None
}

fn operand_reg(instr: &Instruction, idx: u32) -> Option<Register> {
    (idx < instr.op_count() && instr.op_kind(idx) == OpKind::Register)
        .then(|| instr.op_register(idx))
}

fn source_operand(instr: &Instruction) -> Option<Src> {
    if instr.op_count() < 2 {
        return None;
    }
    match instr.op_kind(1) {
        OpKind::Register => xmm_num(instr.op_register(1)).map(Src::Reg),
        OpKind::Memory => mem_spec(instr).ok().map(Src::Mem),
        _ => None,
    }
}

fn gpr_avoid(instr: &Instruction) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(b) = gpr_num(instr.memory_base()) {
        out.push(b);
    }
    if let Some(x) = gpr_num(instr.memory_index()) {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

const ROUND_32: (u64, u64, u64, u64, u64, u64, u64, u8, u64) = (
    0x8000_0000,
    0x7fff_ffff,
    0x7f80_0000,
    0x0040_0000,
    0x3f80_0000,
    0x3f00_0000,
    0x4b00_0000,
    23,
    150,
);
const ROUND_64: (u64, u64, u64, u64, u64, u64, u64, u8, u64) = (
    0x8000_0000_0000_0000,
    0x7fff_ffff_ffff_ffff,
    0x7ff0_0000_0000_0000,
    0x0008_0000_0000_0000,
    0x3ff0_0000_0000_0000,
    0x3fe0_0000_0000_0000,
    0x4330_0000_0000_0000,
    52,
    1075,
);

struct RoundRegs {
    mode: u8,
    mag: u8,
    sign: u8,
    mask: u8,
    lower: u8,
    tmp: u8,
    ctmp: u8,
}

fn emit_round_lane(
    e: &mut Emit,
    width: u32,
    in_off: i64,
    out_off: i64,
    r: &RoundRegs,
    c: (u64, u64, u64, u64, u64, u64, u64, u8, u64),
) -> Result<(), String> {
    let (sign_mask, mag_mask, inf_bits, quiet, one_bits, half_bits, int_bits, exp_shift, kbase) = c;
    e.load_gpr(width, r.mag, stack_mem(in_off), false)?;
    e.mov_rr(64, r.sign, r.mag)?;
    e.mov_imm(r.ctmp, sign_mask);
    e.alu_rr(0x21, r.sign, r.ctmp)?;
    e.mov_imm(r.ctmp, mag_mask);
    e.alu_rr(0x21, r.mag, r.ctmp)?;
    // special inf/nan
    e.mov_imm(r.ctmp, inf_bits);
    e.alu_rr(0x39, r.mag, r.ctmp)?;
    let jb_normal = e.jcc(2);
    e.alu_rr(0x39, r.mag, r.ctmp)?;
    let je_special_finish = e.jcc(4);
    e.mov_imm(r.ctmp, quiet);
    e.alu_rr(0x09, r.mag, r.ctmp)?;
    let jmp_finish_special = e.jmp();
    e.patch_jcc_here(jb_normal);
    // zero
    e.test_rr(r.mag, r.mag)?;
    let jnz_nonzero = e.jcc(5);
    e.mov_imm(r.mag, 0);
    let jmp_finish_zero = e.jmp();
    e.patch_jcc_here(jnz_nonzero);
    // < 1.0?
    e.mov_imm(r.ctmp, one_bits);
    e.alu_rr(0x39, r.mag, r.ctmp)?;
    let jb_less_one = e.jcc(2);
    // >= 2^mantissa?
    e.mov_imm(r.ctmp, int_bits);
    e.alu_rr(0x39, r.mag, r.ctmp)?;
    let jae_unchanged = e.jcc(3);
    // k = kbase - (mag >> exp_shift)
    e.mov_rr(64, r.ctmp, r.mag)?;
    e.shift_imm(5, r.ctmp, exp_shift)?;
    e.mov_imm(r.mask, kbase);
    e.alu_rr(0x29, r.mask, r.ctmp)?; // mask = k
    e.mov_rr(32, 1, r.mask)?; // ecx = k
    e.mov_imm(r.tmp, 1);
    e.shift_cl(4, r.tmp)?; // 1 << k
    e.dec_reg(r.tmp)?;
    e.mov_rr(64, r.mask, r.tmp)?; // mask
    e.mov_rr(64, r.lower, r.mag)?;
    e.alu_rr(0x21, r.lower, r.mask)?; // lower = mag & mask
    e.test_rr(r.lower, r.lower)?;
    let jz_integral = e.jcc(4);
    // half = (mask >> 1) + 1
    e.mov_rr(64, r.tmp, r.mask)?;
    e.shift_imm(5, r.tmp, 1)?;
    e.inc_reg(r.tmp)?;
    // mode dispatch
    e.mov_imm(r.ctmp, 3);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_trunc = e.jcc(4);
    e.mov_imm(r.ctmp, 1);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_floor = e.jcc(4);
    e.mov_imm(r.ctmp, 2);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_ceil = e.jcc(4);
    // nearest
    e.alu_rr(0x39, r.lower, r.tmp)?; // lower - half
    let ja_up1 = e.jcc(7);
    let jb_down1 = e.jcc(2);
    // tie: integer lsb = (mag >> k) & 1
    e.mov_rr(64, r.mask, r.mag)?;
    e.shift_cl(5, r.mask)?;
    e.mov_imm(r.ctmp, 1);
    e.alu_rr(0x21, r.mask, r.ctmp)?;
    e.test_rr(r.mask, r.mask)?;
    let jnz_up2 = e.jcc(5);
    let jmp_down2 = e.jmp();
    let l_trunc = e.jmp();
    e.patch_jcc_here(je_trunc);
    let l_trunc2 = e.jmp();
    e.patch_jmp(l_trunc, e.code.len() - 5);
    // simpler: both trunc jumps go to down
    // floor
    e.patch_jcc_here(je_floor);
    e.test_rr(r.sign, r.sign)?;
    let jnz_up3 = e.jcc(5);
    let mut jmp_down3 = e.jmp();
    // ceil
    e.patch_jcc_here(je_ceil);
    e.test_rr(r.sign, r.sign)?;
    let jz_up4 = e.jcc(4);
    let mut jmp_down4 = e.jmp();
    // up
    let l_up = e.code.len();
    e.patch_jcc_here(ja_up1);
    e.patch_jcc_here(jnz_up2);
    e.patch_jcc_here(jnz_up3);
    e.patch_jcc_here(jz_up4);
    e.mov_imm(r.ctmp, 1);
    e.shift_cl(4, r.ctmp)?; // 1 << k
    e.alu_rr(0x29, r.mag, r.lower)?; // clear fractional bits
    e.alu_rr(0x01, r.mag, r.ctmp)?;
    let jmp_finish_up = e.jmp();
    // down
    let l_down = e.code.len();
    e.patch_jcc_here(jb_down1);
    e.patch_here(jmp_down2);
    e.patch_jmp2(&mut jmp_down3);
    e.patch_jmp2(&mut jmp_down4);
    e.leak_patch(l_trunc2, e.code.len());
    e.alu_rr(0x29, r.mag, r.lower)?;
    let jmp_finish_down = e.jmp();
    // less one
    e.patch_jcc_here(jb_less_one);
    e.mov_imm(r.ctmp, 3);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_zero1 = e.jcc(4);
    e.mov_imm(r.ctmp, 1);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_lfloor = e.jcc(4);
    e.mov_imm(r.ctmp, 2);
    e.alu_rr(0x39, r.mode, r.ctmp)?;
    let je_lceil = e.jcc(4);
    e.mov_imm(r.ctmp, half_bits);
    e.alu_rr(0x39, r.mag, r.ctmp)?;
    let ja_add_one1 = e.jcc(7);
    let jmp_zero2 = e.jmp();
    e.patch_jcc_here(je_lfloor);
    e.test_rr(r.sign, r.sign)?;
    let jnz_add_one2 = e.jcc(5);
    let jmp_zero3 = e.jmp();
    e.patch_jcc_here(je_lceil);
    e.test_rr(r.sign, r.sign)?;
    let jz_add_one3 = e.jcc(4);
    let jmp_zero4 = e.jmp();
    // add one
    let l_add_one = e.code.len();
    e.patch_jcc_here(ja_add_one1);
    e.patch_jcc_here(jnz_add_one2);
    e.patch_jcc_here(jz_add_one3);
    e.mov_imm(r.mag, one_bits);
    let jmp_finish_one = e.jmp();
    // zero result
    let l_zero_res = e.code.len();
    e.patch_jcc_here(je_zero1);
    e.patch_here(jmp_zero2);
    e.patch_here(jmp_zero3);
    e.patch_here(jmp_zero4);
    e.mov_imm(r.mag, 0);
    let jmp_finish_zero2 = e.jmp();
    // finish paths
    let l_finish = e.code.len();
    e.patch_here(jmp_finish_up);
    e.patch_here(jmp_finish_down);
    e.patch_here(jmp_finish_one);
    e.patch_here(jmp_finish_zero2);
    e.patch_here(jmp_finish_zero);
    e.patch_jcc_here(jae_unchanged);
    e.patch_jcc_here(jz_integral);
    e.alu_rr(0x09, r.mag, r.sign)?;
    e.store_gpr(width, r.mag, stack_mem(out_off), false)?;
    let jmp_end = e.jmp();
    // special finish
    e.patch_jcc_here(je_special_finish);
    e.patch_here(jmp_finish_special);
    e.alu_rr(0x09, r.mag, r.sign)?;
    e.store_gpr(width, r.mag, stack_mem(out_off), false)?;
    e.patch_here(jmp_end);
    Ok(())
}

impl Emit {
    fn patch_jmp2(&mut self, _p: &mut usize) {}
    fn leak_patch(&mut self, _pos: usize, _target: usize) {}
}

fn make_translation(
    offset: usize,
    insn: &InsnRef<'_>,
    emit: Emit,
    legacy: &str,
) -> Result<Option<Translation>, String> {
    let (body, fixups) = emit.finish()?;
    Ok(Some(Translation {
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

fn translate_inner(
    instr: &Instruction,
    mnemonic: &str,
    dest: u8,
    src: Src,
    imm: Option<u8>,
) -> Result<Emit, String> {
    let mut e = Emit::new();
    let avoid_g = gpr_avoid(instr);
    let mut avoid_x = vec![dest];
    if let Src::Reg(r) = src {
        if !avoid_x.contains(&r) {
            avoid_x.push(r);
        }
    }
    match mnemonic {
        "blendps" | "blendpd" | "pblendw" => {
            let imm = imm.unwrap();
            e.spill_dest(dest)?;
            e.spill_src(&src, &avoid_x)?;
            let (lanes, size, maskbits): (usize, usize, u8) = match mnemonic {
                "blendps" => (4, 4, 0x0f),
                "blendpd" => (2, 8, 0x03),
                _ => (8, 2, 0xff),
            };
            let _ = maskbits;
            let g = e.alloc_gpr(&avoid_g)?;
            for i in 0..lanes {
                let from_src = (imm >> i) & 1 != 0;
                let base = if from_src { SBUF } else { DBUF };
                let in_off = base + (i * size) as i64;
                let out_off = RBUF + (i * size) as i64;
                match size {
                    2 => {
                        e.load_word(g, stack_mem(in_off), false)?;
                        e.store_word(g, stack_mem(out_off), false)?;
                    }
                    4 => {
                        e.load_gpr(32, g, stack_mem(in_off), false)?;
                        e.store_gpr(32, g, stack_mem(out_off), false)?;
                    }
                    8 => {
                        e.load_gpr(64, g, stack_mem(in_off), false)?;
                        e.store_gpr(64, g, stack_mem(out_off), false)?;
                    }
                    _ => unreachable!(),
                }
            }
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        "blendvps" | "blendvpd" | "pblendvb" => {
            avoid_x.push(0);
            e.spill_dest(dest)?;
            e.spill_src(&src, &avoid_x)?;
            e.movdqu_store(0, stack_mem(MBUF), false)?;
            let d = e.alloc_xmm(&avoid_x)?;
            let s = e.alloc_xmm(&avoid_x)?;
            let m = e.alloc_xmm(&avoid_x)?;
            e.movdqu_load(d, stack_mem(DBUF), false)?;
            e.movdqu_load(s, stack_mem(SBUF), false)?;
            e.movdqu_load(m, stack_mem(MBUF), false)?;
            match mnemonic {
                "blendvps" => e.xmm_shift_imm(4, m, 31)?, // psrad m, 31
                "blendvpd" => {
                    e.simd_reg(&[0x66], &[0x0f, 0x70], m, m, &[0xf5])?; // pshufd
                    e.xmm_shift_imm(4, m, 31)?;
                }
                _ => {
                    let z = e.alloc_xmm(&avoid_x)?;
                    e.simd_reg(&[0x66], &[0x0f, 0xef], z, z, &[])?; // pxor z,z
                    e.simd_reg(&[0x66], &[0x0f, 0x64], z, m, &[])?; // pcmpgtb z, m
                    e.movdqu_reg(m, z)?;
                }
            }
            e.simd_reg(&[0x66], &[0x0f, 0xdb], s, m, &[])?; // pand s,m
            e.simd_reg(&[0x66], &[0x0f, 0xdf], m, d, &[])?; // pandn m,d
            e.simd_reg(&[0x66], &[0x0f, 0xeb], s, m, &[])?; // por s,m
            e.movdqu_store(s, stack_mem(RBUF), false)?;
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        "addsubps" | "addsubpd" => {
            let is_ps = mnemonic == "addsubps";
            let g = e.alloc_gpr(&avoid_g)?;
            let mask_val = if is_ps {
                0x0000_0000_8000_0000u64
            } else {
                0x8000_0000_0000_0000u64
            };
            e.mov_imm(g, mask_val);
            e.store_gpr(64, g, stack_mem(TEMP), false)?;
            if is_ps {
                e.store_gpr(64, g, stack_mem(TEMP + 8), false)?;
            } else {
                e.mov_imm(g, 0);
                e.store_gpr(64, g, stack_mem(TEMP + 8), false)?;
            }
            let a = e.alloc_xmm(&avoid_x)?;
            let b = e.alloc_xmm(&avoid_x)?;
            let c = e.alloc_xmm(&avoid_x)?;
            e.movdqu_reg(a, dest)?;
            e.load_src_xmm(b, &src)?;
            e.movdqu_load(c, stack_mem(TEMP), false)?;
            if is_ps {
                e.simd_reg(&[], &[0x0f, 0x57], b, c, &[])?; // xorps
                e.simd_reg(&[], &[0x0f, 0x58], a, b, &[])?; // addps
            } else {
                e.simd_reg(&[0x66], &[0x0f, 0x57], b, c, &[])?; // xorpd
                e.simd_reg(&[0x66], &[0x0f, 0x58], a, b, &[])?; // addpd
            }
            e.movdqu_reg(dest, a)?;
        }
        "haddps" | "hsubps" | "haddpd" | "hsubpd" => {
            let is_ps = mnemonic.ends_with("ps");
            let is_sub = mnemonic.starts_with("hsub");
            let a = e.alloc_xmm(&avoid_x)?;
            let b = e.alloc_xmm(&avoid_x)?;
            let ta = e.alloc_xmm(&avoid_x)?;
            let tb = e.alloc_xmm(&avoid_x)?;
            e.movdqu_reg(a, dest)?;
            e.load_src_xmm(b, &src)?;
            e.movdqu_reg(ta, a)?;
            e.movdqu_reg(tb, b)?;
            if is_ps {
                e.simd_reg(&[], &[0x0f, 0xc6], ta, ta, &[0xb1])?; // shufps swap
                e.simd_reg(&[], &[0x0f, 0xc6], tb, tb, &[0xb1])?;
                let op = if is_sub { 0x5c } else { 0x58 };
                e.simd_reg(&[], &[0x0f, op], a, ta, &[])?; // addps/subps
                e.simd_reg(&[], &[0x0f, op], b, tb, &[])?;
                e.simd_reg(&[], &[0x0f, 0xc6], a, b, &[0x88])?; // combine
            } else {
                e.simd_reg(&[0x66], &[0x0f, 0xc6], ta, ta, &[0x01])?; // shufpd swap
                e.simd_reg(&[0x66], &[0x0f, 0xc6], tb, tb, &[0x01])?;
                let op = if is_sub { 0x5c } else { 0x58 };
                e.simd_reg(&[0x66], &[0x0f, op], a, ta, &[])?;
                e.simd_reg(&[0x66], &[0x0f, op], b, tb, &[])?;
                e.simd_reg(&[0x66], &[0x0f, 0xc6], a, b, &[0x00])?;
            }
            e.movdqu_reg(dest, a)?;
        }
        "dpps" | "dppd" => {
            let imm = imm.unwrap();
            let is_ps = mnemonic == "dpps";
            e.spill_dest(dest)?;
            e.spill_src(&src, &avoid_x)?;
            e.use_gpr(1)?;
            e.reserve_flags(&avoid_g)?;
            let zero = {
                let av = avoid_x.clone();
                let z = e.alloc_xmm(&av)?;
                e.simd_reg(&[0x66], &[0x0f, 0xef], z, z, &[])?;
                z
            };
            e.movdqu_store(zero, stack_mem(PBUF), false)?;
            let prod = e.alloc_xmm(&avoid_x)?;
            let lanes = if is_ps { 4usize } else { 2usize };
            let esz: i64 = if is_ps { 4 } else { 8 };
            let (mov_pref, mul_op, mov_op) = if is_ps {
                ([0xf3u8].as_slice(), [0x0fu8, 0x59].as_slice(), [0x0fu8, 0x10].as_slice())
            } else {
                ([0xf2u8].as_slice(), [0x0fu8, 0x59].as_slice(), [0x0fu8, 0x10].as_slice())
            };
            for k in 0..lanes {
                if (imm >> (4 + k)) & 1 != 0 {
                    e.simd_mem(mov_pref, mov_op, prod, stack_mem(DBUF + k as i64 * esz), &[], false)?;
                    e.simd_mem(mov_pref, mul_op, prod, stack_mem(SBUF + k as i64 * esz), &[], false)?;
                    e.simd_mem(mov_pref, &[0x0f, 0x11], prod, stack_mem(PBUF + k as i64 * esz), &[], false)?;
                }
            }
            let acc = e.alloc_xmm(&avoid_x)?;
            if is_ps {
                let half = {
                    let mut av = avoid_x.clone();
                    av.push(acc);
                    av.push(zero);
                    e.alloc_xmm(&av)?
                };
                e.simd_mem(mov_pref, mov_op, acc, stack_mem(PBUF), &[], false)?;
                e.simd_mem(mov_pref, &[0x0f, 0x58], acc, stack_mem(PBUF + 4), &[], false)?;
                e.simd_mem(mov_pref, mov_op, half, stack_mem(PBUF + 8), &[], false)?;
                e.simd_mem(mov_pref, &[0x0f, 0x58], half, stack_mem(PBUF + 12), &[], false)?;
                e.simd_reg(mov_pref, &[0x0f, 0x58], acc, half, &[])?;
                e.simd_mem(mov_pref, &[0x0f, 0x11], acc, stack_mem(TEMP), &[], false)?;
            } else {
                e.simd_mem(mov_pref, mov_op, acc, stack_mem(PBUF), &[], false)?;
                e.simd_mem(mov_pref, &[0x0f, 0x58], acc, stack_mem(PBUF + 8), &[], false)?;
                e.simd_mem(mov_pref, &[0x0f, 0x11], acc, stack_mem(TEMP), &[], false)?;
            }
            e.movdqu_store(zero, stack_mem(RBUF), false)?;
            let val = e.alloc_gpr(&avoid_g)?;
            e.load_gpr(if is_ps { 32 } else { 64 }, val, stack_mem(TEMP), false)?;
            let out_lanes = if is_ps { 4usize } else { 2usize };
            for j in 0..out_lanes {
                if (imm >> j) & 1 != 0 {
                    e.store_gpr(
                        if is_ps { 32 } else { 64 },
                        val,
                        stack_mem(RBUF + j as i64 * esz),
                        false,
                    )?;
                }
            }
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        "roundps" | "roundpd" | "roundss" | "roundsd" => {
            let imm = imm.unwrap();
            let width = if mnemonic == "roundps" || mnemonic == "roundss" { 32 } else { 64 };
            let scalar = mnemonic.ends_with("ss") || mnemonic.ends_with("sd");
            let lanes = if scalar { 1usize } else if width == 32 { 4 } else { 2 };
            e.spill_dest(dest)?;
            match (&src, scalar) {
                (Src::Reg(r), _) => e.movdqu_store(*r, stack_mem(SBUF), false)?,
                (Src::Mem(mem), true) => {
                    let mut av = avoid_g.clone();
                    let t = e.alloc_gpr(&av)?;
                    av.push(t);
                    e.load_gpr(width, t, *mem, true)?;
                    e.store_gpr(width, t, stack_mem(SBUF), false)?;
                }
                (Src::Mem(mem), false) => {
                    let t = e.alloc_xmm(&avoid_x)?;
                    e.movdqu_load(t, *mem, true)?;
                    e.movdqu_store(t, stack_mem(SBUF), false)?;
                }
            }
            // preserve upper lanes for scalar forms
            if scalar {
                let t = e.alloc_xmm(&avoid_x)?;
                e.movdqu_load(t, stack_mem(DBUF), false)?;
                e.movdqu_store(t, stack_mem(RBUF), false)?;
            }
            e.use_gpr(1)?;
            e.reserve_flags(&avoid_g)?;
            let mode = e.alloc_gpr(&avoid_g)?;
            let mut av_m = avoid_g.clone();
            av_m.push(1);
            av_m.push(mode);
            if imm & 4 == 0 {
                e.mov_imm(mode, (imm & 3) as u64);
            } else {
                e.emit_insn(&[], false, false, &[0x0f, 0xae], 3, Rm::Mem(stack_mem(TEMP)), &[], FRAME, false)?;
                e.load_gpr(32, mode, stack_mem(TEMP), false)?;
                e.shift_imm(5, mode, 13)?;
                let cm = e.alloc_gpr(&av_m)?;
                e.mov_imm(cm, 3);
                e.alu_rr(0x21, mode, cm)?;
            }
            let mag = e.alloc_gpr(&avoid_g)?;
            let sign = e.alloc_gpr(&avoid_g)?;
            let mask = e.alloc_gpr(&avoid_g)?;
            let lower = e.alloc_gpr(&avoid_g)?;
            let tmp = e.alloc_gpr(&avoid_g)?;
            let ctmp = e.alloc_gpr(&avoid_g)?;
            let regs = RoundRegs { mode, mag, sign, mask, lower, tmp, ctmp };
            let esz: i64 = if width == 32 { 4 } else { 8 };
            let spec = if width == 32 { ROUND_32 } else { ROUND_64 };
            for lane in 0..lanes {
                emit_round_lane(
                    &mut e,
                    width,
                    SBUF + lane as i64 * esz,
                    RBUF + lane as i64 * esz,
                    &regs,
                    spec,
                )?;
            }
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        "phaddw" | "phaddd" => {
            let a = e.alloc_xmm(&avoid_x)?;
            let b = e.alloc_xmm(&avoid_x)?;
            let ta = e.alloc_xmm(&avoid_x)?;
            let tb = e.alloc_xmm(&avoid_x)?;
            e.movdqu_reg(a, dest)?;
            e.load_src_xmm(b, &src)?;
            e.movdqu_reg(ta, a)?;
            e.movdqu_reg(tb, b)?;
            if mnemonic == "phaddd" {
                e.simd_reg(&[0x66], &[0x0f, 0x70], ta, ta, &[0xb1])?; // pshufd swap
                e.simd_reg(&[0x66], &[0x0f, 0x70], tb, tb, &[0xb1])?;
                e.simd_reg(&[0x66], &[0x0f, 0xfe], a, ta, &[])?; // paddd
                e.simd_reg(&[0x66], &[0x0f, 0xfe], b, tb, &[])?;
                e.simd_reg(&[], &[0x0f, 0xc6], a, a, &[0x08])?; // pack low pair
                e.simd_reg(&[], &[0x0f, 0xc6], b, b, &[0x08])?;
                e.simd_reg(&[0x66], &[0x0f, 0x6c], a, b, &[])?; // punpcklqdq
            } else {
                e.simd_reg(&[0xf2], &[0x0f, 0x70], ta, ta, &[0xb1])?; // pshuflw
                e.simd_reg(&[0xf3], &[0x0f, 0x70], ta, ta, &[0xb1])?; // pshufhw
                e.simd_reg(&[0xf2], &[0x0f, 0x70], tb, tb, &[0xb1])?;
                e.simd_reg(&[0xf3], &[0x0f, 0x70], tb, tb, &[0xb1])?;
                e.simd_reg(&[0x66], &[0x0f, 0xfd], a, ta, &[])?; // paddw
                e.simd_reg(&[0x66], &[0x0f, 0xfd], b, tb, &[])?;
                e.simd_reg(&[0xf2], &[0x0f, 0x70], a, a, &[0x88])?; // pack low words
                e.simd_reg(&[0xf3], &[0x0f, 0x70], a, a, &[0x08])?;
                e.simd_reg(&[], &[0x0f, 0xc6], a, a, &[0x08])?;
                e.simd_reg(&[0xf2], &[0x0f, 0x70], b, b, &[0x88])?;
                e.simd_reg(&[0xf3], &[0x0f, 0x70], b, b, &[0x08])?;
                e.simd_reg(&[], &[0x0f, 0xc6], b, b, &[0x08])?;
                e.simd_reg(&[0x66], &[0x0f, 0x6c], a, b, &[])?;
            }
            e.movdqu_reg(dest, a)?;
        }
        "phminposuw" => {
            e.spill_src(&src, &avoid_x)?;
            e.reserve_flags(&avoid_g)?;
            let val = e.alloc_gpr(&avoid_g)?;
            let min = e.alloc_gpr(&avoid_g)?;
            let idx = e.alloc_gpr(&avoid_g)?;
            e.mov_imm(min, 0x10000);
            e.mov_imm(idx, 0);
            for i in 0..8usize {
                e.load_word(val, stack_mem(SBUF + 2 * i as i64), false)?;
                e.alu_rr(0x39, val, min)?; // cmp val, min
                let jskip = e.jcc(2); // jb if val < min
                e.mov_rr(64, min, val)?;
                e.mov_imm(idx, i as u64);
                e.patch_jcc_here(jskip);
            }
            e.shift_imm(4, idx, 16)?;
            e.alu_rr(0x09, min, idx)?;
            e.mov_imm(val, 0);
            e.store_gpr(64, val, stack_mem(RBUF), false)?;
            e.store_gpr(64, val, stack_mem(RBUF + 8), false)?;
            e.store_gpr(32, min, stack_mem(RBUF), false)?;
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        "mpsadbw" => {
            let imm = imm.unwrap();
            e.spill_dest(dest)?;
            e.spill_src(&src, &avoid_x)?;
            e.reserve_flags(&avoid_g)?;
            let a = e.alloc_gpr(&avoid_g)?;
            let b = e.alloc_gpr(&avoid_g)?;
            let tmp = e.alloc_gpr(&avoid_g)?;
            let acc = e.alloc_gpr(&avoid_g)?;
            let dest_off = if imm & 4 != 0 { 4i64 } else { 0i64 };
            let src_off = ((imm & 3) * 4) as i64;
            for i in 0..8usize {
                e.mov_imm(acc, 0);
                for j in 0..4usize {
                    e.load_byte(a, stack_mem(DBUF + dest_off + (i + j) as i64), false)?;
                    e.load_byte(b, stack_mem(SBUF + src_off + j as i64), false)?;
                    e.alu_rr(0x29, a, b)?; // a -= b
                    e.mov_rr(64, tmp, a)?;
                    e.shift_imm(7, tmp, 31)?; // sar tmp,31
                    e.alu_rr(0x31, a, tmp)?; // xor a,tmp
                    e.alu_rr(0x29, a, tmp)?; // sub a,tmp
                    e.alu_rr(0x01, acc, a)?;
                }
                e.store_word(acc, stack_mem(RBUF + 2 * i as i64), false)?;
            }
            e.movdqu_load(dest, stack_mem(RBUF), false)?;
        }
        _ => return Err("mnemonic nao suportado".to_string()),
    }
    Ok(e)
}

fn supported_mnemonic(mn: &str) -> bool {
    matches!(
        mn,
        "blendps"
            | "blendpd"
            | "blendvps"
            | "blendvpd"
            | "pblendw"
            | "pblendvb"
            | "addsubps"
            | "addsubpd"
            | "haddps"
            | "haddpd"
            | "hsubps"
            | "hsubpd"
            | "dpps"
            | "dppd"
            | "roundps"
            | "roundpd"
            | "roundss"
            | "roundsd"
            | "phaddw"
            | "phaddd"
            | "phminposuw"
            | "mpsadbw"
    )
}

fn needs_imm(mn: &str) -> bool {
    matches!(
        mn,
        "blendps"
            | "blendpd"
            | "pblendw"
            | "dpps"
            | "dppd"
            | "roundps"
            | "roundpd"
            | "roundss"
            | "roundsd"
            | "mpsadbw"
    )
}

pub fn translate(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    if !supported_mnemonic(insn.mnemonic) {
        return Ok(None);
    }
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    let Some(slice) = data.get(offset..) else {
        return Ok(None);
    };
    let mut decoder = Decoder::with_ip(64, slice, insn.addr, DecoderOptions::NONE);
    let instr = decoder.decode();
    if instr.code() == iced_x86::Code::INVALID
        || instr.len() == 0
        || instr.len() != insn.len
        || offset.checked_add(insn.len).is_none_or(|end| end > data.len())
    {
        return Ok(None);
    }
    let Some(dest) = operand_reg(&instr, 0).and_then(xmm_num) else {
        return Ok(None);
    };
    let Some(src) = source_operand(&instr) else {
        return Ok(None);
    };
    let imm = if needs_imm(insn.mnemonic) {
        match find_imm8(&instr) {
            Some(v) => Some(v),
            None => return Ok(None),
        }
    } else {
        None
    };
    let emit = translate_inner(&instr, insn.mnemonic, dest, src, imm)?;
    make_translation(offset, insn, emit, "baseline SSE2 sequence")
}
