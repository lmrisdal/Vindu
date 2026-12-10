//! Running `apply` as administrator when some changes need it.
//!
//! A process can't raise its own rights, so vindu starts itself again with
//! the `runas` verb (the UAC prompt), waits for it and passes on its exit
//! code. The elevated copy attaches to the original console so its output
//! shows up where `apply` was started.

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevation,
    TokenElevationType, TokenElevationTypeLimited,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::{
    AllocConsole, AttachConsole, FreeConsole, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Reads one fixed-size value from the current process token.
fn token_info<T: Default>(class: i32) -> Option<T> {
    let mut value = T::default();
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            class,
            (&mut value as *mut T).cast::<c_void>(),
            size_of::<T>() as u32,
            &mut len,
        );
        CloseHandle(token);
        (ok != 0).then_some(value)
    }
}

/// Whether vindu already runs as administrator.
pub fn is_elevated() -> bool {
    token_info::<TOKEN_ELEVATION>(TokenElevation).is_some_and(|e| e.TokenIsElevated != 0)
}

/// Whether the user is an administrator running with limited rights, so
/// elevating keeps the same user. For a standard user, UAC would ask for
/// another account, and that account's `HKCU` would be changed instead.
pub fn can_elevate() -> bool {
    token_info::<TOKEN_ELEVATION_TYPE>(TokenElevationType)
        .is_some_and(|t| t == TokenElevationTypeLimited)
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Quotes one argument for the Windows command line (`CommandLineToArgvW`
/// rules).
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Starts vindu again as administrator with `args` and waits for it.
/// Returns its exit code, or `None` if the user said no to the UAC prompt.
pub fn relaunch(args: &[String]) -> Result<Option<u32>> {
    let exe = std::env::current_exe()?;
    let dir = std::env::current_dir()?;
    let params: Vec<String> = args.iter().map(|a| quote(a)).collect();
    let (verb, exe, params, dir) = (
        wide(OsStr::new("runas")),
        wide(exe.as_os_str()),
        wide(OsStr::new(&params.join(" "))),
        wide(dir.as_os_str()),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: exe.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: dir.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            let err = GetLastError();
            if err == ERROR_CANCELLED {
                return Ok(None);
            }
            bail!("{}", std::io::Error::from_raw_os_error(err as i32));
        }
        if info.hProcess.is_null() {
            bail!("no process handle for the elevated vindu");
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Ok(Some(code))
    }
}

/// In the elevated copy: moves output to the console of process `pid`, the
/// non-elevated vindu waiting for it. If that fails, opens a console window
/// of its own instead and returns `false`; the caller should then wait for
/// Enter before exiting so the output can be read.
pub fn attach_console(pid: u32) -> bool {
    unsafe {
        FreeConsole();
        let attached = AttachConsole(pid) != 0;
        if !attached {
            AllocConsole();
        }
        for (name, std, access) in [
            ("CONOUT$", STD_OUTPUT_HANDLE, GENERIC_READ | GENERIC_WRITE),
            ("CONOUT$", STD_ERROR_HANDLE, GENERIC_READ | GENERIC_WRITE),
            ("CONIN$", STD_INPUT_HANDLE, GENERIC_READ | GENERIC_WRITE),
        ] {
            let name = wide(Path::new(name).as_os_str());
            let handle = CreateFileW(
                name.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if handle != INVALID_HANDLE_VALUE {
                SetStdHandle(std, handle);
            }
        }
        attached
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments() {
        assert_eq!(quote("apply"), "apply");
        assert_eq!(quote(""), r#""""#);
        assert_eq!(
            quote(r"C:\My Files\vindu.yaml"),
            r#""C:\My Files\vindu.yaml""#
        );
        assert_eq!(quote(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote(r#"a"b"#), r#""a\"b""#);
    }
}
