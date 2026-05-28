// SPDX-License-Identifier: Apache-2.0

// EEPROM emulation for the Intel 82540EM (e1000).
// The 82540EM uses a Microwire (93C46) serial EEPROM accessed via
// bit-banging the EECD register. We also support the EERD register
// for newer drivers that use it.

pub const EEPROM_SIZE: usize = 64;
pub const EEPROM_CHECKSUM_WORD: usize = 0x3F;
pub const EEPROM_CHECKSUM_TARGET: u16 = 0xBABA;

// EECD register bits
pub const EECD_SK: u32 = 1 << 0;  // Clock
pub const EECD_CS: u32 = 1 << 1;  // Chip Select
pub const EECD_DI: u32 = 1 << 2;  // Data In (host -> EEPROM)
pub const EECD_DO: u32 = 1 << 3;  // Data Out (EEPROM -> host)
const EECD_GNT: u32 = 1 << 7; // Grant EEPROM Access
const EECD_PRES: u32 = 1 << 8; // EEPROM Present

// Microwire opcodes (3-bit, MSB first)
const MW_OP_READ: u8 = 0b110;

#[derive(Debug, Clone, Copy, PartialEq)]
enum EepromState {
    Idle,
    ReceivingCommand,
    OutputtingData,
}

pub struct EepromController {
    pub data: [u16; EEPROM_SIZE],
    state: EepromState,
    eecd: u32,
    old_sk: bool,
    bits_in: u32,
    bits_in_count: u8,
    bits_out: u16,
    bits_out_count: u8,
}

impl EepromController {
    pub fn new(mac: [u8; 6]) -> Self {
        EepromController {
            data: build_eeprom(mac),
            state: EepromState::Idle,
            eecd: EECD_PRES | EECD_GNT,
            old_sk: false,
            bits_in: 0,
            bits_in_count: 0,
            bits_out: 0,
            bits_out_count: 0,
        }
    }

    pub fn read_eecd(&self) -> u32 {
        self.eecd
    }

    pub fn write_eecd(&mut self, val: u32) {
        let cs = (val & EECD_CS) != 0;
        let sk = (val & EECD_SK) != 0;
        let di = (val & EECD_DI) != 0;

        // Always grant access
        self.eecd = (val & !(EECD_DO | EECD_GNT | EECD_PRES)) | EECD_PRES | EECD_GNT;

        if !cs {
            self.state = EepromState::Idle;
            self.bits_in = 0;
            self.bits_in_count = 0;
            self.bits_out = 0;
            self.bits_out_count = 0;
            self.eecd &= !EECD_DO;
            self.old_sk = sk;
            return;
        }

        // Detect rising edge of SK
        let rising_edge = sk && !self.old_sk;
        self.old_sk = sk;

        if !rising_edge {
            return;
        }

        match self.state {
            EepromState::Idle => {
                // Start receiving on first DI=1 with CS high
                if di {
                    self.state = EepromState::ReceivingCommand;
                    self.bits_in = 1; // start bit
                    self.bits_in_count = 1;
                }
            }
            EepromState::ReceivingCommand => {
                self.bits_in = (self.bits_in << 1) | (di as u32);
                self.bits_in_count += 1;

                // For a 64-word EEPROM: start bit (1) + opcode (2) + address (6) = 9 bits
                if self.bits_in_count >= 9 {
                    let opcode = ((self.bits_in >> 6) & 0x3) as u8;
                    let addr = (self.bits_in & 0x3F) as usize;

                    // Reconstruct the 3-bit opcode including start bit
                    let full_opcode = (1 << 2) | opcode;

                    if full_opcode == MW_OP_READ && addr < EEPROM_SIZE {
                        self.bits_out = self.data[addr];
                        self.bits_out_count = 16;
                        self.state = EepromState::OutputtingData;
                        // DO is set on the NEXT rising edge, not this one
                        self.eecd &= !EECD_DO;
                    } else {
                        self.state = EepromState::Idle;
                    }
                }
            }
            EepromState::OutputtingData => {
                if self.bits_out_count > 0 {
                    if self.bits_out & 0x8000 != 0 {
                        self.eecd |= EECD_DO;
                    } else {
                        self.eecd &= !EECD_DO;
                    }
                    self.bits_out <<= 1;
                    self.bits_out_count -= 1;
                } else {
                    self.eecd &= !EECD_DO;
                    self.state = EepromState::Idle;
                }
            }
        }
    }

    pub fn read_eerd(&self, val: u32) -> u32 {
        if val & super::regs::EERD_START != 0 {
            let addr =
                ((val & super::regs::EERD_ADDR_MASK) >> super::regs::EERD_ADDR_SHIFT) as usize;
            let data = if addr < EEPROM_SIZE {
                self.data[addr]
            } else {
                0
            };
            (u32::from(data) << super::regs::EERD_DATA_SHIFT) | super::regs::EERD_DONE
        } else {
            0
        }
    }
}

pub fn build_eeprom(mac: [u8; 6]) -> [u16; EEPROM_SIZE] {
    // Full 64-word EEPROM template matching QEMU's e1000.
    // Source: QEMU hw/net/e1000.c e1000_eeprom_template[]
    #[rustfmt::skip]
    let mut eeprom: [u16; EEPROM_SIZE] = [
        0x0000, 0x0000, 0x0000, 0x0000,  0xffff, 0x0000, 0x0000, 0x0000,
        0x3000, 0x1000, 0x6403, 0x100e,  0x8086, 0x100e, 0x8086, 0x3040,
        0x0008, 0x2000, 0x7e14, 0x0048,  0x1000, 0x00d8, 0x0000, 0x2700,
        0x6cc9, 0x3150, 0x0722, 0x040b,  0x0984, 0x0000, 0xc000, 0x0706,
        0x1008, 0x0000, 0x0f04, 0x7fff,  0x4d01, 0xffff, 0xffff, 0xffff,
        0xffff, 0xffff, 0xffff, 0xffff,  0xffff, 0xffff, 0xffff, 0xffff,
        0x0100, 0x4000, 0x121c, 0xffff,  0xffff, 0xffff, 0xffff, 0xffff,
        0xffff, 0xffff, 0xffff, 0xffff,  0xffff, 0xffff, 0xffff, 0x0000,
    ];

    // Patch MAC address (words 0-2, little-endian pairs)
    eeprom[0] = u16::from_le_bytes([mac[0], mac[1]]);
    eeprom[1] = u16::from_le_bytes([mac[2], mac[3]]);
    eeprom[2] = u16::from_le_bytes([mac[4], mac[5]]);

    // Compute checksum so all 64 words sum to 0xBABA
    let sum: u16 = eeprom[..EEPROM_CHECKSUM_WORD]
        .iter()
        .fold(0u16, |acc, &w| acc.wrapping_add(w));
    eeprom[EEPROM_CHECKSUM_WORD] = EEPROM_CHECKSUM_TARGET.wrapping_sub(sum);

    eeprom
}
