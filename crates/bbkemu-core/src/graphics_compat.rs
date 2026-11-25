//! Narrow compatibility bridge for an observed game-engine/firmware bitmap ABI mismatch.
//!
//! The identified engine writes 159-column, LSB-top vertical pages, but its
//! fullscreen wrapper passes them to the firmware's horizontal SysPicture API.
//! Recognize executable code on BOTH sides of that call; never infer a layout
//! from a filename, a GAM flag, an arbitrary RAM pointer, or nonblank pixels.
//!
//! Only the firmware's nine source LDA instructions see a horizontal read view.
//! Guest RAM, destination reads, IRQ handlers, CPU registers, timing, and the
//! hardware LCD map remain unchanged. This is a scoped compatibility workaround,
//! not a claim that all BBK bitmap APIs or hardware LCD modes are now emulated.

use crate::{cpu::CpuWrapper, memory::{Memory, RAM_SIZE}, save::PictureReadState};

const WIDTH: usize = 159;
const HEIGHT: usize = 96;
const ROW_BYTES: usize = 20;
const HORIZONTAL_BYTES: usize = ROW_BYTES * HEIGHT;
pub(crate) const CALL_GATE: u16 = 0xd2f6;
const PICTURE_API: u16 = 0xe78e;
// The verified far-call protocol gives the target entry its gate SP minus three.
const CALL_GATE_CODE: &[u8] = &[
    0xaa,0x20,0xf8,0xe8,0x48,0xa0,0x02,0xb1,0x26,0x20,0xfb,0xe8,0x88,0x38,0xb1,0x26,
    0x48,0x88,0xb1,0x26,0x85,0x26,0x68,0x85,0x27,0x8a,0x20,0x72,0xd5,0xaa,0x68,0x20,
    0xfe,0xe8,0x8a,0x60,
];
const CALL_GATE_TAIL: &[u8] = &[
    0xa8,0x38,0xa5,0x26,0xe9,0x01,0x85,0x26,0xa5,0x27,0xe9,0x00,0x85,0x27,0x48,0xa5,
    0x26,0x48,0x98,0x60,
];

const REFRESH_WRAPPER: &[u8] = &[
    0xa0,0x00,0xb1,0x28,0x8d,0x2f,0x00,0xc8,0xb1,0x28,0x8d,0x30,0x00,0x08,0x78,0x38,
    0xad,0x28,0x00,0xe9,0x06,0x8d,0x28,0x00,0xad,0x29,0x00,0xe9,0x00,0x8d,0x29,0x00,
    0x28,0xa0,0x00,0xa9,0x00,0x91,0x28,0xc8,0xa9,0x9e,0x91,0x28,0xc8,0xa9,0x5f,0x91,
    0x28,0xc8,0xad,0x2f,0x00,0x91,0x28,0xc8,0xad,0x30,0x00,0x91,0x28,0xc8,0xa9,0x00,
    0x91,0x28,0xa2,0x8e,0x8e,0x26,0x00,0xa2,0xe7,0x8e,0x27,0x00,0x20,0xf6,0xd2,
];
const VERTICAL_XY: &[u8] = &[
    0xa5,0xc1,0x29,0x07,0x85,0xc8,0xa5,0xc1,0x4a,0x4a,0x4a,0x85,0xe9,0x85,0xeb,
    0xa9,0x00,0x85,0xea,0x85,0xec,
];
const VERTICAL_STRIDE: &[u8] = &[
    0xa5,0xc6,0x18,0x69,0x9f,0x85,0xf6,0xa5,0xc7,0x69,0x00,0x85,0xf7,0xa5,0xc8,
    0x18,0x69,0x04,0x29,0x07,0x85,0xf8,
];
const VERTICAL_WRITER: &[u8] = &[
    0xb1,0xc4,0x85,0xf5,0xa5,0xf5,0x29,0x03,0xf0,0x0e,0xc9,0x01,0xd0,0x11,0xbd,0xd8,
    0x55,0x05,0xf1,0x85,0xf1,0x4c,0x58,0x51,0xbd,0xd0,0x55,0x25,0xf1,0x85,0xf1,0xe8,
    0xe0,0x08,0xd0,0x10,0xa5,0xf1,0xa4,0xf2,0x91,0xc6,0xb1,0xf6,0x85,0xf1,0xa9,0x01,
    0x85,0xf9,0xa2,0x00,
];
const VERTICAL_MASKS: &[u8] = &[
    0xfe,0xfd,0xfb,0xf7,0xef,0xdf,0xbf,0x7f,0x01,0x02,0x04,0x08,0x10,0x20,0x40,0x80,
];
// Relative locations in the same executable page, not absolute GAM file offsets.
const ENGINE_MARKERS: &[(i32, &[u8])] = &[
    (0, REFRESH_WRAPPER), (-0x29c, VERTICAL_XY), (-0x21c, VERTICAL_STRIDE),
    (-0x1db, VERTICAL_WRITER), (0x2bc, VERTICAL_MASKS),
];
const PICTURE_PREFIX: &[u8] = &[
    0x8d,0x81,0x20,0xa0,0x00,0xb1,0x28,0x8d,0x82,0x20,0xc8,0xb1,0x28,0x8d,0x83,0x20,
    0xc9,0xa0,0x90,0x01,0x60,0xcd,0x81,0x20,0xb0,0x0c,0xae,0x81,0x20,0xad,0x83,0x20,
    0x8d,0x81,0x20,0x8e,0x83,0x20,0xc8,0xb1,0x28,0x8d,0x84,0x20,0xc9,0x60,0x90,0x01,
    0x60,0xcd,0x82,0x20,0xb0,0x0c,0xae,0x82,0x20,0xad,0x84,0x20,0x8d,0x82,0x20,0x8e,
];
const SOURCE_LDAS: [u32; 9] = [0x11a,0x172,0x1c3,0x24a,0x262,0x2ef,0x307,0x379,0x462];
const PICTURE_END: u32 = 0x507;

/// Called before debugger/CPU execution. This changes compatibility metadata only.
pub(crate) fn prepare(cpu: &mut CpuWrapper) {
    let (pc, sp, a) = (cpu.pc(), cpu.sp(), cpu.a());
    let mem = cpu.memory_mut();
    mem.picture_read_enabled = false;
    if let Some(mut view) = mem.picture_read {
        if pc == view.return_pc && sp == view.return_sp
            && mem.bank_switch.translate(pc) == view.return_physical {
            mem.picture_read = None;
            mem.refresh_pages();
        } else {
            let physical_pc = mem.bank_switch.translate(pc);
            // This recognized far-call dispatcher enters its target with three
            // bytes below gate SP (= caller's post-return SP minus five).
            // Do not capture an IRQ's nested picture call before the outer entry.
            if view.rom_entry == 0 && sp == view.return_sp.wrapping_sub(5)
                && picture_function_matches(mem, physical_pc) {
                view.rom_entry = physical_pc;
                view.rom_sp = sp;
                mem.picture_read = Some(view);
            }
            return;
        }
    }
    if pc != CALL_GATE || a != 0 || mem.read16(0x26) != PICTURE_API
        || !call_gate_matches(mem, mem.bank_switch.banks[13]) {
        return;
    }
    // JSR pushes address of its final operand; RTS resumes one byte later.
    let ret = mem.ram[0x100 | sp.wrapping_add(1) as usize] as u16
        | (mem.ram[0x100 | sp.wrapping_add(2) as usize] as u16) << 8;
    let Some(wrapper) = ret.checked_sub((REFRESH_WRAPPER.len() - 1) as u16) else { return; };
    if !engine_matches(mem, wrapper) { return; }
    let args = mem.read16(0x28);
    if args < 0x1000 || args as usize + 6 > RAM_SIZE { return; }
    if mem.read(args) != 0 || mem.read(args + 1) != 158
        || mem.read(args + 2) != 95 || mem.read(args + 5) != 0 { return; }
    let source = mem.read16(args + 3);
    if !valid_source(source) { return; }
    // The observed wrapper uses ordinary, linearly mapped RAM, not DMA or ROM.
    let end = source + HORIZONTAL_BYTES as u16 - 1;
    for addr in (source..=end).step_by(0x100) {
        if mem.bank_switch.translate(addr) != addr as u32 { return; }
    }
    if mem.bank_switch.translate(end) != end as u32 { return; }
    let return_pc = ret + 1;
    if !saved_engine_matches(&mem.flash, mem.bank_switch.translate(return_pc)) { return; }
    mem.picture_read = Some(PictureReadState {
        source, return_pc, return_sp: sp.wrapping_add(2),
        return_physical: mem.bank_switch.translate(return_pc), rom_entry: 0, rom_sp: 0,
    });
    mem.refresh_pages();
}

/// Validate restored pending calls against their saved executable, even while
/// the current virtual code pages are temporarily mapped to firmware.
pub(crate) fn saved_engine_matches(flash: &[u8], return_physical: u32) -> bool {
    let Some(wrapper) = return_physical.checked_sub(0x200000 + REFRESH_WRAPPER.len() as u32) else { return false; };
    ENGINE_MARKERS.iter().all(|&(offset, bytes)| {
        let start = wrapper as i64 + offset as i64;
        start >= 0 && flash.get(start as usize..start as usize + bytes.len()) == Some(bytes)
    })
}

fn engine_matches(mem: &Memory, wrapper: u16) -> bool {
    ENGINE_MARKERS.iter().all(|&(offset, bytes)| {
        let start = wrapper as i32 + offset;
        start >= 0x1000 && start as usize + bytes.len() <= 0xd000
            && bytes.iter().enumerate().all(|(i, &b)| {
                let addr = start as u16 + i as u16;
                (0x200000..0x400000).contains(&mem.bank_switch.translate(addr)) && mem.read(addr) == b
            })
    })
}

pub(crate) fn call_gate_matches(mem: &Memory, bank: u32) -> bool {
    (0xe00..=0xfff).contains(&bank)
        && [(0x2f6u32, CALL_GATE_CODE), (0x572u32, CALL_GATE_TAIL)].iter().all(|&(offset, bytes)| {
            bytes.iter().enumerate().all(|(i, &byte)| mem.read_physical((bank << 12) + offset + i as u32) == byte)
        })
}

pub(crate) fn picture_function_matches(mem: &Memory, entry: u32) -> bool {
    (0xe00000..=0x1000000 - PICTURE_END - 1).contains(&entry)
        && PICTURE_PREFIX.iter().enumerate().all(|(i, &b)| mem.read_physical(entry + i as u32) == b)
        && SOURCE_LDAS.iter().all(|&offset| {
            mem.read_physical(entry + offset) == 0xb1 && mem.read_physical(entry + offset + 1) == 0x2f
        })
        && mem.read_physical(entry + PICTURE_END) == 0x60
}

/// Enable just for one verified source LDA. No view remains active during IRQs.
pub(crate) fn enable_source_read(cpu: &mut CpuWrapper) {
    let (pc, sp) = (cpu.pc(), cpu.sp());
    let mem = cpu.memory_mut();
    mem.picture_read_enabled = mem.picture_read.is_some_and(|view| {
        let physical = mem.bank_switch.translate(pc);
        view.rom_entry != 0 && sp == view.rom_sp
            && physical.checked_sub(view.rom_entry).is_some_and(|offset| SOURCE_LDAS.contains(&offset))
            && mem.read_physical(physical) == 0xb1 && mem.read_physical(physical + 1) == 0x2f
    });
}

/// Convert one horizontal byte on demand from live vertical source RAM.
/// No source bytes are rewritten or cached; IRQ writes are preserved.
pub(crate) fn read_source(view: PictureReadState, ram: &[u8], physical: u32) -> Option<u8> {
    let offset = physical.checked_sub(view.source as u32)? as usize;
    if offset >= HORIZONTAL_BYTES || !valid_source(view.source) { return None; }
    let y = offset / ROW_BYTES;
    let first_x = (offset % ROW_BYTES) * 8;
    let mut byte = 0;
    for bit in 0..8 {
        let x = first_x + bit;
        if x < WIDTH && ram[view.source as usize + (y / 8) * WIDTH + x] & (1 << (y % 8)) != 0 {
            byte |= 0x80 >> bit;
        }
    }
    Some(byte)
}

pub(crate) fn valid_source(source: u16) -> bool {
    source >= 0x1000 && source as usize + HORIZONTAL_BYTES <= RAM_SIZE
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture() -> CpuWrapper {
        let mut cpu = CpuWrapper::new(Memory::new());
        cpu.memory_mut().init();
        cpu.memory_mut().set_bank(5, 0x225);
        for &(offset, bytes) in ENGINE_MARKERS {
            let start = (0x25314i32 + offset) as usize;
            cpu.memory_mut().flash[start..start + bytes.len()].copy_from_slice(bytes);
        }
        let m = cpu.memory_mut();
        m.ram[0x26..0x2a].copy_from_slice(&[0x8e,0xe7,0x00,0x17]);
        m.ram[0x1700..0x1706].copy_from_slice(&[0,158,95,0x3c,0x2e,0]);
        m.ram[0x1df..0x1e1].copy_from_slice(&[0x62,0x53]);
        cpu.set_pc(CALL_GATE);
        cpu.set_sp(0xde);
        cpu.set_a(0);
        install_picture_rom(&mut cpu, 0xe957e2);
        cpu
    }
    pub(crate) fn install_picture_rom(cpu: &mut CpuWrapper, entry: u32) {
        let mut rom = vec![0; 0x200000];
        cpu.memory_mut().set_bank(13, 0xe88);
        rom[0x882f6..0x882f6 + CALL_GATE_CODE.len()].copy_from_slice(CALL_GATE_CODE);
        rom[0x88572..0x88572 + CALL_GATE_TAIL.len()].copy_from_slice(CALL_GATE_TAIL);
        let offset = (entry - 0xe00000) as usize;
        rom[offset..offset + PICTURE_PREFIX.len()].copy_from_slice(PICTURE_PREFIX);
        for &site in &SOURCE_LDAS { rom[offset + site as usize..offset + site as usize + 2].copy_from_slice(&[0xb1,0x2f]); }
        rom[offset + PICTURE_END as usize] = 0x60;
        cpu.memory_mut().load_rom_e(&rom);
    }
    pub(crate) fn enter_picture(cpu: &mut CpuWrapper, entry: u32) {
        cpu.memory_mut().set_bank(6, entry >> 12);
        cpu.set_pc(0x6000 | (entry as u16 & 0xfff));
        cpu.set_sp(0xdb);
        prepare(cpu);
    }

    #[test]
    fn requires_all_engine_markers_and_exact_fullscreen_call() {
        let mut cpu = fixture(); prepare(&mut cpu);
        assert!(cpu.memory().picture_read.is_some());
        for &(offset, _) in ENGINE_MARKERS {
            let mut cpu = fixture();
            cpu.memory_mut().flash[(0x25314i32 + offset) as usize] ^= 1;
            prepare(&mut cpu); assert!(cpu.memory().picture_read.is_none());
        }
        for (index, value) in [(0,1),(1,157),(2,94),(5,1),(4,0x0f),(4,0x7f)] {
            let mut cpu = fixture(); cpu.memory_mut().ram[0x1700 + index] = value;
            prepare(&mut cpu); assert!(cpu.memory().picture_read.is_none());
        }
        let mut cpu = fixture(); cpu.memory_mut().set_bank(3,0x220);
        prepare(&mut cpu); assert!(cpu.memory().picture_read.is_none());
    }

    #[test]
    fn converts_all_pixels_lsb_top_and_clips_the_160th_column_without_mutation() {
        let mut ram = vec![0; RAM_SIZE];
        let view = PictureReadState { source: 0x2e3c, return_pc: 0x5363, return_sp: 0xe0, return_physical: 0x225363, rom_entry: 0, rom_sp: 0 };
        for y in 0..HEIGHT { for x in 0..WIDTH {
            if (x * 7 + y * 11) % 13 < 5 { ram[view.source as usize + y / 8 * WIDTH + x] |= 1 << (y % 8); }
        }}
        let before = ram.clone();
        for y in 0..HEIGHT { for x in 0..160 {
            let byte = read_source(view, &ram, view.source as u32 + (y * ROW_BYTES + x / 8) as u32).unwrap();
            assert_eq!(byte & (0x80 >> (x % 8)) != 0, x < WIDTH && (x * 7 + y * 11) % 13 < 5);
        }}
        assert_eq!(ram, before);
        assert_eq!(read_source(view,&ram,view.source as u32 - 1),None);
        assert_eq!(read_source(view,&ram,view.source as u32 + 1920),None);
    }

    #[test]
    fn scopes_view_to_matching_rom_source_instruction_and_stack_not_irq_or_destination() {
        for entry in [0xe957e2,0xeb582d] {
            let mut cpu = fixture(); install_picture_rom(&mut cpu,entry); prepare(&mut cpu);
            enter_picture(&mut cpu,entry);
            assert_eq!(cpu.memory().picture_read.unwrap().rom_entry,entry);
            cpu.memory_mut().ram[0x2e3c] = 1; // source (0,0) -> horizontal 0x80, not raw 0x01
            for &site in &SOURCE_LDAS {
                cpu.set_pc(0x6000 | ((entry + site) as u16 & 0xfff));
                enable_source_read(&mut cpu);
                assert_eq!(cpu.memory().read(0x2e3c),0x80);
                // An IRQ / nested call uses a deeper stack, even in this ROM.
                cpu.set_sp(0xd8); enable_source_read(&mut cpu);
                assert_eq!(cpu.memory().read(0x2e3c),1);
                cpu.memory_mut().write(0x2e3d,1); // retain guest writes, no restore-overwrite
                cpu.set_sp(0xdb); enable_source_read(&mut cpu);
                assert_eq!(cpu.memory().read(0x2e3c),0xc0);
                cpu.memory_mut().ram[0x2e3d] = 0;
            }
            cpu.set_pc(0x6000 | ((entry + 0x2b8) as u16 & 0xfff)); // destination STA, never a source read
            enable_source_read(&mut cpu); assert_eq!(cpu.memory().read(0x2e3c),1);
            cpu.memory_mut().set_bank(6,0x225); enable_source_read(&mut cpu);
            assert!(!cpu.memory().picture_read_enabled);
            cpu.set_pc(0x5363); cpu.set_sp(0xe0); prepare(&mut cpu);
            assert!(cpu.memory().picture_read.is_none());
        }
    }

    #[test]
    fn irq_cannot_steal_initial_picture_entry_and_reset_clears_pending() {
        let mut cpu = fixture(); prepare(&mut cpu);
        cpu.memory_mut().set_bank(6,0xe95);
        cpu.set_pc(0x67e2); cpu.set_sp(0xd8); // IRQ nesting before outer entry
        prepare(&mut cpu);
        assert_eq!(cpu.memory().picture_read.unwrap().rom_entry,0);
        cpu.set_sp(0xdb); prepare(&mut cpu);
        assert_eq!(cpu.memory().picture_read.unwrap().rom_entry,0xe957e2);
        cpu.memory_mut().picture_read_enabled = true;
        cpu.memory_mut().reset_game();
        assert!(cpu.memory().picture_read.is_none() && !cpu.memory().picture_read_enabled);
    }

    #[test]
    fn forged_pending_snapshot_cannot_bypass_engine_signature_checks() {
        let mut cpu = fixture(); prepare(&mut cpu);
        let mut emu = crate::Emulator::new_default(); emu.cpu = cpu;
        let good = emu.save_state(); good.validate().unwrap();
        for &(offset, _) in ENGINE_MARKERS {
            let mut bad = good.clone();
            bad.flash[(0x25314i32 + offset) as usize] ^= 1;
            assert!(bad.validate().is_err());
        }
        let mut bad = good.clone(); bad.runtime.picture_read.as_mut().unwrap().return_physical += 1;
        assert!(bad.validate().is_err());
        let mut bad = good.clone(); bad.runtime.picture_read.as_mut().unwrap().source = 0x7fff;
        assert!(bad.validate().is_err());
        let mut bad = good; bad.runtime.picture_read.as_mut().unwrap().rom_entry = 0xe957e2;
        assert!(bad.validate().is_err(), "attached ROM SP must match call protocol");
    }

    #[test]
    fn unknown_or_modified_firmware_keeps_native_reads() {
        let mut cpu = fixture(); install_picture_rom(&mut cpu,0xe957e2);
        cpu.memory_mut().rom_e.as_mut().unwrap()[0x95a2c] ^= 1;
        prepare(&mut cpu); enter_picture(&mut cpu,0xe957e2);
        assert_eq!(cpu.memory().picture_read.unwrap().rom_entry,0);
        cpu.set_pc(0x6a2c); enable_source_read(&mut cpu);
        assert!(!cpu.memory().picture_read_enabled);
    }
}
