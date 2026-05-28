// SPDX-License-Identifier: Apache-2.0

// Legacy TX and RX descriptor formats for the Intel 82540EM (e1000).

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct TxDesc {
    pub buffer_addr: u64,
    pub length: u16,
    pub cso: u8,
    pub cmd: u8,
    pub status: u8,
    pub css: u8,
    pub special: u16,
}

// SAFETY: TxDesc is a plain-old-data type matching the hardware descriptor layout.
unsafe impl vm_memory::ByteValued for TxDesc {}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct RxDesc {
    pub buffer_addr: u64,
    pub length: u16,
    pub csum: u16,
    pub status: u8,
    pub errors: u8,
    pub special: u16,
}

// SAFETY: RxDesc is a plain-old-data type matching the hardware descriptor layout.
unsafe impl vm_memory::ByteValued for RxDesc {}

const _: () = {
    assert!(std::mem::size_of::<TxDesc>() == 16);
    assert!(std::mem::size_of::<RxDesc>() == 16);
};
