//! Reading a Windows ISO and writing a new one.
//!
//! The ISO is attached read-only through the virtual disk API, which gives
//! it a drive letter, and its files are copied out. The new ISO is written
//! with IMAPI2, Windows' own disc image writer: a UDF file system (which
//! holds files over 4 GB, like `install.wim`) that boots on BIOS and UEFI.
//! Files go in one by one as streams and are read in place while the ISO
//! is written.

use std::ffi::c_void;
use std::fs::File;
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use windows::Win32::Foundation::VARIANT_FALSE;
use windows::Win32::Storage::Imapi::{
    BootOptions, EmulationNone, FsiFileSystemUDF, IBootOptions, IFileSystemImage,
    IFileSystemImage2, MsftFileSystemImage, PlatformEFI, PlatformId, PlatformX86,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, DISPATCH_PROPERTYPUT, DISPPARAMS, IDispatch, IStream,
};
use windows::Win32::System::Ole::{
    DISPID_PROPERTYPUT, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayGetLBound,
    SafeArrayGetUBound, SafeArrayPutElement,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_ARRAY, VT_VARIANT};
use windows::core::{BSTR, GUID, Interface, w};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{GetLogicalDrives, QueryDosDeviceW};
use windows_sys::Win32::Storage::Vhd::{
    ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, AttachVirtualDisk, GetVirtualDiskPhysicalPath,
    OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk, VIRTUAL_DISK_ACCESS_READ, VIRTUAL_STORAGE_TYPE,
    VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows_sys::Win32::System::Com::{STGM_READ, STGM_SHARE_DENY_NONE};
use windows_sys::Win32::UI::Shell::SHCreateStreamOnFileEx;

use crate::com::Com;

/// An ISO attached as a drive, detached when dropped.
pub struct Attached {
    handle: HANDLE,
    /// E.g. `E:\`.
    pub root: PathBuf,
}

impl Drop for Attached {
    fn drop(&mut self) {
        // SAFETY: the handle from OpenVirtualDisk; closing it detaches a disk
        // that wasn't attached permanently.
        unsafe { CloseHandle(self.handle) };
    }
}

/// Attaches `iso` read-only and returns its drive.
pub fn attach(iso: &Path) -> Result<Attached> {
    let storage = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_ISO,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let path = wide(iso);
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: valid pointers that outlive the calls; no extra parameters.
    unsafe {
        let err = OpenVirtualDisk(
            &storage,
            path.as_ptr(),
            VIRTUAL_DISK_ACCESS_READ,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            std::ptr::null(),
            &mut handle,
        );
        if err != ERROR_SUCCESS {
            bail!("could not open {}: {}", iso.display(), os_error(err));
        }
        let mut attached = Attached {
            handle,
            root: PathBuf::new(),
        };
        let err = AttachVirtualDisk(
            handle,
            std::ptr::null_mut(),
            ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY,
            0,
            std::ptr::null(),
            std::ptr::null(),
        );
        if err != ERROR_SUCCESS {
            bail!("could not attach {}: {}", iso.display(), os_error(err));
        }
        let mut size = 520u32;
        let mut device = vec![0u16; 260];
        let err = GetVirtualDiskPhysicalPath(handle, &mut size, device.as_mut_ptr());
        if err != ERROR_SUCCESS {
            bail!(
                "could not find the drive of {}: {}",
                iso.display(),
                os_error(err)
            );
        }
        // `\\.\CDROM1` is `\Device\CdRom1` to the drive letters.
        let device = from_wide(&device);
        let number = device
            .trim_start_matches(r"\\.\")
            .to_ascii_lowercase()
            .trim_start_matches("cdrom")
            .to_string();
        let target = format!(r"\device\cdrom{number}");
        // The drive letter shows up a moment after attaching.
        for _ in 0..40 {
            if let Some(letter) = drive_of(&target) {
                attached.root = PathBuf::from(format!(r"{letter}:\"));
                return Ok(attached);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        bail!("{} was attached but got no drive letter", iso.display())
    }
}

/// The drive letter whose device is `target` (lowercase), if any.
fn drive_of(target: &str) -> Option<char> {
    // SAFETY: no preconditions.
    let drives = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| drives & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .find(|letter| {
            let name: Vec<u16> = format!("{letter}:").encode_utf16().chain([0]).collect();
            let mut buf = vec![0u16; 512];
            // SAFETY: a NUL-terminated name and a buffer of the given length.
            let n = unsafe { QueryDosDeviceW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
            n > 0 && from_wide(&buf).to_ascii_lowercase() == target
        })
}

/// Copies the folder tree `from` into `to`, clearing read-only flags
/// (everything on an ISO is read-only). Returns the bytes copied.
pub fn copy_tree(from: &Path, to: &Path) -> Result<u64> {
    std::fs::create_dir_all(to).with_context(|| format!("could not create {}", to.display()))?;
    let mut total = 0;
    for entry in
        std::fs::read_dir(from).with_context(|| format!("could not read {}", from.display()))?
    {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            total += copy_tree(&entry.path(), &target)?;
        } else {
            total += std::fs::copy(entry.path(), &target)
                .with_context(|| format!("could not copy {}", entry.path().display()))?;
            let mut permissions = std::fs::metadata(&target)?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            std::fs::set_permissions(&target, permissions)?;
        }
    }
    Ok(total)
}

/// Writes the folder `source`, the files of a Windows ISO, as a bootable
/// ISO at `output`.
pub fn write(source: &Path, output: &Path, volume: &str) -> Result<()> {
    let bios = source.join(r"boot\etfsboot.com");
    let uefi = source.join(r"efi\microsoft\boot\efisys.bin");
    for boot in [&bios, &uefi] {
        if !boot.exists() {
            bail!("{} is missing; is this a Windows ISO?", boot.display());
        }
    }
    let _com = Com::init()?;
    // SAFETY: COM calls on objects created here, with live arguments.
    unsafe {
        let image: IFileSystemImage = CoCreateInstance(&MsftFileSystemImage, None, CLSCTX_ALL)
            .context("could not start IMAPI2")?;
        // Without this, IMAPI2 stops at the size of a CD.
        image.SetFreeMediaBlocks(0)?;
        image.SetFileSystemsToCreate(FsiFileSystemUDF)?;
        image.SetUDFRevision(0x102)?;
        image.SetVolumeName(&BSTR::from(volume))?;
        // Read files in place instead of copying them to %TEMP% first.
        image.SetStageFiles(VARIANT_FALSE)?;

        set_boot_entries(
            &image,
            &[
                boot_options(&bios, PlatformX86)?,
                boot_options(&uefi, PlatformEFI)?,
            ],
        )
        .context("could not make the ISO bootable")?;

        println!("Adding files to the ISO...");
        add_tree(&image, source).context("could not add the files to the ISO")?;
        let result = image
            .CreateResultImage()
            .context("could not lay out the ISO")?;
        let blocks = result.TotalBlocks()? as u64;
        let block_size = result.BlockSize()? as u64;
        let stream = result.ImageStream()?;
        copy_stream(&stream, output, blocks * block_size)
    }
}

/// Sets the image's boot entries and checks that all of them took.
///
/// Set through `IDispatch`, as scripts do, rather than the typed property
/// setter, which IMAPI2 can refuse with `E_NOINTERFACE`.
unsafe fn set_boot_entries(image: &IFileSystemImage, entries: &[IBootOptions]) -> Result<()> {
    // SAFETY: COM calls on live objects; the SAFEARRAY is owned by
    // `argument`, which destroys it (and releases its elements) when dropped.
    unsafe {
        let array = SafeArrayCreateVector(VT_VARIANT, 0, entries.len() as u32);
        if array.is_null() {
            bail!("could not set up the boot entries");
        }
        let mut argument = VARIANT::default();
        (*argument.Anonymous.Anonymous).vt = VARENUM(VT_ARRAY.0 | VT_VARIANT.0);
        (*argument.Anonymous.Anonymous).Anonymous.parray = array;
        for (i, entry) in entries.iter().enumerate() {
            let variant = VARIANT::from(entry.cast::<IDispatch>()?);
            SafeArrayPutElement(array, &(i as i32), (&raw const variant).cast::<c_void>())?;
        }

        let dispatch = image.cast::<IDispatch>()?;
        let name = w!("BootImageOptionsArray");
        let mut id = 0;
        dispatch.GetIDsOfNames(&GUID::zeroed(), &name, 1, 0, &mut id)?;
        let mut named = DISPID_PROPERTYPUT;
        let params = DISPPARAMS {
            rgvarg: &mut argument,
            rgdispidNamedArgs: &mut named,
            cArgs: 1,
            cNamedArgs: 1,
        };
        dispatch.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_PROPERTYPUT,
            &params,
            None,
            None,
            None,
        )?;

        // A put that doesn't fail may still not have taken every entry.
        let read = image.cast::<IFileSystemImage2>()?.BootImageOptionsArray()?;
        let count = (SafeArrayGetUBound(read, 1)? - SafeArrayGetLBound(read, 1)? + 1) as usize;
        let _ = SafeArrayDestroy(read);
        if count != entries.len() {
            bail!("IMAPI2 kept {count} of {} boot entries", entries.len());
        }
        Ok(())
    }
}

/// Adds the folder tree `source` to the root of `image`, each file as a
/// stream. `AddTree` would stage files in %TEMP% when they are on a USB or
/// network drive, whatever `StageFiles` says; a stream is read in place.
unsafe fn add_tree(image: &IFileSystemImage, source: &Path) -> Result<()> {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    walk(source, Path::new(""), &mut folders, &mut files)?;
    // SAFETY: COM calls on a live object; IMAPI2 keeps its own reference to
    // each stream.
    unsafe {
        let root = image.Root()?;
        // Parents come before their children, as they were found.
        for folder in &folders {
            root.AddDirectory(&image_path(folder))
                .with_context(|| format!("could not add {}", folder.display()))?;
        }
        for file in &files {
            root.AddFile(&image_path(file), &open_stream(&source.join(file))?)
                .with_context(|| format!("could not add {}", file.display()))?;
        }
    }
    Ok(())
}

/// Collects the folders and files under `base.join(relative)`, as paths
/// relative to `base`, each folder before what is in it.
fn walk(
    base: &Path,
    relative: &Path,
    folders: &mut Vec<PathBuf>,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    let dir = base.join(relative);
    for entry in
        std::fs::read_dir(&dir).with_context(|| format!("could not read {}", dir.display()))?
    {
        let entry = entry?;
        let path = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            folders.push(path.clone());
            walk(base, &path, folders, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// `sources\boot.wim` as IMAPI2 names it in the image: `\sources\boot.wim`.
fn image_path(relative: &Path) -> BSTR {
    BSTR::from(format!(r"\{}", relative.display()))
}

/// A boot entry for `file` on `platform`.
unsafe fn boot_options(file: &Path, platform: PlatformId) -> Result<IBootOptions> {
    // SAFETY: COM calls on an object created here; the stream is kept by
    // the boot options.
    unsafe {
        let options: IBootOptions = CoCreateInstance(&BootOptions, None, CLSCTX_ALL)?;
        options.SetPlatformId(platform)?;
        options.SetEmulation(EmulationNone)?;
        options.AssignBootImage(&open_stream(file)?)?;
        Ok(options)
    }
}

/// A read-only COM stream on a file, which others may still open.
fn open_stream(file: &Path) -> Result<IStream> {
    let path = wide(file);
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: a NUL-terminated path and an out pointer that receives an
    // IStream reference, which `from_raw` takes over.
    unsafe {
        let hr = SHCreateStreamOnFileEx(
            path.as_ptr(),
            STGM_READ | STGM_SHARE_DENY_NONE,
            0,
            0,
            std::ptr::null_mut(),
            &mut raw,
        );
        crate::com::check(hr, &format!("open {}", file.display()))?;
        Ok(IStream::from_raw(raw))
    }
}

/// Writes `stream` to `output`, showing progress.
unsafe fn copy_stream(stream: &IStream, output: &Path, total: u64) -> Result<()> {
    let mut file =
        File::create(output).with_context(|| format!("could not create {}", output.display()))?;
    let mut buffer = vec![0u8; 4 << 20];
    let (mut written, mut shown) = (0u64, u64::MAX);
    loop {
        let mut read = 0u32;
        // SAFETY: the buffer is as long as the length passed.
        unsafe {
            stream
                .Read(
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    Some(&mut read),
                )
                .ok()
                .context("could not write the ISO")?;
        }
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read as usize])
            .with_context(|| format!("could not write {}", output.display()))?;
        written += u64::from(read);
        let percent = written * 100 / total.max(1);
        if percent != shown {
            shown = percent;
            print!("\rWriting the ISO: {percent}%");
            let _ = std::io::stdout().flush();
        }
    }
    println!();
    file.flush()?;
    if written < total {
        bail!("IMAPI2 announced {total} bytes but its stream ended after {written}");
    }
    Ok(())
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn os_error(err: u32) -> std::io::Error {
    std::io::Error::from_raw_os_error(err as i32)
}
