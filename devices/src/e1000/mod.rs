// SPDX-License-Identifier: Apache-2.0
//
// Intel 82540EM (e1000) NIC emulation for Cloud Hypervisor.

mod descriptors;
mod eeprom;
pub mod regs;
mod rx;
mod tx;

use std::any::Any;
use std::result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use anyhow::anyhow;
use log::{debug, info, warn};
use pci::{
    BarReprogrammingParams, MsixConfig, PCI_CONFIGURATION_ID, PciBarConfiguration,
    PciBarPrefetchable, PciBarRegionType, PciCapability, PciCapabilityId, PciClassCode,
    PciConfiguration, PciDevice, PciDeviceError, PciHeaderType, PciInterruptPin, PciSubclass,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use vm_allocator::{AddressAllocator, SystemAllocator};
use vm_device::interrupt::InterruptSourceGroup;
use vm_device::{BusDevice, Resource};
use vm_memory::bitmap::AtomicBitmap;
use vm_memory::{Address, GuestAddress, GuestAddressSpace, GuestMemoryAtomic, GuestMemoryMmap};
use vm_migration::{Migratable, MigratableError, Pausable, Snapshot, Snapshottable, Transportable};
use vmm_sys_util::eventfd::EventFd;

use self::eeprom::EepromController;
use self::regs::*;

type GuestMemoryMmapAtomic = GuestMemoryAtomic<GuestMemoryMmap<AtomicBitmap>>;

const REG_COUNT: usize = E1000_BAR_SIZE as usize / 4;
const MAX_RX_PACKET: usize = 16384;
const MSIX_TABLE_OFF: u64 = 0x10000; // MSI-X table at 64KB into BAR 0
const MSIX_PBA_OFF: u64 = 0x11000;   // MSI-X PBA at 68KB into BAR 0

#[derive(Debug, Error)]
pub enum E1000Error {
    #[error("Failed to retrieve PciConfigurationState")]
    RetrievePciConfigurationState(#[source] anyhow::Error),
}

#[derive(Copy, Clone)]
enum E1000Subclass {
    Ethernet = 0x00,
}

impl PciSubclass for E1000Subclass {
    fn get_register_value(&self) -> u8 {
        *self as u8
    }
}

#[derive(Serialize, Deserialize)]
pub struct E1000DeviceState {
    mac: [u8; 6],
}

const PHY_REG_COUNT: usize = 32;

pub struct E1000Device {
    id: String,
    mac: [u8; 6],
    mac_reg: Box<[u32; REG_COUNT]>,
    phy_reg: [u16; PHY_REG_COUNT],
    eeprom: EepromController,

    configuration: PciConfiguration,
    bar_regions: Vec<PciBarConfiguration>,

    msix_config: Option<Arc<Mutex<MsixConfig>>>,
    interrupt_source_group: Option<Arc<dyn InterruptSourceGroup>>,
    guest_memory: Option<GuestMemoryMmapAtomic>,
    tap: Option<net_util::Tap>,

    rx_thread: Option<thread::JoinHandle<()>>,
    rx_kill: Option<EventFd>,
    rx_tap: Option<net_util::Tap>,
    rx_channel: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    ioaddr: u32, // IO BAR indirect address register
    ims_active: Arc<AtomicBool>, // Set when driver writes IMS — gates RX thread interrupts
    tx_packets: u32, // TX packet counter for statistics registers
    rx_packets: u32, // RX packet counter
    tx_bytes: u64,
    rx_bytes: u64,
}

impl E1000Device {
    pub fn new(
        id: String,
        mac: [u8; 6],
        msix_config: Option<Arc<Mutex<MsixConfig>>>,
        snapshot: Option<&Snapshot>,
    ) -> Result<Self, E1000Error> {
        let pci_configuration_state = vm_migration::state_from_id(snapshot, PCI_CONFIGURATION_ID)
            .map_err(|e| {
            E1000Error::RetrievePciConfigurationState(anyhow!(
                "Failed to get PciConfigurationState from Snapshot: {e}"
            ))
        })?;

        let mut configuration = PciConfiguration::new(
            E1000_VENDOR_ID,
            E1000_DEVICE_ID,
            E1000_REVISION_ID,
            PciClassCode::NetworkController,
            &E1000Subclass::Ethernet,
            None,
            PciHeaderType::Device,
            E1000_SUBSYSTEM_VENDOR_ID,
            E1000_SUBSYSTEM_ID,
            None, // No MSI-X — 82540EM uses INTx
            pci_configuration_state,
        );

        // Enable memory space + bus mastering
        let command: [u8; 2] = [0x07, 0x00];
        let bar_reprogram = configuration.write_config_register(1, 0, &command);
        assert!(bar_reprogram.is_empty());

        // Set interrupt pin A
        configuration.set_irq(0, PciInterruptPin::IntA);

        // Set cache line size (required by Intel driver for DMA)
        // PCI config offset 0x0C = Cache Line Size (in 32-bit words)
        // 0x10 = 64-byte cache line (standard x86)
        let cls: [u8; 1] = [0x10];
        configuration.write_config_register(3, 0, &cls);

        // Add Power Management capability — the IO BAR only works when the
        // PCI Status register has the Capabilities List bit set.
        // Bytes: [cap_id=0x01 (PM), next_ptr=0x00 (filled by caller),
        //         PMC low=0x23 (v3, no PME), PMC high=0x00,
        //         PMCSR low=0x00 (D0), PMCSR high=0x00]
        // Note: cap_id and next_ptr are written by add_capability(), so the
        // bytes we provide start at the PMC field.
        struct PmCap;
        impl PciCapability for PmCap {
            fn bytes(&self) -> &[u8] {
                &[0x23, 0x00, 0x00, 0x00, 0x00, 0x00]
            }
            fn id(&self) -> PciCapabilityId {
                PciCapabilityId::PowerManagement
            }
        }
        configuration.add_capability(&PmCap).unwrap();

        let eeprom = EepromController::new(mac);

        let mut mac_reg = Box::new([0u32; REG_COUNT]);
        Self::init_regs(&mut mac_reg, &mac);

        let mut phy_reg = [0u16; PHY_REG_COUNT];
        Self::init_phy_regs(&mut phy_reg);

        Ok(E1000Device {
            id,
            mac,
            mac_reg,
            phy_reg,
            eeprom,
            configuration,
            bar_regions: vec![],
            msix_config,
            interrupt_source_group: None,
            guest_memory: None,
            tap: None,
            rx_thread: None,
            rx_kill: None,
            rx_tap: None,
            rx_channel: None,
            ioaddr: 0,
            ims_active: Arc::new(AtomicBool::new(false)),
            tx_packets: 0,
            rx_packets: 0,
            tx_bytes: 0,
            rx_bytes: 0,
        })
    }

    fn init_regs(mac_reg: &mut [u32; REG_COUNT], mac: &[u8; 6]) {
        // STATUS: Link Up, Full Duplex, 1000 Mb/s
        // STATUS must include GIO_MASTER_ENABLE (bit 19), ASDV (bits 9:8),
        // MTXCKOK (bit 10), and bit 31 — driver checks these post-reset.
        mac_reg[reg_index(STATUS)] = 0x80080783;

        // CTRL: Match QEMU's initial value (SWDPIN0|SWDPIN2|SPD_1000|SLU|FD)
        mac_reg[reg_index(CTRL)] = 0x00140241;

        // PBA: 48KB RX / 16KB TX packet buffer allocation
        mac_reg[reg_index(PBA)] = 0x00100030;

        // MANC: return 0 (management disabled)
        mac_reg[reg_index(MANC)] = 0;

        // RAL0/RAH0: MAC address
        mac_reg[reg_index(RAL0)] = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
        mac_reg[reg_index(RAH0)] = u32::from_le_bytes([mac[4], mac[5], 0, 0]) | RAH_AV;
    }

    fn init_phy_regs(phy: &mut [u16; PHY_REG_COUNT]) {
        phy[PHY_CTRL as usize] = 0x1140;
        // Bit 2: link up, bit 5: autoneg complete, bit 0/3/8/11/13/14: extended caps
        phy[PHY_STATUS as usize] = 0x796D;
        phy[PHY_ID1 as usize] = 0x0141;
        // M88E1011 model 2 rev 0 — matches QEMU exactly
        phy[PHY_ID2 as usize] = 0x0C20;
        phy[PHY_AUTONEG_ADV as usize] = 0x01E1;
        phy[PHY_LP_ABILITY as usize] = 0x45E1;
        phy[PHY_AUTONEG_EXP as usize] = 0x000F;
        phy[PHY_1000T_CTRL as usize] = 0x0300;
        phy[PHY_1000T_STATUS as usize] = 0x3C00;
        phy[PHY_EXT_STATUS as usize] = 0x3000;
        phy[M88_PHY_SPEC_CTRL as usize] = 0x0360;
        // 0x8000=speed 1000, 0x2000=FD, 0x0800=resolved, 0x0400=link
        phy[M88_PHY_SPEC_STATUS as usize] = 0xAC00;
        phy[M88_EXT_PHY_SPEC_CTRL as usize] = 0x0D60;
    }

    pub fn set_interrupt_source_group(&mut self, isg: Arc<dyn InterruptSourceGroup>) {
        self.interrupt_source_group = Some(isg);
    }

    pub fn set_irq_line(&mut self, irq: u8) {
        self.configuration.set_irq(irq, PciInterruptPin::IntA);
    }

    fn is_io_bar(&self, base: u64) -> bool {
        self.bar_regions
            .iter()
            .any(|bar| bar.addr() == base && bar.region_type() == PciBarRegionType::IoRegion)
    }

    pub fn set_guest_memory(&mut self, mem: GuestMemoryMmapAtomic) {
        self.guest_memory = Some(mem);
    }

    pub fn set_tap(&mut self, tap: net_util::Tap) {
        self.rx_tap = Some(tap.clone());
        self.tap = Some(tap);
    }

    pub fn start_rx_thread(&mut self) {
        let rx_tap = match self.rx_tap.take() {
            Some(t) => t,
            None => {
                warn!("e1000: no RX TAP fd, cannot start RX thread");
                return;
            }
        };

        let kill_evt = match EventFd::new(libc::EFD_NONBLOCK) {
            Ok(e) => e,
            Err(e) => {
                warn!("e1000: failed to create kill EventFd: {e}");
                return;
            }
        };
        let kill_fd = match kill_evt.try_clone() {
            Ok(e) => e,
            Err(e) => {
                warn!("e1000: failed to clone kill EventFd: {e}");
                return;
            }
        };

        let (tx_chan, rx_chan) = std::sync::mpsc::sync_channel::<Vec<u8>>(256);

        let isg = self.interrupt_source_group.clone();
        let ims_active = self.ims_active.clone();
        let handle = thread::Builder::new()
            .name("e1000_rx".to_string())
            .spawn(move || {
                rx_thread_fn(rx_tap, kill_fd, tx_chan, isg, ims_active);
            })
            .expect("e1000: failed to spawn RX thread");

        self.rx_thread = Some(handle);
        self.rx_kill = Some(kill_evt);
        self.rx_channel = Some(rx_chan);

        info!("e1000: RX thread started");
    }

    fn drain_rx_queue(&mut self) {
        let channel = match self.rx_channel.take() {
            Some(c) => c,
            None => return,
        };

        if let Some(mem_atomic) = &self.guest_memory {
            let mem = mem_atomic.memory();
            let mut combined_cause = 0u32;

            while let Ok(packet) = channel.try_recv() {
                let pkt_len = packet.len();
                let cause =
                    rx::receive_packet(&mut *self.mac_reg, &*mem, &packet, &self.mac);
                if cause != 0 {
                    self.rx_packets += 1;
                    self.rx_bytes += pkt_len as u64;
                }
                combined_cause |= cause;
            }

            self.rx_channel = Some(channel);

            if combined_cause != 0 {
                self.set_interrupt_cause(combined_cause);
            }
        } else {
            self.rx_channel = Some(channel);
        }
    }

    fn set_interrupt_cause(&mut self, cause: u32) {
        self.mac_reg[reg_index(ICR)] |= cause;
        self.update_interrupt();
    }

    fn update_interrupt(&self) {
        let icr = self.mac_reg[reg_index(ICR)];
        let ims = self.mac_reg[reg_index(IMS)];

        if let Some(isg) = &self.interrupt_source_group
            && icr & ims != 0
            && let Err(e) = isg.trigger(0)
        {
            debug!("e1000: failed to trigger interrupt: {e}");
        }
    }

    fn handle_ctrl_write(&mut self, val: u32) {
        let mut ctrl = val;

        // RST: just clear the bit, don't reinit anything.
        // QEMU: mac_reg[CTRL] = val & ~E1000_CTRL_RST
        // The driver expects all previously configured state to survive.
        ctrl &= !CTRL_RST;

        if ctrl & CTRL_PHY_RST != 0 {
            ctrl &= !CTRL_PHY_RST;
        }

        let old_ctrl = self.mac_reg[reg_index(CTRL)];
        self.mac_reg[reg_index(CTRL)] = ctrl;

        // Fire LSC on SLU transition from 0→1
        if ctrl & CTRL_SLU != 0 {
            self.mac_reg[reg_index(STATUS)] |= STATUS_LU;
            if old_ctrl & CTRL_SLU == 0 {
                self.set_interrupt_cause(ICR_LSC);
            }
        }
    }

    fn handle_mdic_write(&mut self, val: u32) {
        // Only PHY address 1 responds. Other addresses return with MDIC_ERROR.
        let phy_addr = (val >> MDIC_PHYADD_SHIFT) & 0x1F;
        let reg_addr = ((val & MDIC_REGADD_MASK) >> MDIC_REGADD_SHIFT) as usize;

        if phy_addr != 1 || reg_addr >= PHY_REG_COUNT {
            self.mac_reg[reg_index(MDIC)] = val | MDIC_READY | MDIC_ERROR;
        } else if val & MDIC_OP_READ != 0 {
            let data = u32::from(self.phy_reg[reg_addr]);
            self.mac_reg[reg_index(MDIC)] = (val & !MDIC_DATA_MASK) | data | MDIC_READY;
        } else {
            let phy_data = (val & MDIC_DATA_MASK) as u16;
            if reg_addr == PHY_CTRL as usize {
                self.set_phy_ctrl(phy_data);
            } else {
                self.phy_reg[reg_addr] = phy_data;
            }
            self.mac_reg[reg_index(MDIC)] = val | MDIC_READY;
        }

        // Fire MDAC interrupt if MDIC_INT_EN is set — unconditional, even on
        // the error paths above, so a driver polling for completion doesn't hang.
        if val & MDIC_INT_EN != 0 {
            self.set_interrupt_cause(ICR_MDAC);
        }
    }

    fn set_phy_ctrl(&mut self, val: u16) {
        let autoneg_en = val & (1 << 12) != 0;
        let anrestart = val & (1 << 9) != 0;

        // RESET (bit 15) and ANRESTART (bit 9) are self-clearing;
        // bits 0-5 reserved — matches QEMU set_phy_ctrl behavior
        let cleaned = val & !(0x3F | (1 << 15) | (1 << 9));
        self.phy_reg[PHY_CTRL as usize] = cleaned;

        // On autoneg restart, set link up and fire LSC interrupt — the Windows
        // driver waits for LSC to consider the link "up" and proceed with init.
        if autoneg_en && anrestart {
            self.mac_reg[reg_index(STATUS)] |= STATUS_LU;
            self.phy_reg[PHY_STATUS as usize] |= 0x0024; // AN_COMP | LINK_UP
            self.set_interrupt_cause(ICR_LSC);
        }
    }

    fn process_tx(&mut self) {
        let tctl = self.mac_reg[reg_index(TCTL)];
        if tctl & TCTL_EN == 0 {
            return;
        }

        let mem_atomic = match &self.guest_memory {
            Some(m) => m,
            None => return,
        };

        let mem = mem_atomic.memory();

        let mut tap_taken = match self.tap.take() {
            Some(t) => t,
            None => return,
        };
        let result = tx::process_tx(&mut *self.mac_reg, &*mem, &mut tap_taken);
        self.tap = Some(tap_taken);
        self.tx_packets += result.packets;
        self.tx_bytes += result.bytes;

        if result.interrupt_cause != 0 {
            self.set_interrupt_cause(result.interrupt_cause);
        }
    }

    fn write_register(&mut self, offset: u32, val: u32) {
        self.drain_rx_queue();
        match offset {
            CTRL | CTRL_DUP => self.handle_ctrl_write(val),
            STATUS => {} // read-only
            EERD => {
                self.mac_reg[reg_index(EERD)] = self.eeprom.read_eerd(val);
            }
            EECD => {
                self.eeprom.write_eecd(val);
            }
            MDIC => self.handle_mdic_write(val),

            ICR => {
                // Write-to-clear
                self.mac_reg[reg_index(ICR)] &= !val;
                self.update_interrupt();
            }
            ICS => {
                self.mac_reg[reg_index(ICR)] |= val;
                self.update_interrupt();
            }
            IMS => {
                self.mac_reg[reg_index(IMS)] |= val;
                if val != 0 {
                    self.ims_active.store(true, Ordering::Release);
                }
                self.update_interrupt();
            }
            IMC => {
                self.mac_reg[reg_index(IMS)] &= !val;
                self.update_interrupt();
            }

            RCTL => {
                self.mac_reg[reg_index(RCTL)] = val;
            }
            TCTL => {
                self.mac_reg[reg_index(TCTL)] = val;
                self.process_tx();
            }

            RDBAL => self.mac_reg[reg_index(RDBAL)] = val & !0xF,
            RDBAH => self.mac_reg[reg_index(RDBAH)] = val,
            RDLEN => self.mac_reg[reg_index(RDLEN)] = val & 0xFFF80, // 128-byte aligned
            RDH => self.mac_reg[reg_index(RDH)] = val & 0xFFFF,
            RDT => self.mac_reg[reg_index(RDT)] = val & 0xFFFF,

            TDBAL => self.mac_reg[reg_index(TDBAL)] = val & !0xF,
            TDBAH => self.mac_reg[reg_index(TDBAH)] = val,
            TDLEN => self.mac_reg[reg_index(TDLEN)] = val & 0xFFF80,
            TDH => self.mac_reg[reg_index(TDH)] = val & 0xFFFF,
            TDT => {
                self.mac_reg[reg_index(TDT)] = val & 0xFFFF;
                self.process_tx();
            }

            RAL0 => self.mac_reg[reg_index(RAL0)] = val,
            RAH0 => self.mac_reg[reg_index(RAH0)] = val | RAH_AV,

            // RXCSUM: accept writes silently but always return 0 on read.
            // We set IPCS|TCPCS|UDPCS in the RX descriptor status to indicate
            // the hardware validated checksums, so the driver doesn't need this.
            RXCSUM => {}

            // Store-only registers
            CTRL_EXT | FCAL | FCAH | FCT | VET | ITR | FCTTV | TIPG | RDTR | RADV | TIDV
            | TADV | MANC | PBA => {
                self.mac_reg[reg_index(offset)] = val;
            }

            // MTA range
            o if (MTA_BASE..=MTA_END).contains(&o) && o % 4 == 0 => {
                self.mac_reg[reg_index(o)] = val;
            }

            _ => {
                // Unknown register: store silently
                let idx = reg_index(offset);
                if idx < REG_COUNT {
                    self.mac_reg[idx] = val;
                }
            }
        }
    }

    fn read_register(&mut self, offset: u32) -> u32 {
        // Drain pending RX packets on every read — try_recv on an empty
        // channel is just an atomic load so this is nearly free, and it
        // ensures packets are in the ring before the driver's ISR/NAPI
        // polls descriptors after reading ICR.
        self.drain_rx_queue();

        let val = match offset {
            CTRL_DUP => self.mac_reg[reg_index(CTRL)], // shadow of CTRL
            STATUS => self.mac_reg[reg_index(STATUS)],
            EECD => self.eeprom.read_eecd(),
            ICR => {
                let v = self.mac_reg[reg_index(ICR)];
                self.mac_reg[reg_index(ICR)] = 0;
                self.update_interrupt();
                v
            }
            // QEMU: ICS reads return ICR value (Windows/VxWorks compat)
            ICS => self.mac_reg[reg_index(ICR)],
            // RXCSUM: always return 0 (no checksum offload)
            RXCSUM => 0,
            // Statistics: read-to-clear counters
            GPRC | TPR => {
                let v = self.rx_packets;
                self.rx_packets = 0;
                v
            }
            GPTC | TPT => {
                let v = self.tx_packets;
                self.tx_packets = 0;
                v
            }
            GORCL | TORL => {
                let v = self.rx_bytes as u32;
                self.rx_bytes = 0;
                v
            }
            GORCH | TORH => 0,
            GOTCL | TOTL => {
                let v = self.tx_bytes as u32;
                self.tx_bytes = 0;
                v
            }
            GOTCH | TOTH => 0,
            _ => {
                let idx = reg_index(offset);
                if idx < REG_COUNT {
                    self.mac_reg[idx]
                } else {
                    0
                }
            }
        };
        val
    }

    fn state(&self) -> E1000DeviceState {
        E1000DeviceState { mac: self.mac }
    }
}

const VNET_HDR_SIZE: usize = 12;

#[allow(clippy::needless_pass_by_value)]
fn rx_thread_fn(
    mut tap: net_util::Tap,
    kill_evt: EventFd,
    tx_chan: std::sync::mpsc::SyncSender<Vec<u8>>,
    interrupt: Option<Arc<dyn InterruptSourceGroup>>,
    ims_active: Arc<AtomicBool>,
) {
    use std::io::Read;
    use std::os::unix::io::AsRawFd;

    let epoll_fd = match epoll::create(true) {
        Ok(fd) => fd,
        Err(e) => {
            warn!("e1000: epoll_create failed: {e}");
            return;
        }
    };

    let tap_fd = tap.as_raw_fd();
    let kill_raw_fd = kill_evt.as_raw_fd();

    let _ = epoll::ctl(
        epoll_fd,
        epoll::ControlOptions::EPOLL_CTL_ADD,
        tap_fd,
        epoll::Event::new(epoll::Events::EPOLLIN, 0),
    );
    let _ = epoll::ctl(
        epoll_fd,
        epoll::ControlOptions::EPOLL_CTL_ADD,
        kill_raw_fd,
        epoll::Event::new(epoll::Events::EPOLLIN, 1),
    );

    let mut buf = vec![0u8; MAX_RX_PACKET];
    let mut events = vec![epoll::Event::new(epoll::Events::empty(), 0); 2];

    loop {
        let nfds = match epoll::wait(epoll_fd, -1, &mut events) {
            Ok(n) => n,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                warn!("e1000: epoll_wait failed: {e}");
                break;
            }
        };

        if events.iter().take(nfds).any(|ev| ev.data == 1) {
            break;
        }

        let mut queued = false;
        loop {
            match tap.read(&mut buf) {
                Ok(n) if n > VNET_HDR_SIZE => {
                    if tx_chan.try_send(buf[VNET_HDR_SIZE..n].to_vec()).is_err() {
                        debug!("e1000: RX channel full, dropping packet");
                    } else {
                        queued = true;
                    }
                }
                _ => break,
            }
        }
        if queued
            && ims_active.load(Ordering::Acquire)
            && let Some(ref isg) = interrupt
        {
            let _ = isg.trigger(0);
        }
    }

    // SAFETY: epoll_fd is a valid file descriptor we created above.
    unsafe { libc::close(epoll_fd) };
}

// BusDevice implementation
impl BusDevice for E1000Device {
    fn read(&mut self, base: u64, offset: u64, data: &mut [u8]) {
        self.read_bar(base, offset, data);
    }

    fn write(&mut self, base: u64, offset: u64, data: &[u8]) -> Option<Arc<Barrier>> {
        self.write_bar(base, offset, data)
    }
}

// PciDevice implementation
impl PciDevice for E1000Device {
    fn write_config_register(
        &mut self,
        reg_idx: usize,
        offset: u64,
        data: &[u8],
    ) -> (Vec<BarReprogrammingParams>, Option<Arc<Barrier>>) {
        (
            self.configuration
                .write_config_register(reg_idx, offset, data),
            None,
        )
    }

    fn read_config_register(&mut self, reg_idx: usize) -> u32 {
        self.configuration.read_reg(reg_idx)
    }

    fn allocate_bars(
        &mut self,
        _allocator: &mut SystemAllocator,
        mmio32_allocator: &mut AddressAllocator,
        _mmio64_allocator: &mut AddressAllocator,
        resources: Option<Vec<Resource>>,
    ) -> std::result::Result<Vec<PciBarConfiguration>, PciDeviceError> {
        let mut bars = Vec::new();
        let region_type = PciBarRegionType::Memory32BitRegion;
        let bar_id = 0;
        let region_size = E1000_BAR_SIZE;
        let restoring = resources.is_some();

        // Request allocation near the start of the 32-bit MMIO region.
        // CH's initial BAR address at the top of the region (0xe7fxxxxx) doesn't
        // get KVM MMIO exits unless Windows relocates it. Requesting a low address
        // ensures the BAR lands in the range where exits work from the start.
        let bar_addr = mmio32_allocator
            .allocate(
                Some(vm_memory::GuestAddress(0xc0080000)),
                region_size,
                Some(E1000_BAR_ALIGNMENT),
            )
            .or_else(|| mmio32_allocator.allocate(None, region_size, Some(E1000_BAR_ALIGNMENT)))
            .ok_or(PciDeviceError::IoAllocationFailed(region_size))?;

        let bar = PciBarConfiguration::default()
            .set_index(bar_id)
            .set_address(bar_addr.raw_value())
            .set_size(region_size)
            .set_region_type(region_type)
            .set_prefetchable(PciBarPrefetchable::NotPrefetchable);

        if !restoring {
            self.configuration
                .add_pci_bar(&bar)
                .map_err(|e| PciDeviceError::IoRegistrationFailed(bar_addr.raw_value(), e))?;
        }

        bars.push(bar);

        // BAR 1: IO port (64 bytes) — required by the Windows Intel driver
        let io_bar_id = 1;
        let io_region_size = 64u64;
        let io_bar_addr = _allocator
            .allocate_io_addresses(None, io_region_size, Some(io_region_size))
            .ok_or(PciDeviceError::IoAllocationFailed(io_region_size))?;

        let io_bar = PciBarConfiguration::default()
            .set_index(io_bar_id)
            .set_address(io_bar_addr.raw_value())
            .set_size(io_region_size)
            .set_region_type(PciBarRegionType::IoRegion);

        if !restoring {
            self.configuration
                .add_pci_bar(&io_bar)
                .map_err(|e| PciDeviceError::IoRegistrationFailed(io_bar_addr.raw_value(), e))?;
        }
        bars.push(io_bar);

        self.bar_regions.clone_from(&bars);

        Ok(bars)
    }

    fn free_bars(
        &mut self,
        _allocator: &mut SystemAllocator,
        mmio32_allocator: &mut AddressAllocator,
        _mmio64_allocator: &mut AddressAllocator,
    ) -> std::result::Result<(), PciDeviceError> {
        for bar in self.bar_regions.drain(..) {
            mmio32_allocator.free(GuestAddress(bar.addr()), bar.size());
        }
        Ok(())
    }

    fn move_bar(&mut self, old_base: u64, new_base: u64) -> result::Result<(), std::io::Error> {
        for bar in self.bar_regions.iter_mut() {
            if bar.addr() == old_base {
                *bar = bar.set_address(new_base);
            }
        }
        Ok(())
    }

    fn restore_bar_addr(&mut self, params: &BarReprogrammingParams) {
        self.configuration.restore_bar_addr(params);
    }

    fn read_bar(&mut self, base: u64, offset: u64, data: &mut [u8]) {
        if self.is_io_bar(base) {
            // IO BAR: indirect register access (IOADDR/IODATA)
            if offset + (data.len() as u64) > E1000_IO_BAR_SIZE {
                return;
            }
            let val = match offset & !0x3 {
                IOADDR => self.ioaddr,
                IODATA => self.read_register(self.ioaddr),
                _ => 0,
            };
            let val_bytes = val.to_le_bytes();
            let byte_offset = (offset as usize) & 0x3;
            let len = data.len().min(4 - byte_offset);
            data[..len].copy_from_slice(&val_bytes[byte_offset..byte_offset + len]);
            return;
        }

        // MMIO BAR
        if offset >= E1000_BAR_SIZE || data.len() > 4 {
            return;
        }

        // Route MSI-X table/PBA reads to MsixConfig
        if let Some(ref msix_config) = self.msix_config {
            if (MSIX_TABLE_OFF..MSIX_TABLE_OFF + 0x1000).contains(&offset) {
                msix_config
                    .lock()
                    .unwrap()
                    .read_table(offset - MSIX_TABLE_OFF, data);
                return;
            }
            if (MSIX_PBA_OFF..MSIX_PBA_OFF + 0x1000).contains(&offset) {
                msix_config
                    .lock()
                    .unwrap()
                    .read_pba(offset - MSIX_PBA_OFF, data);
                return;
            }
        }

        let reg_offset = (offset as u32) & !0x3;
        let val = self.read_register(reg_offset);
        let val_bytes = val.to_le_bytes();

        let byte_offset = (offset as usize) & 0x3;
        let len = data.len().min(4 - byte_offset);
        data[..len].copy_from_slice(&val_bytes[byte_offset..byte_offset + len]);
    }

    fn write_bar(
        &mut self,
        base: u64,
        offset: u64,
        data: &[u8],
    ) -> Option<Arc<Barrier>> {
        if self.is_io_bar(base) {
            // IO BAR: indirect register access (IOADDR/IODATA)
            if data.is_empty() || offset + (data.len() as u64) > E1000_IO_BAR_SIZE {
                return None;
            }
            let aligned = offset & !0x3;
            let byte_offset = (offset as usize) & 0x3;
            let mut val_bytes = match aligned {
                IOADDR => self.ioaddr.to_le_bytes(),
                IODATA => {
                    if data.len() < 4 {
                        self.read_register(self.ioaddr).to_le_bytes()
                    } else {
                        [0u8; 4]
                    }
                }
                _ => [0u8; 4],
            };
            let len = data.len().min(4 - byte_offset);
            val_bytes[byte_offset..byte_offset + len].copy_from_slice(&data[..len]);
            let val = u32::from_le_bytes(val_bytes);

            match aligned {
                IOADDR => self.ioaddr = val,
                IODATA => self.write_register(self.ioaddr, val),
                _ => {}
            }
            return None;
        }

        // MMIO BAR
        if offset >= E1000_BAR_SIZE || data.is_empty() {
            return None;
        }

        // Route MSI-X table/PBA writes to MsixConfig
        if let Some(ref msix_config) = self.msix_config {
            if (MSIX_TABLE_OFF..MSIX_TABLE_OFF + 0x1000).contains(&offset) {
                msix_config
                    .lock()
                    .unwrap()
                    .write_table(offset - MSIX_TABLE_OFF, data);
                return None;
            }
            if (MSIX_PBA_OFF..MSIX_PBA_OFF + 0x1000).contains(&offset) {
                msix_config
                    .lock()
                    .unwrap()
                    .write_pba(offset - MSIX_PBA_OFF, data);
                return None;
            }
        }

        let reg_offset = (offset as u32) & !0x3;

        // For sub-word writes, do a read-modify-write
        let mut val = if data.len() < 4 {
            self.mac_reg[reg_index(reg_offset)]
        } else {
            0
        };

        let byte_offset = (offset as usize) & 0x3;
        let mut val_bytes = val.to_le_bytes();
        let len = data.len().min(4 - byte_offset);
        val_bytes[byte_offset..byte_offset + len].copy_from_slice(&data[..len]);
        val = u32::from_le_bytes(val_bytes);

        self.write_register(reg_offset, val);
        None
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn id(&self) -> Option<String> {
        Some(self.id.clone())
    }
}

impl Pausable for E1000Device {}

impl Snapshottable for E1000Device {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn snapshot(&mut self) -> std::result::Result<Snapshot, MigratableError> {
        let mut snapshot = Snapshot::new_from_state(&self.state())?;
        snapshot.add_snapshot(self.configuration.id(), self.configuration.snapshot()?);
        Ok(snapshot)
    }
}

impl Transportable for E1000Device {}
impl Migratable for E1000Device {}

impl Drop for E1000Device {
    fn drop(&mut self) {
        if let Some(kill) = self.rx_kill.take() {
            let _ = kill.write(1);
        }
        if let Some(handle) = self.rx_thread.take() {
            let _ = handle.join();
        }
    }
}
