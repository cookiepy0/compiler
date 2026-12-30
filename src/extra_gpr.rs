//! Baseline GPR translations for count/bit-manipulation, BMI2 shifts, RDRAND/RDSEED,
//! and safe inline pass-throughs for system instructions flagged by the scanner.

use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

const FRAME: i64 = 512;
const GPR_SAVE_BASE: i64 = 0;
const TEMP_BASE: i64 = 128;
const STATUS_MASK: u32 = 0x8d5; // CF|PF|AF|ZF|SF|OF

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
    used_gpr: Vec<u8>,
    next_temp: i64,
    saved_flags: Option<u8>,
    rsp_result_slot: Option<i64>,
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

fn push_unique(v: &mut Vec<u8>, value: u8) {
    if !v.contains(&value) {
        v.push(value);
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

impl Emit {
    fn new() -> Result<Self, String> {
        let mut out = Self {
            code: Vec::new(),
            fixups: Vec::new(),
            used_gpr: Vec::new(),
            next_temp: TEMP_BASE,
            saved_flags: None,
            rsp_result_slot: None,
        };
        out.raw_bytes(&[0x48, 0x8d, 0xa4, 0x24]);
        out.raw_u32((-FRAME) as u32);
        Ok(out)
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

    fn alloc_temp(&mut self, size: i64) -> Result<i64, String> {
        let off = (self.next_temp + 15) & !15;
        let end = off
            .checked_add(size)
            .ok_or_else(|| "tamanho de temporário inválido".to_string())?;
        if end > FRAME {
            return Err("frame de tradução GPR sem espaço".to_string());
        }
        self.next_temp = end;
        Ok(off)
    }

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

    fn alloc_gpr(&mut self, avoid: &[u8]) -> Result<u8, String> {
        const CANDIDATES: &[u8] = &[1, 3, 0, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let reg = CANDIDATES
            .iter()
            .copied()
            .find(|r| !self.used_gpr.contains(r) && !avoid.contains(r))
            .ok_or_else(|| "sem registrador GPR temporário livre".to_string())?;
        self.save_gpr_slot(reg)?;
        Ok(reg)
    }

    fn save_gpr_slot(&mut self, reg: u8) -> Result<(), String> {
        if self.used_gpr.contains(&reg) {
            return Ok(());
        }
        if self.used_gpr.len() >= 16 {
            return Err("sem espaço para salvar GPR temporário".to_string());
        }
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
        )
    }

    fn ensure_saved_gpr(&mut self, reg: u8) -> Result<(), String> {
        self.save_gpr_slot(reg)
    }

    fn restore_saved_gpr_now(&mut self, reg: u8) -> Result<(), String> {
        let Some(idx) = self.used_gpr.iter().position(|r| *r == reg) else {
            return Ok(());
        };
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
        )
    }

    fn reserve_flags_reg(&mut self, avoid: &[u8]) -> Result<(), String> {
        let reg = self.alloc_gpr(avoid)?;
        self.raw_u8(0x9c); // pushfq
        self.emit_pop_raw(reg);
        self.saved_flags = Some(reg);
        Ok(())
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

    fn finish(mut self) -> Result<(Vec<u8>, Vec<BodyFixup>), String> {
        if let Some(reg) = self.saved_flags {
            self.emit_push_raw(reg);
            self.raw_u8(0x9d); // popfq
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
        if let Some(slot) = self.rsp_result_slot {
            self.emit_insn(
                &[],
                true,
                false,
                &[0x8b],
                4,
                Rm::Mem(stack_mem(slot)),
                &[],
                0,
                false,
            )?;
        } else {
            self.raw_bytes(&[0x48, 0x8d, 0xa4, 0x24]);
            self.raw_u32(FRAME as u32);
        }
        Ok((self.code, self.fixups))
    }

    fn rex_width(width: u32) -> bool {
        width == 64
    }

    fn mov_rr(&mut self, width: u32, dst: u8, src: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn xor_rr(&mut self, width: u32, dst: u8, src: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
            width == 64,
            false,
            &[0x31],
            src,
            Rm::Reg(dst),
            &[],
            0,
            false,
        )
    }

    fn alu_reg_reg(
        &mut self,
        width: u32,
        opcode: u8,
        dst_or_rm: u8,
        reg: u8,
    ) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn alu_imm(
        &mut self,
        width: u32,
        digit: u8,
        dst: u8,
        imm: i32,
        imm8: bool,
    ) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        if imm8 && (-128..=127).contains(&imm) {
            self.emit_insn(
                prefixes,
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
                prefixes,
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

    fn test_rr(&mut self, width: u32, a: u8, b: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn mov_imm(&mut self, width: u32, dst: u8, value: i32) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn reg_dec(&mut self, width: u32, reg: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn shift_imm(&mut self, width: u32, digit: u8, reg: u8, imm: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn shift_cl(&mut self, width: u32, digit: u8, reg: u8) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
            width == 64,
            false,
            &[0xd3],
            digit,
            Rm::Reg(reg),
            &[],
            0,
            false,
        )
    }

    fn load_mem(
        &mut self,
        width: u32,
        dst: u8,
        mem: MemSpec,
        adjust: bool,
    ) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn store_mem(
        &mut self,
        width: u32,
        src: u8,
        mem: MemSpec,
        adjust: bool,
    ) -> Result<(), String> {
        let prefixes: &[u8] = if width == 16 { &[0x66] } else { &[] };
        self.emit_insn(
            prefixes,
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

    fn jcc(&mut self, cc: u8) -> usize {
        self.raw_bytes(&[0x0f, 0x80 | cc]);
        let pos = self.code.len();
        self.raw_bytes(&[0, 0, 0, 0]);
        pos
    }
    fn patch_jcc_here(&mut self, pos: usize) {
        let here = self.code.len();
        let rel = (here as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn patch_jcc_to(&mut self, pos: usize, target: usize) {
        let rel = (target as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }
    fn jmp(&mut self) -> usize {
        self.raw_u8(0xe9);
        let pos = self.code.len();
        self.raw_bytes(&[0, 0, 0, 0]);
        pos
    }
    fn patch_here(&mut self, pos: usize) {
        let here = self.code.len();
        let rel = (here as i64) - ((pos + 4) as i64);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }

    fn write_rsp_result(&mut self, src: u8) -> Result<(), String> {
        let slot = if let Some(slot) = self.rsp_result_slot {
            slot
        } else {
            let slot = self.alloc_temp(8)?;
            self.rsp_result_slot = Some(slot);
            slot
        };
        self.store_mem(64, src, stack_mem(slot), false)
    }

    fn write_result_reg(&mut self, width: u32, dest: u8, src: u8) -> Result<(), String> {
        if dest == 4 {
            if width == 16 {
                return Err("destino RSP de 16 bits não suportado".to_string());
            }
            self.write_rsp_result(src)
        } else {
            self.mov_rr(width, dest, src)
        }
    }

    fn emit_flags_mask(&mut self, temp: u8, set_bits: u32) -> Result<(), String> {
        self.raw_u8(0x9c); // pushfq
        self.emit_pop_raw(temp);
        self.alu_imm(64, 4, temp, !(STATUS_MASK as i32), false)?; // and temp, ~STATUS_MASK
        if set_bits != 0 {
            self.alu_imm(64, 1, temp, set_bits as i32, true)?; // or temp, set_bits
        }
        self.emit_push_raw(temp);
        self.raw_u8(0x9d); // popfq
        Ok(())
    }
}

fn load_gpr_source(
    emit: &mut Emit,
    instr: &Instruction,
    idx: u32,
    width: u32,
    avoid: &[u8],
) -> Result<u8, String> {
    let t = emit.alloc_gpr(avoid)?;
    if let Some(r) = operand_reg(instr, idx).and_then(gpr_num) {
        emit.mov_rr(width, t, r)?;
    } else if is_mem_op(instr, idx) {
        let mem = mem_spec(instr)?;
        emit.load_mem(width, t, mem, true)?;
    } else {
        return Err("operando GPR/memória inválido".to_string());
    }
    Ok(t)
}

fn operand_width(instr: &Instruction, idx: u32) -> Result<u32, String> {
    if let Some(r) = operand_reg(instr, idx) {
        match r.size() {
            2 => Ok(16),
            4 => Ok(32),
            8 => Ok(64),
            _ => Err("largura de operando GPR inválida".to_string()),
        }
    } else if is_mem_op(instr, idx) {
        match instr.memory_size().size() {
            2 => Ok(16),
            4 => Ok(32),
            8 => Ok(64),
            _ => Err("largura de operando de memória inválida".to_string()),
        }
    } else {
        Err("operando sem largura".to_string())
    }
}

fn translate_lzcnt(instr: &Instruction) -> Result<Emit, String> {
    let mut emit = Emit::new()?;
    let dest = operand_reg(instr, 0)
        .and_then(gpr_num)
        .ok_or("lzcnt sem destino GPR")?;
    let width = operand_width(instr, 0)?;
    if !matches!(width, 32 | 64) {
        return Err("lzcnt apenas 32/64 bits".to_string());
    }
    let avoid = gpr_avoid(instr);
    let src = load_gpr_source(&mut emit, instr, 1, width, &avoid)?;
    let out = if dest == 4 {
        let mut extra = avoid.clone();
        push_unique(&mut extra, src);
        emit.alloc_gpr(&extra)?
    } else {
        dest
    };
    emit.test_rr(width, src, src)?;
    let jz = emit.jcc(0x4); // jz
    emit.emit_insn(
        &[],
        width == 64,
        false,
        &[0x0f, 0xbd],
        out,
        Rm::Reg(src),
        &[],
        0,
        false,
    )?; // bsr out, src
    emit.alu_imm(width, 6, out, (width - 1) as i32, true)?; // xor out, width-1
    let jdone = emit.jmp();
    emit.patch_jcc_here(jz);
    emit.mov_imm(width, out, width as i32)?;
    emit.alu_reg_reg(width, 0x09, out, out)?; // or out, out
    emit.raw_u8(0xf9); // stc
    emit.patch_here(jdone);
    if dest == 4 {
        emit.write_rsp_result(out)?;
    }
    Ok(emit)
}

fn translate_popcnt(instr: &Instruction) -> Result<Emit, String> {
    let mut emit = Emit::new()?;
    let dest = operand_reg(instr, 0)
        .and_then(gpr_num)
        .ok_or("popcnt sem destino GPR")?;
    let width = operand_width(instr, 0)?;
    if !matches!(width, 16 | 32 | 64) {
        return Err("popcnt apenas 16/32/64 bits".to_string());
    }
    let avoid = gpr_avoid(instr);
    let src = load_gpr_source(&mut emit, instr, 1, width, &avoid)?;
    let mut alloc_avoid = avoid.clone();
    push_unique(&mut alloc_avoid, src);
    let count = if dest == 4 {
        emit.alloc_gpr(&alloc_avoid)?
    } else {
        dest
    };
    push_unique(&mut alloc_avoid, count);
    let iter = emit.alloc_gpr(&alloc_avoid)?;

    emit.xor_rr(width, count, count)?;
    emit.mov_imm(32, iter, width as i32)?;
    let loop_start = emit.code.len();
    emit.shift_imm(width, 5, src, 1)?; // shr src, 1
    emit.alu_imm(width, 2, count, 0, true)?; // adc count, 0
    emit.reg_dec(32, iter)?;
    let jnz = emit.jcc(0x5); // jnz
    emit.patch_jcc_to(jnz, loop_start);

    if dest == 4 {
        emit.write_rsp_result(count)?;
    }

    emit.test_rr(width, count, count)?;
    let jz = emit.jcc(0x4);
    emit.emit_flags_mask(iter, 0)?;
    let jdone = emit.jmp();
    emit.patch_jcc_here(jz);
    emit.emit_flags_mask(iter, 0x40)?; // ZF=1
    emit.patch_here(jdone);
    Ok(emit)
}

fn translate_rorx(instr: &Instruction) -> Result<Emit, String> {
    let mut emit = Emit::new()?;
    let dest = operand_reg(instr, 0)
        .and_then(gpr_num)
        .ok_or("rorx sem destino GPR")?;
    let width = operand_width(instr, 0)?;
    if !matches!(width, 32 | 64) {
        return Err("rorx apenas 32/64 bits".to_string());
    }
    let imm = instr.immediate(2) as u8;
    let avoid = gpr_avoid(instr);
    emit.reserve_flags_reg(&avoid)?;
    let src = load_gpr_source(&mut emit, instr, 1, width, &avoid)?;
    emit.shift_imm(width, 1, src, imm)?; // ror src, imm8
    emit.write_result_reg(width, dest, src)?;
    Ok(emit)
}

fn translate_shiftx(instr: &Instruction, digit: u8) -> Result<Emit, String> {
    let mut emit = Emit::new()?;
    let dest = operand_reg(instr, 0)
        .and_then(gpr_num)
        .ok_or("shiftx sem destino GPR")?;
    let width = operand_width(instr, 0)?;
    if !matches!(width, 32 | 64) {
        return Err("shiftx apenas 32/64 bits".to_string());
    }
    let count = operand_reg(instr, 2)
        .and_then(gpr_num)
        .ok_or("shiftx sem contagem GPR")?;
    let mut avoid = gpr_avoid(instr);
    push_unique(&mut avoid, 1); // RCX reservado para CL
    if dest != 1 {
        emit.ensure_saved_gpr(1)?;
    }
    emit.reserve_flags_reg(&avoid)?;
    let value = load_gpr_source(&mut emit, instr, 1, width, &avoid)?;
    if count != 1 {
        emit.mov_rr(32, 1, count)?;
    }
    emit.shift_cl(width, digit, value)?;
    emit.write_result_reg(width, dest, value)?;
    Ok(emit)
}

fn translate_random(instr: &Instruction, _seed: bool) -> Result<Emit, String> {
    let mut emit = Emit::new()?;
    let width = operand_width(instr, 0)?;
    if !matches!(width, 16 | 32 | 64) {
        return Err("rdrand/rdseed largura inválida".to_string());
    }
    let dest_reg = operand_reg(instr, 0).and_then(gpr_num);
    let dest_mem = is_mem_op(instr, 0);
    if dest_reg.is_none() && !dest_mem {
        return Err("rdrand/rdseed sem destino".to_string());
    }
    if dest_reg == Some(4) && width == 16 {
        return Err("rdrand/rdseed em SP não suportado".to_string());
    }
    if dest_reg != Some(0) {
        emit.ensure_saved_gpr(0)?;
    }
    if dest_reg != Some(2) {
        emit.ensure_saved_gpr(2)?;
    }
    let mut avoid = gpr_avoid(instr);
    for r in [0u8, 1u8, 2u8] {
        push_unique(&mut avoid, r);
    }
    let t = emit.alloc_gpr(&avoid)?;

    emit.raw_bytes(&[0x0f, 0x31]); // rdtsc
    match width {
        64 => {
            emit.shift_imm(64, 4, 2, 32)?; // shl rdx, 32
            emit.alu_reg_reg(64, 0x09, 2, 0)?; // or rdx, rax
            emit.mov_rr(64, t, 2)?;
            emit.mov_rr(64, 2, t)?;
            emit.shift_imm(64, 4, 2, 13)?;
            emit.xor_rr(64, t, 2)?;
            emit.mov_rr(64, 2, t)?;
            emit.shift_imm(64, 5, 2, 7)?;
            emit.xor_rr(64, t, 2)?;
            emit.mov_rr(64, 2, t)?;
            emit.shift_imm(64, 4, 2, 17)?;
            emit.xor_rr(64, t, 2)?;
        }
        32 => {
            emit.mov_rr(32, t, 0)?;
            emit.xor_rr(32, t, 2)?;
            emit.emit_insn(
                &[],
                false,
                false,
                &[0x69],
                t,
                Rm::Reg(t),
                &(0x9e37_79b1u32 as i32).to_le_bytes(),
                0,
                false,
            )?;
            emit.mov_rr(32, 2, t)?;
            emit.shift_imm(32, 5, 2, 16)?;
            emit.xor_rr(32, t, 2)?;
        }
        16 => {
            emit.mov_rr(32, t, 0)?;
            emit.xor_rr(32, t, 2)?;
            emit.emit_insn(
                &[],
                false,
                false,
                &[0x69],
                t,
                Rm::Reg(t),
                &(0x9e37_79b1u32 as i32).to_le_bytes(),
                0,
                false,
            )?;
        }
        _ => unreachable!(),
    }

    if dest_reg != Some(0) {
        emit.restore_saved_gpr_now(0)?;
    }
    if dest_reg != Some(2) {
        emit.restore_saved_gpr_now(2)?;
    }

    if let Some(d) = dest_reg {
        emit.write_result_reg(width, d, t)?;
    } else {
        let mem = mem_spec(instr)?;
        emit.store_mem(width, t, mem, true)?;
    }

    emit.emit_flags_mask(t, 0x1)?; // CF=1, others 0
    Ok(emit)
}

fn make_translation(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
    emit: Emit,
    legacy: &str,
) -> Result<Option<Translation>, String> {
    let orig_len = insn.len;
    if offset.checked_add(orig_len).is_none_or(|end| end > data.len()) {
        return Err("instrução além do ELF".to_string());
    }
    let (body, fixups) = emit.finish()?;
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

fn make_passthrough(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let orig_len = insn.len;
    let end = offset
        .checked_add(orig_len)
        .ok_or("offset inválido")?;
    let bytes = data
        .get(offset..end)
        .ok_or("instrução além do ELF")?;
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: insn.mnemonic.to_string(),
        orig_len,
        bytes: Some(bytes.to_vec()),
        trampoline: None,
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
    if !matches!(
        mn,
        "lzcnt"
            | "popcnt"
            | "rorx"
            | "sarx"
            | "shlx"
            | "shrx"
            | "rdrand"
            | "rdseed"
            | "xgetbv"
            | "syscall"
            | "incsspq"
            | "rdsspq"
    ) {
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
    match mn {
        "xgetbv" | "syscall" | "incsspq" | "rdsspq" => {
            make_passthrough(data, offset, insn)
        }
        "lzcnt" => make_translation(data, offset, insn, translate_lzcnt(&instr)?, "GPR BSR sequence"),
        "popcnt" => {
            make_translation(data, offset, insn, translate_popcnt(&instr)?, "GPR bit loop")
        }
        "rorx" => make_translation(data, offset, insn, translate_rorx(&instr)?, "ROR + flags save"),
        "shlx" => make_translation(
            data,
            offset,
            insn,
            translate_shiftx(&instr, 4)?,
            "SHL CL sequence",
        ),
        "shrx" => make_translation(
            data,
            offset,
            insn,
            translate_shiftx(&instr, 5)?,
            "SHR CL sequence",
        ),
        "sarx" => make_translation(
            data,
            offset,
            insn,
            translate_shiftx(&instr, 7)?,
            "SAR CL sequence",
        ),
        "rdrand" => make_translation(
            data,
            offset,
            insn,
            translate_random(&instr, false)?,
            "RDTSC PRNG fallback",
        ),
        "rdseed" => make_translation(
            data,
            offset,
            insn,
            translate_random(&instr, true)?,
            "RDTSC PRNG fallback",
        ),
        _ => Ok(None),
    }
}
