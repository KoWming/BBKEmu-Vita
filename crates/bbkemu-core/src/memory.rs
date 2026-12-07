//! Memory bus with bank switching and hardware register handling

#[cfg(test)]
use mos6502::memory::Bus;

/// Physical memory map constants
pub const RAM_SIZE: usize = 0x8000; // 32 KiB
pub const FLASH_SIZE: usize = 0x200000; // 2 MiB
pub const ROM8_SIZE: usize = 0x200000; // 2 MiB (font ROM)
pub const ROME_SIZE: usize = 0x200000; // 2 MiB (OS ROM)
/// Size of the persisted battery-backed Flash filesystem image (`84 KiB`):
/// - `[0x00000..0x0D000]`: low Flash sectors (`0x200000..0x20CFFF`, including FAT directory at `0x208020..0x208FFF`)
/// - `[0x0D000..0x15000]`: high Flash sectors (`0x3F8000..0x3FFFFF`)
pub const BATTERY_SRAM_LEN: usize = 0x15000;

/// Hardware register addresses
pub mod registers {
    // Page 0 (0x00-0xFF)
    pub const DATA1: u16 = 0x00;
    pub const DATA2: u16 = 0x01;
    pub const DATA3: u16 = 0x02;
    pub const DATA4: u16 = 0x03;
    pub const ISR: u16 = 0x04;
    pub const TISR: u16 = 0x05;
    pub const BK_SEL: u16 = 0x0C;
    pub const BK_ADRL: u16 = 0x0D;
    pub const BK_ADRH: u16 = 0x0E;
    pub const IRCNT: u16 = 0x1B;

    // Page 2 (0x200-0x2FF)
    pub const SYSCON: u16 = 0x200;
    pub const INCR: u16 = 0x207;
    pub const ADDR1L: u16 = 0x208;
    pub const ADDR1M: u16 = 0x209;
    pub const ADDR1H: u16 = 0x20A;
    pub const ADDR2L: u16 = 0x20B;
    pub const ADDR2M: u16 = 0x20C;
    pub const ADDR2H: u16 = 0x20D;
    pub const ADDR3L: u16 = 0x20E;
    pub const ADDR3M: u16 = 0x20F;
    pub const ADDR3H: u16 = 0x210;
    pub const ADDR4L: u16 = 0x211;
    pub const ADDR4M: u16 = 0x212;
    pub const ADDR4H: u16 = 0x213;
    pub const PB: u16 = 0x21B;
    pub const STCON: u16 = 0x226;
    pub const ST1LD: u16 = 0x227;
    pub const ST2LD: u16 = 0x228;
    pub const ST3LD: u16 = 0x229;
    pub const ST4LD: u16 = 0x22A;
    pub const MTCT: u16 = 0x22B;
    pub const STCTCON: u16 = 0x22E;
    pub const CTLD: u16 = 0x22F;
    pub const ALMMIN: u16 = 0x230;
    pub const ALMHR: u16 = 0x231;
    pub const ALMDAYL: u16 = 0x232;
    pub const ALMDAYH: u16 = 0x233;
    pub const RTCSEC: u16 = 0x234;
    pub const RTCMIN: u16 = 0x235;
    pub const RTCHR: u16 = 0x236;
    pub const RTCDAYL: u16 = 0x237;
    pub const RTCDAYH: u16 = 0x238;
    pub const IER: u16 = 0x23A;
    pub const TIER: u16 = 0x23B;
    pub const AUDCON: u16 = 0x23F;
    pub const KEYCODE: u16 = 0x24E;
    pub const MACCTL: u16 = 0x260;

    // Page 2 high (0x2000-0x2FFF)
    pub const KEY_BUFF_TOP: u16 = 0x2003;
    pub const KEY_BUFF_BOTTOM: u16 = 0x2004;
    pub const KEY_BUFFER: u16 = 0x2008;
}

/// Bank switch controller
pub struct BankSwitch {
    /// Physical address per bank (4 KiB pages)
    pub banks: [u32; 16],
    /// Currently selected bank register
    selected: u8,
}

impl Default for BankSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl BankSwitch {
    pub fn new() -> Self {
        Self {
            banks: [0; 16],
            selected: 0,
        }
    }

    /// Translate a 16-bit address to physical address via bank mapping
    #[inline(always)]
    pub fn translate(&self, addr: u16) -> u32 {
        let bank = (addr >> 12) as usize;
        (self.banks[bank] << 12) | (addr & 0x0FFF) as u32
    }

    /// Set a bank mapping
    pub fn set(&mut self, bank: u8, physical: u32) {
        if (bank as usize) < 16 {
            self.banks[bank as usize] = physical;
        }
    }

    /// Get selected bank register
    pub fn selected(&self) -> u8 {
        self.selected
    }

    /// Set selected bank register
    pub fn set_selected(&mut self, val: u8) {
        self.selected = val & 0x0F;
    }

    /// Read bank address register (low)
    pub fn read_adrl(&self) -> u8 {
        (self.banks[self.selected as usize] & 0xFF) as u8
    }

    /// Read bank address register (high)
    pub fn read_adrh(&self) -> u8 {
        ((self.banks[self.selected as usize] >> 8) & 0x0F) as u8
    }

    /// Write bank address register (low)
    pub fn write_adrl(&mut self, val: u8) {
        let sel = self.selected as usize;
        self.banks[sel] = (self.banks[sel] & 0xFF00) | val as u32;
    }

    /// Write bank address register (high)
    pub fn write_adrh(&mut self, val: u8) {
        let sel = self.selected as usize;
        self.banks[sel] = (self.banks[sel] & 0x00FF) | ((val as u32 & 0x0F) << 8);
    }
}

/// Flash command state
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum FlashCmd {
    Normal,
    ByteProgram,
    SoftwareId,
    CfiQuery,
}

/// Main memory bus
pub struct Memory {
    /// RAM (32 KiB)
    pub ram: Vec<u8>,
    /// Flash (2 MiB)
    pub flash: Vec<u8>,
    /// Font ROM (2 MiB, optional - loaded from 8.BIN)
    pub rom_8: Option<Vec<u8>>,
    /// OS ROM (2 MiB, optional - loaded from E.BIN, not needed for HLE)
    pub rom_e: Option<Vec<u8>>,
    /// Bank switch controller
    ///
    /// The inline read path caches one base pointer per bank, so a caller that
    /// writes [`BankSwitch::banks`] directly must call [`Memory::refresh_pages`]
    /// (or use [`Memory::set_bank`], which does it) before the CPU runs again.
    pub bank_switch: BankSwitch,
    /// Flash command state
    flash_cmd: FlashCmd,
    flash_cycles: u8,
    /// Physical flash writes since power-on (command cycles included).
    pub(crate) flash_writes: u64,
    /// Upper 4 KiB-aligned Flash offset (`0x00D000..=0x1F8000`) occupied by the loaded `.gam` image.
    gam_flash_end: usize,
    /// Set by [`Memory::load_battery_sram`] so the immediately following [`Memory::reset_game`]
    /// preserves the newly seeded Flash filesystem windows without leaking stale Flash across games.
    battery_sram_seeded: bool,
    /// Timer counters
    timer_counters: [u32; 5],
    /// Pending, signature-verified game/firmware bitmap compatibility call.
    pub(crate) picture_read: Option<crate::save::PictureReadState>,
    /// Transient read view: enabled for a single firmware source instruction only.
    pub(crate) picture_read_enabled: bool,
    /// Cached pointer to `self.ram.as_ptr()` for zero-bounds-check ZP/stack/bank2 paths.
    pub(crate) ram_ptr: usize,
    /// Direct 256-byte page read pointers (`0` = fall back to page-0/slow path).
    pub(crate) read_pages: [usize; 256],
    /// Direct 256-byte page write pointers (`0` = fall back to page-0/bank2/slow path).
    pub(crate) write_pages: [usize; 256],
    /// Set by guest writes to `SYSCON` (halt bit) or `IER`/`TIER` so a fast CPU
    /// batch exits immediately after the instruction to re-evaluate halt/IRQ state.
    pub(crate) batch_break: bool,
    /// True when an interrupt source is currently pending while `FLAG_I` masks it;
    /// lets `CLI`/`PLP`/`RTI` inside `run_fast_batch` break immediately once `I` clears.
    pub(crate) irq_masked_pending: bool,
    /// Monotonic count of guest store operations targeting physical LCD VRAM (`0x0401..=0x1000`).
    pub(crate) vram_write_ops: u32,
    /// Monotonic count of guest stores to physical LCD VRAM (`0x0401..=0x1000`) that altered a byte.
    pub(crate) vram_mutation_ops: u32,
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory {
    pub fn new() -> Self {
        let mut memory = Self {
            ram: vec![0; RAM_SIZE],
            flash: vec![0xFF; FLASH_SIZE],
            rom_8: None,
            rom_e: None,
            bank_switch: BankSwitch::new(),
            flash_cmd: FlashCmd::Normal,
            flash_cycles: 0,
            flash_writes: 0,
            gam_flash_end: 0x1F8000,
            battery_sram_seeded: false,
            timer_counters: [0; 5],
            picture_read: None,
            picture_read_enabled: false,
            ram_ptr: 0,
            read_pages: [0; 256],
            write_pages: [0; 256],
            batch_break: false,
            irq_masked_pending: false,
            vram_write_ops: 0,
            vram_mutation_ops: 0,
        };
        memory.refresh_pages();
        memory
    }

    /// Reset a game session while retaining firmware and the persisted Flash filesystem windows.
    pub(crate) fn reset_game(&mut self) {
        self.ram.fill(0);
        if self.battery_sram_seeded {
            self.battery_sram_seeded = false;
            self.flash[0x008000..0x008020].fill(0xFF);
        } else {
            self.flash[0x008000..].fill(0xFF);
        }
        self.gam_flash_end = 0x1F8000;
        self.bank_switch = BankSwitch::new();
        self.flash_cmd = FlashCmd::Normal;
        self.flash_cycles = 0;
        self.timer_counters = [0; 5];
        self.picture_read = None;
        self.picture_read_enabled = false;
        self.batch_break = false;
        self.irq_masked_pending = false;
        self.vram_write_ops = 0;
        self.vram_mutation_ops = 0;
        self.refresh_pages();
    }

    /// Record the end offset in `self.flash` of the currently loaded `.gam` cartridge image.
    pub(crate) fn set_gam_flash_end(&mut self, end: usize) {
        self.gam_flash_end = ((end + 0xFFF) & !0xFFF).clamp(0x00D000, 0x1F8000);
    }

    /// Seed the persisted battery-backed Flash windows before [`crate::Emulator::load_gam`].
    ///
    /// Accepts complete `84 KiB` (`BATTERY_SRAM_LEN`) images plus any optional trailing
    /// `(u16_le sector_index, [u8; 4096])` overflow sectors in `0x00D000..0x1F8000`.
    /// Torn `32 KiB` (`0x8000`) partial dumps from pre-v0.81 builds (which lacked the
    /// `0x208000` FAT directory sector due to the `+0x8000` write shift) are ignored so
    /// games can initialize a clean, self-consistent Flash filesystem.
    pub fn load_battery_sram(&mut self, data: &[u8]) {
        self.flash.fill(0xFF);
        if data.len() >= BATTERY_SRAM_LEN && (data.len() - BATTERY_SRAM_LEN).is_multiple_of(0x1002) {
            self.flash[0x000000..0x00D000].copy_from_slice(&data[0x00000..0x0D000]);
            self.flash[0x008000..0x008020].fill(0xFF);
            self.flash[0x1F8000..0x200000].copy_from_slice(&data[0x0D000..0x15000]);
            let mut cursor = BATTERY_SRAM_LEN;
            while cursor + 0x1002 <= data.len() {
                let sec_idx = u16::from_le_bytes([data[cursor], data[cursor + 1]]) as usize;
                let sec_off = sec_idx << 12;
                if (0x00D000..0x1F8000).contains(&sec_off) {
                    self.flash[sec_off..sec_off + 0x1000]
                        .copy_from_slice(&data[cursor + 2..cursor + 0x1002]);
                }
                cursor += 0x1002;
            }
            self.battery_sram_seeded = true;
        } else {
            self.battery_sram_seeded = false;
        }
        self.refresh_pages();
    }

    /// Export the battery-backed Flash windows (`[0x000000..0x00D000]` with the 32-byte
    /// synthetic cartridge header masked to `0xFF`, `[0x1F8000..0x200000]`, plus any
    /// modified 4 KiB sectors in `gam_flash_end..0x1F8000`).
    pub fn export_battery_sram(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BATTERY_SRAM_LEN);
        out.extend_from_slice(&self.flash[0x000000..0x00D000]);
        out[0x008000..0x008020].fill(0xFF);
        out.extend_from_slice(&self.flash[0x1F8000..0x200000]);
        let scan_start = self.gam_flash_end.clamp(0x00D000, 0x1F8000);
        for sec in (scan_start..0x1F8000).step_by(0x1000) {
            let slice = &self.flash[sec..sec + 0x1000];
            if slice.iter().any(|&b| b != 0xFF) {
                out.extend_from_slice(&((sec >> 12) as u16).to_le_bytes());
                out.extend_from_slice(slice);
            }
        }
        out
    }

    pub(crate) fn timer_counters(&self) -> [u32; 5] {
        self.timer_counters
    }

    pub(crate) fn set_timer_counters(&mut self, counters: [u32; 5]) {
        self.timer_counters = counters;
    }

    /// Initialize memory with default bank mappings
    pub fn init(&mut self) {
        // Set default INCR register (auto-increment for all 4 channels)
        self.ram[registers::INCR as usize] = 0x0F;

        for bank in 1..=4 {
            self.bank_switch.set(bank, bank as u32);
        }
        self.refresh_pages();
    }

    /// Load font ROM (8.BIN) - optional
    pub fn load_rom_8(&mut self, data: &[u8]) {
        let mut rom = vec![0u8; ROM8_SIZE];
        let len = data.len().min(ROM8_SIZE);
        rom[..len].copy_from_slice(&data[..len]);
        self.rom_8 = Some(rom);
        self.refresh_pages();
    }

    /// Load OS ROM (E.BIN) - optional for HLE mode
    pub fn load_rom_e(&mut self, data: &[u8]) {
        let mut rom = vec![0u8; ROME_SIZE];
        let len = data.len().min(ROME_SIZE);
        rom[..len].copy_from_slice(&data[..len]);
        self.rom_e = Some(rom);
        self.refresh_pages();
    }

    /// Get mutable references to RAM and Flash for cheat engine
    pub fn get_ram_and_flash(&mut self) -> (&mut [u8], &mut [u8]) {
        (&mut self.ram, &mut self.flash)
    }

    /// Read a byte from memory (side-effect-free; does not advance DATA1..4).
    #[inline]
    pub fn read(&self, addr: u16) -> u8 {
        // SAFETY: `addr >> 8` is always in `0..256`; any non-zero entry in
        // `read_pages` points to a live 256-byte window inside `ram`, `flash`,
        // `rom_8` or `rom_e`, and excludes page 0 I/O, flash CFI/save windows,
        // and any active `picture_read` source range.
        let base = unsafe { *self.read_pages.get_unchecked((addr >> 8) as usize) };
        if base != 0 {
            return unsafe { *(base as *const u8).add((addr & 0xFF) as usize) };
        }
        if addr >= 0x000F && addr < 0x0100 {
            return unsafe { *(self.ram_ptr as *const u8).add(addr as usize) };
        }
        self.read_slow(addr)
    }

    /// Cold half of [`Memory::read`]: page 0 registers, ROM without a cartridge
    /// image, flash command/CFI modes and the picture-read view.
    #[inline(never)]
    fn read_slow(&self, addr: u16) -> u8 {
        match addr {
            // Page 0 - hardware registers
            0x0000..=0x00FF => self.read_page0(addr),
            // Pages 1-15: direct RAM (0x0100-0x0FFF)
            0x0100..=0x02FF | 0x0400..=0x0FFF => self.ram[addr as usize],
            0x0300..=0x03FF => self.rom_e.as_ref().map_or(self.ram[addr as usize], |rom| {
                rom[0x1FFF00 + addr as usize - 0x0300]
            }),
            // Pages 16-255: bank-switched (0x1000-0xFFFF)
            _ => {
                let paddr = self.bank_switch.translate(addr);
                self.read_physical(paddr)
            }
        }
    }

    /// Write a byte to memory.
    ///
    /// Kept out-of-line so the 256-arm 6502 interpreter stays compact inside
    /// Cortex-A9's 32 KiB L1 I-cache while still serving direct RAM pages,
    /// zero-page RAM (0x0F..=0xFF), and OS work RAM (0x2000..=0x20FF, guarded
    /// at 0x2028) without calling `write_slow`.
    #[inline(never)]
    pub fn write(&mut self, addr: u16, val: u8) {
        let base = unsafe { *self.write_pages.get_unchecked((addr >> 8) as usize) };
        if base != 0 {
            let ptr = unsafe { (base as *mut u8).add((addr & 0xFF) as usize) };
            let phys = (ptr as usize).wrapping_sub(self.ram_ptr);
            if phys.wrapping_sub(0x0401) < 0x0C00 {
                self.vram_write_ops = self.vram_write_ops.wrapping_add(1);
                let old = unsafe { *ptr };
                if old != val {
                    self.vram_mutation_ops = self.vram_mutation_ops.wrapping_add(1);
                    unsafe { *ptr = val };
                }
                return;
            }
            unsafe { *ptr = val };
            return;
        }
        if addr < 0x0100 {
            if addr >= 0x000F {
                unsafe { *(self.ram_ptr as *mut u8).add(addr as usize) = val };
                return;
            }
        } else if (addr & 0xFF00) == 0x2000 && self.bank_switch.banks[2] == 2 {
            // OS bitmap/work RAM lives in 0x2000..=0x20FF (e.g. $20CF..$20E6);
            // only 0x2028 needs the non-zero idle-countdown guard.
            let v = if addr == 0x2028 && val == 0 { 0xFF } else { val };
            unsafe { *(self.ram_ptr as *mut u8).add(addr as usize) = v };
            return;
        }
        self.write_slow(addr, val);
    }

    /// Cold half of [`Memory::write`].
    #[inline(never)]
    fn write_slow(&mut self, addr: u16, val: u8) {
        match addr {
            0x0000..=0x00FF => self.write_page0(addr, val),
            0x0100..=0x02FF | 0x0400..=0x0FFF => {
                self.write_ram(addr, val);
            }
            0x0300..=0x03FF if self.rom_e.is_some() => {}
            0x0300..=0x03FF => self.write_ram(addr, val),
            _ => {
                let paddr = self.bank_switch.translate(addr);
                self.write_physical(paddr, val);
            }
        }
    }

    /// Write to RAM with special handling
    fn write_ram(&mut self, addr: u16, val: u8) {
        if (0x0401..=0x0FFF).contains(&addr) {
            self.vram_write_ops = self.vram_write_ops.wrapping_add(1);
            if self.ram[addr as usize] != val {
                self.vram_mutation_ops = self.vram_mutation_ops.wrapping_add(1);
            }
        }
        self.ram[addr as usize] = val;

        // Disable audio channels when writing to PB register
        if addr == registers::PB {
            self.ram[addr as usize] = 0;
        } else if (addr == registers::SYSCON && (val & 0x08) != 0)
            || addr == registers::IER
            || addr == registers::TIER
        {
            self.batch_break = true;
        }
    }

    /// Read a 16-bit value (little-endian)
    #[inline]
    pub fn read16(&self, addr: u16) -> u16 {
        self.read(addr) as u16 | (self.read(addr.wrapping_add(1)) as u16) << 8
    }

    /// Read from page 0 hardware registers
    #[inline]
    fn read_page0(&self, addr: u16) -> u8 {
        match addr {
            // Direct memory access registers
            registers::DATA1..=registers::DATA4 => {
                let channel = (addr - registers::DATA1) as usize;
                self.direct_read(channel)
            }
            // Bank switch registers
            registers::BK_SEL => self.bank_switch.selected(),
            registers::BK_ADRL => self.bank_switch.read_adrl(),
            registers::BK_ADRH => self.bank_switch.read_adrh(),
            // Other registers - read from RAM
            _ => self.ram[addr as usize],
        }
    }

    /// Write to page 0 hardware registers
    #[inline]
    fn write_page0(&mut self, addr: u16, val: u8) {
        match addr {
            // Direct memory access registers
            registers::DATA1..=registers::DATA4 => {
                let channel = (addr - registers::DATA1) as usize;
                self.direct_write(channel, val);
            }
            // Interrupt status register - write to clear
            registers::ISR => {
                self.ram[addr as usize] &= val;
            }
            // Timer interrupt status register - write to clear
            registers::TISR => {
                self.ram[addr as usize] &= val;
            }
            // Bank switch select
            registers::BK_SEL => {
                self.bank_switch.set_selected(val);
            }
            // The three bank registers below are refreshed together at the end
            // of the match, so a low/high pair written back to back rebuilds the
            // page table once instead of twice.
            // Bank switch address low
            registers::BK_ADRL => {
                self.bank_switch.write_adrl(val);
            }
            // Bank switch address high
            registers::BK_ADRH => {
                self.bank_switch.write_adrh(val);
            }
            // Other registers - write to RAM
            _ => {
                self.ram[addr as usize] = val;
            }
        }

        // A bank address write repoints one 4 KiB window (16 x 256 B pages).
        // `BK_SEL` only selects which bank register receives the next address
        // write and does not alter any active mapping.
        if matches!(addr, registers::BK_ADRL | registers::BK_ADRH) {
            let sel = self.bank_switch.selected() as usize;
            self.refresh_bank(sel);
        }
    }

    /// Rebuild [`Memory::read_pages`] and [`Memory::write_pages`] for every bank.
    ///
    /// Each entry maps one 256-byte virtual page to its backing host address,
    /// or `0` when the page must take the page-0/guarded/slow path (page 0 I/O,
    /// page 2 `PB`/`SYSCON`, page 3 ROM overlay writes, the `0x2000..=0x20FF`
    /// window containing guarded `0x2028`, flash save/CFI windows, unmapped
    /// ROM, or pages overlapping an active `picture_read` source).
    pub fn refresh_pages(&mut self) {
        let ram = self.ram.as_ptr() as usize;
        self.ram_ptr = ram;

        // Bank 0 (0x0000..=0x0FFF): fixed layout, never bank-switched.
        self.read_pages[0] = 0;
        self.write_pages[0] = 0;
        self.read_pages[1] = ram + 0x0100;
        self.write_pages[1] = ram + 0x0100;
        self.read_pages[2] = ram + 0x0200;
        self.write_pages[2] = 0; // PB (0x21B), SYSCON (0x200), IER/TIER (0x23A/0x23B)
        if let Some(ref rom_e) = self.rom_e {
            self.read_pages[3] = rom_e.as_ptr() as usize + 0x1FFF00;
            self.write_pages[3] = 0;
        } else {
            self.read_pages[3] = ram + 0x0300;
            self.write_pages[3] = ram + 0x0300;
        }
        for page in 4..16 {
            let base = ram + (page << 8);
            self.read_pages[page] = base;
            self.write_pages[page] = base;
        }

        for bank in 1..16 {
            self.refresh_bank(bank);
        }
    }

    /// Rebuild the 16 page-table entries belonging to a single 4 KiB bank (1..16).
    #[inline]
    fn refresh_bank(&mut self, bank: usize) {
        if bank == 0 || bank >= 16 {
            return;
        }
        let ram = self.ram.as_ptr() as usize;
        let flash = self.flash.as_ptr() as usize;
        let flash_direct = matches!(self.flash_cmd, FlashCmd::Normal | FlashCmd::ByteProgram);
        let phys = self.bank_switch.banks[bank] << 12;
        let p0 = bank << 4;

        if phys < RAM_SIZE as u32 {
            let base = ram + phys as usize;
            for i in 0..16 {
                let p = base + (i << 8);
                self.read_pages[p0 + i] = p;
                self.write_pages[p0 + i] = p;
            }
            if phys == 0x2000 {
                // Only page 0x2000..=0x20FF holds guarded 0x2028; pages
                // 0x2100..=0x2FFF remain direct-writable, and 0x2000..=0x20FF
                // is still fast-handled inline inside `Memory::write`.
                self.write_pages[p0] = 0;
            } else if phys == 0x0000 {
                // Safety: if low RAM is ever mapped above bank 0, keep writes
                // to page 2 (SYSCON/IER/TIER) going through `write_physical`.
                self.write_pages[p0 + 2] = 0;
            }
            if let Some(view) = self.picture_read {
                let src_start = view.source as u32;
                let src_end = src_start + 1920;
                for i in 0..16 {
                    let page_phys = phys + ((i as u32) << 8);
                    if page_phys + 256 > src_start && page_phys < src_end {
                        self.read_pages[p0 + i] = 0;
                    }
                }
            }
        } else if (0x200000..0x400000).contains(&phys) {
            self.write_pages[p0..p0 + 16].fill(0);
            if flash_direct {
                let base = flash + (phys - 0x200000) as usize;
                for i in 0..16 {
                    self.read_pages[p0 + i] = base + (i << 8);
                }
            } else {
                self.read_pages[p0..p0 + 16].fill(0);
            }
        } else if (0x800000..0xA00000).contains(&phys) {
            self.write_pages[p0..p0 + 16].fill(0);
            if let Some(ref rom) = self.rom_8 {
                let base = rom.as_ptr() as usize + (phys - 0x800000) as usize;
                for i in 0..16 {
                    self.read_pages[p0 + i] = base + (i << 8);
                }
            } else {
                self.read_pages[p0..p0 + 16].fill(0);
            }
        } else if (0xE00000..0x1000000).contains(&phys) {
            self.write_pages[p0..p0 + 16].fill(0);
            if let Some(ref rom) = self.rom_e {
                let base = rom.as_ptr() as usize + (phys - 0xE00000) as usize;
                for i in 0..16 {
                    self.read_pages[p0 + i] = base + (i << 8);
                }
            } else {
                self.read_pages[p0..p0 + 16].fill(0);
            }
        } else {
            self.read_pages[p0..p0 + 16].fill(0);
            self.write_pages[p0..p0 + 16].fill(0);
        }
    }

    /// Point one 4 KiB bank at `physical` and update its 16 page-table entries.
    pub fn set_bank(&mut self, bank: u8, physical: u32) {
        self.bank_switch.set(bank, physical);
        self.refresh_bank(bank as usize);
    }

    /// Direct memory read via address registers
    fn direct_read(&self, channel: usize) -> u8 {
        // Calculate address from ADDR registers
        let base = registers::ADDR1L as usize + channel * 3;
        let addr_l = self.ram[base] as u32;
        let addr_m = self.ram[base + 1] as u32;
        let addr_h = self.ram[base + 2] as u32;
        let paddr = addr_l | (addr_m << 8) | (addr_h << 16);

        // Auto-increment if enabled
        let incr = self.ram[registers::INCR as usize];
        if (incr & (1 << channel)) != 0 {
            // Note: auto-increment happens on read, but we can't mutate in read
            // This is handled in the CPU step
        }

        self.read_physical(paddr)
    }

    /// Direct memory write via address registers
    fn direct_write(&mut self, channel: usize, val: u8) {
        // Calculate address from ADDR registers
        let base = registers::ADDR1L as usize + channel * 3;
        let addr_l = self.ram[base] as u32;
        let addr_m = self.ram[base + 1] as u32;
        let addr_h = self.ram[base + 2] as u32;
        let paddr = addr_l | (addr_m << 8) | (addr_h << 16);

        // Auto-increment if enabled
        let incr = self.ram[registers::INCR as usize];
        if (incr & (1 << channel)) != 0 {
            self.increment_address(channel);
        }

        self.write_physical(paddr, val);
    }

    /// Increment address register for a channel
    fn increment_address(&mut self, channel: usize) {
        let base = registers::ADDR1L as usize + channel * 3;

        // Increment low byte
        self.ram[base] = self.ram[base].wrapping_add(1);
        if self.ram[base] == 0 {
            // Carry to middle byte
            self.ram[base + 1] = self.ram[base + 1].wrapping_add(1);
            if self.ram[base + 1] == 0 {
                // Carry to high byte
                self.ram[base + 2] = self.ram[base + 2].wrapping_add(1);
            }
        }
    }

    /// Read from physical address
    #[inline]
    pub fn read_physical(&self, addr: u32) -> u8 {
        if addr < 0x8000 {
            // Only a verified firmware source LDA receives a layout-adjusted byte.
            if self.picture_read_enabled {
                if let Some(view) = self.picture_read {
                    if let Some(byte) = crate::graphics_compat::read_source(view, &self.ram, addr) {
                        return byte;
                    }
                }
            }
            self.ram[addr as usize]
        } else if (0x200000..0x400000).contains(&addr) {
            // Flash
            self.read_flash(addr - 0x200000)
        } else if (0x800000..0xA00000).contains(&addr) {
            // Font ROM (8.BIN)
            if let Some(ref rom) = self.rom_8 {
                rom[(addr - 0x800000) as usize]
            } else {
                0x00
            }
        } else if (0xE00000..0x1000000).contains(&addr) {
            // OS ROM (E.BIN)
            if let Some(ref rom) = self.rom_e {
                rom[(addr - 0xE00000) as usize]
            } else {
                0x00
            }
        } else {
            0x00
        }
    }

    /// Write to physical address
    #[inline]
    fn write_physical(&mut self, addr: u32, val: u8) {
        if addr < 0x8000 {
            // RAM
            //
            // 0x2028 is the OS idle countdown (seconds). The OS decrements it
            // once a second and, when it reaches zero, sets 0x201E bit 4: a
            // power-off request. The machine then ends the running game, which
            // the emulator surfaces as "game exited" - a real handheld switching
            // itself off, which is not something we want to reproduce while
            // somebody is playing. Keep the countdown from reaching zero so the
            // request is never raised; every other value still passes through,
            // so the OS keeps counting normally.
            let val = if addr == 0x2028 && val == 0 {
                0xFF
            } else {
                val
            };
            if (0x0401..=0x1000).contains(&addr) {
                self.vram_write_ops = self.vram_write_ops.wrapping_add(1);
                if self.ram[addr as usize] != val {
                    self.vram_mutation_ops = self.vram_mutation_ops.wrapping_add(1);
                }
            }
            self.ram[addr as usize] = val;
            if (addr == registers::SYSCON as u32 && (val & 0x08) != 0)
                || addr == registers::IER as u32
                || addr == registers::TIER as u32
            {
                self.batch_break = true;
            }
        } else if (0x200000..0x400000).contains(&addr) {
            // Flash
            self.write_flash(addr - 0x200000, val);
        }
        // ROM areas are read-only
    }

    /// Read from flash
    #[inline]
    fn read_flash(&self, addr: u32) -> u8 {
        match self.flash_cmd {
            FlashCmd::Normal | FlashCmd::ByteProgram => {
                self.flash[(addr as usize) & (FLASH_SIZE - 1)]
            }
            // Software ID and CFI query share the same info table
            FlashCmd::SoftwareId | FlashCmd::CfiQuery => {
                // Full CFI/Software ID info block (0x35 bytes)
                static FLASH_INFO: [u8; 0x35] = [
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // 0x00-0x07
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // 0x08-0x0F
                    0x51, 0x52, 0x59, 0x01, 0x07, 0x00, 0x00,
                    0x00, // 0x10-0x17 (QRY + geometry)
                    0x00, 0x00, 0x00, 0x27, 0x36, 0x00, 0x00, 0x04, // 0x18-0x1F
                    0x00, 0x04, 0x06, 0x01, 0x00, 0x01, 0x01, 0x15, // 0x20-0x27
                    0x00, 0x00, 0x00, 0x00, 0x02, 0xFF, 0x01, 0x10, // 0x28-0x2F
                    0x00, 0x1F, 0x00, 0x00, 0x01, // 0x30-0x34
                ];
                FLASH_INFO.get(addr as usize).copied().unwrap_or(0x00)
            }
        }
    }

    /// Write to flash with AMD command sequence
    fn write_flash(&mut self, addr: u32, val: u8) {
        self.flash_writes = self.flash_writes.wrapping_add(1);
        let was_info = matches!(self.flash_cmd, FlashCmd::SoftwareId | FlashCmd::CfiQuery);
        match self.flash_cycles {
            0 => {
                // 1st Bus Write Cycle
                if addr == 0x5555 && val == 0xAA {
                    self.flash_cycles += 1;
                } else if val == 0xF0 {
                    // Software ID Exit / CFI Exit
                    self.flash_cmd = FlashCmd::Normal;
                }
            }
            1 | 4 => {
                // 2nd Bus Write Cycle / 5th Bus Write Cycle
                if addr == 0x2AAA && val == 0x55 {
                    self.flash_cycles += 1;
                }
            }
            2 => {
                // 3rd Bus Write Cycle
                if addr != 0x5555 {
                    return;
                }
                match val {
                    0xA0 => {
                        // Byte-Program
                        self.flash_cmd = FlashCmd::ByteProgram;
                        self.flash_cycles += 1;
                    }
                    0x80 => {
                        self.flash_cycles += 1;
                    }
                    0x90 => {
                        // Software ID Entry
                        self.flash_cmd = FlashCmd::SoftwareId;
                        self.flash_cycles = 0;
                    }
                    0x98 => {
                        // CFI Query Entry
                        self.flash_cmd = FlashCmd::CfiQuery;
                        self.flash_cycles = 0;
                    }
                    0xF0 => {
                        // Software ID Exit / CFI Exit
                        self.flash_cmd = FlashCmd::Normal;
                        self.flash_cycles = 0;
                    }
                    _ => {}
                }
            }
            3 => {
                // 4th Bus Write Cycle
                if self.flash_cmd == FlashCmd::ByteProgram {
                    self.flash_cmd = FlashCmd::Normal;
                    self.flash_cycles = 0;
                    self.flash[(addr as usize) & (FLASH_SIZE - 1)] = val;
                } else if addr == 0x5555 && val == 0xAA {
                    self.flash_cycles += 1;
                }
            }
            5 => {
                // 6th Bus Write Cycle
                match val {
                    0x10 if addr == 0x5555 => {
                        // Chip-Erase
                        self.flash.fill(0xFF);
                    }
                    0x30 => {
                        // 4 KiB Sector-Erase
                        let sector = (addr as usize) & 0x1FF000;
                        self.flash[sector..sector + 0x1000].fill(0xFF);
                    }
                    0x50 => {
                        // 64 KiB Block-Erase
                        let block = (addr as usize) & 0x1F0000;
                        self.flash[block..block + 0x10000].fill(0xFF);
                    }
                    _ => {}
                }
                self.flash_cmd = FlashCmd::Normal;
                self.flash_cycles = 0;
            }
            _ => {
                self.flash_cycles = 0;
            }
        }
        let is_info = matches!(self.flash_cmd, FlashCmd::SoftwareId | FlashCmd::CfiQuery);
        if was_info != is_info {
            self.refresh_pages();
        }
    }

    /// Advance hardware timers by 400-cycle ticks.
    pub fn update_timers(&mut self, ticks: u32) {
        // Update main timer counter
        self.ram[registers::MTCT as usize] = self.ram[registers::MTCT as usize].wrapping_add(1);

        // Check for timer interrupts
        let stcon = self.ram[registers::STCON as usize];
        let tier = self.ram[registers::TIER as usize];

        for i in 0..4 {
            if (stcon & (1 << i)) != 0 {
                self.timer_counters[i] += ticks;
                if self.timer_counters[i] >= 0x100 {
                    self.timer_counters[i] = self.ram[registers::ST1LD as usize + i] as u32;
                    if (tier & (1 << i)) != 0 {
                        self.ram[registers::TISR as usize] |= 1 << i;
                        self.ram[registers::SYSCON as usize] &= 0xF7;
                    }
                }
            }
        }

        // Counter timer (CT): controlled by STCTCON bit 4
        let stctcon = self.ram[registers::STCTCON as usize];
        if (stctcon & 0x10) != 0 {
            self.timer_counters[4] += ticks;
            if self.timer_counters[4] >= 0x1000 {
                self.timer_counters[4] = self.ram[registers::CTLD as usize] as u32;
                if (self.ram[registers::IER as usize] & 0x02) != 0 {
                    self.ram[registers::ISR as usize] |= 0x02;
                    self.ram[registers::SYSCON as usize] &= 0xF7;
                }
            }
        }
    }

    /// Advance real-time clock by one second.
    ///
    /// Called once per second (every 60 frames at 60 FPS).
    /// Controlled by STCTCON bit 6 (RTC enable); alarm matching by bit 5.
    pub fn update_rtc(&mut self) {
        let stctcon = self.ram[registers::STCTCON as usize];
        if (stctcon & 0x40) == 0 {
            return;
        }

        // Increment seconds; cascade overflows through minutes, hours, days
        if self.ram[registers::RTCSEC as usize] < 59 {
            self.ram[registers::RTCSEC as usize] += 1;
        } else {
            self.ram[registers::RTCSEC as usize] = 0;
            if self.ram[registers::RTCMIN as usize] < 59 {
                self.ram[registers::RTCMIN as usize] += 1;
            } else {
                self.ram[registers::RTCMIN as usize] = 0;
                if self.ram[registers::RTCHR as usize] < 23 {
                    self.ram[registers::RTCHR as usize] += 1;
                } else {
                    self.ram[registers::RTCHR as usize] = 0;
                    // 16-bit day counter split across RTCDAYL/RTCDAYH
                    let (day_l, overflow) =
                        self.ram[registers::RTCDAYL as usize].overflowing_add(1);
                    self.ram[registers::RTCDAYL as usize] = day_l;
                    if overflow {
                        self.ram[registers::RTCDAYH as usize] =
                            self.ram[registers::RTCDAYH as usize].wrapping_add(1) & 0x01;
                    }
                }
            }
        }

        // Alarm matching: check when STCTCON bit 5 is set
        if (stctcon & 0x20) != 0
            && self.ram[registers::RTCMIN as usize] == self.ram[registers::ALMMIN as usize]
            && self.ram[registers::RTCHR as usize] == self.ram[registers::ALMHR as usize]
            && self.ram[registers::RTCDAYL as usize] == self.ram[registers::ALMDAYL as usize]
            && self.ram[registers::RTCDAYH as usize] == self.ram[registers::ALMDAYH as usize]
        {
            self.ram[registers::ISR as usize] |= 0x01;
        }
    }

    /// Get flash command state for save states
    pub fn flash_cmd(&self) -> u8 {
        self.flash_cmd as u8
    }

    /// Get flash command cycles for save states
    pub fn flash_cycles(&self) -> u8 {
        self.flash_cycles
    }

    /// Restore flash command state from save state
    pub fn set_flash_state(&mut self, cmd: u8, cycles: u8) {
        self.flash_cmd = match cmd {
            1 => FlashCmd::ByteProgram,
            2 => FlashCmd::SoftwareId,
            3 => FlashCmd::CfiQuery,
            _ => FlashCmd::Normal,
        };
        self.flash_cycles = cycles;
        self.refresh_pages();
    }

    /// Get RAM slice for save states
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// Get mutable RAM slice
    pub fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.ram
    }
}

impl Memory {
    /// A CPU bus read: 256-byte page-table hit, zero-page RAM fast-path, or
    /// cold slow path (which handles `DATA1..DATA4` auto-increment).
    ///
    /// Kept `#[inline(never)]` so the 6502 interpreter stays well inside
    /// Cortex-A9's 32 KiB L1 instruction cache.
    #[inline(never)]
    pub fn get_byte(&mut self, address: u16) -> u8 {
        let base = unsafe { *self.read_pages.get_unchecked((address >> 8) as usize) };
        if base != 0 {
            return unsafe { *(base as *const u8).add((address & 0xFF) as usize) };
        }
        if address >= 0x000F && address < 0x0100 {
            return unsafe { *(self.ram_ptr as *const u8).add(address as usize) };
        }
        self.get_byte_slow(address)
    }

    /// Cold path for CPU bus reads: page 0 I/O registers (`DATA1..4` with
    /// auto-increment, `BK_*`), flash CFI/save windows, unmapped ROM, and
    /// active `picture_read` source pages.
    #[inline(never)]
    fn get_byte_slow(&mut self, address: u16) -> u8 {
        let value = self.read_slow(address);
        if address <= registers::DATA4 {
            self.after_direct_read(address);
        }
        value
    }

    /// Fetch a 16-bit immediate/address operand at `pc` in one page-table
    /// lookup whenever `pc` and `pc + 1` stay inside the same mapped page.
    #[inline(never)]
    pub(crate) fn fetch16_fast(&mut self, pc: u16) -> u16 {
        let off = (pc & 0xFF) as usize;
        if off != 0xFF {
            let base = unsafe { *self.read_pages.get_unchecked((pc >> 8) as usize) };
            if base != 0 {
                unsafe {
                    let p = (base as *const u8).add(off);
                    return u16::from_le_bytes([*p, *p.add(1)]);
                }
            }
        }
        let lo = self.get_byte(pc);
        let hi = self.get_byte(pc.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }

    /// Fast zero-page byte read (`0x0F..=0xFF` is plain RAM; `0x00..=0x0E` is I/O).
    #[inline(always)]
    pub(crate) fn zp_read(&mut self, addr: u8) -> u8 {
        if addr >= 0x0F {
            unsafe { *(self.ram_ptr as *const u8).add(addr as usize) }
        } else {
            self.get_byte_slow(addr as u16)
        }
    }

    /// Fast zero-page byte write (`0x0F..=0xFF` is plain RAM; `0x00..=0x0E` is I/O).
    #[inline(always)]
    pub(crate) fn zp_write(&mut self, addr: u8, val: u8) {
        if addr >= 0x0F {
            unsafe { *(self.ram_ptr as *mut u8).add(addr as usize) = val };
        } else {
            self.write_slow(addr as u16, val);
        }
    }

    /// Fast zero-page 16-bit pointer read with 8-bit wrap (`($FF)` wraps to `$00`).
    #[inline(always)]
    pub(crate) fn zp_read16(&mut self, addr: u8) -> u16 {
        if addr >= 0x0F && addr < 0xFF {
            unsafe {
                let p = (self.ram_ptr as *const u8).add(addr as usize);
                u16::from_le_bytes([*p, *p.add(1)])
            }
        } else {
            let lo = self.get_byte_slow(addr as u16);
            let hi = self.get_byte_slow(addr.wrapping_add(1) as u16);
            u16::from_le_bytes([lo, hi])
        }
    }

    /// Direct page-1 stack read with no bounds check (`0x0100 | sp` < `RAM_SIZE`).
    #[inline(always)]
    pub(crate) fn stack_read_fast(&self, sp: u8) -> u8 {
        unsafe { *(self.ram_ptr as *const u8).add(0x0100 | sp as usize) }
    }

    /// Direct page-1 stack write with no bounds check (`0x0100 | sp` < `RAM_SIZE`).
    #[inline(always)]
    pub(crate) fn stack_write_fast(&mut self, sp: u8, val: u8) {
        unsafe { *(self.ram_ptr as *mut u8).add(0x0100 | sp as usize) = val };
    }

    /// Auto-increment a DMA address register after a window read.
    #[inline(never)]
    fn after_direct_read(&mut self, address: u16) {
        let channel = address as usize;
        if self.ram[registers::INCR as usize] & (1 << channel) != 0 {
            self.increment_address(channel);
        }
    }
}

/// The reference `mos6502` core, used by the parity tests, sees the same bus.
#[cfg(test)]
impl Bus for Memory {
    #[inline]
    fn get_byte(&mut self, address: u16) -> u8 {
        Memory::get_byte(self, address)
    }

    #[inline]
    fn set_byte(&mut self, address: u16, value: u8) {
        self.write(address, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtc_rollover_tolerates_guest_written_day_high_bits() {
        let mut memory = Memory::new();
        memory.ram[registers::STCTCON as usize] = 0x40;
        memory.ram[registers::RTCSEC as usize] = 59;
        memory.ram[registers::RTCMIN as usize] = 59;
        memory.ram[registers::RTCHR as usize] = 23;
        memory.ram[registers::RTCDAYL as usize] = 0xFF;
        memory.ram[registers::RTCDAYH as usize] = 0xFF;
        memory.update_rtc();
        assert_eq!(memory.ram[registers::RTCDAYH as usize], 0);
    }

    #[test]
    fn direct_bus_reads_advance_enabled_channel() {
        let mut memory = Memory::new();
        memory.init();
        memory.ram[registers::ADDR1L as usize] = 0x00;
        memory.ram[registers::ADDR1M as usize] = 0x01;
        memory.ram[registers::ADDR1H as usize] = 0x00;
        memory.ram[0x100] = 0x12;
        memory.ram[0x101] = 0x34;

        assert_eq!(Bus::get_byte(&mut memory, registers::DATA1), 0x12);
        assert_eq!(Bus::get_byte(&mut memory, registers::DATA1), 0x34);
        assert_eq!(memory.ram[registers::ADDR1L as usize], 0x02);
    }

    #[test]
    fn direct_bus_reads_do_not_advance_disabled_channel() {
        let mut memory = Memory::new();
        memory.init();
        memory.ram[registers::INCR as usize] = 0;
        memory.ram[registers::ADDR1L as usize] = 0x00;
        memory.ram[registers::ADDR1M as usize] = 0x01;
        memory.ram[0x100] = 0x56;

        assert_eq!(Bus::get_byte(&mut memory, registers::DATA1), 0x56);
        assert_eq!(Bus::get_byte(&mut memory, registers::DATA1), 0x56);
        assert_eq!(memory.ram[registers::ADDR1L as usize], 0x00);
    }

    #[test]
    fn idle_countdown_cannot_reach_the_power_off_request() {
        let mut memory = Memory::new();
        memory.init();

        memory.write(0x2028, 5);
        assert_eq!(
            memory.ram[0x2028], 5,
            "ordinary countdown values pass through"
        );
        memory.write(0x2028, 1);
        assert_eq!(memory.ram[0x2028], 1);

        // The OS decrements this once a second and raises the power-off request
        // (0x201E bit 4) when it reaches zero; wrap it instead so a game is never
        // interrupted by the handheld trying to switch itself off.
        memory.write(0x2028, 0);
        assert_eq!(memory.ram[0x2028], 0xFF);
    }

    /// The inline read table must never disagree with the banked translate for
    /// any address, including after a bank register write and after loading a ROM.
    #[test]
    fn page_table_matches_physical_mapping_for_every_bank() {
        let mut mem = Memory::new();
        mem.init();
        mem.ram[0x1234] = 0x5A;
        mem.flash[0x800] = 0xA5;
        mem.load_rom_8(&[0x11; 16]);
        mem.load_rom_e(&[0x22; 16]);

        // Bank 5 pointed at the flash window, bank 6 at RAM, bank 7 at the font
        // ROM, bank 8 at the OS ROM and bank 9 at the wrapping save window.
        mem.set_bank(5, 0x200000);
        mem.set_bank(6, 0x1);
        mem.set_bank(7, 0x800000);
        mem.set_bank(8, 0xE00000);
        mem.set_bank(9, 0x200000 + (0x200000 - 0x8000) / 0x1000);

        for bank in 0..16u32 {
            for offset in [0u32, 0x800, 0xFFF] {
                let addr = (bank * 0x1000 + offset) as u16;
                if addr < 0x1000 || (0x0300..=0x03FF).contains(&addr) {
                    continue;
                }
                let fast = mem.read(addr);
                let slow = mem.read_slow(addr);
                assert_eq!(fast, slow, "bank {bank} offset {offset:#x}");
            }
        }
    }

    #[test]
    fn flash_program_and_sector_erase_do_not_corrupt_cartridge_code_and_round_trip_sram() {
        let mut mem = Memory::new();
        mem.init();
        // Cartridge executable sits at 0x00D000..0x025000 (phys 0x20D000..0x225000).
        mem.flash[0x00D000..0x015000].fill(0xEA); // NOPs
        mem.set_gam_flash_end(0x025000);
        mem.refresh_pages();

        let issue_flash_byte = |m: &mut Memory, raw_addr: u32, val: u8| {
            m.write_physical(0x205555, 0xAA);
            m.write_physical(0x202AAA, 0x55);
            m.write_physical(0x205555, 0xA0);
            m.write_physical(0x200000 + raw_addr, val);
        };
        let issue_sector_erase = |m: &mut Memory, raw_addr: u32| {
            m.write_physical(0x205555, 0xAA);
            m.write_physical(0x202AAA, 0x55);
            m.write_physical(0x205555, 0x80);
            m.write_physical(0x205555, 0xAA);
            m.write_physical(0x202AAA, 0x55);
            m.write_physical(0x200000 + raw_addr, 0x30);
        };

        // Erase & program OS filesystem sectors 0x005000, 0x0080FF, 0x00B000, and 0x1FF000:
        issue_sector_erase(&mut mem, 0x005000);
        issue_sector_erase(&mut mem, 0x00B000);
        issue_flash_byte(&mut mem, 0x005000, 0xC0);
        issue_flash_byte(&mut mem, 0x0080FF, 0x03);
        issue_flash_byte(&mut mem, 0x00BFF0, 0x02);
        issue_flash_byte(&mut mem, 0x1FF123, 0x5A);
        // Also program one overflow save sector above the .gam end (0x1F0000):
        issue_flash_byte(&mut mem, 0x1F0004, 0x7E);

        // Cartridge code at 0x00D000 and 0x013000 MUST remain 100% untouched (0xEA):
        assert!(mem.flash[0x00D000..0x015000].iter().all(|&b| b == 0xEA));
        // Readback through both read_physical and banked fast-page reads must match:
        assert_eq!(mem.read_physical(0x205000), 0xC0);
        assert_eq!(mem.read_physical(0x2080FF), 0x03);
        assert_eq!(mem.read_physical(0x20BFF0), 0x02);
        assert_eq!(mem.read_physical(0x3FF123), 0x5A);
        mem.set_bank(5, 0x205);
        assert_eq!(mem.read(0x5000), 0xC0);
        mem.set_bank(5, 0x3FF);
        assert_eq!(mem.read(0x5123), 0x5A);

        // Export battery SRAM and round-trip into a fresh Memory:
        let sram = mem.export_battery_sram();
        assert_eq!(sram.len(), BATTERY_SRAM_LEN + 0x1002);
        let mut mem2 = Memory::new();
        mem2.load_battery_sram(&sram);
        mem2.reset_game();
        assert_eq!(mem2.read_physical(0x205000), 0xC0);
        assert_eq!(mem2.read_physical(0x2080FF), 0x03);
        assert_eq!(mem2.read_physical(0x20BFF0), 0x02);
        assert_eq!(mem2.read_physical(0x3FF123), 0x5A);
        assert_eq!(mem2.read_physical(0x3F0004), 0x7E);

        // Torn 32 KiB legacy dump is ignored cleanly:
        let mut mem3 = Memory::new();
        mem3.load_battery_sram(&vec![0x11; 0x8000]);
        assert!(mem3.flash.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn page_three_uses_os_rom_vector_page_when_loaded() {
        let mut memory = Memory::new();
        let mut rom = vec![0; ROME_SIZE];
        rom[0x1FFF42] = 0xA5;
        memory.load_rom_e(&rom);

        assert_eq!(memory.read(0x0342), 0xA5);
        memory.write(0x0342, 0x5A);
        assert_eq!(memory.read(0x0342), 0xA5);
    }
}
