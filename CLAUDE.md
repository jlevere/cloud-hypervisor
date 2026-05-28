# Cloud Hypervisor — E1000 NIC for KDNET

## Purpose

This fork adds an emulated Intel 82540EM (e1000) NIC to Cloud Hypervisor
so that Windows guests can use **KDNET** (kernel debugging over network).

KDNET requires a NIC with a matching `kdnet_*.dll` transport driver.
Virtio-net has no KDNET transport. The e1000 does — Windows ships
`kd_02_8086.dll` which speaks directly to e1000 hardware registers.
By presenting PCI device `8086:100E` to the guest, KDNET works without
any custom driver.

## Branch

`feat/e1000-nic` — all e1000 work lives here.

## E1000 Implementation Status

**Code: complete and working on Linux.** 1,298 lines across 6 files in
`devices/src/e1000/`. Clippy clean, zero warnings.

| Component | Status |
|---|---|
| PCI identity (8086:100E, rev 03) | Done |
| EEPROM (Microwire bit-bang + EERD) | Done |
| PHY/MDIC (M88E1011 register model) | Done |
| TX (legacy + extended descriptors → TAP) | Done |
| TX IP/TCP/UDP checksum fixup | Done |
| RX (epoll thread → channel → guest ring) | Done |
| RX checksum status (IPCS/TCPCS/UDPCS) | Done |
| Legacy INTx interrupts | Done |
| Statistics counters (TPT/GPRC/etc) | Done |
| Autoneg/LSC interrupt on PHY restart | Done |
| FCS length padding | Done |
| Vnet header handling (12-byte) | Done |
| CLI `--e1000 tap=X,mac=X` | Done |
| Linux guest: ping | Verified, 0% loss, 0.13ms RTT |
| Windows guest: driver loads | Verified |
| Windows guest: ICMP ping | **Verified on CH, 0% loss, 0.2ms RTT** |
| Windows guest: SSH (TCP) | **Verified on CH** |
| KDNET debugger attach | **Verified — `kd.exe` Connected to target** |

## What's Left

The e1000 device model is working end-to-end with Windows on CH (ping + SSH
verified). Remaining work:

1. **KDNET testing.** With normal NDIS networking confirmed, KDNET should work
   since it uses a subset of the same registers. Need to configure KDNET on
   the test image with `bcdedit /dbgsettings net` and try attaching `kd.exe`
   from a debugger host.

2. **Outstanding code-review items** (not blocking):
   - Audit stat registers the Windows driver polls (CRCERRS, MPC, COLC,
     RNBC, TSCTC) to ensure they return 0 vs stale guest writes.
   - Document the RX-thread → ICR ordering more precisely (works in practice
     because drain runs on every MMIO access).
   - `add_capability().unwrap()` in `new()` should propagate errors.

## Key Files

```
devices/src/e1000/
  mod.rs          — E1000Device, PCI/Bus impls, register dispatch, RX thread
  regs.rs         — Register offsets, bit masks, PHY register indices
  descriptors.rs  — TxDesc/RxDesc with compile-time size assertions
  tx.rs           — TX descriptor ring → TAP (with 12-byte vnet header)
  rx.rs           — TAP → RX descriptor ring (with FCS length padding)
  eeprom.rs       — Microwire bit-bang state machine + EERD

vmm/src/vm_config.rs    — E1000Config struct
vmm/src/config.rs       — --e1000 CLI parsing
vmm/src/device_manager.rs — add_e1000_device(), TAP + interrupt setup
```

## Reference Material

All in `docs/ref/`:
- `intel_8254x_sdm.pdf` — Intel SDM #317453 (514 pages, the canonical spec)
- `qemu_e1000.c` — QEMU's e1000 implementation (our primary cross-reference)
- `linux_e1000_main.c` / `linux_e1000_hw.c` — Linux kernel driver source

## Test Infrastructure

**Proxmox host:** `100.123.247.127` (Tailscale)
- Build: rsync to `/root/cloud-hypervisor/`, `cargo build --release`
- Linux test rootfs: `/root/ch-test/test-rootfs.raw` (Debian, e1000 module, iperf3)
- Windows test: VM 991 (clone of template 103, e1000 on net1)
- ntbench project: `/opt/ntbench/` (CLOUDHV.fd firmware, snapshot/restore tooling)
- jackson-dev: VM 116 (Windows dev workstation, WinDbg at `C:\WinDbg\`)
- WinDbg/kd.exe copied from ntbench debug image

**Build and test cycle:**
```bash
# On macOS:
rsync -avz --checksum --exclude 'target/' --exclude '.git/' \
  devices/src/e1000/ root@100.123.247.127:/root/cloud-hypervisor/devices/src/e1000/

# On Proxmox:
cd /root/cloud-hypervisor && cargo build --release

# Linux e1000 test:
ip tuntap add dev tap_e1000 mode tap
ip addr add 192.168.249.1/24 dev tap_e1000
ip link set tap_e1000 up
echo 0 > /proc/sys/net/ipv4/conf/all/rp_filter
dnsmasq --interface=tap_e1000 ...  # if DHCP needed

cloud-hypervisor \
  --kernel /boot/vmlinuz-$(uname -r) \
  --cmdline "root=/dev/vda rw console=ttyS0" \
  --disk path=/root/ch-test/test-rootfs.raw,direct=off,image_type=raw \
  --cpus boot=2 --memory size=1024M \
  --serial tty --console off \
  --net tap=tap_virtio,mac=52:54:00:12:34:56 \
  --e1000 tap=tap_e1000,mac=52:54:00:12:34:57
```

## Key Lessons Learned

- **FCS padding:** RX descriptor `length` must include 4-byte FCS even though
  the TAP doesn't provide CRC bytes. Without this, every received packet is
  4 bytes short and the driver drops it silently. (QEMU: `e1000x_fcs_len()`)

- **Vnet header:** TAP devices created by CH's `open_tap()` have
  `IFF_VNET_HDR` set. The 12-byte `virtio_net_hdr_v1` must be prepended on
  TX writes and stripped on RX reads. Cannot be disabled (`set_vnet_hdr_size(0)`
  returns EINVAL).

- **PHY registers matter:** The Linux e1000 driver reads M88E1000 PHY
  registers during link setup. Wrong values in `M88_PHY_SPEC_STATUS`
  (especially speed/duplex bits 15:13) cause link detection to fail silently.
  Match QEMU's defaults: `0xAC00`.

- **EEPROM uses Microwire bit-bang (EECD), not EERD.** The 82540EM driver
  uses the serial clock/data protocol, not the register-based EERD interface.
  EERD is for newer chips (82541+).

- **Drain RX on every register access.** The RX thread queues packets into
  a channel; `drain_rx_queue()` writes them to guest memory. Must run on
  every MMIO read AND write so packets are in the ring before the driver's
  ISR/NAPI polls descriptors.

- **ntbench snapshot images can't cold boot.** They BSOD with
  `BAD_SYSTEM_CONFIG_INFO` because the disk state is inconsistent (snapshot
  taken from a running VM). Only usable via CH snapshot restore.

- **Extended TX data descriptors (CRITICAL for Windows).** When the Windows
  Intel driver has checksum offload enabled, it queues context descriptors
  (DEXT=1, DTYP=0) followed by extended data descriptors (DEXT=1, DTYP=1) for
  every IP packet. The DTYP field is at bit 20 of the dword at descriptor
  offset 8 — in our struct, bit 4 of `cso`. Treating all DEXT=1 as context
  means data descriptors get skipped → no IP packets transmitted → driver
  watchdog resets adapter every ~20s.

- **TX IP/TCP/UDP checksum fixup.** When checksum offload is enabled, the
  guest writes zero/partial checksums expecting the hardware to fill them in.
  We must compute them before writing to the TAP, otherwise the host kernel
  drops every IP packet as corrupt. Use IP `total_length` field to size the
  L4 checksum window (Ethernet padding is not part of L4).

- **RX descriptor: IPCS|TCPCS|UDPCS, NOT IXSM.** Setting IXSM tells the Windows
  driver to skip all checksum interpretation and fall into a software-validate
  path on the `csum` field — which we don't compute. Set IPCS|TCPCS|UDPCS with
  errors byte = 0 instead, telling the driver "hardware validated, no errors."

- **Statistics counters prevent watchdog resets.** The Windows driver polls
  TPT/GPRC and other stat registers periodically. If they always return 0,
  the watchdog concludes "no progress = hardware hung" and resets the adapter
  every ~20s. Implement TPT/GPTC/GPRC/TPR/GO[RT]CL/TO[RT]L as read-to-clear
  counters incremented on TX/RX.

- **Windows test image:** `/root/ch-test/win/e1000-final.qcow2` on Proxmox.
  Pre-configured with SSH, firewall off (via registry), Administrator/password.
  See `memory/project_e1000-windows-working.md` for boot command.
