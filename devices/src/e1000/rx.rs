// SPDX-License-Identifier: Apache-2.0

// Receive path for the e1000 device.

use log::{debug, warn};
use vm_memory::{Bytes, GuestAddress, GuestMemory};

use super::descriptors::RxDesc;
use super::regs::*;

pub fn receive_packet<M: GuestMemory>(
    mac_reg: &mut [u32],
    mem: &M,
    packet: &[u8],
    mac_addr: &[u8; 6],
) -> u32 {
    let rctl = mac_reg[reg_index(RCTL)];
    if rctl & RCTL_EN == 0 {
        return 0;
    }

    if !should_accept_packet(rctl, packet, mac_addr) {
        return 0;
    }

    let rdbal = mac_reg[reg_index(RDBAL)] as u64;
    let rdbah = mac_reg[reg_index(RDBAH)] as u64;
    let base = (rdbah << 32) | rdbal;
    let len = mac_reg[reg_index(RDLEN)] as u64;

    if len == 0 || base == 0 {
        return 0;
    }

    let ring_count = len / 16;
    let mut head = mac_reg[reg_index(RDH)];
    let tail = mac_reg[reg_index(RDT)];

    if head == tail {
        debug!("e1000: RX ring full, dropping packet");
        return 0;
    }

    let buf_size = rx_buffer_size(rctl);
    let fcs_len: usize = if rctl & RCTL_SECRC != 0 { 0 } else { 4 };
    let mut remaining = packet;
    let mut interrupt_cause = 0u32;

    while !remaining.is_empty() {
        if head == tail {
            warn!("e1000: RX ring exhausted mid-packet");
            break;
        }

        let desc_addr = GuestAddress(base + (head as u64) * 16);
        let desc: RxDesc = match mem.read_obj(desc_addr) {
            Ok(d) => d,
            Err(e) => {
                warn!("e1000: failed to read RX descriptor at {:#x}: {e}", desc_addr.0);
                break;
            }
        };

        let buf_addr = GuestAddress(desc.buffer_addr);
        let chunk_len = remaining.len().min(buf_size);

        if let Err(e) = mem.write_slice(&remaining[..chunk_len], buf_addr) {
            warn!("e1000: failed to write RX data at {:#x}: {e}", buf_addr.0);
            break;
        }

        remaining = &remaining[chunk_len..];
        let is_eop = remaining.is_empty();

        let reported_len = if is_eop {
            (chunk_len + fcs_len) as u16
        } else {
            chunk_len as u16
        };
        // Status bits: tell the Windows Intel driver that IP/TCP/UDP checksums
        // were validated by hardware and there were no errors. We don't set
        // IXSM because IXSM means "ignore all the IPCS/TCPCS/UDPCS bits", which
        // would cause the driver to fall through to its software validation
        // path on the (uncomputed) csum field.
        let mut rx_status =
            RXD_STAT_DD | RXD_STAT_IPCS | RXD_STAT_TCPCS | RXD_STAT_UDPCS;
        if is_eop {
            rx_status |= RXD_STAT_EOP;
        }

        let wb = RxDesc {
            buffer_addr: desc.buffer_addr,
            length: reported_len,
            csum: 0,
            status: rx_status,
            errors: 0,
            special: 0,
        };
        let _ = mem.write_obj(wb, desc_addr);

        head = (head + 1) % ring_count as u32;
    }

    mac_reg[reg_index(RDH)] = head;
    interrupt_cause |= ICR_RXT0;

    let ring_size = ring_count as u32;
    let avail = if tail >= head {
        tail - head
    } else {
        ring_size - head + tail
    };
    if ring_size > 0 && avail <= ring_size / 4 {
        interrupt_cause |= ICR_RXDMT0;
    }

    interrupt_cause
}

fn should_accept_packet(rctl: u32, packet: &[u8], mac_addr: &[u8; 6]) -> bool {
    if packet.len() < 6 {
        return false;
    }

    let dst = &packet[..6];

    // Broadcast
    if dst == [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF] {
        return (rctl & RCTL_BAM) != 0;
    }

    // Multicast (bit 0 of first octet set)
    if dst[0] & 1 != 0 {
        return (rctl & RCTL_MPE) != 0;
    }

    // Unicast: promiscuous or exact match
    if (rctl & RCTL_UPE) != 0 {
        return true;
    }

    dst == mac_addr
}
