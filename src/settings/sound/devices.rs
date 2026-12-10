//! Audio endpoints through Core Audio (`IMMDeviceEnumerator`), and setting
//! the default one through `IPolicyConfig`, the undocumented interface the
//! Sound control panel and Settings use. windows-sys has no COM interfaces,
//! so the few methods needed are called through their vtables here.

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
use windows_sys::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, eCapture, eCommunications, eConsole, eMultimedia,
    eRender,
};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows_sys::core::{GUID, HRESULT, PWSTR};

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
const STGM_READ: u32 = 0;
const VT_LPWSTR: u16 = 31;

/// Playback or recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Output,
    Input,
}

impl Flow {
    fn raw(self) -> EDataFlow {
        match self {
            Flow::Output => eRender,
            Flow::Input => eCapture,
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Flow::Output => "output",
            Flow::Input => "input",
        }
    }
}

/// What a device is the default for, as in Settings' "Set as default sound
/// device".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// "Use as default for audio": the console and multimedia roles.
    Audio,
    /// "Use as default for communications".
    Communications,
}

impl Use {
    fn roles(self) -> &'static [ERole] {
        match self {
            Use::Audio => &[eConsole, eMultimedia],
            Use::Communications => &[eCommunications],
        }
    }
}

/// An active audio endpoint.
pub struct Device {
    pub id: String,
    /// As shown in Settings, e.g. `Speakers (Realtek(R) Audio)`.
    pub name: String,
}

/// The active endpoints of one flow.
pub fn list(flow: Flow) -> Result<Vec<Device>> {
    let _com = Com::init()?;
    let enumerator = Object::create(&CLSID_MM_DEVICE_ENUMERATOR, &IID_IMM_DEVICE_ENUMERATOR)?;
    let mut collection = std::ptr::null_mut();
    // SAFETY: IMMDeviceEnumerator::EnumAudioEndpoints is vtable slot 3.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, EDataFlow, u32, *mut *mut c_void) -> HRESULT =
            enumerator.method(3);
        check(
            f(
                enumerator.0,
                flow.raw(),
                DEVICE_STATE_ACTIVE,
                &mut collection,
            ),
            "list the audio devices",
        )?;
    }
    let collection = Object(collection);
    let mut count = 0u32;
    // SAFETY: IMMDeviceCollection::GetCount is slot 3, Item is slot 4.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT = collection.method(3);
        check(f(collection.0, &mut count), "count the audio devices")?;
    }
    let mut devices = Vec::new();
    for i in 0..count {
        let mut device = std::ptr::null_mut();
        // SAFETY: as above.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT =
                collection.method(4);
            check(f(collection.0, i, &mut device), "open an audio device")?;
        }
        let device = Object(device);
        devices.push(Device {
            id: device_id(&device)?,
            name: friendly_name(&device)?,
        });
    }
    Ok(devices)
}

/// The id of the default endpoint of one flow for one use, if there is one.
pub fn default_id(flow: Flow, usage: Use) -> Result<Option<String>> {
    let _com = Com::init()?;
    let enumerator = Object::create(&CLSID_MM_DEVICE_ENUMERATOR, &IID_IMM_DEVICE_ENUMERATOR)?;
    let mut ids = Vec::new();
    for &role in usage.roles() {
        let mut device = std::ptr::null_mut();
        // SAFETY: IMMDeviceEnumerator::GetDefaultAudioEndpoint is slot 4.
        let hr = unsafe {
            let f: unsafe extern "system" fn(
                *mut c_void,
                EDataFlow,
                ERole,
                *mut *mut c_void,
            ) -> HRESULT = enumerator.method(4);
            f(enumerator.0, flow.raw(), role, &mut device)
        };
        if hr < 0 {
            // E_NOTFOUND: no device of this kind at all.
            return Ok(None);
        }
        ids.push(device_id(&Object(device))?);
    }
    // All roles must point at the same device to count as its default.
    Ok(ids.windows(2).all(|w| w[0] == w[1]).then(|| ids.remove(0)))
}

/// Makes `id` the default endpoint of its flow for one use.
pub fn set_default(id: &str, usage: Use) -> Result<()> {
    let _com = Com::init()?;
    let policy = Object::create(&CLSID_POLICY_CONFIG_CLIENT, &IID_IPOLICY_CONFIG)?;
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    for &role in usage.roles() {
        // SAFETY: IPolicyConfig::SetDefaultEndpoint is slot 13; `wide` is a
        // NUL-terminated string that outlives the call.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *const u16, ERole) -> HRESULT =
                policy.method(13);
            check(
                f(policy.0, wide.as_ptr(), role),
                "set the default audio device",
            )?;
        }
    }
    Ok(())
}

fn device_id(device: &Object) -> Result<String> {
    let mut id: PWSTR = std::ptr::null_mut();
    // SAFETY: IMMDevice::GetId is slot 5; the string is CoTaskMemAlloc'd and
    // freed here after copying.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT = device.method(5);
        check(f(device.0, &mut id), "read an audio device id")?;
        let text = wide_to_string(id);
        CoTaskMemFree(id.cast());
        Ok(text)
    }
}

/// PROPVARIANT, with only the string member needed here.
#[repr(C)]
struct PropVariant {
    vt: u16,
    reserved: [u16; 3],
    data: [usize; 2],
}

windows_link::link!("ole32.dll" "system" fn PropVariantClear(pvar : *mut PropVariant) -> HRESULT);

fn friendly_name(device: &Object) -> Result<String> {
    let mut store = std::ptr::null_mut();
    // SAFETY: IMMDevice::OpenPropertyStore is slot 4.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT =
            device.method(4);
        check(f(device.0, STGM_READ, &mut store), "read an audio device")?;
    }
    let store = Object(store);
    let mut value = PropVariant {
        vt: 0,
        reserved: [0; 3],
        data: [0; 2],
    };
    // SAFETY: IPropertyStore::GetValue is slot 5; `value` is cleared after
    // its string is copied.
    unsafe {
        let f: unsafe extern "system" fn(
            *mut c_void,
            *const PROPERTYKEY,
            *mut PropVariant,
        ) -> HRESULT = store.method(5);
        check(
            f(store.0, &PKEY_DEVICE_FRIENDLY_NAME, &mut value),
            "read an audio device name",
        )?;
        let name = if value.vt == VT_LPWSTR {
            wide_to_string(value.data[0] as *const u16)
        } else {
            String::new()
        };
        PropVariantClear(&mut value);
        Ok(name)
    }
}

/// # Safety
/// `ptr` is null or a NUL-terminated UTF-16 string.
unsafe fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0;
    // SAFETY: the string is NUL-terminated.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

fn check(hr: HRESULT, what: &str) -> Result<()> {
    if hr < 0 {
        bail!("could not {what} (HRESULT {:#010x})", hr as u32);
    }
    Ok(())
}

/// COM initialized on this thread for as long as it lives.
struct Com(bool);

impl Com {
    fn init() -> Result<Self> {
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
struct Object(*mut c_void);

impl Object {
    fn create(clsid: &GUID, iid: &GUID) -> Result<Self> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: the GUIDs are live and `ptr` receives the interface.
        check(
            unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_ALL, iid, &mut ptr) },
            "create an audio object",
        )?;
        Ok(Self(ptr))
    }

    /// The function in vtable slot `index`.
    ///
    /// # Safety
    /// `F` must be the signature of that method.
    unsafe fn method<F: Copy>(&self, index: usize) -> F {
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
