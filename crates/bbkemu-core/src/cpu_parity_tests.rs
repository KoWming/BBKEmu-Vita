//! Per-opcode differential test against the reference `mos6502` core.
//!
//! For each of the 256 opcodes, many random machine states are generated,
//! including the D flag, page-crossing indices, zero-page pointers at
//! $FF, the PC near $FFFF and the SP at both ends. Each state is stepped once
//! on both cores. Registers, flags and cycles must match, and so must the
//! exact sequence of bus reads and writes. Side-effecting registers on the
//! BBK bus are observed only through that sequence.

use super::*;
use mos6502::cpu::CPU;
use mos6502::instruction::Nmos6502;
use mos6502::registers::Status;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Read(u16, u8),
    Write(u16, u8),
}

struct TraceBus {
    mem: Vec<u8>,
    log: Vec<Access>,
}

impl CpuBus for TraceBus {
    fn bus_read(&mut self, addr: u16) -> u8 {
        let v = self.mem[addr as usize];
        self.log.push(Access::Read(addr, v));
        v
    }
    fn bus_write(&mut self, addr: u16, val: u8) {
        self.log.push(Access::Write(addr, val));
        self.mem[addr as usize] = val;
    }
}

impl mos6502::memory::Bus for TraceBus {
    fn get_byte(&mut self, addr: u16) -> u8 {
        CpuBus::bus_read(self, addr)
    }
    fn set_byte(&mut self, addr: u16, val: u8) {
        CpuBus::bus_write(self, addr, val)
    }
}

/// xorshift64*: deterministic, dependency-free.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn byte(&mut self) -> u8 {
        (self.next() >> 32) as u8
    }
    /// Mostly random, but often one of the values that sit on a boundary.
    fn edgy(&mut self) -> u8 {
        match self.next() % 8 {
            0 => 0x00,
            1 => 0xFF,
            2 => 0x80,
            3 => 0x7F,
            _ => self.byte(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Regs {
    pc: u16,
    a: u8,
    x: u8,
    y: u8,
    sp: u8,
    p: u8,
    cycles: u64,
}

/// 4000 random states per opcode in release; 500 in debug keeps `cargo test` quick.
const STATES_PER_OPCODE: usize = if cfg!(debug_assertions) { 500 } else { 4000 };

#[test]
fn every_opcode_matches_the_reference_core() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut base = vec![0u8; 0x10000];
    let mut compared = 0usize;
    for op in 0..=255u8 {
        for case in 0..STATES_PER_OPCODE {
            for b in base.iter_mut() {
                *b = rng.byte();
            }
            let pc = match case % 6 {
                0 => 0xFFFF - (rng.next() % 3) as u16,
                1 => 0x00FE + (rng.next() % 3) as u16,
                _ => rng.next() as u16,
            };
            base[pc as usize] = op;
            // Operands that make indexed and indirect modes cross pages or wrap
            // within the zero page.
            let o1 = pc.wrapping_add(1) as usize;
            if case % 5 == 0 {
                base[o1] = 0xFF;
            }
            let (a, x, y) = (rng.edgy(), rng.edgy(), rng.edgy());
            let sp = rng.edgy();
            let p = rng.byte(); // all eight bits, so D, I and the unused bits vary
            let cycles = rng.next() >> 8;

            let mut new = Cpu::new(TraceBus { mem: base.clone(), log: Vec::new() });
            new.set_pc(pc);
            new.set_a(a);
            new.set_x(x);
            new.set_y(y);
            new.set_sp(sp);
            new.set_status(p);
            new.set_cycles(cycles);
            let new_c = new.step();

            let mut r = CPU::new(TraceBus { mem: base.clone(), log: Vec::new() }, Nmos6502);
            r.registers.program_counter = pc;
            r.registers.accumulator = a;
            r.registers.index_x = x;
            r.registers.index_y = y;
            r.registers.stack_pointer.0 = sp;
            r.registers.status = Status::from_bits_truncate(p);
            r.cycles = cycles;
            let before = r.cycles;
            if let Some(d) = r.fetch_next_and_decode() {
                r.execute_instruction(d);
            }
            let ref_c = (r.cycles - before) as u32;

            let got = Regs {
                pc: new.pc(),
                a: new.a(),
                x: new.x(),
                y: new.y(),
                sp: new.sp(),
                p: new.status(),
                cycles: new.cycles(),
            };
            let want = Regs {
                pc: r.registers.program_counter,
                a: r.registers.accumulator,
                x: r.registers.index_x,
                y: r.registers.index_y,
                sp: r.registers.stack_pointer.0,
                p: r.registers.status.bits(),
                cycles: r.cycles,
            };
            let ctx = || {
                format!(
                    "opcode {op:#04x} case {case}: pc={pc:#06x} a={a:#04x} x={x:#04x} y={y:#04x} \
                     sp={sp:#04x} p={p:#04x} operands={:#04x} {:#04x}",
                    base[o1],
                    base[pc.wrapping_add(2) as usize]
                )
            };
            assert_eq!(new_c, ref_c, "cycles returned differ, {}", ctx());
            assert_eq!(got, want, "registers differ, {}", ctx());
            assert_eq!(new.memory().log, r.memory.log, "bus access sequence differs, {}", ctx());
            compared += 1;
        }
    }
    assert_eq!(compared, 256 * STATES_PER_OPCODE);
}

#[test]
fn reset_and_power_on_match_the_reference_core() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for _ in 0..2000 {
        let mut mem = vec![0u8; 0x10000];
        for b in mem.iter_mut() {
            *b = rng.byte();
        }
        let (a, x, y, sp, p) = (rng.byte(), rng.byte(), rng.byte(), rng.edgy(), rng.byte());
        let mut new = Cpu::new(TraceBus { mem: mem.clone(), log: Vec::new() });
        let mut r = CPU::new(TraceBus { mem, log: Vec::new() }, Nmos6502);
        assert_eq!(new.status(), r.registers.status.bits(), "power-on status");
        assert_eq!(
            (new.pc(), new.sp(), new.a()),
            (r.registers.program_counter, r.registers.stack_pointer.0, r.registers.accumulator)
        );
        new.set_a(a);
        new.set_x(x);
        new.set_y(y);
        new.set_sp(sp);
        new.set_status(p);
        r.registers.accumulator = a;
        r.registers.index_x = x;
        r.registers.index_y = y;
        r.registers.stack_pointer.0 = sp;
        r.registers.status = Status::from_bits_truncate(p);
        new.reset();
        r.reset();
        assert_eq!(
            (new.pc(), new.a(), new.x(), new.y(), new.sp(), new.status(), new.cycles()),
            (
                r.registers.program_counter,
                r.registers.accumulator,
                r.registers.index_x,
                r.registers.index_y,
                r.registers.stack_pointer.0,
                r.registers.status.bits(),
                r.cycles
            )
        );
        assert_eq!(new.memory().log, r.memory.log, "reset bus accesses");
    }
}
