//! Fast fallback translations for lane insert/extract SSE4.1 instructions.
use crate::elf::ElfInfo;
use crate::scan::InsnRef;
use crate::translate::{BodyFixup, RipTarget, Trampoline, Translation};
use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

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
        _ => return Err("segmento inválido".into()),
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
        Some(gpr_num(br).ok_or("base inválida")?)
    };
    let ir = i.memory_index();
    let index = if ir == Register::None {
        None
    } else {
        Some(gpr_num(ir).ok_or("índice inválido")?)
    };
    let scale = i.memory_index_scale() as u8;
    if !matches!(scale, 1 | 2 | 4 | 8) {
        return Err("escala inválida".into());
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
fn mem_plus(mut m: Mem, d: i64) -> Mem {
    if let Some(t) = m.rip {
        m.rip = Some(t.wrapping_add(d as u64));
    } else {
        m.disp = m.disp.wrapping_add(d);
    }
    m
}
fn stack(off: i64) -> Rm {
    Rm::Mem(Mem {
        base: Some(4),
        index: None,
        scale: 1,
        disp: off,
        rip: None,
        seg: None,
    })
}

struct Enc {
    code: Vec<u8>,
    fixups: Vec<BodyFixup>,
}
impl Enc {
    fn raw(&mut self, b: &[u8]) {
        self.code.extend_from_slice(b);
    }
    fn emit(
        &mut self,
        prefixes: &[u8],
        w: bool,
        force_rex: bool,
        opcode: &[u8],
        reg: u8,
        rm: Rm,
        imm: &[u8],
        rsp_delta: i64,
    ) {
        let (rx, rb) = match rm {
            Rm::Reg(r) => (0, (r >> 3) & 1),
            Rm::Mem(m) => {
                if m.rip.is_some() {
                    (0, 0)
                } else {
                    (
                        m.index.map(|x| (x >> 3) & 1).unwrap_or(0),
                        m.base.map(|x| (x >> 3) & 1).unwrap_or(0),
                    )
                }
            }
        };
        let rex = 0x40 | (u8::from(w) << 3) | (((reg >> 3) & 1) << 2) | (rx << 1) | rb;
        if let Rm::Mem(m) = rm {
            if let Some(s) = m.seg {
                self.raw(&[s]);
            }
        }
        self.raw(prefixes);
        if rex != 0x40 || force_rex {
            self.raw(&[rex]);
        }
        self.raw(opcode);
        let mut pending = None;
        match rm {
            Rm::Reg(r) => self.raw(&[0xc0 | ((reg & 7) << 3) | (r & 7)]),
            Rm::Mem(mut m) => {
                if let Some(t) = m.rip {
                    self.raw(&[((reg & 7) << 3) | 5]);
                    let pos = self.code.len();
                    self.raw(&[0; 4]);
                    pending = Some((pos, RipTarget::Absolute(t)));
                } else {
                    if m.base == Some(4) {
                        m.disp = m.disp.wrapping_add(rsp_delta);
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
                            let lo = b & 7;
                            let sib = lo == 4;
                            let modb = if disp == 0 && lo != 5 {
                                0
                            } else if (-128..=127).contains(&disp) {
                                1
                            } else {
                                2
                            };
                            self.raw(&[(modb << 6) | ((reg & 7) << 3) | lo]);
                            if sib {
                                self.raw(&[0x24]);
                            }
                            if modb == 1 {
                                self.raw(&[disp as i8 as u8]);
                            } else if modb == 2 {
                                self.raw(&(disp as u32).to_le_bytes());
                            }
                        }
                        (bo, Some(idx)) => {
                            let b = bo.unwrap_or(5);
                            let lb = b & 7;
                            let li = idx & 7;
                            let sb = match m.scale {
                                1 => 0,
                                2 => 1,
                                4 => 2,
                                _ => 3,
                            };
                            let nb = bo.is_none();
                            let modb = if nb {
                                0
                            } else if disp == 0 && lb != 5 {
                                0
                            } else if (-128..=127).contains(&disp) {
                                1
                            } else {
                                2
                            };
                            self.raw(&[
                                (modb << 6) | ((reg & 7) << 3) | 4,
                                (sb << 6) | (li << 3) | lb,
                            ]);
                            if nb {
                                self.raw(&(disp as u32).to_le_bytes());
                            } else if modb == 1 {
                                self.raw(&[disp as i8 as u8]);
                            } else if modb == 2 {
                                self.raw(&(disp as u32).to_le_bytes());
                            }
                        }
                    }
                }
            }
        }
        self.raw(imm);
        if let Some((d, t)) = pending {
            self.fixups.push(BodyFixup {
                disp_offset: d,
                next_ip_offset: self.code.len(),
                target: t,
            });
        }
    }
}

fn frame(enc: &mut Enc, n: i32) {
    // lea rsp, [rsp - n]
    enc.raw(&[0x48, 0x8d, 0xa4, 0x24]);
    enc.raw(&(-(n as i64) as u32).to_le_bytes());
}
fn unframe(enc: &mut Enc, n: i32) {
    enc.raw(&[0x48, 0x8d, 0xa4, 0x24]);
    enc.raw(&(n as i64 as u32).to_le_bytes());
}
fn save_gpr(enc: &mut Enc, r: u8, off: i64, load: bool) {
    enc.emit(
        &[],
        true,
        false,
        &[if load { 0x8b } else { 0x89 }],
        r,
        stack(off),
        &[],
        0,
    );
}
fn xmm_stack(enc: &mut Enc, r: u8, off: i64, load: bool) {
    enc.emit(
        &[0xf3],
        false,
        false,
        &[0x0f, if load { 0x6f } else { 0x7f }],
        r,
        stack(off),
        &[],
        0,
    );
}
fn pick_temp(avoid: &[u8]) -> u8 {
    (0u8..8).find(|r| !avoid.contains(r)).unwrap_or(0)
}

fn translate_pinsr(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    let (sz, lane_mask) = match insn.mnemonic {
        "pinsrb" => (1usize, 0x0f),
        "pinsrw" => (2, 0x07),
        "pinsrd" => (4, 0x03),
        "pinsrq" => (8, 0x01),
        _ => return Ok(None),
    };
    let dest = xmm_num(i.op0_register()).ok_or("destino XMM inválido")?;
    let lane = (i.immediate8() as usize) & lane_mask;
    let mut enc = Enc {
        code: Vec::new(),
        fixups: Vec::new(),
    };
    frame(&mut enc, 64);
    // salva o XMM destino em [rsp+16]
    xmm_stack(&mut enc, dest, 16, false);
    let mut temp = None;
    match i.op1_kind() {
        OpKind::Register => {
            let src = gpr_num(i.op1_register()).ok_or("fonte GPR inválida")?;
            let off = 16 + (lane * sz) as i64;
            match sz {
                1 => enc.emit(&[], false, true, &[0x88], src, stack(off), &[], 0),
                2 => enc.emit(&[0x66], false, false, &[0x89], src, stack(off), &[], 0),
                4 => enc.emit(&[], false, false, &[0x89], src, stack(off), &[], 0),
                _ => enc.emit(&[], true, false, &[0x89], src, stack(off), &[], 0),
            }
        }
        OpKind::Memory => {
            let m = mem_of(i)?;
            let mut avoid = Vec::new();
            if let Some(b) = m.base {
                avoid.push(b);
            }
            if let Some(x) = m.index {
                avoid.push(x);
            }
            let t = pick_temp(&avoid);
            temp = Some(t);
            save_gpr(&mut enc, t, 0, false);
            if sz == 1 {
                enc.emit(
                    &[],
                    false,
                    false,
                    &[0x0f, 0xb6],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else if sz == 2 {
                enc.emit(
                    &[],
                    false,
                    false,
                    &[0x0f, 0xb7],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else if sz == 4 {
                enc.emit(
                    &[],
                    false,
                    false,
                    &[0x8b],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else {
                enc.emit(
                    &[],
                    true,
                    false,
                    &[0x8b],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            }
            let off = 16 + (lane * sz) as i64;
            match sz {
                1 => enc.emit(&[], false, true, &[0x88], t, stack(off), &[], 0),
                2 => enc.emit(&[0x66], false, false, &[0x89], t, stack(off), &[], 0),
                4 => enc.emit(&[], false, false, &[0x89], t, stack(off), &[], 0),
                _ => enc.emit(&[], true, false, &[0x89], t, stack(off), &[], 0),
            }
        }
        _ => return Ok(None),
    }
    xmm_stack(&mut enc, dest, 16, true);
    if let Some(t) = temp {
        save_gpr(&mut enc, t, 0, true);
    }
    unframe(&mut enc, 64);
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 lane insert".into(),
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
    }))
}

fn translate_pextr(
    data: &[u8],
    offset: usize,
    insn: &InsnRef<'_>,
    i: &Instruction,
) -> Result<Option<Translation>, String> {
    let (sz, lane_mask) = match insn.mnemonic {
        "pextrb" => (1usize, 0x0f),
        "pextrw" => (2, 0x07),
        "pextrd" | "extractps" => (4, 0x03),
        "pextrq" => (8, 0x01),
        _ => return Ok(None),
    };
    let src = xmm_num(i.op1_register()).ok_or("fonte XMM inválida")?;
    let lane = (i.immediate8() as usize) & lane_mask;
    let off = 16 + (lane * sz) as i64;
    let mut enc = Enc {
        code: Vec::new(),
        fixups: Vec::new(),
    };
    frame(&mut enc, 64);
    xmm_stack(&mut enc, src, 16, false);
    match i.op0_kind() {
        OpKind::Register => {
            let d = gpr_num(i.op0_register()).ok_or("destino GPR inválido")?;
            if sz == 1 {
                enc.emit(&[], false, false, &[0x0f, 0xb6], d, stack(off), &[], 0);
            } else if sz == 2 {
                enc.emit(&[], false, false, &[0x0f, 0xb7], d, stack(off), &[], 0);
            } else if sz == 4 {
                enc.emit(&[], false, false, &[0x8b], d, stack(off), &[], 0);
            } else {
                enc.emit(&[], true, false, &[0x8b], d, stack(off), &[], 0);
            }
        }
        OpKind::Memory => {
            let m = mem_of(i)?;
            let mut avoid = Vec::new();
            if let Some(b) = m.base {
                avoid.push(b);
            }
            if let Some(x) = m.index {
                avoid.push(x);
            }
            let t = pick_temp(&avoid);
            save_gpr(&mut enc, t, 0, false);
            if sz == 1 {
                enc.emit(&[], false, false, &[0x0f, 0xb6], t, stack(off), &[], 0);
                enc.emit(
                    &[],
                    false,
                    true,
                    &[0x88],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else if sz == 2 {
                enc.emit(&[], false, false, &[0x0f, 0xb7], t, stack(off), &[], 0);
                enc.emit(
                    &[0x66],
                    false,
                    false,
                    &[0x89],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else if sz == 4 {
                enc.emit(&[], false, false, &[0x8b], t, stack(off), &[], 0);
                enc.emit(
                    &[],
                    false,
                    false,
                    &[0x89],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            } else {
                enc.emit(&[], true, false, &[0x8b], t, stack(off), &[], 0);
                enc.emit(
                    &[],
                    true,
                    false,
                    &[0x89],
                    t,
                    Rm::Mem(mem_plus(m, 64)),
                    &[],
                    0,
                );
            }
            save_gpr(&mut enc, t, 0, true);
        }
        _ => return Ok(None),
    }
    unframe(&mut enc, 64);
    let _ = data;
    Ok(Some(Translation {
        offset,
        addr: insn.addr,
        mnemonic: insn.mnemonic.to_string(),
        legacy_mnemonic: "SSE2 lane extract".into(),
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
    }))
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
            | "pextrw"
            | "pextrd"
            | "pextrq"
            | "extractps"
    ) {
        return Ok(None);
    }
    let Some(offset) = elf.vaddr_to_offset(insn.addr) else {
        return Ok(None);
    };
    let Some(bytes) = data.get(offset..offset.saturating_add(insn.len)) else {
        return Ok(None);
    };
    let mut dec = Decoder::with_ip(64, bytes, insn.addr, DecoderOptions::NONE);
    let i = dec.decode();
    if i.code() == iced_x86::Code::INVALID || i.len() != insn.len {
        return Ok(None);
    }
    if insn.mnemonic.starts_with("pinsr") {
        translate_pinsr(data, offset, insn, &i)
    } else {
        translate_pextr(data, offset, insn, &i)
    }
}
