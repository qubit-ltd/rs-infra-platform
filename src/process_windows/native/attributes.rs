// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Owns the Windows process-thread attribute list used during process creation.

use std::io;
use std::mem::size_of;
use std::ptr::null;
use std::ptr::null_mut;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList;
use windows_sys::Win32::System::Threading::InitializeProcThreadAttributeList;
use windows_sys::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST;
use windows_sys::Win32::System::Threading::UpdateProcThreadAttribute;

/// Owns the initialized process-thread attribute list allocation.
///
/// The list is deleted before its backing storage is released.
pub(super) struct Attributes {
    /// Pointer-aligned backing storage required by the Windows API.
    storage: Vec<usize>,
}

impl Attributes {
    /// Allocates and initializes space for the two creation attributes.
    ///
    /// # Returns
    ///
    /// The initialized list, with no attributes set yet.
    ///
    /// # Errors
    ///
    /// Returns an error if Windows reports no required storage size or fails
    /// to initialize the list.
    pub(super) fn new() -> Result<Self> {
        let mut bytes = 0;
        // SAFETY: the first call queries the exact attribute-list allocation
        // size.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes);
        }
        ensure!(bytes > 0, "query process attribute allocation failed");
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: usize storage has pointer alignment and the requested byte
        // capacity.
        if unsafe { InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut bytes) } == 0 {
            return Err(io::Error::last_os_error()).context("initialize process attributes");
        }
        Ok(Self { storage })
    }

    /// Returns the mutable Windows API pointer into the owned allocation.
    ///
    /// # Returns
    ///
    /// The list pointer, which is valid only while this instance owns the
    /// backing storage.
    #[must_use]
    #[inline]
    pub(super) fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }

    /// Stores a handle-list attribute whose input remains alive at creation.
    ///
    /// # Parameters
    ///
    /// - `attribute` is the Windows attribute identifier for the supplied list,
    ///   such as `PROC_THREAD_ATTRIBUTE_JOB_LIST` or
    ///   `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
    /// - `handles` supplies the entries for that attribute. The caller must
    ///   keep the slice's backing storage alive and unmodified until
    ///   `CreateProcessW` returns.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` once Windows registers the attribute.
    ///
    /// # Errors
    ///
    /// Returns the Windows error with context if the attribute update fails.
    pub(super) fn set(&mut self, attribute: u32, handles: &[HANDLE]) -> Result<()> {
        // SAFETY: callers retain each handle array until after CreateProcessW
        // returns.
        if unsafe {
            UpdateProcThreadAttribute(
                self.pointer(),
                0,
                attribute as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("set atomic process creation attribute");
        }
        Ok(())
    }
}

impl Drop for Attributes {
    /// Releases the initialized Windows attribute list before its storage.
    #[inline]
    fn drop(&mut self) {
        // SAFETY: the initialized list remains allocated until after deletion.
        unsafe {
            DeleteProcThreadAttributeList(self.pointer());
        }
    }
}
