//! HTTPS GET through WinHTTP, which follows redirects and uses the system's
//! proxy settings.

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
};

/// A response: its status code and body.
pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void, what: &str) -> Result<Handle> {
        if handle.is_null() {
            bail!("{what} failed: {}", last_error());
        }
        Ok(Handle(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from WinHTTP and is closed only here.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn last_error() -> String {
    // SAFETY: no arguments.
    let code = unsafe { GetLastError() };
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

/// `https://host/path?query` -> (`host`, `/path?query`).
fn split_url(url: &str) -> Result<(&str, &str)> {
    let Some(rest) = url.strip_prefix("https://") else {
        bail!("{url}: only https URLs are supported");
    };
    Ok(match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    })
}

/// GETs `url` with the given `(name, value)` headers. Any status code is a
/// response; only a failed connection is an error.
pub fn get(url: &str, headers: &[(&str, &str)]) -> Result<Response> {
    let (host, path) = split_url(url)?;
    let agent = wide(concat!("vindu/", env!("CARGO_PKG_VERSION")));
    // SAFETY: every pointer is a NUL-terminated UTF-16 string or a buffer
    // that outlives the call it is passed to; handles are closed on drop.
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        let host_w = wide(host);
        let connection = Handle::new(
            WinHttpConnect(session.0, host_w.as_ptr(), 443, 0),
            &format!("connecting to {host}"),
        )?;
        let verb = wide("GET");
        let path_w = wide(path);
        let request = Handle::new(
            WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "WinHttpOpenRequest",
        )?;
        let header_text: String = headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        let header_w = wide(&header_text);
        let (header_ptr, header_len) = if headers.is_empty() {
            (std::ptr::null(), 0)
        } else {
            (header_w.as_ptr(), u32::MAX)
        };
        if WinHttpSendRequest(request.0, header_ptr, header_len, std::ptr::null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0
        {
            bail!("could not get {url}: {}", last_error());
        }
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &mut size,
            std::ptr::null_mut(),
        ) == 0
        {
            bail!("could not get {url}: {}", last_error());
        }
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            if WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            ) == 0
            {
                bail!("could not download {url}: {}", last_error());
            }
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
        Ok(Response { status, body })
    }
}

/// The SHA-256 of `data`, as lowercase hex.
pub fn sha256(data: &[u8]) -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut hash = [0u8; 32];
    let Ok(len) = u32::try_from(data.len()) else {
        bail!("file too large to hash");
    };
    // SAFETY: the input and output buffers are valid for the lengths given.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            len,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    if status != 0 {
        bail!("BCryptHash failed: {status:#x}");
    }
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        assert_eq!(
            split_url("https://api.github.com/repos/a/b").unwrap(),
            ("api.github.com", "/repos/a/b")
        );
        assert_eq!(split_url("https://x.org").unwrap(), ("x.org", "/"));
        assert!(split_url("http://x.org").is_err());
    }

    #[test]
    fn hashes_sha256() {
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
