// SPDX-License-Identifier: Apache-2.0

// Intel 82540EM (e1000) register offsets and bit definitions.
// Reference: Intel PCI/PCI-X Family of Gigabit Ethernet Controllers SDM (317453)

// Device identity
pub const E1000_VENDOR_ID: u16 = 0x8086;
pub const E1000_DEVICE_ID: u16 = 0x100E; // 82540EM
pub const E1000_REVISION_ID: u8 = 0x03;
// Match QEMU's subsystem IDs — the Windows Intel driver checks these
pub const E1000_SUBSYSTEM_VENDOR_ID: u16 = 0x1AF4;
pub const E1000_SUBSYSTEM_ID: u16 = 0x1100;

// BAR 0: 128 KB MMIO
pub const E1000_BAR_SIZE: u64 = 0x20000;
pub const E1000_BAR_ALIGNMENT: u64 = 0x20000;

// BAR 1: 64-byte IO port region (indirect register access)
pub const E1000_IO_BAR_SIZE: u64 = 64;
pub const IOADDR: u64 = 0x00; // Write MMIO register offset here
pub const IODATA: u64 = 0x04; // Read/write data for register at IOADDR

// Register offsets (byte offsets, divide by 4 for mac_reg index)
pub const CTRL: u32 = 0x0000;
pub const CTRL_DUP: u32 = 0x0004; // CTRL duplicate (shadow) — some drivers write reset here
pub const STATUS: u32 = 0x0008;
pub const EECD: u32 = 0x0010;
pub const EERD: u32 = 0x0014;
pub const CTRL_EXT: u32 = 0x0018;
pub const MDIC: u32 = 0x0020;
pub const FCAL: u32 = 0x0028;
pub const FCAH: u32 = 0x002C;
pub const FCT: u32 = 0x0030;
pub const VET: u32 = 0x0038;
pub const ICR: u32 = 0x00C0;
pub const ITR: u32 = 0x00C4;
pub const ICS: u32 = 0x00C8;
pub const IMS: u32 = 0x00D0;
pub const IMC: u32 = 0x00D8;
pub const RCTL: u32 = 0x0100;
pub const FCTTV: u32 = 0x0170;
pub const TCTL: u32 = 0x0400;
pub const TIPG: u32 = 0x0410;
pub const RDBAL: u32 = 0x2800;
pub const RDBAH: u32 = 0x2804;
pub const RDLEN: u32 = 0x2808;
pub const RDH: u32 = 0x2810;
pub const RDT: u32 = 0x2818;
pub const RDTR: u32 = 0x2820;
pub const RADV: u32 = 0x282C;
pub const TDBAL: u32 = 0x3800;
pub const TDBAH: u32 = 0x3804;
pub const TDLEN: u32 = 0x3808;
pub const TDH: u32 = 0x3810;
pub const TDT: u32 = 0x3818;
pub const TIDV: u32 = 0x3820;
pub const TADV: u32 = 0x382C;
pub const MTA_BASE: u32 = 0x5200;
pub const MTA_END: u32 = 0x53FC;
pub const RAL0: u32 = 0x5400;
pub const RAH0: u32 = 0x5404;
pub const PBA: u32 = 0x1000;
// Statistics registers (read-to-clear)
pub const GPRC: u32 = 0x4074;   // Good Packets Received Count
pub const GPTC: u32 = 0x4080;   // Good Packets Transmitted Count
pub const GORCL: u32 = 0x4088;  // Good Octets Received Count Low
pub const GORCH: u32 = 0x408C;  // Good Octets Received Count High
pub const GOTCL: u32 = 0x4090;  // Good Octets Transmitted Count Low
pub const GOTCH: u32 = 0x4094;  // Good Octets Transmitted Count High
pub const TPR: u32 = 0x40D0;    // Total Packets Received
pub const TPT: u32 = 0x40D4;    // Total Packets Transmitted
pub const TORL: u32 = 0x40C0;   // Total Octets Received Low
pub const TORH: u32 = 0x40C4;   // Total Octets Received High
pub const TOTL: u32 = 0x40C8;   // Total Octets Transmitted Low
pub const TOTH: u32 = 0x40CC;   // Total Octets Transmitted High

pub const RXCSUM: u32 = 0x5000;
pub const MANC: u32 = 0x5820;

// CTRL register bits
pub const CTRL_FD: u32 = 1 << 0; // Full Duplex
pub const CTRL_ASDE: u32 = 1 << 5; // Auto-Speed Detection Enable
pub const CTRL_SLU: u32 = 1 << 6; // Set Link Up
pub const CTRL_FRCSPD: u32 = 1 << 11; // Force Speed
pub const CTRL_RST: u32 = 1 << 26; // Device Reset
pub const CTRL_VME: u32 = 1 << 30; // VLAN Mode Enable
pub const CTRL_PHY_RST: u32 = 1 << 31; // PHY Reset

// STATUS register bits
pub const STATUS_FD: u32 = 1 << 0; // Full Duplex
pub const STATUS_LU: u32 = 1 << 1; // Link Up
pub const STATUS_SPEED_1000: u32 = 0b11 << 6; // Speed 1000 Mb/s

// EERD register bits
pub const EERD_START: u32 = 1 << 0;
pub const EERD_DONE: u32 = 1 << 4;
pub const EERD_ADDR_SHIFT: u32 = 8;
pub const EERD_ADDR_MASK: u32 = 0xFF << EERD_ADDR_SHIFT;
pub const EERD_DATA_SHIFT: u32 = 16;

// ICR (Interrupt Cause Read) bits
pub const ICR_TXDW: u32 = 1 << 0; // TX Descriptor Written Back
pub const ICR_TXQE: u32 = 1 << 1; // TX Queue Empty
pub const ICR_LSC: u32 = 1 << 2; // Link Status Change
pub const ICR_RXDMT0: u32 = 1 << 4; // RX Descriptor Minimum Threshold
pub const ICR_RXT0: u32 = 1 << 7; // RX Timer Interrupt
pub const ICR_MDAC: u32 = 1 << 9; // MDIO Access Complete

// RCTL register bits
pub const RCTL_EN: u32 = 1 << 1; // Receiver Enable
pub const RCTL_SBP: u32 = 1 << 2; // Store Bad Packets
pub const RCTL_UPE: u32 = 1 << 3; // Unicast Promiscuous
pub const RCTL_MPE: u32 = 1 << 4; // Multicast Promiscuous
pub const RCTL_BAM: u32 = 1 << 15; // Broadcast Accept Mode
pub const RCTL_BSIZE_SHIFT: u32 = 16;
pub const RCTL_BSIZE_MASK: u32 = 0x3 << RCTL_BSIZE_SHIFT;
pub const RCTL_BSEX: u32 = 1 << 25; // Buffer Size Extension
pub const RCTL_SECRC: u32 = 1 << 26; // Strip Ethernet CRC

// TCTL register bits
pub const TCTL_EN: u32 = 1 << 1; // Transmit Enable
pub const TCTL_PSP: u32 = 1 << 3; // Pad Short Packets

// TX descriptor command bits
pub const TXD_CMD_EOP: u8 = 1 << 0; // End Of Packet
pub const TXD_CMD_IFCS: u8 = 1 << 1; // Insert FCS
pub const TXD_CMD_RS: u8 = 1 << 3; // Report Status
pub const TXD_CMD_DEXT: u8 = 1 << 5; // Descriptor Extension (context OR extended-data)

// Extended descriptor DTYP field — bit 20 of the dword at descriptor offset 8.
// In our TxDesc that maps to bit 4 of the `cso` byte.
pub const TXD_DTYP_DATA_MASK: u8 = 0x10; // cso byte bit 4 = data descriptor when DEXT=1

// TX/RX descriptor status bits
pub const TXD_STAT_DD: u8 = 1 << 0; // Descriptor Done
pub const TXD_STAT_EC: u8 = 1 << 1; // Excessive Collisions / error
pub const RXD_STAT_DD: u8 = 1 << 0;
pub const RXD_STAT_EOP: u8 = 1 << 1;
pub const RXD_STAT_IXSM: u8 = 1 << 2; // Ignore Checksum Indication
pub const RXD_STAT_UDPCS: u8 = 1 << 4; // UDP checksum calculated
pub const RXD_STAT_TCPCS: u8 = 1 << 5; // TCP checksum calculated
pub const RXD_STAT_IPCS: u8 = 1 << 6; // IP checksum calculated

// RAH register bits
pub const RAH_AV: u32 = 1 << 31; // Address Valid

// MDIC register bits (return sane PHY defaults)
pub const MDIC_DATA_MASK: u32 = 0xFFFF;
pub const MDIC_REGADD_SHIFT: u32 = 16;
pub const MDIC_REGADD_MASK: u32 = 0x1F << MDIC_REGADD_SHIFT;
pub const MDIC_PHYADD_SHIFT: u32 = 21;
pub const MDIC_OP_READ: u32 = 0x2 << 26;
pub const MDIC_READY: u32 = 1 << 28;
pub const MDIC_INT_EN: u32 = 1 << 29;
pub const MDIC_ERROR: u32 = 1 << 30;

// PHY (M88E1011) register indices
pub const PHY_CTRL: u32 = 0;
pub const PHY_STATUS: u32 = 1;
pub const PHY_ID1: u32 = 2;
pub const PHY_ID2: u32 = 3;
pub const PHY_AUTONEG_ADV: u32 = 4;
pub const PHY_LP_ABILITY: u32 = 5;
pub const PHY_AUTONEG_EXP: u32 = 6;
pub const PHY_1000T_CTRL: u32 = 9;
pub const PHY_1000T_STATUS: u32 = 10;
pub const PHY_EXT_STATUS: u32 = 15;
pub const M88_PHY_SPEC_CTRL: u32 = 16;
pub const M88_PHY_SPEC_STATUS: u32 = 17;
pub const M88_EXT_PHY_SPEC_CTRL: u32 = 20;
pub const M88_EXT_PHY_SPEC_STATUS: u32 = 21;

pub fn reg_index(offset: u32) -> usize {
    (offset as usize) >> 2
}

pub fn reg_name(offset: u32) -> &'static str {
    match offset {
        CTRL => "CTRL",
        CTRL_DUP => "CTRL_DUP",
        STATUS => "STATUS",
        EECD => "EECD",
        EERD => "EERD",
        CTRL_EXT => "CTRL_EXT",
        MDIC => "MDIC",
        ICR => "ICR",
        ITR => "ITR",
        ICS => "ICS",
        IMS => "IMS",
        IMC => "IMC",
        RCTL => "RCTL",
        TCTL => "TCTL",
        TIPG => "TIPG",
        RDBAL => "RDBAL",
        RDBAH => "RDBAH",
        RDLEN => "RDLEN",
        RDH => "RDH",
        RDT => "RDT",
        RDTR => "RDTR",
        RADV => "RADV",
        TDBAL => "TDBAL",
        TDBAH => "TDBAH",
        TDLEN => "TDLEN",
        TDH => "TDH",
        TDT => "TDT",
        TIDV => "TIDV",
        TADV => "TADV",
        RAL0 => "RAL0",
        RAH0 => "RAH0",
        PBA => "PBA",
        MANC => "MANC",
        FCAL => "FCAL",
        FCAH => "FCAH",
        FCT => "FCT",
        VET => "VET",
        FCTTV => "FCTTV",
        o if (MTA_BASE..=MTA_END).contains(&o) => "MTA",
        _ => "???",
    }
}

pub fn rx_buffer_size(rctl: u32) -> usize {
    let bsize_field = (rctl & RCTL_BSIZE_MASK) >> RCTL_BSIZE_SHIFT;
    let bsex = (rctl & RCTL_BSEX) != 0;
    match (bsize_field, bsex) {
        (0, false) | (0, true) => 2048,
        (1, false) => 1024,
        (2, false) => 512,
        (3, false) => 256,
        (1, true) => 16384,
        (2, true) => 8192,
        (3, true) => 4096,
        _ => unreachable!(),
    }
}
