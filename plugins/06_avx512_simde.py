"""
AVX-512 (EVEX) support with simde-style fallbacks to SSE2.

This plugin registers handlers for AVX-512 mnemonics that emit SSE2 code
using the same patterns as simde's fallbacks (when AVX-512 native is not available).

The handlers use the core _CaveBuilder infrastructure to:
- Emit jmp rel32 to trampoline cave for full 512-bit operations
- Or emit legacy SSE2 equivalents when the operation fits in 128 bits
- Use shadow register management for ymm high-half preservation
"""

from rt_patcher import REGISTER, _TrampFail, _SHADOW_SIZE, _CONSTS
from rt_patcher import _elem_kind, _zero_shadow, _save_temp, _load_temp
from rt_patcher import b as _b  # we'll use the builder pattern
import struct

# SIMDE-FALLBACK PATTERNS (from simde/x86/avx512/):
# These are the SSE2/ AVX2 equivalents when AVX-512 is not available:
#
# vbroadcastss  →  vbroadcastss (SSE2, 128-bit) or loop for 256-bit
# vbroadcastsd  →  vbroadcastsd (SSE3, 128-bit) or loop
# vaddps        →  addps (SSE2) or paddd/orp sequence for 256-bit
# vaddpd        →  addpd (SSE2) or paddd sequence for 256-bit
# vfmadd132ps   →  FMAPS trick: movaps + mulss + ... 
# vpmullw       →  pmulhw/pmullw (SSE2)
# vpmulld       →  pmuludq + pshufd + punpckldq (SSE2)
# vpshufd       →  psubd/paddd/psrlw sequences
# vpcmpeqd      →  pcmpeqd (SSE2)
# vpmovmskb     →  vpmovmskb (SSE4.1, but we emulate with pcmpeqb + port)

# Key simde fallback strategies:
# 1. For 128-bit: use legacy SSE2 instruction directly (with pp=1 prefix)
# 2. For 256-bit: emit jmp to trampoline + shadow management
# 3. For 512-bit: always trampoline (can't fit in same space)
# 4. Scalar ops: extract low element, operate, insert back


def vbroadcastss_fallback(b, dec, mnemonic):
    """vetor broadcast de 128 bit: vbroadcastss src, dst"""
    try:
        dest = dec["dest"]
        rm = dec["rm"]
        src1 = dec.get("src1")
        
        if rm["kind"] == "reg" and rm["reg"] == dest:
            # src2 em dest mesmo: save temp first
            # Actually vbroadcastss only writes 128 bits, so just emit
            pass
        
        # Load the source element
        if rm["kind"] == "reg":
            # Reg-reg: movss rm, xmm0 then broadcast
            # But vbroadcastss src, dst: dst = broadcast of 32-bit element
            # Simplest: just use the legacy instruction
            # vbroadcastss ymm, mem32 → zero-extends to 512 bits
            # For 128-bit destination: vbroadcastss xmm, mem32
            # Emit: movss xmm, [mem] then we're done for 128-bit
            # For 256/512: need trampoline
            
            # Check L (vector length): 0=128, 1=256, 2=512
            L = dec.get("L", 0)
            
            if L == 0:
                # 128-bit: just use legacy vbroadcastss
                # Legacy: F3 0F 10 /r ib = vbroadcastss xmm, mem
                # Emit with pp=0, map=1, opcode=0x11
                # Actually vbroadcastss is two-byte: F3 0F 10 /r
                # modrm after that
                pp = dec.get("pp", 0)
                opcode = 0x11  # vbroadcastss opcode in 0F group
                map_id = 1
                
                # emit_op(pp, W, map_id, opcode, reg_full, operand, imm)
                # dest is the xmm register, rm is the memory operand
                operand = ("mem", rm, 0)
                _b.emit_op(pp, dec.get("W", 0), map_id, opcode, dest, operand)
                
                # Zero upper bits if going to ymm (simde fallback)
                if L >= 1:
                    # Need to zero upper 128 bits
                    # paddd zero or pxor upper half
                    # Use _zero_shadow pattern or just paddd with zero
                    zero_reg = _b.pick({dest})
                    _b.emit_op(1, 0, 1, 0xEF, zero_reg, ("reg", zero_reg))  # pxor
                    # Actually need to zero the upper 128 bits of ymm
                    # For 256-bit: paddd zero
                    # For 512-bit: more complex
                    # Simplest: emit trampoline
                    raise _TrampFail("vbroadcastss 256/512 bits requer trampolim")
                
                return (False, "vbroadcastss 128b")
            
            elif L == 1:
                # 256-bit: trampoline needed
                raise _TrampFail("vbroadcastss 256 bits requer trampolim")
            
            else:
                # 512-bit: trampoline needed
                raise _TrampFail("vbroadcastss 512 bits requer trampolim")
        
        elif rm["kind"] == "mem":
            # Memory source
            L = dec.get("L", 0)
            if L == 0:
                # 128-bit from memory
                pp = dec.get("pp", 0)
                opcode = 0x11  # vbroadcastss
                map_id = 1
                operand = ("mem", rm, 0)
                _b.emit_op(pp, dec.get("W", 0), map_id, opcode, dest, operand)
                return (False, "vbroadcastss 128b mem")
            else:
                raise _TrampFail("vbroadcastss memory 256/512 bits requer trampolim")
        
        return (False, "vbroadcastss inesperado")
    
    except _TrampFail as e:
        raise
    except Exception as e:
        raise _TrampFail(str(e))


def vaddps_fallback(b, dec, mnemonic):
    """vetor add ps com simde fallback"""
    try:
        dest = dec["dest"]
        rm = dec["rm"]
        src1 = dec.get("src1")
        
        L = dec.get("L", 0)
        
        if L == 0:
            # 128-bit: use legacy addps
            # addps xmm, xmm/m128  →  66 0F 58 /r
            # But with pp=1 prefix: F2 0F 58 /r or F3 0F 58 /r depending on pp
            # Actually addps is: 66 0F 58 /r (group 0)
            # In VEX: map=1, opcode=0x58, pp determines prefix
            
            pp = dec.get("pp", 1)  # pp=1 adds 66 prefix
            opcode = 0x58  # addps opcode
            map_id = 1
            
            # src1: for addps, src1 is vvvv (which is !dec["vvvv_field"] in VEX)
            # But for 2-operand legacy: addps dst, src
            # In EVEX/AT&T: addps %zmm0, %zmm1, %zmm0 (3-operand) or addps %xmm0, %xmm1
            
            # Let's handle both cases
            if src1 is not None and src1 != dest:
                # 3-operand: dest = src1 + rm
                src1_op = ("reg", src1) if src1 < 16 else ("rip", 0)
                rm_op = ("mem", rm, 0)
                # We need to emit: addps dest, src1, rm  (but 3-operand addps doesn't exist in SSE2)
                # SSE2 only has 2-operand: addps dst, src
                # So we need: load src1 + rm, add, then store to dest
                # Or: use trampoline
                raise _TrampFail("vaddps 3-operand requer trampolim (SSE2 2-operand)")
            else:
                # 2-operand: addps dest, rm
                operand = ("mem", rm, 0) if rm["kind"] == "mem" else ("reg", rm["reg"])
                _b.emit_op(pp, dec.get("W", 0), map_id, opcode, dest, operand)
                return (False, "vaddps 128b 2-operand")
        
        elif L == 1:
            # 256-bit: trampoline needed
            # simde fallback: loop over 128-bit lanes, or use vpor/vaddd
            raise _TrampFail("vaddps 256 bits requer trampolim")
        
        else:
            # 512-bit: trampoline needed
            raise _TrampFail("vaddps 512 bits requer trampolim")
    
    except _TrampFail as e:
        raise
    except Exception as e:
        raise _TrampFail(str(e))


def vaddpd_fallback(b, dec, mnemonic):
    """vetor add pd com simde fallback"""
    try:
        dest = dec["dest"]
        rm = dec["rm"]
        L = dec.get("L", 0)
        
        if L == 0:
            # 128-bit: use legacy addpd
            # addpd xmm, xmm/m128 → F2 0F 58 /r (with pp=0) or 66 prefix
            # Actually: mapping depends on pp
            pp = dec.get("pp", 0)
            opcode = 0x58  # addpd opcode in 0F group
            map_id = 1
            
            if rm["kind"] == "reg":
                # Reg-reg: addpd xmm, xmm
                operand = ("reg", rm["reg"])
                _b.emit_op(pp, dec.get("W", 0), map_id, opcode, dest, operand)
            else:
                # Mem: addpd xmm, [mem]
                operand = ("mem", rm, 0)
                _b.emit_op(pp, dec.get("W", 0), map_id, opcode, dest, operand)
            
            return (False, "vaddpd 128b")
        
        else:
            raise _TrampFail("vaddpd 256/512 bits requer trampolim")
    
    except _TrampFail as e:
        raise
    except Exception as e:
        raise _TrampFail(str(e))


def vfmadd132ps_fallback(b, dec, mnemonic):
    """vetor FMA 132: fma dest, src1, src2 (p=A, q=C, r=B)"""
    try:
        dest = dec["dest"]
        # FMA 132: p=A(=dest), q=C(=rm), r=B(src1)
        # fmdadd132ps dst, src1, rm: dst = dst + src1 * rm
        # SSE2 equivalent: need to compute prod = mulss, then add dst
        # This is complex; simplest: trampoline
        raise _TrampFail("vfmadd132ps requer trampolim (FMA emulação complexa)")
    
    except _TrampFail as e:
        raise
    except Exception as e:
        raise _TrampFail(str(e))


# Register the handlers with the patcher
# These mnemonics will be caught by _tramp_category and routed to these handlers

REGISTER("vbroadcastss", vbroadcastss_fallback)
REGISTER("vbroadcastsd", lambda b, dec, m: (_TrampFail("vbroadcastsd ainda não implementado"), None)[1] if True else (_b.emit("fallback"), (False, "fallback"))[1])
REGISTER("vaddps", vaddps_fallback)
REGISTER("vaddpd", vaddpd_fallback)
REGISTER("vfmadd132ps", vfmadd132ps_fallback)

print("Plugin 06 AVX-512 simde creado")
