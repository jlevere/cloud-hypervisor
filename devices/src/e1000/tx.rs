// SPDX-License-Identifier: Apache-2.0

// Transmit path for the e1000 device.

use std::io::Write;

use log::{debug, warn};
use vm_memory::{Bytes, GuestAddress, GuestMemory};

use super::descriptors::TxDesc;
use super::regs::*;

const VNET_HDR_SIZE: usize = 12;

// Cap on accumulated TX frame size including the vnet header. Jumbo frames
// max out around 16 KB; 64 KB gives generous headroom and bounds memory if a
// buggy guest never sets EOP.
const MAX_TX_FRAME: usize = 65536;

fn ones_complement_sum(data: &[u8], start: usize, end: usize) -> u32 {
    let mut sum: u32 = 0;
    let mut i = start;
    while i + 1 < end {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < end {
        sum += (data[i] as u32) << 8;
    }
    sum
}

fn fold_checksum(mut sum: u32) -> u16 {
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn fixup_ip_checksum(frame: &mut [u8]) {
    if frame.len() < 34 || frame[12] != 0x08 || frame[13] != 0x00 {
        return;
    }
    let ip_start = 14;
    let ihl = (frame[ip_start] & 0x0F) as usize * 4;
    // IP total length field at offset 16-17 of IP header tells the real packet
    // size — the Ethernet frame may have trailing padding (min 60 bytes) which
    // we must NOT include in the L4 checksum window.
    let total_len = u16::from_be_bytes([frame[ip_start + 2], frame[ip_start + 3]]) as usize;
    if ihl < 20 || total_len < ihl || ip_start + total_len > frame.len() {
        return;
    }

    // Fix IP header checksum (over the IHL bytes of the IP header)
    frame[ip_start + 10] = 0;
    frame[ip_start + 11] = 0;
    let csum = fold_checksum(ones_complement_sum(frame, ip_start, ip_start + ihl));
    frame[ip_start + 10] = (csum >> 8) as u8;
    frame[ip_start + 11] = (csum & 0xFF) as u8;

    // Fix TCP/UDP checksum (pseudo-header + L4 segment per IP total_length)
    let proto = frame[ip_start + 9];
    let l4_start = ip_start + ihl;
    let l4_end = ip_start + total_len;
    let l4_len = l4_end - l4_start;

    let csum_offset = match proto {
        6 if l4_len >= 20 => l4_start + 16,  // TCP checksum at L4 offset 16
        17 if l4_len >= 8 => l4_start + 6,   // UDP checksum at L4 offset 6
        _ => return,
    };

    // Zero the L4 checksum field
    frame[csum_offset] = 0;
    frame[csum_offset + 1] = 0;

    // Pseudo-header: src IP + dst IP + zero + proto + L4 length
    let mut sum: u32 = 0;
    sum += ones_complement_sum(frame, ip_start + 12, ip_start + 20); // src + dst IP
    sum += proto as u32;
    sum += l4_len as u32;
    sum += ones_complement_sum(frame, l4_start, l4_end);

    let csum = fold_checksum(sum);
    // UDP/IPv4: a computed checksum of 0 must be transmitted as 0xFFFF — a
    // wire value of 0 means "sender chose not to compute" (RFC 768).
    let csum = if proto == 17 && csum == 0 { 0xFFFF } else { csum };
    frame[csum_offset] = (csum >> 8) as u8;
    frame[csum_offset + 1] = (csum & 0xFF) as u8;
}

pub struct TxResult {
    pub interrupt_cause: u32,
    pub packets: u32,
    pub bytes: u64,
}

pub fn process_tx<M: GuestMemory>(
    mac_reg: &mut [u32],
    mem: &M,
    tap: &mut dyn Write,
) -> TxResult {
    let tdbal = mac_reg[reg_index(TDBAL)] as u64;
    let tdbah = mac_reg[reg_index(TDBAH)] as u64;
    let base = (tdbah << 32) | tdbal;
    let len = mac_reg[reg_index(TDLEN)] as u64;

    let zero = TxResult { interrupt_cause: 0, packets: 0, bytes: 0 };
    if len == 0 || base == 0 {
        return zero;
    }

    let ring_count = len / 16;
    let mut head = mac_reg[reg_index(TDH)];
    let tail = mac_reg[reg_index(TDT)];
    let mut frame_buf: Vec<u8> = vec![0u8; VNET_HDR_SIZE];
    let mut interrupt_cause = 0u32;
    let mut pkt_count = 0u32;
    let mut byte_count = 0u64;

    while head != tail {
        let desc_addr = GuestAddress(base + (head as u64) * 16);
        let desc: TxDesc = match mem.read_obj(desc_addr) {
            Ok(d) => d,
            Err(e) => {
                warn!("e1000: failed to read TX descriptor at {:#x}: {e}", desc_addr.0);
                break;
            }
        };

        // Extended descriptors (DEXT=1): check DTYP to distinguish context vs data.
        // DTYP is bit 20 of the u32 at descriptor offset 8 = bit 4 of our `cso` field.
        // DTYP bit 20 = 0 → context descriptor (skip, set DD)
        // DTYP bit 20 = 1 → extended data descriptor (process as data)
        if desc.cmd & TXD_CMD_DEXT != 0 && desc.cso & TXD_DTYP_DATA_MASK == 0 {
            // Context descriptor: just set DD and skip
            let mut wb = desc;
            wb.status |= TXD_STAT_DD;
            let _ = mem.write_obj(wb, desc_addr);
            head = (head + 1) % ring_count as u32;
            continue;
        }

        // For extended data descriptors (DEXT=1, DTYP=1), the data length
        // is DTALEN = 20 bits at offset 8: lower 16 bits in `length` + bits 16-19 in cso[3:0]
        let buf_len = if desc.cmd & TXD_CMD_DEXT != 0 {
            (desc.length as usize) | ((desc.cso as usize & 0x0F) << 16)
        } else {
            desc.length as usize
        };

        let buf_addr = GuestAddress(desc.buffer_addr);
        let eop = desc.cmd & TXD_CMD_EOP != 0;
        let mut had_error = false;

        // Cap accumulated frame size at MAX_TX_FRAME to bound memory if a buggy
        // guest builds a descriptor chain that never sets EOP.
        if buf_len > 0 && frame_buf.len() + buf_len <= MAX_TX_FRAME {
            let start = frame_buf.len();
            frame_buf.resize(start + buf_len, 0);
            if let Err(e) = mem.read_slice(&mut frame_buf[start..], buf_addr) {
                warn!("e1000: failed to read TX data at {:#x}: {e}", buf_addr.0);
                had_error = true;
            }
        } else if buf_len > 0 {
            warn!("e1000: TX frame exceeds {} bytes, dropping", MAX_TX_FRAME);
            had_error = true;
        }

        if eop && !had_error && frame_buf.len() > VNET_HDR_SIZE {
            // The guest may leave IP/TCP/UDP checksums zero or partial when TX
            // offload is enabled. Compute them so the host kernel accepts the
            // packets and doesn't drop them as corrupt.
            fixup_ip_checksum(&mut frame_buf[VNET_HDR_SIZE..]);

            if let Err(e) = tap.write_all(&frame_buf) {
                debug!("e1000: TAP write failed: {e}");
            }
            pkt_count += 1;
            byte_count += (frame_buf.len() - VNET_HDR_SIZE) as u64;
            interrupt_cause |= ICR_TXQE;
        }

        if eop || had_error {
            frame_buf.clear();
            frame_buf.resize(VNET_HDR_SIZE, 0);
        }

        // Write back descriptor done status. Always set DD when RS is set so the
        // guest's TX queue doesn't stall waiting on a descriptor we failed to
        // process; set the EC (error) status bit on failures so the driver can
        // see something went wrong.
        if desc.cmd & TXD_CMD_RS != 0 {
            let mut wb = desc;
            wb.status |= TXD_STAT_DD;
            if had_error {
                wb.status |= TXD_STAT_EC;
            }
            let _ = mem.write_obj(wb, desc_addr);
            interrupt_cause |= ICR_TXDW;
        }

        head = (head + 1) % ring_count as u32;
    }

    mac_reg[reg_index(TDH)] = head;
    TxResult { interrupt_cause, packets: pkt_count, bytes: byte_count }
}
