//! Versioned machine snapshots. SRAM persistence is a separate frontend concern.

use anyhow::{ensure, Result};
use bincode::Options;
use serde::{Deserialize, Serialize};

use crate::{input::Input, memory::{FLASH_SIZE, RAM_SIZE}};

pub const SAVE_STATE_VERSION: u32 = 2;
/// Includes room for fixed-size libretro buffers and their zero padding.
pub const MAX_SAVE_STATE_BYTES: usize = 3 * 1024 * 1024;
/// Serialized byte prefix (`MAGIC` + `version` + `ram.len()` + `ram[0..=0x1000]`)
/// sufficient to decode the 159x96 LCD preview without reading the 2 MiB flash tail.
pub const LCD_PREVIEW_PREFIX_BYTES: usize = 8 + 4 + 8 + 0x1001;
const MAGIC: &[u8; 8] = b"BBKSNP\0\0";

#[derive(Clone, Serialize, Deserialize)]
pub struct SaveState {
    pub version: u32,
    pub ram: Vec<u8>,
    /// Full flash is required: games and writable flash extend beyond 0x14000.
    pub flash: Vec<u8>,
    pub cpu: CpuState,
    pub bank_switch: BankState,
    pub bank_sys_d: u16,
    pub flash_cmd: u8,
    pub flash_cycles: u8,
    pub runtime: RuntimeState,
}

/// Borrowed counterpart of [`SaveState`] with an identical `bincode` wire
/// layout, allowing snapshots to stream directly to disk without cloning the
/// 2 MiB `flash` and 32 KiB `ram` buffers first.
#[derive(Serialize)]
pub(crate) struct SaveStateRef<'a> {
    pub version: u32,
    pub ram: &'a [u8],
    pub flash: &'a [u8],
    pub cpu: CpuState,
    pub bank_switch: BankStateRef<'a>,
    pub bank_sys_d: u16,
    pub flash_cmd: u8,
    pub flash_cycles: u8,
    pub runtime: RuntimeStateRef<'a>,
}

#[derive(Serialize)]
pub(crate) struct BankStateRef<'a> {
    pub banks: &'a [u32],
    pub selected: u8,
}

#[derive(Serialize)]
pub(crate) struct RuntimeStateRef<'a> {
    pub running: bool,
    pub frame_count: u64,
    pub timer_cycle_remainder: u32,
    pub timer_counters: [u32; 5],
    pub cpu_rate: f32,
    pub timer_rate: f32,
    pub fast_step: bool,
    pub far_calls: Vec<FarCallState>,
    pub input: &'a Input,
    pub picture_read: Option<PictureReadState>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CpuState {
    pub pc: u16,
    pub sp: u8,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub status: u8,
    pub cycles: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BankState {
    pub banks: Vec<u32>,
    pub selected: u8,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FarCallState {
    pub return_pc: u16,
    pub banks: [u32; 4],
}

/// Instruction-scoped bitmap read view; original guest RAM is never converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureReadState {
    pub source: u16,
    pub return_pc: u16,
    pub return_sp: u8,
    pub return_physical: u32,
    /// Zero until a matching firmware picture entry is reached.
    pub rom_entry: u32,
    pub rom_sp: u8,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RuntimeState {
    pub running: bool,
    pub frame_count: u64,
    pub timer_cycle_remainder: u32,
    pub timer_counters: [u32; 5],
    pub cpu_rate: f32,
    pub timer_rate: f32,
    pub fast_step: bool,
    pub far_calls: Vec<FarCallState>,
    pub input: Input,
    pub picture_read: Option<PictureReadState>,
}

impl SaveState {
    /// Check invariants before any live machine state is changed.
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == SAVE_STATE_VERSION, "unsupported save state version");
        ensure!(self.ram.len() == RAM_SIZE, "invalid save state RAM length");
        ensure!(self.flash.len() == FLASH_SIZE, "incomplete or invalid save state flash length");
        ensure!(self.bank_switch.banks.len() == 16, "invalid save state bank count");
        ensure!(self.bank_switch.selected < 16, "invalid selected bank");
        ensure!(self.bank_switch.banks.iter().all(|&b| b <= 0xFFF), "invalid physical bank");
        ensure!(self.flash_cmd <= 3 && self.flash_cycles <= 5, "invalid flash command state");
        let r = &self.runtime;
        ensure!(r.cpu_rate.is_finite() && (0.25..=8.0).contains(&r.cpu_rate), "invalid CPU rate");
        ensure!(r.timer_rate.is_finite() && (0.25..=8.0).contains(&r.timer_rate), "invalid timer rate");
        ensure!(r.timer_cycle_remainder < (400.0 / r.timer_rate) as u32, "invalid timer phase");
        ensure!(r.timer_counters[..4].iter().all(|&c| c < 0x100) && r.timer_counters[4] < 0x1000, "invalid timer counters");
        // Leave ample arithmetic headroom even for deliberately hostile snapshots.
        ensure!(self.cpu.cycles < (1 << 60) && r.frame_count < (1 << 56), "invalid machine clock");
        ensure!(r.far_calls.len() <= 256 && r.far_calls.iter().all(|c| c.banks.iter().all(|&b| b <= 0xFFF)), "invalid far call stack");
        ensure!(r.input.valid_snapshot(), "invalid input state");
        if let Some(view) = r.picture_read {
            ensure!(crate::graphics_compat::valid_source(view.source), "invalid picture source range");
            ensure!((0x1000..0xd000).contains(&view.return_pc)
                && (0x200000..0x400000).contains(&view.return_physical), "invalid picture return point");
            ensure!(view.rom_entry == 0 || (0xe00000..=0xfffaf8).contains(&view.rom_entry), "invalid picture ROM entry");
            ensure!(view.return_pc as u32 & 0xfff == view.return_physical & 0xfff
                && crate::graphics_compat::saved_engine_matches(&self.flash, view.return_physical), "unrecognized picture engine state");
            ensure!(view.rom_entry == 0 || view.rom_sp == view.return_sp.wrapping_sub(5), "invalid picture stack state");
        }
        Ok(())
    }

    /// Serialize the snapshot without panicking on allocator or encoder errors.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(bincode::serialize(self)?);
        Ok(bytes)
    }

    /// Stream a borrowed machine snapshot directly into `writer` with zero
    /// intermediate 2 MiB buffer allocations.
    pub(crate) fn write_ref_into<W: std::io::Write>(
        state: &SaveStateRef<'_>,
        mut writer: W,
    ) -> Result<()> {
        writer.write_all(MAGIC)?;
        bincode::serialize_into(&mut writer, state)?;
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        // The snapshot consists solely of bounded, serializable machine data.
        self.try_to_bytes().expect("machine snapshot serialization")
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= MAX_SAVE_STATE_BYTES, "save state exceeds size limit");
        ensure!(data.starts_with(MAGIC), "legacy or unrecognized save state; restart game");
        let state: Self = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_SAVE_STATE_BYTES as u64)
            .allow_trailing_bytes() // libretro supplies a fixed-size padded buffer
            .deserialize(&data[MAGIC.len()..])?;
        state.validate()?;
        Ok(state)
    }

    /// Extract the leading guest RAM slice (`0..=0x1000` or fuller) from a
    /// serialized `SaveState` or its leading `LCD_PREVIEW_PREFIX_BYTES` prefix.
    pub fn extract_ram_prefix(data: &[u8]) -> Option<&[u8]> {
        if data.len() < LCD_PREVIEW_PREFIX_BYTES || !data.starts_with(MAGIC) {
            return None;
        }
        let version = u32::from_le_bytes(data[8..12].try_into().ok()?);
        if version != SAVE_STATE_VERSION {
            return None;
        }
        let ram_len = u64::from_le_bytes(data[12..20].try_into().ok()?) as usize;
        if ram_len != RAM_SIZE {
            return None;
        }
        let avail = (data.len() - 20).min(RAM_SIZE);
        (avail > 0x1000).then_some(&data[20..20 + avail])
    }
}
