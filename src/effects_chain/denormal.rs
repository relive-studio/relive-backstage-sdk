// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 illyacordoba and Foneet
// Part of ReLIVE Backstage: https://github.com/relive-studio/relive-backstage-sdk
// See LICENSE and NOTICE.
//
// Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except
// in compliance with the License. You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software distributed under the License
// is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express
// or implied. See the License for the specific language governing permissions and limitations under
// the License.

//! Hardware flush-to-zero for the audio callback (`effects-chain.md` C7.1).
//!
//! This is the only module that uses `unsafe`: three tiny inline-assembly
//! sequences that read and write the floating-point control register of the
//! current thread. Everything else relies on the software flush (C7.2).

#![allow(unsafe_code)]

use std::marker::PhantomData;

/// Enables flush-to-zero (and denormals-are-zero where the CPU supports it) on
/// the current thread, and restores the previous mode when dropped.
///
/// Create one at the start of each audio callback and let it drop at the end.
/// The guard is `!Send` because the register it changes belongs to the thread.
/// On targets without support it does nothing ([`is_active`](Self::is_active)
/// is `false`); the software flush still keeps the DSP safe.
///
/// Note: Rust does not model the floating-point environment, so in theory the
/// compiler may move float operations across the register change. Creating the
/// guard at the start of the callback, before any DSP, keeps this harmless.
pub struct DenormalGuard {
    saved: Option<imp::Saved>,
    _not_send: PhantomData<*const ()>,
}

impl DenormalGuard {
    /// Save the current mode and enable flush-to-zero.
    pub fn new() -> Self {
        DenormalGuard {
            saved: imp::enable(),
            _not_send: PhantomData,
        }
    }

    /// `true` when the hardware mode was changed on this target.
    pub fn is_active(&self) -> bool {
        self.saved.is_some()
    }
}

impl Default for DenormalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DenormalGuard {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.take() {
            imp::restore(saved);
        }
    }
}

#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse"
))]
mod imp {
    //! x86 / x86-64 SSE: MXCSR bit 15 (FTZ) and bit 6 (DAZ), Intel SDM vol. 1
    //! "MXCSR Control and Status Register" (SOURCES S14).
    use std::arch::asm;
    use std::sync::atomic::{AtomicU8, Ordering};

    pub(super) type Saved = u32;

    const FTZ: u32 = 1 << 15;
    const DAZ: u32 = 1 << 6;

    /// 0 = not probed yet, 1 = DAZ unsupported, 2 = DAZ supported.
    static DAZ_STATE: AtomicU8 = AtomicU8::new(0);

    #[repr(C, align(16))]
    struct FxsaveArea([u8; 512]);

    /// Setting an MXCSR bit the CPU does not support raises a general-protection
    /// fault, and some early SSE2 CPUs lack DAZ. The supported bits are reported
    /// as MXCSR_MASK at byte 28 of the FXSAVE image; 0 there means the default
    /// mask 0xFFBF, which excludes DAZ (Intel SDM, S14).
    fn daz_supported() -> bool {
        match DAZ_STATE.load(Ordering::Relaxed) {
            1 => return false,
            2 => return true,
            _ => {}
        }
        let mut area = FxsaveArea([0; 512]);
        // SAFETY: FXSAVE writes exactly 512 bytes to a 16-byte-aligned address;
        // `area` is a live, 16-byte-aligned, 512-byte local. Every CPU with SSE
        // has FXSAVE.
        unsafe {
            asm!("fxsave [{p}]", p = in(reg) area.0.as_mut_ptr(), options(nostack, preserves_flags));
        }
        let mask = u32::from_le_bytes([area.0[28], area.0[29], area.0[30], area.0[31]]);
        let mask = if mask == 0 { 0xFFBF } else { mask };
        let ok = mask & DAZ != 0;
        DAZ_STATE.store(if ok { 2 } else { 1 }, Ordering::Relaxed);
        ok
    }

    fn read_mxcsr() -> u32 {
        let mut v: u32 = 0;
        // SAFETY: STMXCSR stores 4 bytes to the given address, which points at the
        // live local `v`.
        unsafe {
            asm!("stmxcsr [{p}]", p = in(reg) &mut v as *mut u32, options(nostack, preserves_flags));
        }
        v
    }

    fn write_mxcsr(v: u32) {
        // SAFETY: LDMXCSR loads 4 bytes from the given address (the live local
        // `v`). Callers only set bits that are supported (see `daz_supported`) or
        // restore a value read earlier from the register itself.
        unsafe {
            asm!("ldmxcsr [{p}]", p = in(reg) &v as *const u32, options(nostack, readonly, preserves_flags));
        }
    }

    pub(super) fn enable() -> Option<Saved> {
        let old = read_mxcsr();
        let mut new = old | FTZ;
        if daz_supported() {
            new |= DAZ;
        }
        write_mxcsr(new);
        Some(old)
    }

    pub(super) fn restore(saved: Saved) {
        write_mxcsr(saved);
    }
}

#[cfg(target_arch = "aarch64")]
mod imp {
    //! AArch64: FPCR bit 24 (FZ), Arm ARM DDI 0487 (SOURCES S15).
    //! Not exercised by the Windows x86-64 test run.
    use std::arch::asm;

    pub(super) type Saved = u64;

    const FZ: u64 = 1 << 24;

    pub(super) fn enable() -> Option<Saved> {
        let old: u64;
        // SAFETY: reading FPCR has no side effects.
        unsafe {
            asm!("mrs {v}, fpcr", v = out(reg) old, options(nomem, nostack, preserves_flags));
        }
        // SAFETY: FZ is an architected FPCR bit; setting it only changes how
        // subnormal results are produced on this thread.
        unsafe {
            asm!("msr fpcr, {v}", v = in(reg) old | FZ, options(nomem, nostack, preserves_flags));
        }
        Some(old)
    }

    pub(super) fn restore(saved: Saved) {
        // SAFETY: writes back a value read earlier from FPCR on this thread.
        unsafe {
            asm!("msr fpcr, {v}", v = in(reg) saved, options(nomem, nostack, preserves_flags));
        }
    }
}

#[cfg(not(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse"
    ),
    target_arch = "aarch64"
)))]
mod imp {
    pub(super) type Saved = ();

    pub(super) fn enable() -> Option<Saved> {
        None
    }

    pub(super) fn restore(_: Saved) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    fn tiny_product() -> f32 {
        // 1e-30 · 1e-10 = 1e-40, below f32's smallest normal (~1.18e-38).
        black_box(black_box(1e-30f32) * black_box(1e-10f32))
    }

    #[test]
    fn flushes_subnormal_results_and_restores() {
        let before = tiny_product();
        assert!(before != 0.0, "subnormals should exist without the guard");
        {
            let g = DenormalGuard::new();
            if g.is_active() {
                assert_eq!(tiny_product(), 0.0);
            }
        }
        assert_eq!(tiny_product(), before, "mode must be restored on drop");
    }
}
