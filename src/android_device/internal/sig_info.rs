// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
// Bionic NDK27 asm-generic/siginfo.h fixes siginfo_t at 128 bytes and puts
// si_signo at offset zero on every supported Android ABI. No union offsets are
// used.
/// Bionic-compatible aligned storage for the supported Android `siginfo_t` ABI.
#[repr(C, align(16))]
struct SigInfo(
    /// The 128-byte output buffer for `waitid`, with `si_signo` at offset zero.
    [u8; 128],
);
