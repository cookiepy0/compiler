//! Software AES, PCLMULQDQ and scalar FMA translations using only baseline
//! SSE2/GPR instructions.

use iced_x86::{Decoder, DecoderOptions, EncodingKind, Instruction, OpKind, Register};

use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};

// ---------------------------------------------------------------------------
// AES tables (generated at compile time)
// ---------------------------------------------------------------------------

const fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    let mut i = 0;
    while i < 8 {
        if b & 1 != 0 {
            r ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
        i += 1;
    }
    r
}

const fn gf_pow(mut a: u8, mut n: u32) -> u8 {
    let mut r = 1u8;
    while n > 0 {
        if n & 1 != 0 {
            r = gf_mul(r, a);
        }
        a = gf_mul(a, a);
        n >>= 1;
    }
    r
}

const fn rotl8(x: u8, n: u32) -> u8 {
    (((x as u32) << n) | ((x as u32) >> (8 - n))) as u8
}

const fn build_sbox() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let inv = gf_pow(i as u8, 254);
        table[i] = inv ^ rotl8(inv, 1) ^ rotl8(inv, 2) ^ rotl8(inv, 3) ^ rotl8(inv, 4) ^ 0x63;
        i += 1;
    }
    table
}

const fn build_inv_sbox(sbox: &[u8; 256]) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        table[sbox[i] as usize] = i as u8;
        i += 1;
    }
    table
}

const fn build_mul_table(c: u8) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = gf_mul(i as u8, c);
        i += 1;
    }
    table
}

const SBOX: [u8; 256] = build_sbox();
const ISBOX: [u8; 256] = build_inv_sbox(&SBOX);
const MUL2: [u8; 256] = build_mul_table(2);
const MUL3: [u8; 256] = build_mul_table(3);
const MUL9: [u8; 256] = build_mul_table(9);
const MUL11: [u8; 256] = build_mul_table(11);
const MUL13: [u8; 256] = build_mul_table(13);
const MUL14: [u8; 256] = build_mul_table(14);

const SBOX_OFF: usize = 5;
const ISBOX_OFF: usize = SBOX_OFF + 256;
const MUL2_OFF: usize = ISBOX_OFF + 256;
const MUL3_OFF: usize = MUL2_OFF + 256;
const MUL9_OFF: usize = MUL3_OFF + 256;
const MUL11_OFF: usize = MUL9_OFF + 256;
const MUL13_OFF: usize = MUL11_OFF + 256;
const MUL14_OFF: usize = MUL13_OFF + 256;
const CODE_START: usize = MUL14_OFF + 256;

// ---------------------------------------------------------------------------
// Small x86-64 encoder
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct MemSpec {
    base: Option<u8>,
    index: Option<u8>,
    scale: u8,
    disp: i64,
    rip_target: Option<u64>,
    segment: Option<u8>,
}

impl MemSpec {
    fn stack(off: i64) -> Self {
        Self {
            base: Some(4),
            index: None,
            scale: 1,
            disp: off,
            rip_target: None,
            segment: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Rm {
    Reg(u8),
    Mem(MemSpec),
}

struct Asm {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
}

impl Asm {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            fixups: Vec::new(),
        }
    }

    fn new_aes() -> Self {
        let mut code = Vec::with_capacity(CODE_START + 4096);
        code.push(0xe9);
        let rel = CODE_START as i32 - 5;
        code.extend_from_slice(&rel.to_le_bytes());
        code.extend_from_slice(&SBOX);
        code.extend_from_slice(&ISBOX);
        code.extend_from_slice(&MUL2);
        code.extend_from_slice(&MUL3);
        code.extend_from_slice(&MUL9);
        code.extend_from_slice(&MUL11);
        code.extend_from_slice(&MUL13);
        code.extend_from_slice(&MUL14);
        debug_assert_eq!(code.len(), CODE_START);
        Self {
            code,
            fixups: Vec::new(),
        }
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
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
    ) -> Result<(), String> {
        let rex_r = (reg_field >> 3) & 1;
        let (rex_x, rex_b) = match rm {
            Rm::Reg(r) => (0, (r >> 3) & 1),
            Rm::Mem(m) => {
                if m.rip_target.is_some() {
                    (0, 0)
                } else {
                    (
                        m.index.map(|i| (i >> 3) & 1).unwrap_or(0),
                        m.base.map(|b| (b >> 3) & 1).unwrap_or(0),
                    )
                }
            }
        };
        let rex = 0x40 | (u8::from(rex_w) << 3) | (rex_r << 2) | (rex_x << 1) | rex_b;
        if let Rm::Mem(m) = rm {
            if let Some(segment) = m.segment {
                self.code.push(segment);
            }
        }
        self.code.extend_from_slice(prefixes);
        if rex != 0x40 || force_rex {
            self.code.push(rex);
        }
        self.code.extend_from_slice(opcode);
        let mut pending: Option<(usize, RipTarget)> = None;
        match rm {
            Rm::Reg(r) => {
                self.code.push(0xc0 | ((reg_field & 7) << 3) | (r & 7));
            }
            Rm::Mem(mem) => {
                if let Some(target) = mem.rip_target {
                    self.code.push(((reg_field & 7) << 3) | 5);
                    let pos = self.code.len();
                    self.code.extend_from_slice(&[0u8; 4]);
                    pending = Some((pos, RipTarget::Absolute(target)));
                } else {
                    let disp = mem.disp as i32 as u32;
                    match (mem.base, mem.index) {
                        (None, None) => {
                            self.code.push(((reg_field & 7) << 3) | 4);
                            self.code.push(0x25);
                            self.code.extend_from_slice(&disp.to_le_bytes());
                        }
                        (Some(b), None) => {
                            let low = b & 7;
                            if low == 4 {
                                self.code.push(0x80 | ((reg_field & 7) << 3) | low);
                                self.code.push(0x24);
                            } else {
                                self.code.push(0x80 | ((reg_field & 7) << 3) | low);
                            }
                            self.code.extend_from_slice(&disp.to_le_bytes());
                        }
                        (None, Some(idx)) => {
                            let scale_bits = match mem.scale {
                                1 => 0,
                                2 => 1,
                                4 => 2,
                                8 => 3,
                                _ => return Err("escala de memória inválida".to_string()),
                            };
                            self.code.push(((reg_field & 7) << 3) | 4);
                            self.code.push((scale_bits << 6) | ((idx & 7) << 3) | 5);
                            self.code.extend_from_slice(&disp.to_le_bytes());
                        }
                        (Some(b), Some(idx)) => {
                            let scale_bits = match mem.scale {
                                1 => 0,
                                2 => 1,
                                4 => 2,
                                8 => 3,
                                _ => return Err("escala de memória inválida".to_string()),
                            };
                            self.code.push(0x80 | ((reg_field & 7) << 3) | 4);
                            self.code
                                .push((scale_bits << 6) | ((idx & 7) << 3) | (b & 7));
                            self.code.extend_from_slice(&disp.to_le_bytes());
                        }
                    }
                }
            }
        }
        self.code.extend_from_slice(imm);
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

    // Internal RIP-relative LEA whose target is a known offset in this body.
    fn lea_rip(&mut self, reg: u8, target_off: usize) {
        let rex = 0x48 | (((reg >> 3) & 1) << 2);
        self.code.push(rex);
        self.code.push(0x8d);
        self.code.push(((reg & 7) << 3) | 5);
        let next_ip = self.code.len() + 4;
        let disp = target_off as i64 - next_ip as i64;
        self.code.extend_from_slice(&(disp as i32).to_le_bytes());
    }

    fn lea_stack(&mut self, dst: u8, disp: i64) -> Result<(), String> {
        self.emit_insn(
            &[],
            true,
            false,
            &[0x8d],
            dst,
            Rm::Mem(MemSpec::stack(disp)),
            &[],
        )
    }

    fn mov_r64_mem(&mut self, dst: u8, mem: MemSpec) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0x8b], dst, Rm::Mem(mem), &[])
    }

    fn mov_mem_r64(&mut self, src: u8, mem: MemSpec) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0x89], src, Rm::Mem(mem), &[])
    }

    fn xor_r32_r32(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0x31], src, Rm::Reg(dst), &[])
    }

    fn xor_r64_r64(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0x31], src, Rm::Reg(dst), &[])
    }

    fn mov_r32_imm(&mut self, reg: u8, imm: u32) {
        if reg >= 8 {
            self.code.push(0x41);
        }
        self.code.push(0xb8 | (reg & 7));
        self.code.extend_from_slice(&imm.to_le_bytes());
    }

    fn test_reg8_imm8(&mut self, reg: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0xf6], 0, Rm::Reg(reg), &[imm])
    }

    fn shl_r64_imm1(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xc1], 4, Rm::Reg(reg), &[1])
    }

    fn shr_r64_imm1(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0xd1], 5, Rm::Reg(reg), &[])
    }

    fn shld_r64_imm1(&mut self, dst: u8, src: u8) -> Result<(), String> {
        self.emit_insn(&[], true, false, &[0x0f, 0xa4], src, Rm::Reg(dst), &[1])
    }

    fn dec_r32(&mut self, reg: u8) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0xff], 1, Rm::Reg(reg), &[])
    }

    fn emit_jcc(&mut self, cc: u8) -> usize {
        self.code.push(0x0f);
        self.code.push(0x80 | cc);
        let pos = self.code.len();
        self.code.extend_from_slice(&[0u8; 4]);
        pos
    }

    fn patch_rel32(&mut self, pos: usize, target: usize) {
        let rel = target as i64 - (pos as i64 + 4);
        self.code[pos..pos + 4].copy_from_slice(&(rel as i32).to_le_bytes());
    }

    fn movdqu_store_stack(&mut self, xmm: u8, slot: i64) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x7f],
            xmm,
            Rm::Mem(MemSpec::stack(slot)),
            &[],
        )
    }

    fn movdqu_load_stack(&mut self, xmm: u8, slot: i64) -> Result<(), String> {
        self.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x6f],
            xmm,
            Rm::Mem(MemSpec::stack(slot)),
            &[],
        )
    }

    fn movzx_byte_stack(&mut self, dst: u8, slot: i64) -> Result<(), String> {
        self.emit_insn(
            &[],
            false,
            false,
            &[0x0f, 0xb6],
            dst,
            Rm::Mem(MemSpec::stack(slot)),
            &[],
        )
    }

    fn movzx_byte_mem(&mut self, dst: u8, mem: MemSpec) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0x0f, 0xb6], dst, Rm::Mem(mem), &[])
    }

    fn mov_byte_stack(&mut self, slot: i64, src_reg: u8) -> Result<(), String> {
        self.emit_insn(
            &[],
            false,
            false,
            &[0x88],
            src_reg,
            Rm::Mem(MemSpec::stack(slot)),
            &[],
        )
    }

    fn xor_r32_imm8(&mut self, reg: u8, imm: u8) -> Result<(), String> {
        self.emit_insn(&[], false, false, &[0x83], 6, Rm::Reg(reg), &[imm])
    }
}

// ---------------------------------------------------------------------------
// Decode helpers
// ---------------------------------------------------------------------------

const FRAME: i64 = 512;
const RSP_ADJUST: i64 = FRAME + 8;

const XMM_SAVE: i64 = 0;
const GPR_SAVE: i64 = 64;
const BUF_A: i64 = 192;
const BUF_B: i64 = 208;
const BUF_TMP: i64 = 224;
const BUF_MIX: i64 = 240;
const RESULT_SLOT: i64 = 256;

const SAVED_GPRS: &[u8] = &[0, 1, 2, 6, 7, 8, 9, 10, 11];

fn reg_xmm(r: Register) -> Option<u8> {
    let n = r as u32;
    if n >= Register::XMM0 as u32 && n <= Register::XMM15 as u32 {
        Some((n - Register::XMM0 as u32) as u8)
    } else {
        None
    }
}

fn gpr_num(r: Register) -> Option<u8> {
    match r {
        Register::RAX => Some(0),
        Register::RCX => Some(1),
        Register::RDX => Some(2),
        Register::RBX => Some(3),
        Register::RSP => Some(4),
        Register::RBP => Some(5),
        Register::RSI => Some(6),
        Register::RDI => Some(7),
        Register::R8 => Some(8),
        Register::R9 => Some(9),
        Register::R10 => Some(10),
        Register::R11 => Some(11),
        Register::R12 => Some(12),
        Register::R13 => Some(13),
        Register::R14 => Some(14),
        Register::R15 => Some(15),
        _ => None,
    }
}

fn decode_at(data: &[u8], offset: usize, addr: u64) -> Option<Instruction> {
    let bytes = data.get(offset..)?;
    let mut dec = Decoder::with_ip(64, bytes, addr, DecoderOptions::NONE);
    let instr = dec.decode();
    if instr.code() == iced_x86::Code::INVALID || instr.len() == 0 {
        None
    } else {
        Some(instr)
    }
}

fn is_mem_op(instr: &Instruction, idx: u32) -> bool {
    idx < instr.op_count() && instr.op_kind(idx) == OpKind::Memory
}

fn xmm_operand(instr: &Instruction, idx: u32) -> Result<u8, String> {
    if idx >= instr.op_count() || instr.op_kind(idx) != OpKind::Register {
        return Err("operando XMM esperado".to_string());
    }
    reg_xmm(instr.op_register(idx)).ok_or_else(|| "registrador XMM fora de XMM0-15".to_string())
}

fn mem_spec(instr: &Instruction, rsp_adjust: i64) -> Result<MemSpec, String> {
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
    if base_reg == Register::RIP {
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
        Some(gpr_num(base_reg).ok_or_else(|| "base de memória não é GPR 64 bits".to_string())?)
    };
    let index_reg = instr.memory_index();
    let index = if index_reg == Register::None {
        None
    } else {
        Some(gpr_num(index_reg).ok_or_else(|| "índice de memória não é GPR 64 bits".to_string())?)
    };
    let scale = instr.memory_index_scale() as u8;
    if !matches!(scale, 1 | 2 | 4 | 8) {
        return Err("escala de memória inválida".to_string());
    }
    let mut disp = instr.memory_displacement64() as i64;
    if base == Some(4) {
        disp = disp.wrapping_add(rsp_adjust);
    }
    Ok(MemSpec {
        base,
        index,
        scale,
        disp,
        rip_target: None,
        segment,
    })
}

// ---------------------------------------------------------------------------
// AES software sequences
// ---------------------------------------------------------------------------

fn shift_src(j: usize, inverse: bool) -> usize {
    let col = j / 4;
    let row = j % 4;
    let src_col = if inverse {
        (col + 4 - row) % 4
    } else {
        (col + row) % 4
    };
    4 * src_col + row
}

fn table_off_for_coef(c: u8) -> Option<usize> {
    match c {
        2 => Some(MUL2_OFF),
        3 => Some(MUL3_OFF),
        9 => Some(MUL9_OFF),
        11 => Some(MUL11_OFF),
        13 => Some(MUL13_OFF),
        14 => Some(MUL14_OFF),
        _ => None,
    }
}

fn emit_sub_shift(
    asm: &mut Asm,
    src_slot: i64,
    dst_slot: i64,
    inverse: bool,
) -> Result<(), String> {
    asm.lea_rip(10, if inverse { ISBOX_OFF } else { SBOX_OFF });
    for out_idx in 0..16usize {
        let src_idx = shift_src(out_idx, inverse);
        asm.movzx_byte_stack(0, src_slot + src_idx as i64)?;
        asm.movzx_byte_mem(
            0,
            MemSpec {
                base: Some(10),
                index: Some(0),
                scale: 1,
                disp: 0,
                rip_target: None,
                segment: None,
            },
        )?;
        asm.mov_byte_stack(dst_slot + out_idx as i64, 0)?;
    }
    Ok(())
}

fn emit_xor_buffers(asm: &mut Asm, a_slot: i64, b_slot: i64, out_slot: i64) -> Result<(), String> {
    for i in 0..16i64 {
        asm.movzx_byte_stack(0, a_slot + i)?;
        asm.movzx_byte_stack(1, b_slot + i)?;
        asm.xor_r32_r32(0, 1)?;
        asm.mov_byte_stack(out_slot + i, 0)?;
    }
    Ok(())
}

fn emit_mix_columns(
    asm: &mut Asm,
    src_slot: i64,
    dst_slot: i64,
    inverse: bool,
) -> Result<(), String> {
    const MIX: [[u8; 4]; 4] = [[2, 3, 1, 1], [1, 2, 3, 1], [1, 1, 2, 3], [3, 1, 1, 2]];
    const INVMIX: [[u8; 4]; 4] = [
        [14, 11, 13, 9],
        [9, 14, 11, 13],
        [13, 9, 14, 11],
        [11, 13, 9, 14],
    ];
    let matrix = if inverse { &INVMIX } else { &MIX };
    asm.lea_rip(11, MUL2_OFF);
    for col in 0..4usize {
        for row in 0..4usize {
            asm.xor_r32_r32(9, 9)?;
            for k in 0..4usize {
                let c = matrix[row][k];
                let src_off = src_slot + (col * 4 + k) as i64;
                asm.movzx_byte_stack(0, src_off)?;
                if c != 1 {
                    let off = table_off_for_coef(c)
                        .ok_or_else(|| "coeficiente AES inválido".to_string())?;
                    asm.movzx_byte_mem(
                        0,
                        MemSpec {
                            base: Some(11),
                            index: Some(0),
                            scale: 1,
                            disp: off as i64 - MUL2_OFF as i64,
                            rip_target: None,
                            segment: None,
                        },
                    )?;
                }
                asm.xor_r32_r32(9, 0)?;
            }
            asm.mov_byte_stack(dst_slot + (col * 4 + row) as i64, 9)?;
        }
    }
    Ok(())
}

fn emit_aes_keygen_assist(asm: &mut Asm, src_slot: i64, rcon: u8) -> Result<(), String> {
    asm.lea_rip(10, SBOX_OFF);
    let tasks: [(usize, usize, bool); 16] = [
        (0, 4, false),
        (1, 5, false),
        (2, 6, false),
        (3, 7, false),
        (4, 5, true),
        (5, 6, false),
        (6, 7, false),
        (7, 4, false),
        (8, 12, false),
        (9, 13, false),
        (10, 14, false),
        (11, 15, false),
        (12, 13, true),
        (13, 14, false),
        (14, 15, false),
        (15, 12, false),
    ];
    for (out_idx, src_idx, xor_rcon) in tasks {
        asm.movzx_byte_stack(0, src_slot + src_idx as i64)?;
        asm.movzx_byte_mem(
            0,
            MemSpec {
                base: Some(10),
                index: Some(0),
                scale: 1,
                disp: 0,
                rip_target: None,
                segment: None,
            },
        )?;
        if xor_rcon {
            asm.xor_r32_imm8(0, rcon)?;
        }
        asm.mov_byte_stack(RESULT_SLOT + out_idx as i64, 0)?;
    }
    Ok(())
}

fn copy_op_to_buf(
    asm: &mut Asm,
    instr: &Instruction,
    idx: u32,
    buf_slot: i64,
    scratch: Option<u8>,
) -> Result<(), String> {
    if is_mem_op(instr, idx) {
        let scratch =
            scratch.ok_or_else(|| "sem XMM temporário para operando de memória".to_string())?;
        let mem = mem_spec(instr, RSP_ADJUST)?;
        asm.emit_insn(
            &[0xf3],
            false,
            false,
            &[0x0f, 0x6f],
            scratch,
            Rm::Mem(mem),
            &[],
        )?;
        asm.movdqu_store_stack(scratch, buf_slot)?;
    } else {
        let r = xmm_operand(instr, idx)?;
        asm.movdqu_store_stack(r, buf_slot)?;
    }
    Ok(())
}

fn save_gprs(asm: &mut Asm) -> Result<(), String> {
    for (i, &reg) in SAVED_GPRS.iter().enumerate() {
        asm.mov_mem_r64(reg, MemSpec::stack(GPR_SAVE + (i as i64) * 8))?;
    }
    Ok(())
}

fn restore_gprs(asm: &mut Asm) -> Result<(), String> {
    for (i, &reg) in SAVED_GPRS.iter().enumerate() {
        asm.mov_r64_mem(reg, MemSpec::stack(GPR_SAVE + (i as i64) * 8))?;
    }
    Ok(())
}

fn emit_pclmul(asm: &mut Asm, imm: u8) -> Result<(), String> {
    let off_a = if imm & 1 != 0 { 8 } else { 0 };
    let off_b = if imm & 0x10 != 0 { 8 } else { 0 };
    asm.mov_r64_mem(6, MemSpec::stack(BUF_A + off_a))?; // rsi = src1 half
    asm.mov_r64_mem(2, MemSpec::stack(BUF_B + off_b))?; // rdx = src2 half
    asm.xor_r32_r32(0, 0)?; // rax = result low
    asm.xor_r32_r32(1, 1)?; // rcx = result high
    asm.xor_r32_r32(7, 7)?; // rdi = shifted high
    asm.mov_r32_imm(8, 64); // r8d = counter
    let loop_start = asm.code.len();
    asm.test_reg8_imm8(2, 1)?; // test dl, 1
    let jz_pos = asm.emit_jcc(0x84);
    asm.xor_r64_r64(0, 6)?;
    asm.xor_r64_r64(1, 7)?;
    let after_xor = asm.code.len();
    asm.patch_rel32(jz_pos, after_xor);
    asm.shld_r64_imm1(7, 6)?;
    asm.shl_r64_imm1(6)?;
    asm.shr_r64_imm1(2)?;
    asm.dec_r32(8)?;
    let jnz_pos = asm.emit_jcc(0x85);
    asm.patch_rel32(jnz_pos, loop_start);
    asm.mov_mem_r64(0, MemSpec::stack(RESULT_SLOT))?;
    asm.mov_mem_r64(1, MemSpec::stack(RESULT_SLOT + 8))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scalar FMA (SSE2 mul + add, non-fused)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum OpRef {
    Reg(u8),
    Mem(MemSpec),
}

fn fma_rm(op: OpRef) -> Rm {
    match op {
        OpRef::Reg(r) => Rm::Reg(r),
        OpRef::Mem(m) => Rm::Mem(m),
    }
}

fn operand_ref(instr: &Instruction, idx: u32) -> Result<OpRef, String> {
    if is_mem_op(instr, idx) {
        Ok(OpRef::Mem(mem_spec(instr, 16)?))
    } else {
        Ok(OpRef::Reg(xmm_operand(instr, idx)?))
    }
}

fn translate_fma(
    data: &[u8],
    offset: usize,
    instr: &Instruction,
    insn: &InsnRef<'_>,
    mnemonic: &str,
) -> Result<Option<Translation>, String> {
    if !matches!(
        mnemonic,
        "vfmadd132ss"
            | "vfmadd132sd"
            | "vfmadd213ss"
            | "vfmadd213sd"
            | "vfmadd231ss"
            | "vfmadd231sd"
            | "vfmaddss"
            | "vfmaddsd"
    ) {
        return Ok(None);
    }
    if matches!(instr.encoding(), EncodingKind::EVEX)
        || instr.op_mask() != Register::None
        || instr.rounding_control() != iced_x86::RoundingControl::None
    {
        return Err("FMA EVEX/mascarado não suportado".to_string());
    }
    let sd = mnemonic.ends_with("sd");
    let fma4 = matches!(mnemonic, "vfmaddss" | "vfmaddsd");
    let expected_ops = if fma4 { 4 } else { 3 };
    if instr.op_count() != expected_ops {
        return Err("quantidade de operandos FMA inesperada".to_string());
    }

    let (dest, a, b, c): (u8, u8, OpRef, OpRef) = if fma4 {
        let dest = xmm_operand(instr, 0)?;
        let src1 = xmm_operand(instr, 1)?;
        let src2 = operand_ref(instr, 2)?;
        let src3 = xmm_operand(instr, 3)?;
        (dest, src1, src2, OpRef::Reg(src3))
    } else {
        let dest = xmm_operand(instr, 0)?;
        let src2 = xmm_operand(instr, 1)?;
        let src3 = operand_ref(instr, 2)?;
        match mnemonic {
            "vfmadd132ss" | "vfmadd132sd" => (dest, dest, src3, OpRef::Reg(src2)),
            "vfmadd213ss" | "vfmadd213sd" => (dest, src2, OpRef::Reg(dest), src3),
            _ => (dest, src2, src3, OpRef::Reg(dest)),
        }
    };

    let mut avoid = vec![dest, a];
    if let OpRef::Reg(r) = b {
        if !avoid.contains(&r) {
            avoid.push(r);
        }
    }
    if let OpRef::Reg(r) = c {
        if !avoid.contains(&r) {
            avoid.push(r);
        }
    }
    let temp = (0u8..16)
        .find(|r| !avoid.contains(r))
        .ok_or_else(|| "sem registrador XMM temporário para FMA".to_string())?;

    let mut asm = Asm::new();
    // 16-byte scratch slot for the one temporary XMM register.
    asm.lea_stack(4, -16)?;
    asm.movdqu_store_stack(temp, 0)?;
    // temp = a (register)
    asm.emit_insn(&[], false, false, &[0x0f, 0x28], temp, Rm::Reg(a), &[])?;
    let prefix: &[u8] = if sd { &[0xf2] } else { &[0xf3] };
    // temp = temp * b
    asm.emit_insn(prefix, false, false, &[0x0f, 0x59], temp, fma_rm(b), &[])?;
    // temp = temp + c
    asm.emit_insn(prefix, false, false, &[0x0f, 0x58], temp, fma_rm(c), &[])?;
    if fma4 {
        // FMA4 scalar clears the unused bits of the 128-bit lane.
        asm.emit_insn(
            &[0x66],
            false,
            false,
            &[0x0f, 0xef],
            dest,
            Rm::Reg(dest),
            &[],
        )?;
    }
    // Merge the low scalar into dest (preserving the upper lanes of dest for VEX,
    // or the just-zeroed lanes for FMA4).
    asm.emit_insn(
        prefix,
        false,
        false,
        &[0x0f, 0x10],
        dest,
        Rm::Reg(temp),
        &[],
    )?;
    asm.movdqu_load_stack(temp, 0)?;
    asm.lea_stack(4, 16)?;

    let orig_len = if insn.len != 0 {
        if instr.len() != insn.len {
            return Err("tamanho decodificado difere de InsnRef.len".to_string());
        }
        insn.len
    } else {
        instr.len()
    };
    if orig_len < 5 {
        return Err("instrução FMA curta demais para trampolim".to_string());
    }
    if offset
        .checked_add(orig_len)
        .is_none_or(|end| end > data.len())
    {
        return Err("instrução FMA além do ELF".to_string());
    }
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 scalar FMA sequence".to_string(),
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(asm.code),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: asm.fixups,
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn translate(
    data: &[u8],
    elf: &ElfInfo,
    insn: &InsnRef<'_>,
) -> Result<Option<Translation>, String> {
    let mnemonic = insn.mnemonic;
    if !matches!(
        mnemonic,
        "aesenc"
            | "aesenclast"
            | "aesdec"
            | "aesdeclast"
            | "aesimc"
            | "aeskeygenassist"
            | "pclmulqdq"
            | "vpclmulqdq"
            | "vfmadd132ss"
            | "vfmadd132sd"
            | "vfmadd213ss"
            | "vfmadd213sd"
            | "vfmadd231ss"
            | "vfmadd231sd"
            | "vfmaddss"
            | "vfmaddsd"
    ) {
        return Ok(None);
    }
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    let instr = match decode_at(data, offset, insn.addr) {
        Some(i) => i,
        None => return Ok(None),
    };
    if insn.len != 0 && instr.len() != insn.len {
        return Err("tamanho decodificado difere de InsnRef.len".to_string());
    }
    let decoded_name = format!("{:?}", instr.mnemonic()).to_ascii_lowercase();
    if decoded_name != mnemonic {
        return Err("mnemonic não corresponde ao encoding".to_string());
    }
    if matches!(instr.encoding(), EncodingKind::EVEX) {
        return Err("instrução EVEX não suportada".to_string());
    }
    if mnemonic.starts_with("vfmadd") {
        return translate_fma(data, offset, &instr, insn, mnemonic);
    }

    let orig_len = if insn.len != 0 { insn.len } else { instr.len() };
    if orig_len < 5 {
        return Err("instrução curta demais para trampolim".to_string());
    }
    if offset
        .checked_add(orig_len)
        .is_none_or(|end| end > data.len())
    {
        return Err("instrução além do ELF".to_string());
    }

    let is_aes = mnemonic.starts_with("aes");
    let mut asm = if is_aes { Asm::new_aes() } else { Asm::new() };
    asm.raw(&[0x9c]); // pushfq
    asm.lea_stack(4, -FRAME)?;

    // Validate operands and discover the destination / sources / immediate.
    let (dest, src_indices, imm): (u8, Vec<u32>, u8) = match mnemonic {
        "aesenc" | "aesenclast" | "aesdec" | "aesdeclast" | "aesimc" => {
            if instr.op_count() != 2 {
                return Err("operandos AES inválidos".to_string());
            }
            (xmm_operand(&instr, 0)?, vec![0, 1], 0)
        }
        "aeskeygenassist" => {
            if instr.op_count() != 3 {
                return Err("operandos AESKEYGENASSIST inválidos".to_string());
            }
            (xmm_operand(&instr, 0)?, vec![1], instr.immediate(2) as u8)
        }
        "pclmulqdq" => {
            if instr.op_count() != 3 {
                return Err("operandos PCLMULQDQ inválidos".to_string());
            }
            (
                xmm_operand(&instr, 0)?,
                vec![0, 1],
                instr.immediate(2) as u8,
            )
        }
        "vpclmulqdq" => {
            if instr.op_count() != 4 {
                return Err("operandos VPCLMULQDQ inválidos".to_string());
            }
            (
                xmm_operand(&instr, 0)?,
                vec![1, 2],
                instr.immediate(3) as u8,
            )
        }
        _ => return Ok(None),
    };

    // Pick an XMM scratch register if a source operand is in memory.
    let needs_mem_scratch = src_indices
        .iter()
        .any(|&i| i < instr.op_count() && is_mem_op(&instr, i));
    let mut used_xmm = vec![dest];
    for &i in &src_indices {
        if i < instr.op_count() && instr.op_kind(i) == OpKind::Register {
            if let Some(r) = reg_xmm(instr.op_register(i)) {
                if !used_xmm.contains(&r) {
                    used_xmm.push(r);
                }
            }
        }
    }
    let scratch = if needs_mem_scratch {
        Some(
            (0u8..16)
                .find(|r| !used_xmm.contains(r))
                .ok_or_else(|| "sem XMM temporário para operando de memória".to_string())?,
        )
    } else {
        None
    };

    if let Some(s) = scratch {
        asm.movdqu_store_stack(s, XMM_SAVE)?;
    }

    match mnemonic {
        "aesenc" | "aesenclast" | "aesdec" | "aesdeclast" => {
            copy_op_to_buf(&mut asm, &instr, 0, BUF_A, None)?; // state
            copy_op_to_buf(&mut asm, &instr, 1, BUF_B, scratch)?; // round key
        }
        "aesimc" => {
            copy_op_to_buf(&mut asm, &instr, 1, BUF_B, scratch)?;
        }
        "aeskeygenassist" => {
            copy_op_to_buf(&mut asm, &instr, 1, BUF_B, scratch)?;
        }
        "pclmulqdq" => {
            copy_op_to_buf(&mut asm, &instr, 0, BUF_A, None)?; // src1 = dest
            copy_op_to_buf(&mut asm, &instr, 1, BUF_B, scratch)?; // src2 = r/m
        }
        "vpclmulqdq" => {
            copy_op_to_buf(&mut asm, &instr, 1, BUF_A, None)?; // src1 = vvvv
            copy_op_to_buf(&mut asm, &instr, 2, BUF_B, scratch)?; // src2 = r/m
        }
        _ => return Ok(None),
    }

    save_gprs(&mut asm)?;

    match mnemonic {
        "aesenc" => {
            emit_sub_shift(&mut asm, BUF_A, BUF_TMP, false)?;
            emit_mix_columns(&mut asm, BUF_TMP, BUF_MIX, false)?;
            emit_xor_buffers(&mut asm, BUF_MIX, BUF_B, RESULT_SLOT)?;
        }
        "aesenclast" => {
            emit_sub_shift(&mut asm, BUF_A, BUF_TMP, false)?;
            emit_xor_buffers(&mut asm, BUF_TMP, BUF_B, RESULT_SLOT)?;
        }
        "aesdec" => {
            emit_sub_shift(&mut asm, BUF_A, BUF_TMP, true)?;
            emit_mix_columns(&mut asm, BUF_TMP, BUF_MIX, true)?;
            emit_xor_buffers(&mut asm, BUF_MIX, BUF_B, RESULT_SLOT)?;
        }
        "aesdeclast" => {
            emit_sub_shift(&mut asm, BUF_A, BUF_TMP, true)?;
            emit_xor_buffers(&mut asm, BUF_TMP, BUF_B, RESULT_SLOT)?;
        }
        "aesimc" => {
            emit_mix_columns(&mut asm, BUF_B, RESULT_SLOT, true)?;
        }
        "aeskeygenassist" => {
            emit_aes_keygen_assist(&mut asm, BUF_B, imm)?;
        }
        "pclmulqdq" | "vpclmulqdq" => {
            emit_pclmul(&mut asm, imm)?;
        }
        _ => return Ok(None),
    }

    asm.movdqu_load_stack(dest, RESULT_SLOT)?;
    restore_gprs(&mut asm)?;
    if let Some(s) = scratch {
        asm.movdqu_load_stack(s, XMM_SAVE)?;
    }
    asm.lea_stack(4, FRAME)?;
    asm.raw(&[0x9d]); // popfq

    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: if is_aes {
            "software AES sequence".to_string()
        } else {
            "software PCLMUL sequence".to_string()
        },
        orig_len,
        bytes: None,
        trampoline: Some(Trampoline {
            dest: None,
            src1: None,
            op_bytes: Vec::new(),
            body: Some(asm.code),
            rip_target: None,
            rip_disp_offset: None,
            body_fixups: asm.fixups,
        }),
        vex_sync: None,
        vector_ext: false,
        fallback_inline: None,
    }))
}
