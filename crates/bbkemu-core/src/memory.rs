//! Memory bus with bank switching and hardware register handling

#[cfg(test)]
use mos6502::memory::Bus;

/// Physical memory map constants
pub const RAM_SIZE: usize = 0x8000; // 32 KiB
pub const FLASH_SIZE: usize = 0x200000; // 2 MiB
pub const ROM8_SIZE: usize = 0x200000; // 2 MiB (font ROM)
pub const ROME_SIZE: usize = 0x200000; // 2 MiB (OS ROM)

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
    ///
    /// A game that saves to SRAM issues a handful per save; a mis-parsed command
    /// sequence can turn into a block erase (128 KiB of `fill`) per frame, which
    /// is invisible in the CPU cycle count but expensive on a real CPU. The HUD
    /// shows the per-frame delta so that case is measurable on hardware.
    pub(crate) flash_writes: u64,
    /// Timer counters
    timer_counters: [u32; 5],
    /// Pending, signature-verified game/firmware bitmap compatibility call.
    pub(crate) picture_read: Option<crate::save::PictureReadState>,
    /// Transient read view: enabled for a single firmware source instruction only.
    pub(crate) picture_read_enabled: bool,
    /// First byte of each 4 KiB bank's mapped window, for the inline read path.
    ///
    /// A bank whose bytes are not one contiguous, live allocation from its base
    /// (the flash save window that wraps at the end of the chip, a ROM that was
    /// never loaded, banked I/O) is marked in `slow_banks` instead and always
    /// takes [`Memory::read_slow`]. Rebuilt by [`Memory::refresh_pages`]
    /// wherever a mapping can change.
    page_base: [usize; 16],
    /// Bit `i` set: bank `i` must use the slow path for reads.
    slow_banks: u16,
    /// Bit `i` set: bank `i` is RAM that may be stored to with a plain write.
    writable_banks: u16,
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
            timer_counters: [0; 5],
            picture_read: None,
            picture_read_enabled: false,
            page_base: [0; 16],
            slow_banks: u16::MAX,
            writable_banks: 0,
        };
        memory.refresh_pages();
        memory
    }

    /// Reset a game session while retaining firmware and the persisted SRAM window.
    pub(crate) fn reset_game(&mut self) {
        self.ram.fill(0);
        self.flash[0x8000..].fill(0xFF);
        self.bank_switch = BankSwitch::new();
        self.flash_cmd = FlashCmd::Normal;
        self.flash_cycles = 0;
        self.timer_counters = [0; 5];
        self.picture_read = None;
        self.picture_read_enabled = false;
        self.refresh_pages();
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

    /// Read a byte from memory.
    ///
    /// A 6502 instruction touches memory three to five times, so this is the
    /// hottest function in the emulator. On the Vita the out-of-line call and
    /// its register-save prologue cost more than the lookup itself (~20 cycles
    /// per access on a Cortex-A9), so the read is one table lookup plus a load
    /// for every ordinary bank, and only the side-effecting corners call out to
    /// [`Memory::read_slow`].
    #[inline(always)]
    pub fn read(&self, addr: u16) -> u8 {
        if addr < 0x1000 {
            // Pages 1-2 and 4-15 are plain RAM; page 3 is OS ROM when installed.
            if addr >= 0x0100 && (addr & 0xFF00) != 0x0300 {
                return self.ram[addr as usize];
            }
            return self.read_slow(addr);
        }
        let bank = (addr >> 12) as usize;
        // The picture-read view rewrites a handful of firmware source loads and
        // has to see the bytes before they are fetched.
        if (self.slow_banks & (1 << bank)) != 0 || self.picture_read_enabled {
            return self.read_slow(addr);
        }
        // SAFETY: `refresh_pages` only stores a base for a bank whose whole
        // 4 KiB window sits inside one live allocation, and flags every other
        // bank slow; the offset is masked into that window.
        unsafe { *((self.page_base[bank] as *const u8).add((addr & 0x0FFF) as usize)) }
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
    /// Same split as [`Memory::read`]: plain RAM stores inline, everything that
    /// has side effects (page 0 registers, the 0x2028 idle countdown, flash
    /// command sequences) goes through [`Memory::write_slow`].
    #[inline(always)]
    pub fn write(&mut self, addr: u16, val: u8) {
        if addr < 0x1000 {
            if addr >= 0x0100 && (addr & 0xFF00) != 0x0300 && addr != registers::PB {
                self.ram[addr as usize] = val;
                return;
            }
            return self.write_slow(addr, val);
        }
        let bank = (addr >> 12) as usize;
        // Only plain RAM banks are stored to inline; flash takes a command
        // sequence, ROM ignores writes, and the idle countdown at 0x2028 is
        // kept off zero by `write_physical`.
        if (self.writable_banks & (1 << bank)) != 0 && !self.picture_read_enabled {
            // SAFETY: as in `read`; `writable_banks` excludes any window that
            // holds a guarded address.
            unsafe { *((self.page_base[bank] as *mut u8).add((addr & 0x0FFF) as usize)) = val };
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
        self.ram[addr as usize] = val;

        // Disable audio channels when writing to PB register
        if addr == registers::PB {
            self.ram[addr as usize] = 0;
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

        // A bank register write repoints whole 4 KiB windows at once, so the
        // inline read table has to follow it. Refreshing here (rather than in
        // each arm) also covers a low/high address pair written back to back.
        if matches!(
            addr,
            registers::BK_SEL | registers::BK_ADRL | registers::BK_ADRH
        ) {
            self.refresh_pages();
        }
    }

    /// Rebuild [`Memory::page_base`] and the two bitmasks after a mapping change.
    ///
    /// Every bank is either one contiguous 4 KiB window inside a live
    /// allocation - then a plain base pointer serves reads (and, for RAM away
    /// from the guarded 0x2028 address, writes) - or it is pinned to the slow
    /// path: the flash save window wraps from the end of the chip back to its
    /// start, ROM windows may have no image at all, and anything else banked is
    /// not memory.
    pub fn refresh_pages(&mut self) {
        let ram = self.ram.as_ptr() as usize;
        let flash = self.flash.as_ptr() as usize;
        let rom_8 = self.rom_8.as_ref().map(|rom| rom.as_ptr() as usize);
        let rom_e = self.rom_e.as_ref().map(|rom| rom.as_ptr() as usize);
        let save_window = 0x200000 + (FLASH_SIZE as u32 - 0x8000);
        let mut slow = 0u16;
        let mut writable = 0u16;

        for bank in 0..16 {
            let phys = self.bank_switch.banks[bank] << 12;
            let base = if phys < RAM_SIZE as u32 {
                // RAM; 0x2000 holds the guarded idle countdown at 0x2028.
                if phys != 0x2000 {
                    writable |= 1 << bank;
                }
                ram + phys as usize
            } else if (0x200000..0x400000).contains(&phys) {
                if phys >= save_window {
                    slow |= 1 << bank;
                    0
                } else {
                    flash + (phys - 0x200000) as usize
                }
            } else if (0x800000..0xA00000).contains(&phys) {
                match rom_8 {
                    Some(base) => base + (phys - 0x800000) as usize,
                    None => {
                        slow |= 1 << bank;
                        0
                    }
                }
            } else if (0xE00000..0x1000000).contains(&phys) {
                match rom_e {
                    Some(base) => base + (phys - 0xE00000) as usize,
                    None => {
                        slow |= 1 << bank;
                        0
                    }
                }
            } else {
                slow |= 1 << bank;
                0
            };
            self.page_base[bank] = base;
        }

        self.slow_banks = slow;
        self.writable_banks = writable & !slow;
    }

    /// Point one 4 KiB bank at `physical` and rebuild the inline read table.
    pub fn set_bank(&mut self, bank: u8, physical: u32) {
        self.bank_switch.set(bank, physical);
        self.refresh_pages();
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
            self.ram[addr as usize] = val;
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
                // For save area (last 32KiB), rotate to front
                // Otherwise, read directly
                let actual_addr = if addr >= FLASH_SIZE as u32 - 0x8000 {
                    // Save area: rotate last 32KiB to front
                    (addr + 0x8000) % FLASH_SIZE as u32
                } else {
                    addr
                };
                self.flash[actual_addr as usize]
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
                    // Rotate last 32KiB to the front for save
                    let addr = (addr + 0x8000) % FLASH_SIZE as u32;
                    self.flash[addr as usize] = val;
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
                        // Sector-Erase
                        let addr = (addr + 0x8000) % FLASH_SIZE as u32;
                        let sector = addr & 0x1FF000;
                        for i in 0..0x1000 {
                            self.flash[(sector + i) as usize] = 0xFF;
                        }
                    }
                    0x50 => {
                        // Block-Erase
                        let addr = ((addr & 0x1F0000) + 0x8000) % FLASH_SIZE as u32;
                        for i in 0..0x8000 {
                            self.flash[(addr + i) as usize] = 0xFF;
                        }
                        let addr2 = (addr + 0x8000) % FLASH_SIZE as u32;
                        for i in 0..0x8000 {
                            self.flash[(addr2 + i) as usize] = 0xFF;
                        }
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
    /// A CPU bus read: `read`, plus the auto-increment of the direct-access
    /// channel when one of DATA1..DATA4 is read.
    #[inline(always)]
    pub fn get_byte(&mut self, address: u16) -> u8 {
        let value = self.read(address);
        // Only the four DMA windows auto-increment their address register.
        if address <= registers::DATA4 {
            self.after_direct_read(address);
        }
        value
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
