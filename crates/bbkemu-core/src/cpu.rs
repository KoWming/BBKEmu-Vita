//! Hand-written NMOS 6502 interpreter.
//!
//! This replaces `mos6502` 0.10.1 (`Nmos6502` variant) and matches it exactly
//! (the crate is still the reference in the parity tests). Matched behaviour:
//! decode table (illegal opcodes included), cycle counts, flags, decimal mode,
//! the stack, and the exact order of bus reads and writes.
//!
//! It is built for in-order ARM cores. There is one `match` on the opcode,
//! each arm returns its base cycle count, and registers and flags are plain
//! integers. The arms are generated from a transcribed opcode table, so
//! reproduce any edit to them exactly.

use crate::memory::Memory;

pub const FLAG_C: u8 = 0x01;
pub const FLAG_Z: u8 = 0x02;
pub const FLAG_I: u8 = 0x04;
pub const FLAG_D: u8 = 0x08;
pub const FLAG_V: u8 = 0x40;
pub const FLAG_N: u8 = 0x80;

/// Memory as seen by the CPU.
///
/// `stack_read`/`stack_write` are only ever called for page 1 (`0x0100 | sp`);
/// `zp_read`/`zp_write`/`zp_read16` are only ever called for page 0 (`0x00..=0xFF`).
/// An implementation may short-cut them only if indistinguishable from `bus_read`/`bus_write`.
pub trait CpuBus {
    fn bus_read(&mut self, addr: u16) -> u8;
    fn bus_write(&mut self, addr: u16, val: u8);
    #[inline(always)]
    fn bus_read16_fetch(&mut self, pc: u16) -> u16 {
        let lo = self.bus_read(pc);
        let hi = self.bus_read(pc.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }
    #[inline(always)]
    fn zp_read(&mut self, addr: u8) -> u8 {
        self.bus_read(addr as u16)
    }
    #[inline(always)]
    fn zp_write(&mut self, addr: u8, val: u8) {
        self.bus_write(addr as u16, val)
    }
    #[inline(always)]
    fn zp_read16(&mut self, addr: u8) -> u16 {
        let lo = self.zp_read(addr);
        let hi = self.zp_read(addr.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }
    #[inline(always)]
    fn stack_read(&mut self, sp: u8) -> u8 {
        self.bus_read(0x0100 | sp as u16)
    }
    #[inline(always)]
    fn stack_write(&mut self, sp: u8, val: u8) {
        self.bus_write(0x0100 | sp as u16, val)
    }
    /// Hook called by `CLI`, `PLP`, and `RTI` after updating `P` so a fast
    /// execution batch can break immediately if a masked IRQ becomes unmasked.
    #[inline(always)]
    fn on_flags_loaded(&mut self, _p: u8) {}
}

impl CpuBus for Memory {
    #[inline(always)]
    fn bus_read(&mut self, addr: u16) -> u8 {
        self.get_byte(addr)
    }
    #[inline(always)]
    fn bus_write(&mut self, addr: u16, val: u8) {
        self.write(addr, val)
    }
    #[inline(always)]
    fn bus_read16_fetch(&mut self, pc: u16) -> u16 {
        self.fetch16_fast(pc)
    }
    #[inline(always)]
    fn zp_read(&mut self, addr: u8) -> u8 {
        Memory::zp_read(self, addr)
    }
    #[inline(always)]
    fn zp_write(&mut self, addr: u8, val: u8) {
        Memory::zp_write(self, addr, val)
    }
    #[inline(always)]
    fn zp_read16(&mut self, addr: u8) -> u16 {
        Memory::zp_read16(self, addr)
    }
    // Page 1 is plain RAM for both reads and writes in `Memory::read`/`write`
    // (no register, ROM overlay, picture view or write filter lives there).
    #[inline(always)]
    fn stack_read(&mut self, sp: u8) -> u8 {
        self.stack_read_fast(sp)
    }
    #[inline(always)]
    fn stack_write(&mut self, sp: u8, val: u8) {
        self.stack_write_fast(sp, val);
    }
    #[inline(always)]
    fn on_flags_loaded(&mut self, p: u8) {
        if self.irq_masked_pending && (p & FLAG_I) == 0 {
            self.batch_break = true;
        }
    }
}

/// Reason why [`Cpu::run_fast_batch`] returned to [`crate::Emulator::run_frame`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchStop {
    /// Reached or exceeded the cycle budget for this chunk.
    Budget,
    /// Next instruction is `BRK` (0x00); `pc` has not been advanced.
    Brk,
    /// Reached `graphics_compat::CALL_GATE` (0xD2F6); hand off to `step()`.
    CallGate,
    /// PC is on a non-direct page (page 0 / CFI / picture_read) or within the
    /// last two bytes of a 256-byte page (`0xFE..=0xFF`); hand off one
    /// instruction to `step()`.
    SlowPage,
    /// Guest wrote `SYSCON` halt bit, modified `IER`/`TIER`, or unmasked a
    /// pending IRQ via `CLI`/`PLP`/`RTI`; re-check IRQ/halt immediately.
    Break,
    /// Undecoded illegal opcode returned 0 cycles; `pc` was restored.
    InvalidOp,
}

/// Architectural 6502 register file kept separate from the bus so LLVM sees
/// `&mut Regs` and `&mut Memory` as `noalias` and keeps all 6 registers in
/// hardware registers across out-of-line memory calls.
#[derive(Clone, Copy)]
struct Regs {
    pc: u16,
    a: u8,
    x: u8,
    y: u8,
    sp: u8,
    p: u8,
}

/// Strategy for fetching 1- and 2-byte instruction operands.
trait OpFetch<M: CpuBus> {
    fn fetch8(&self, pc: &mut u16, mem: &mut M) -> u8;
    fn fetch16(&self, pc: &mut u16, mem: &mut M) -> u16;
}

/// Generic bus-backed operand fetch (used by `step` / `step_with_opcode`).
struct BusFetch;

impl<M: CpuBus> OpFetch<M> for BusFetch {
    #[inline(always)]
    fn fetch8(&self, pc: &mut u16, mem: &mut M) -> u8 {
        let v = mem.bus_read(*pc);
        *pc = pc.wrapping_add(1);
        v
    }
    #[inline(always)]
    fn fetch16(&self, pc: &mut u16, mem: &mut M) -> u16 {
        let v = mem.bus_read16_fetch(*pc);
        *pc = pc.wrapping_add(2);
        v
    }
}

/// Direct-page operand fetch used by [`Cpu::run_fast_batch`].
///
/// `op_ptr` points to the opcode byte inside a verified 256-byte direct page
/// with offset `<= 0xFD`, so bytes `+1` and `+2` lie inside the same page and
/// can be read with a single load and zero bus calls.
struct DirectFetch {
    op_ptr: *const u8,
}

impl OpFetch<Memory> for DirectFetch {
    #[inline(always)]
    fn fetch8(&self, pc: &mut u16, _mem: &mut Memory) -> u8 {
        *pc = pc.wrapping_add(1);
        // SAFETY: caller verified `op_ptr` sits at offset <= 0xFD in a live 256B page.
        unsafe { *self.op_ptr.add(1) }
    }
    #[inline(always)]
    fn fetch16(&self, pc: &mut u16, _mem: &mut Memory) -> u16 {
        *pc = pc.wrapping_add(2);
        // SAFETY: caller verified `op_ptr` sits at offset <= 0xFD in a live 256B page.
        unsafe { u16::from_le_bytes([*self.op_ptr.add(1), *self.op_ptr.add(2)]) }
    }
}

#[cold]
#[inline(never)]
fn adc_decimal_val(a: u8, v: u8, p: u8) -> (u8, u8) {
    // Nmos6502::adc_decimal, transcribed. Taken by value so `Regs` never has
    // its address taken on the stack inside `run_fast_batch`.
    let c = p & FLAG_C;
    let t = a.wrapping_add(v).wrapping_add(c);
    let mut lo = (a & 0x0f).wrapping_add(v & 0x0f).wrapping_add(c);
    let mut hi = (a >> 4).wrapping_add(v >> 4);
    let mut carry_to_high = false;
    if lo > 9 {
        lo = lo.wrapping_sub(10);
        carry_to_high = true;
    }
    hi = hi.wrapping_add(carry_to_high as u8);
    let (hi, carry) = if hi > 9 { (hi.wrapping_sub(10), true) } else { (hi, false) };
    let r = (hi << 4) | (lo & 0x0f);
    let ov = (!(a ^ v) & (a ^ t)) & 0x80 != 0;
    let new_p = (p & !(FLAG_N | FLAG_V | FLAG_Z | FLAG_C))
        | (r & FLAG_N)
        | (((r == 0) as u8) << 1)
        | ((ov as u8) << 6)
        | carry as u8;
    (r, new_p)
}

#[cold]
#[inline(never)]
fn sbc_decimal_val(a: u8, v: u8, borrow_in: u8, ov: bool, p: u8) -> (u8, u8) {
    // Nmos6502::sbc_decimal, transcribed. V comes from the binary result.
    let mut lo = (a & 0x0f).wrapping_sub(v & 0x0f).wrapping_sub(borrow_in);
    let mut hi = (a >> 4).wrapping_sub(v >> 4);
    let mut borrow = false;
    if lo & 0x10 != 0 {
        lo = lo.wrapping_add(10) & 0x0f;
        borrow = true;
    }
    hi = hi.wrapping_sub(borrow as u8);
    if hi & 0x10 != 0 {
        hi = hi.wrapping_add(10) & 0x0f;
        borrow = true;
    } else {
        borrow = false;
    }
    let r = (hi << 4) | lo;
    let new_p = (p & !(FLAG_N | FLAG_V | FLAG_Z | FLAG_C))
        | (r & FLAG_N)
        | (((r == 0) as u8) << 1)
        | ((ov as u8) << 6)
        | (!borrow) as u8;
    (r, new_p)
}

/// NMOS 6502 core over a bus `M`.
pub struct Cpu<M = Memory> {
    regs: Regs,
    cycles: u64,
    mem: M,
}

/// The emulator's CPU: the core over the BBK memory bus.
pub type CpuWrapper = Cpu<Memory>;

impl<M: CpuBus> Cpu<M> {
    /// Power-on state, as `mos6502::registers::Registers::new()`:
    /// A=X=Y=SP=PC=0, P=0x24, cycles 0.
    pub fn new(memory: M) -> Self {
        Self {
            regs: Regs { pc: 0, a: 0, x: 0, y: 0, sp: 0, p: 0x24 },
            cycles: 0,
            mem: memory,
        }
    }

    /// Restore the power-on registers and clear the cycle counter.
    pub fn power_on(&mut self) {
        self.regs = Regs { pc: 0, a: 0, x: 0, y: 0, sp: 0, p: 0x24 };
        self.cycles = 0;
    }

    pub fn pc(&self) -> u16 { self.regs.pc }
    pub fn set_pc(&mut self, addr: u16) { self.regs.pc = addr; }
    pub fn sp(&self) -> u8 { self.regs.sp }
    pub fn set_sp(&mut self, val: u8) { self.regs.sp = val; }
    pub fn a(&self) -> u8 { self.regs.a }
    pub fn set_a(&mut self, val: u8) { self.regs.a = val; }
    pub fn x(&self) -> u8 { self.regs.x }
    pub fn set_x(&mut self, val: u8) { self.regs.x = val; }
    pub fn y(&self) -> u8 { self.regs.y }
    pub fn set_y(&mut self, val: u8) { self.regs.y = val; }
    /// Processor status. All eight bits are stored, as mos6502 did.
    pub fn status(&self) -> u8 { self.regs.p }
    pub fn set_status(&mut self, bits: u8) { self.regs.p = bits; }
    pub fn cycles(&self) -> u64 { self.cycles }
    pub fn set_cycles(&mut self, cycles: u64) { self.cycles = cycles; }
    pub fn memory(&self) -> &M { &self.mem }
    pub fn memory_mut(&mut self) -> &mut M { &mut self.mem }

    /// mos6502 `reset()`: SP -= 3 with no stack access, set I, and load PC
    /// from $FFFC/$FFFD. A, X, Y and the cycle count are left unchanged.
    pub fn reset(&mut self) {
        self.regs.sp = self.regs.sp.wrapping_sub(3);
        self.regs.p |= FLAG_I;
        let lo = self.mem.bus_read(0xFFFC);
        let hi = self.mem.bus_read(0xFFFD);
        self.regs.pc = u16::from_le_bytes([lo, hi]);
    }

    /// Execute one instruction and return the cycles it took.
    ///
    /// The six opcodes mos6502 cannot decode (0x93 0x9B 0x9C 0x9E 0x9F 0xAB)
    /// leave the CPU untouched apart from the opcode fetch and return 0.
    #[inline]
    pub fn step(&mut self) -> u32 {
        let op = self.mem.bus_read(self.regs.pc);
        self.step_with_opcode(op)
    }

    /// `step()` with the opcode fetch already done by the caller.
    ///
    /// `op` must be what `bus_read(pc)` would return, and skipping that read
    /// must have no visible effect.
    #[inline(never)]
    pub fn step_with_opcode(&mut self, op: u8) -> u32 {
        let c = self.regs.exec(&mut self.mem, &BusFetch, op);
        self.cycles = self.cycles.wrapping_add(c as u64);
        c
    }
}

impl Regs {
    #[inline(always)]
    fn push<M: CpuBus>(&mut self, mem: &mut M, val: u8) {
        mem.stack_write(self.sp, val);
        self.sp = self.sp.wrapping_sub(1);
    }

    #[inline(always)]
    fn pull<M: CpuBus>(&mut self, mem: &mut M) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        mem.stack_read(self.sp)
    }

    // ---- addressing (reads happen in mos6502's order: operands, then pointer) ----

    #[inline(always)]
    fn zp<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F) -> u8 {
        f.fetch8(&mut self.pc, mem)
    }

    #[inline(always)]
    fn zpx<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F) -> u8 {
        f.fetch8(&mut self.pc, mem).wrapping_add(self.x)
    }

    #[inline(always)]
    fn zpy<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F) -> u8 {
        f.fetch8(&mut self.pc, mem).wrapping_add(self.y)
    }

    #[inline(always)]
    fn absx<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F, ex: &mut u32) -> u16 {
        let base = f.fetch16(&mut self.pc, mem);
        let addr = base.wrapping_add(self.x as u16);
        *ex += ((base ^ addr) > 0xFF) as u32;
        addr
    }

    #[inline(always)]
    fn absy<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F, ex: &mut u32) -> u16 {
        let base = f.fetch16(&mut self.pc, mem);
        let addr = base.wrapping_add(self.y as u16);
        *ex += ((base ^ addr) > 0xFF) as u32;
        addr
    }

    #[inline(always)]
    fn izx<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F) -> u16 {
        let ptr = f.fetch8(&mut self.pc, mem).wrapping_add(self.x);
        mem.zp_read16(ptr)
    }

    #[inline(always)]
    fn izy<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F, ex: &mut u32) -> u16 {
        let ptr = f.fetch8(&mut self.pc, mem);
        let base = mem.zp_read16(ptr);
        let addr = base.wrapping_add(self.y as u16);
        *ex += ((base ^ addr) > 0xFF) as u32;
        addr
    }

    #[inline(always)]
    fn branch<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F, taken: bool, ex: &mut u32) {
        let off = f.fetch8(&mut self.pc, mem);
        if taken {
            let target = self.pc.wrapping_add(off as i8 as u16);
            *ex += 1 + ((self.pc ^ target) > 0xFF) as u32;
            self.pc = target;
        }
    }

    // ---- ALU ----

    #[inline(always)]
    fn nz(&mut self, v: u8) {
        self.p = (self.p & !(FLAG_N | FLAG_Z)) | (v & FLAG_N) | (((v == 0) as u8) << 1);
    }

    #[inline(always)]
    fn set_c(&mut self, c: bool) {
        self.p = (self.p & !FLAG_C) | c as u8;
    }

    #[inline(always)]
    fn set_v(&mut self, v: bool) {
        self.p = (self.p & !FLAG_V) | ((v as u8) << 6);
    }

    #[inline(always)]
    fn lda(&mut self, v: u8) { self.a = v; self.nz(v); }
    #[inline(always)]
    fn ldx(&mut self, v: u8) { self.x = v; self.nz(v); }
    #[inline(always)]
    fn ldy(&mut self, v: u8) { self.y = v; self.nz(v); }
    #[inline(always)]
    fn ora(&mut self, v: u8) { self.a |= v; self.nz(self.a); }
    #[inline(always)]
    fn and(&mut self, v: u8) { self.a &= v; self.nz(self.a); }
    #[inline(always)]
    fn eor(&mut self, v: u8) { self.a ^= v; self.nz(self.a); }

    #[inline(always)]
    fn compare(&mut self, r: u8, v: u8) {
        self.set_c(r >= v);
        self.nz(r.wrapping_sub(v));
    }
    #[inline(always)]
    fn cmp(&mut self, v: u8) { self.compare(self.a, v); }
    #[inline(always)]
    fn cpx(&mut self, v: u8) { self.compare(self.x, v); }
    #[inline(always)]
    fn cpy(&mut self, v: u8) { self.compare(self.y, v); }

    #[inline(always)]
    fn bit(&mut self, v: u8) {
        let z = ((self.a & v) == 0) as u8;
        self.p = (self.p & !(FLAG_N | FLAG_V | FLAG_Z)) | (v & (FLAG_N | FLAG_V)) | (z << 1);
    }

    /// Set C, V, N, Z exactly as mos6502 `add_with_carry`/`subtract_with_carry`.
    #[inline(always)]
    fn arith_flags(&mut self, result: u8, c: bool, v: bool) {
        self.a = result;
        self.p = (self.p & !(FLAG_N | FLAG_V | FLAG_Z | FLAG_C))
            | (result & FLAG_N)
            | (((result == 0) as u8) << 1)
            | ((v as u8) << 6)
            | c as u8;
    }

    #[inline(always)]
    fn adc(&mut self, v: u8) {
        let a = self.a;
        let c = self.p & FLAG_C;
        if self.p & FLAG_D == 0 {
            let sum = a as u16 + v as u16 + c as u16;
            let r = sum as u8;
            self.arith_flags(r, sum > 0xFF, (!(a ^ v) & (a ^ r)) & 0x80 != 0);
        } else {
            let (r, new_p) = adc_decimal_val(a, v, self.p);
            self.a = r;
            self.p = new_p;
        }
    }

    #[inline(always)]
    fn sbc(&mut self, v: u8) {
        let a = self.a;
        let borrow_in = 1 - (self.p & FLAG_C);
        let t = a.wrapping_sub(v).wrapping_sub(borrow_in);
        let c = (a as u16) >= v as u16 + borrow_in as u16;
        let ov = (a ^ v) & (a ^ t) & 0x80 != 0;
        if self.p & FLAG_D == 0 {
            self.arith_flags(t, c, ov);
        } else {
            let (r, new_p) = sbc_decimal_val(a, v, borrow_in, ov, self.p);
            self.a = r;
            self.p = new_p;
        }
    }

    #[inline(always)]
    fn asl(&mut self, v: u8) -> u8 {
        let r = v << 1;
        self.set_c(v & 0x80 != 0);
        self.nz(r);
        r
    }
    #[inline(always)]
    fn lsr(&mut self, v: u8) -> u8 {
        let r = v >> 1;
        self.set_c(v & 1 != 0);
        self.nz(r);
        r
    }
    #[inline(always)]
    fn rol(&mut self, v: u8) -> u8 {
        let r = (v << 1) | (self.p & FLAG_C);
        self.set_c(v & 0x80 != 0);
        self.nz(r);
        r
    }
    #[inline(always)]
    fn ror(&mut self, v: u8) -> u8 {
        let r = (v >> 1) | ((self.p & FLAG_C) << 7);
        self.set_c(v & 1 != 0);
        self.nz(r);
        r
    }
    #[inline(always)]
    fn inc(&mut self, v: u8) -> u8 {
        let r = v.wrapping_add(1);
        self.nz(r);
        r
    }
    #[inline(always)]
    fn dec(&mut self, v: u8) -> u8 {
        let r = v.wrapping_sub(1);
        self.nz(r);
        r
    }

    // ---- illegal opcodes, as mos6502 implements them ----

    #[inline(always)]
    fn slo(&mut self, v: u8) -> u8 { let r = self.asl(v); self.ora(r); r }
    #[inline(always)]
    fn rla(&mut self, v: u8) -> u8 { let r = self.rol(v); self.and(r); r }
    #[inline(always)]
    fn sre(&mut self, v: u8) -> u8 { let r = self.lsr(v); self.eor(r); r }
    #[inline(always)]
    fn rra(&mut self, v: u8) -> u8 { let r = self.ror(v); self.adc(r); r }
    #[inline(always)]
    fn dcp(&mut self, v: u8) -> u8 { let r = v.wrapping_sub(1); self.cmp(r); r }
    #[inline(always)]
    fn isc(&mut self, v: u8) -> u8 { let r = v.wrapping_add(1); self.sbc(r); r }
    #[inline(always)]
    fn lax(&mut self, v: u8) { self.a = v; self.x = v; self.nz(v); }
    #[inline(always)]
    fn las(&mut self, v: u8) {
        let r = v & self.sp;
        self.a = r;
        self.x = r;
        self.sp = r;
        self.nz(r);
    }
    #[inline(always)]
    fn anc(&mut self, v: u8) { self.and(v); self.set_c(self.a & 0x80 != 0); }
    #[inline(always)]
    fn alr(&mut self, v: u8) { self.and(v); let a = self.a; self.a = self.lsr(a); }
    #[inline(always)]
    fn arr(&mut self, v: u8) {
        self.and(v);
        let r = (self.a >> 1) | ((self.p & FLAG_C) << 7);
        self.a = r;
        self.nz(r);
        self.set_c(r & 0x40 != 0);
        self.set_v(((r >> 6) ^ (r >> 5)) & 1 != 0);
    }
    #[inline(always)]
    fn xaa(&mut self, v: u8) { self.a = self.x; self.and(v); }
    #[inline(always)]
    fn sbx(&mut self, v: u8) {
        let ax = self.a & self.x;
        let r = ax.wrapping_sub(v);
        self.x = r;
        self.set_c(ax >= v);
        self.nz(r);
    }

    #[inline(always)]
    fn exec<M: CpuBus, F: OpFetch<M>>(&mut self, mem: &mut M, f: &F, op: u8) -> u32 {
        let pc = self.pc;
        self.pc = pc.wrapping_add(1);
        let mut ex = 0u32;
        let base: u32 = match op {
            0x00 => { let r = self.pc.wrapping_add(1); self.push(mem, (r >> 8) as u8); self.push(mem, r as u8); self.push(mem, self.p | 0x30); let lo = mem.bus_read(0xFFFE); let hi = mem.bus_read(0xFFFF); self.pc = u16::from_le_bytes([lo, hi]); self.p |= FLAG_I; 7 } // BRK imp
            0x01 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.ora(v); 6 } // ORA izx
            0x02 => {  2 } // JAM imp
            0x03 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.slo(v); mem.bus_write(a, r); 8 } // SLO izx
            0x04 => { let _ = self.zp(mem, f); 3 } // NOPZ zp
            0x05 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.ora(v); 3 } // ORA zp
            0x06 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.asl(v); mem.zp_write(a, r); 5 } // ASL zp
            0x07 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.slo(v); mem.zp_write(a, r); 5 } // SLO zp
            0x08 => { self.push(mem, self.p | 0x30); 3 } // PHP imp
            0x09 => { let v = f.fetch8(&mut self.pc, mem); self.ora(v); 2 } // ORA imm
            0x0A => { let v = self.a; self.a = self.asl(v); 2 } // ASL acc
            0x0B => { let v = f.fetch8(&mut self.pc, mem); self.anc(v); 2 } // ANC imm
            0x0C => { let _ = f.fetch16(&mut self.pc, mem); 4 } // NOPA abs
            0x0D => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.ora(v); 4 } // ORA abs
            0x0E => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.asl(v); mem.bus_write(a, r); 6 } // ASL abs
            0x0F => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.slo(v); mem.bus_write(a, r); 6 } // SLO abs
            0x10 => { self.branch(mem, f, self.p & FLAG_N == 0, &mut ex); 2 } // BPL rel
            0x11 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.ora(v); 5 } // ORA izy
            0x12 => {  2 } // JAM imp
            0x13 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.slo(v); mem.bus_write(a, r); 8 } // SLO izy
            0x14 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0x15 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.ora(v); 4 } // ORA zpx
            0x16 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.asl(v); mem.zp_write(a, r); 6 } // ASL zpx
            0x17 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.slo(v); mem.zp_write(a, r); 6 } // SLO zpx
            0x18 => { self.p &= !FLAG_C; 2 } // CLC imp
            0x19 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.ora(v); 4 } // ORA absy
            0x1A => {  2 } // NOP imp
            0x1B => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.slo(v); mem.bus_write(a, r); 7 } // SLO absy
            0x1C => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0x1D => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.ora(v); 4 } // ORA absx
            0x1E => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.asl(v); mem.bus_write(a, r); 7 } // ASL absx
            0x1F => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.slo(v); mem.bus_write(a, r); 7 } // SLO absx
            0x20 => { let t = f.fetch16(&mut self.pc, mem); let r = self.pc.wrapping_sub(1); self.push(mem, (r >> 8) as u8); self.push(mem, r as u8); self.pc = t; 6 } // JSR abs
            0x21 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.and(v); 6 } // AND izx
            0x22 => {  2 } // JAM imp
            0x23 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.rla(v); mem.bus_write(a, r); 8 } // RLA izx
            0x24 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.bit(v); 3 } // BIT zp
            0x25 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.and(v); 3 } // AND zp
            0x26 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.rol(v); mem.zp_write(a, r); 5 } // ROL zp
            0x27 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.rla(v); mem.zp_write(a, r); 5 } // RLA zp
            0x28 => { self.p = self.pull(mem); mem.on_flags_loaded(self.p); 4 } // PLP imp
            0x29 => { let v = f.fetch8(&mut self.pc, mem); self.and(v); 2 } // AND imm
            0x2A => { let v = self.a; self.a = self.rol(v); 2 } // ROL acc
            0x2B => { let v = f.fetch8(&mut self.pc, mem); self.anc(v); 2 } // ANC imm
            0x2C => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.bit(v); 4 } // BIT abs
            0x2D => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.and(v); 4 } // AND abs
            0x2E => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.rol(v); mem.bus_write(a, r); 6 } // ROL abs
            0x2F => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.rla(v); mem.bus_write(a, r); 6 } // RLA abs
            0x30 => { self.branch(mem, f, self.p & FLAG_N != 0, &mut ex); 2 } // BMI rel
            0x31 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.and(v); 5 } // AND izy
            0x32 => {  2 } // JAM imp
            0x33 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rla(v); mem.bus_write(a, r); 8 } // RLA izy
            0x34 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0x35 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.and(v); 4 } // AND zpx
            0x36 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.rol(v); mem.zp_write(a, r); 6 } // ROL zpx
            0x37 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.rla(v); mem.zp_write(a, r); 6 } // RLA zpx
            0x38 => { self.p |= FLAG_C; 2 } // SEC imp
            0x39 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.and(v); 4 } // AND absy
            0x3A => {  2 } // NOP imp
            0x3B => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rla(v); mem.bus_write(a, r); 7 } // RLA absy
            0x3C => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0x3D => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.and(v); 4 } // AND absx
            0x3E => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rol(v); mem.bus_write(a, r); 7 } // ROL absx
            0x3F => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rla(v); mem.bus_write(a, r); 7 } // RLA absx
            0x40 => { self.p = self.pull(mem); let lo = self.pull(mem); let hi = self.pull(mem); self.pc = u16::from_le_bytes([lo, hi]); mem.on_flags_loaded(self.p); 6 } // RTI imp
            0x41 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.eor(v); 6 } // EOR izx
            0x42 => {  2 } // JAM imp
            0x43 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.sre(v); mem.bus_write(a, r); 8 } // SRE izx
            0x44 => { let _ = self.zp(mem, f); 3 } // NOPZ zp
            0x45 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.eor(v); 3 } // EOR zp
            0x46 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.lsr(v); mem.zp_write(a, r); 5 } // LSR zp
            0x47 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.sre(v); mem.zp_write(a, r); 5 } // SRE zp
            0x48 => { self.push(mem, self.a); 3 } // PHA imp
            0x49 => { let v = f.fetch8(&mut self.pc, mem); self.eor(v); 2 } // EOR imm
            0x4A => { let v = self.a; self.a = self.lsr(v); 2 } // LSR acc
            0x4B => { let v = f.fetch8(&mut self.pc, mem); self.alr(v); 2 } // ALR imm
            0x4C => { self.pc = f.fetch16(&mut self.pc, mem); 3 } // JMP abs
            0x4D => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.eor(v); 4 } // EOR abs
            0x4E => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.lsr(v); mem.bus_write(a, r); 6 } // LSR abs
            0x4F => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.sre(v); mem.bus_write(a, r); 6 } // SRE abs
            0x50 => { self.branch(mem, f, self.p & FLAG_V == 0, &mut ex); 2 } // BVC rel
            0x51 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.eor(v); 5 } // EOR izy
            0x52 => {  2 } // JAM imp
            0x53 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.sre(v); mem.bus_write(a, r); 8 } // SRE izy
            0x54 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0x55 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.eor(v); 4 } // EOR zpx
            0x56 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.lsr(v); mem.zp_write(a, r); 6 } // LSR zpx
            0x57 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.sre(v); mem.zp_write(a, r); 6 } // SRE zpx
            0x58 => { self.p &= !FLAG_I; mem.on_flags_loaded(self.p); 2 } // CLI imp
            0x59 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.eor(v); 4 } // EOR absy
            0x5A => {  2 } // NOP imp
            0x5B => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.sre(v); mem.bus_write(a, r); 7 } // SRE absy
            0x5C => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0x5D => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.eor(v); 4 } // EOR absx
            0x5E => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.lsr(v); mem.bus_write(a, r); 7 } // LSR absx
            0x5F => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.sre(v); mem.bus_write(a, r); 7 } // SRE absx
            0x60 => { let lo = self.pull(mem); let hi = self.pull(mem); self.pc = u16::from_le_bytes([lo, hi]).wrapping_add(1); 6 } // RTS imp
            0x61 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.adc(v); 6 } // ADC izx
            0x62 => {  2 } // JAM imp
            0x63 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.rra(v); mem.bus_write(a, r); 8 } // RRA izx
            0x64 => { let _ = self.zp(mem, f); 3 } // NOPZ zp
            0x65 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.adc(v); 3 } // ADC zp
            0x66 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.ror(v); mem.zp_write(a, r); 5 } // ROR zp
            0x67 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.rra(v); mem.zp_write(a, r); 5 } // RRA zp
            0x68 => { self.a = self.pull(mem); self.nz(self.a); 4 } // PLA imp
            0x69 => { let v = f.fetch8(&mut self.pc, mem); self.adc(v); 2 } // ADC imm
            0x6A => { let v = self.a; self.a = self.ror(v); 2 } // ROR acc
            0x6B => { let v = f.fetch8(&mut self.pc, mem); self.arr(v); 2 } // ARR imm
            0x6C => { let p = f.fetch16(&mut self.pc, mem); let lo = mem.bus_read(p); let hi = mem.bus_read((p & 0xFF00) | (p.wrapping_add(1) & 0x00FF)); self.pc = u16::from_le_bytes([lo, hi]); 5 } // JMP ind
            0x6D => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.adc(v); 4 } // ADC abs
            0x6E => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.ror(v); mem.bus_write(a, r); 6 } // ROR abs
            0x6F => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.rra(v); mem.bus_write(a, r); 6 } // RRA abs
            0x70 => { self.branch(mem, f, self.p & FLAG_V != 0, &mut ex); 2 } // BVS rel
            0x71 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.adc(v); 5 } // ADC izy
            0x72 => {  2 } // JAM imp
            0x73 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rra(v); mem.bus_write(a, r); 8 } // RRA izy
            0x74 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0x75 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.adc(v); 4 } // ADC zpx
            0x76 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.ror(v); mem.zp_write(a, r); 6 } // ROR zpx
            0x77 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.rra(v); mem.zp_write(a, r); 6 } // RRA zpx
            0x78 => { self.p |= FLAG_I; 2 } // SEI imp
            0x79 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.adc(v); 4 } // ADC absy
            0x7A => {  2 } // NOP imp
            0x7B => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rra(v); mem.bus_write(a, r); 7 } // RRA absy
            0x7C => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0x7D => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.adc(v); 4 } // ADC absx
            0x7E => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.ror(v); mem.bus_write(a, r); 7 } // ROR absx
            0x7F => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.rra(v); mem.bus_write(a, r); 7 } // RRA absx
            0x80 => { f.fetch8(&mut self.pc, mem); 2 } // NOPI imm
            0x81 => { let a = self.izx(mem, f); let v = self.a; mem.bus_write(a, v); 6 } // STA izx
            0x82 => { f.fetch8(&mut self.pc, mem); 2 } // NOPI imm
            0x83 => { let a = self.izx(mem, f); let v = self.a & self.x; mem.bus_write(a, v); 6 } // SAX izx
            0x84 => { let a = self.zp(mem, f); let v = self.y; mem.zp_write(a, v); 3 } // STY zp
            0x85 => { let a = self.zp(mem, f); let v = self.a; mem.zp_write(a, v); 3 } // STA zp
            0x86 => { let a = self.zp(mem, f); let v = self.x; mem.zp_write(a, v); 3 } // STX zp
            0x87 => { let a = self.zp(mem, f); let v = self.a & self.x; mem.zp_write(a, v); 3 } // SAX zp
            0x88 => { self.y = self.y.wrapping_sub(1); self.nz(self.y); 2 } // DEY imp
            0x89 => { f.fetch8(&mut self.pc, mem); 2 } // NOPI imm
            0x8A => { self.a = self.x; self.nz(self.a); 2 } // TXA imp
            0x8B => { let v = f.fetch8(&mut self.pc, mem); self.xaa(v); 2 } // XAA imm
            0x8C => { let a = f.fetch16(&mut self.pc, mem); let v = self.y; mem.bus_write(a, v); 4 } // STY abs
            0x8D => { let a = f.fetch16(&mut self.pc, mem); let v = self.a; mem.bus_write(a, v); 4 } // STA abs
            0x8E => { let a = f.fetch16(&mut self.pc, mem); let v = self.x; mem.bus_write(a, v); 4 } // STX abs
            0x8F => { let a = f.fetch16(&mut self.pc, mem); let v = self.a & self.x; mem.bus_write(a, v); 4 } // SAX abs
            0x90 => { self.branch(mem, f, self.p & FLAG_C == 0, &mut ex); 2 } // BCC rel
            0x91 => { let a = self.izy(mem, f, &mut 0); let v = self.a; mem.bus_write(a, v); 6 } // STA izy
            0x92 => {  2 } // JAM imp
            0x94 => { let a = self.zpx(mem, f); let v = self.y; mem.zp_write(a, v); 4 } // STY zpx
            0x95 => { let a = self.zpx(mem, f); let v = self.a; mem.zp_write(a, v); 4 } // STA zpx
            0x96 => { let a = self.zpy(mem, f); let v = self.x; mem.zp_write(a, v); 4 } // STX zpy
            0x97 => { let a = self.zpy(mem, f); let v = self.a & self.x; mem.zp_write(a, v); 4 } // SAX zpy
            0x98 => { self.a = self.y; self.nz(self.a); 2 } // TYA imp
            0x99 => { let a = self.absy(mem, f, &mut 0); let v = self.a; mem.bus_write(a, v); 5 } // STA absy
            0x9A => { self.sp = self.x; 2 } // TXS imp
            0x9D => { let a = self.absx(mem, f, &mut 0); let v = self.a; mem.bus_write(a, v); 5 } // STA absx
            0xA0 => { let v = f.fetch8(&mut self.pc, mem); self.ldy(v); 2 } // LDY imm
            0xA1 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.lda(v); 6 } // LDA izx
            0xA2 => { let v = f.fetch8(&mut self.pc, mem); self.ldx(v); 2 } // LDX imm
            0xA3 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.lax(v); 6 } // LAX izx
            0xA4 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.ldy(v); 3 } // LDY zp
            0xA5 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.lda(v); 3 } // LDA zp
            0xA6 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.ldx(v); 3 } // LDX zp
            0xA7 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.lax(v); 3 } // LAX zp
            0xA8 => { self.y = self.a; self.nz(self.y); 2 } // TAY imp
            0xA9 => { let v = f.fetch8(&mut self.pc, mem); self.lda(v); 2 } // LDA imm
            0xAA => { self.x = self.a; self.nz(self.x); 2 } // TAX imp
            0xAC => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.ldy(v); 4 } // LDY abs
            0xAD => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.lda(v); 4 } // LDA abs
            0xAE => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.ldx(v); 4 } // LDX abs
            0xAF => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.lax(v); 4 } // LAX abs
            0xB0 => { self.branch(mem, f, self.p & FLAG_C != 0, &mut ex); 2 } // BCS rel
            0xB1 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.lda(v); 5 } // LDA izy
            0xB2 => {  2 } // JAM imp
            0xB3 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.lax(v); 5 } // LAX izy
            0xB4 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.ldy(v); 4 } // LDY zpx
            0xB5 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.lda(v); 4 } // LDA zpx
            0xB6 => { let a = self.zpy(mem, f); let v = mem.zp_read(a); self.ldx(v); 4 } // LDX zpy
            0xB7 => { let a = self.zpy(mem, f); let v = mem.zp_read(a); self.lax(v); 4 } // LAX zpy
            0xB8 => { self.p &= !FLAG_V; 2 } // CLV imp
            0xB9 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.lda(v); 4 } // LDA absy
            0xBA => { self.x = self.sp; self.nz(self.x); 2 } // TSX imp
            0xBB => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.las(v); 4 } // LAS absy
            0xBC => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.ldy(v); 4 } // LDY absx
            0xBD => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.lda(v); 4 } // LDA absx
            0xBE => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.ldx(v); 4 } // LDX absy
            0xBF => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.lax(v); 4 } // LAX absy
            0xC0 => { let v = f.fetch8(&mut self.pc, mem); self.cpy(v); 2 } // CPY imm
            0xC1 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.cmp(v); 6 } // CMP izx
            0xC2 => { f.fetch8(&mut self.pc, mem); 2 } // NOPI imm
            0xC3 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.dcp(v); mem.bus_write(a, r); 8 } // DCP izx
            0xC4 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.cpy(v); 3 } // CPY zp
            0xC5 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.cmp(v); 3 } // CMP zp
            0xC6 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.dec(v); mem.zp_write(a, r); 5 } // DEC zp
            0xC7 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.dcp(v); mem.zp_write(a, r); 5 } // DCP zp
            0xC8 => { self.y = self.y.wrapping_add(1); self.nz(self.y); 2 } // INY imp
            0xC9 => { let v = f.fetch8(&mut self.pc, mem); self.cmp(v); 2 } // CMP imm
            0xCA => { self.x = self.x.wrapping_sub(1); self.nz(self.x); 2 } // DEX imp
            0xCB => { let v = f.fetch8(&mut self.pc, mem); self.sbx(v); 2 } // SBX imm
            0xCC => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.cpy(v); 4 } // CPY abs
            0xCD => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.cmp(v); 4 } // CMP abs
            0xCE => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.dec(v); mem.bus_write(a, r); 6 } // DEC abs
            0xCF => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.dcp(v); mem.bus_write(a, r); 6 } // DCP abs
            0xD0 => { self.branch(mem, f, self.p & FLAG_Z == 0, &mut ex); 2 } // BNE rel
            0xD1 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.cmp(v); 5 } // CMP izy
            0xD2 => {  2 } // JAM imp
            0xD3 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.dcp(v); mem.bus_write(a, r); 8 } // DCP izy
            0xD4 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0xD5 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.cmp(v); 4 } // CMP zpx
            0xD6 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.dec(v); mem.zp_write(a, r); 6 } // DEC zpx
            0xD7 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.dcp(v); mem.zp_write(a, r); 6 } // DCP zpx
            0xD8 => { self.p &= !FLAG_D; 2 } // CLD imp
            0xD9 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.cmp(v); 4 } // CMP absy
            0xDA => {  2 } // NOP imp
            0xDB => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.dcp(v); mem.bus_write(a, r); 7 } // DCP absy
            0xDC => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0xDD => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.cmp(v); 4 } // CMP absx
            0xDE => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.dec(v); mem.bus_write(a, r); 7 } // DEC absx
            0xDF => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.dcp(v); mem.bus_write(a, r); 7 } // DCP absx
            0xE0 => { let v = f.fetch8(&mut self.pc, mem); self.cpx(v); 2 } // CPX imm
            0xE1 => { let a = self.izx(mem, f); let v = mem.bus_read(a); self.sbc(v); 6 } // SBC izx
            0xE2 => { f.fetch8(&mut self.pc, mem); 2 } // NOPI imm
            0xE3 => { let a = self.izx(mem, f); let v = mem.bus_read(a); let r = self.isc(v); mem.bus_write(a, r); 8 } // ISC izx
            0xE4 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.cpx(v); 3 } // CPX zp
            0xE5 => { let a = self.zp(mem, f); let v = mem.zp_read(a); self.sbc(v); 3 } // SBC zp
            0xE6 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.inc(v); mem.zp_write(a, r); 5 } // INC zp
            0xE7 => { let a = self.zp(mem, f); let v = mem.zp_read(a); let r = self.isc(v); mem.zp_write(a, r); 5 } // ISC zp
            0xE8 => { self.x = self.x.wrapping_add(1); self.nz(self.x); 2 } // INX imp
            0xE9 => { let v = f.fetch8(&mut self.pc, mem); self.sbc(v); 2 } // SBC imm
            0xEA => {  2 } // NOP imp
            0xEB => { let v = f.fetch8(&mut self.pc, mem); self.sbc(v); 2 } // USBC imm
            0xEC => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.cpx(v); 4 } // CPX abs
            0xED => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); self.sbc(v); 4 } // SBC abs
            0xEE => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.inc(v); mem.bus_write(a, r); 6 } // INC abs
            0xEF => { let a = f.fetch16(&mut self.pc, mem); let v = mem.bus_read(a); let r = self.isc(v); mem.bus_write(a, r); 6 } // ISC abs
            0xF0 => { self.branch(mem, f, self.p & FLAG_Z != 0, &mut ex); 2 } // BEQ rel
            0xF1 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); self.sbc(v); 5 } // SBC izy
            0xF2 => {  2 } // JAM imp
            0xF3 => { let a = self.izy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.isc(v); mem.bus_write(a, r); 8 } // ISC izy
            0xF4 => { let _ = self.zpx(mem, f); 4 } // NOPZX zpx
            0xF5 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); self.sbc(v); 4 } // SBC zpx
            0xF6 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.inc(v); mem.zp_write(a, r); 6 } // INC zpx
            0xF7 => { let a = self.zpx(mem, f); let v = mem.zp_read(a); let r = self.isc(v); mem.zp_write(a, r); 6 } // ISC zpx
            0xF8 => { self.p |= FLAG_D; 2 } // SED imp
            0xF9 => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); self.sbc(v); 4 } // SBC absy
            0xFA => {  2 } // NOP imp
            0xFB => { let a = self.absy(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.isc(v); mem.bus_write(a, r); 7 } // ISC absy
            0xFC => { let _ = self.absx(mem, f, &mut ex); 4 } // NOPAX absx
            0xFD => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); self.sbc(v); 4 } // SBC absx
            0xFE => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.inc(v); mem.bus_write(a, r); 7 } // INC absx
            0xFF => { let a = self.absx(mem, f, &mut ex); let v = mem.bus_read(a); let r = self.isc(v); mem.bus_write(a, r); 7 } // ISC absx
            // Not decoded by mos6502 Nmos6502 (unstable SHA/TAS/SHY/SHX/LXA): no PC
            // advance, no cycles. Emulator::run_frame stops on 0.
            0x93 | 0x9B | 0x9C | 0x9E | 0x9F | 0xAB => { self.pc = pc; return 0; }
        };
        base + ex
    }
}

impl Cpu<Memory> {
    /// Execute instructions tightly until `budget` cycles elapse or a boundary
    /// event requires returning to [`crate::Emulator::run_frame`].
    ///
    /// Keeps all six 6502 registers in local SSA values (`Regs`, disjoint from
    /// `&mut Memory`) and fetches opcodes + 1/2-byte operands directly from the
    /// verified 256-byte page pointer so hot instructions stay register-resident
    /// with zero out-of-line fetch calls.
    ///
    /// Preconditions enforced by the caller:
    /// - `fast_step == true`, `pc_trace_cap == 0`, `hle_far_calls.is_empty()`
    /// - `mem.picture_read.is_none()` and `mem.picture_read_enabled == false`
    /// - CPU is not currently halted (`ram[0x200] & 0x08 == 0`)
    /// - No unmasked IRQ is immediately pending (`!(check_irq && (p & FLAG_I) == 0)`),
    ///   and `mem.irq_masked_pending == check_irq`.
    #[inline(never)]
    pub(crate) fn run_fast_batch(
        &mut self,
        budget: u32,
        #[cfg(test)] trace_hash: &mut u64,
        #[cfg(test)] trace_steps: &mut u64,
    ) -> (u32, BatchStop) {
        let mut regs = self.regs;
        let mem = &mut self.mem;
        let mut remaining = budget as i32;
        #[cfg(test)]
        let mut total_cycles = self.cycles;
        mem.batch_break = false;

        let stop = loop {
            if remaining <= 0 {
                break BatchStop::Budget;
            }
            let pc = regs.pc;
            if pc == crate::graphics_compat::CALL_GATE {
                break BatchStop::CallGate;
            }
            let off = (pc & 0xFF) as usize;
            // SAFETY: `pc >> 8` is always in `0..256`.
            let base = unsafe { *mem.read_pages.get_unchecked((pc >> 8) as usize) };
            if base == 0 || off > 0xFD {
                break BatchStop::SlowPage;
            }
            // SAFETY: `base != 0` points to a live 256-byte direct page and
            // `off <= 0xFD` guarantees bytes `+0`, `+1`, `+2` stay in that page.
            let op_ptr = unsafe { (base as *const u8).add(off) };
            let op = unsafe { *op_ptr };
            if op == 0x00 {
                break BatchStop::Brk;
            }
            let c = regs.exec(mem, &DirectFetch { op_ptr }, op);
            if c == 0 {
                break BatchStop::InvalidOp;
            }
            #[cfg(test)]
            {
                total_cycles = total_cycles.wrapping_add(c as u64);
                let packed = (regs.pc as u64) << 40
                    | (regs.a as u64) << 32
                    | (regs.x as u64) << 24
                    | (regs.y as u64) << 16
                    | (regs.sp as u64) << 8
                    | regs.p as u64;
                *trace_hash = (*trace_hash ^ packed ^ (total_cycles << 48))
                    .wrapping_mul(0x100_0000_01B3)
                    .rotate_left(29);
                *trace_steps += 1;
            }
            remaining -= c as i32;
            if mem.batch_break {
                break BatchStop::Break;
            }
        };

        self.regs = regs;
        let done = budget.wrapping_sub(remaining as u32);
        self.cycles = self.cycles.wrapping_add(done as u64);
        (done, stop)
    }
}

#[cfg(test)]
#[path = "cpu_parity_tests.rs"]
mod parity_tests;
