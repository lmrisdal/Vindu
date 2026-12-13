//! Calling COM objects that windows-sys has no interfaces for: COM setup,
//! owned interface pointers, and methods called through their vtables.

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{RPC_E_CHANGED_MODE, SysAllocString, SysFreeString};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx,
    CoUninitialize,
};
use windows_sys::core::{GUID, HRESULT};

/// An error naming `what` when `hr` is a failure.
pub fn check(hr: HRESULT, what: &str) -> Result<()> {
    if hr < 0 {
        bail!("could not {what} (HRESULT {:#010x})", hr as u32);
    }
    Ok(())
}

/// Keeps COM's multithreaded apartment up until the process exits. Without
/// it, the last `CoUninitialize` (a `Com` dropped) tears the apartment down
/// and unloads in-process COM and WinRT DLLs, such as the package manager's,
/// while their background threads may still run, which crashes vindu.
pub fn keep_alive() {
    let mut cookie = std::ptr::null_mut();
    // SAFETY: `cookie` receives a value that is never released.
    unsafe { CoIncrementMTAUsage(&mut cookie) };
}

/// COM initialized on this thread for as long as it lives.
pub struct Com(bool);

impl Com {
    pub fn init() -> Result<Self> {
        // SAFETY: no reserved pointer is passed.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
        if hr == RPC_E_CHANGED_MODE {
            // Already initialized differently on this thread; that works too.
            return Ok(Self(false));
        }
        check(hr, "start COM")?;
        Ok(Self(true))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

/// An owned COM interface pointer, released when dropped.
pub struct Object(pub *mut c_void);

impl Object {
    pub fn create(clsid: &GUID, iid: &GUID) -> Result<Self> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: the GUIDs are live and `ptr` receives the interface.
        check(
            unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_ALL, iid, &mut ptr) },
            "create a COM object",
        )?;
        Ok(Self(ptr))
    }

    /// The function in vtable slot `index`.
    ///
    /// # Safety
    /// `F` must be the signature of that method.
    pub unsafe fn method<F: Copy>(&self, index: usize) -> F {
        // SAFETY: a COM object starts with a pointer to its vtable, and the
        // caller names a slot that exists with a matching signature.
        unsafe {
            let vtable = *(self.0 as *const *const usize);
            std::mem::transmute_copy(&*vtable.add(index))
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: IUnknown::Release is slot 2.
            unsafe {
                let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
                release(self.0);
            }
        }
    }
}

/// An owned BSTR.
pub struct Bstr(pub *const u16);

impl Bstr {
    pub fn new(text: &str) -> Self {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated; the BSTR is a copy.
        Self(unsafe { SysAllocString(wide.as_ptr()) })
    }

    /// Takes ownership of a BSTR returned by a COM method.
    pub fn from_raw(ptr: *const u16) -> Self {
        Self(ptr)
    }

    pub fn to_string_lossy(&self) -> String {
        if self.0.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: a BSTR is NUL-terminated.
        unsafe {
            while *self.0.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(self.0, len))
        }
    }
}

impl Drop for Bstr {
    fn drop(&mut self) {
        // SAFETY: allocated by SysAllocString.
        unsafe { SysFreeString(self.0) };
    }
}
