//! Blocking HTTPS confined to the explicit setup process. Check each
//! redirect before opening its host, including after crossing origins.
use anyhow::{Result, bail, ensure};
#[cfg(windows)]
use std::{
    ffi::c_void,
    io::Read,
    ptr::{null, null_mut},
};
use std::{io, sync::atomic::AtomicBool};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinHttp::*;
#[cfg(windows)]
use windows_sys::core::w;

const ADDRESS: &str = "Unexpected download address. Nothing was installed.";

// Only canonical, ASCII, absolute HTTPS URLs. Pass host and path separately
// to WinHTTP so no second URL parser can reinterpret the checked authority.
pub fn address(url: &str) -> Result<(&str, &str)> {
    let Some(after) = url.strip_prefix("https://") else {
        bail!(ADDRESS)
    };
    let Some(i) = after.find('/') else {
        bail!(ADDRESS)
    };
    let (authority, path) = after.split_at(i);
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    let allowed = matches!(
        host,
        "huggingface.co"
            | "files.pythonhosted.org"
            | "github.com"
            | "raw.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
    ) || host.ends_with(".hf.co");
    ensure!(
        allowed
            && host.len() <= 253
            && host.split('.').all(|label| !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'))
            && path
                .bytes()
                .all(|c| c.is_ascii_graphic() && !matches!(c, b'\\' | b'#'))
            && !path.starts_with("//"),
        ADDRESS
    );
    Ok((host, path))
}

#[cfg(unix)]
pub fn open(url: &str, cancel: &AtomicBool) -> Result<impl io::Read + use<>> {
    use std::time::Duration;
    let timeout = Some(Duration::from_secs(15));
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_resolve(timeout)
        .timeout_connect(timeout)
        .timeout_per_read(timeout)
        .timeout_per_write(timeout)
        .user_agent("ShayFind-ModelSetup/2")
        .build()
        .new_agent();
    let mut current = url.to_owned();
    for _ in 0..=8 {
        super::check(cancel)?;
        let (host, _) = address(&current)?;
        let response = agent.get(&current).call().map_err(io::Error::other)?;
        match response.status().as_u16() {
            200 => return Ok(response.into_body().into_reader()),
            301 | 302 | 303 | 307 | 308 => {
                let Some(target) = response
                    .headers()
                    .get("location")
                    .and_then(|header| header.to_str().ok())
                else {
                    bail!(ADDRESS);
                };
                current = if target.starts_with('/') && !target.starts_with("//") {
                    format!("https://{host}{target}")
                } else {
                    target.to_owned()
                };
            }
            408 | 429 | 500..=599 => {
                return Err(io::Error::other("Temporary download failure").into());
            }
            _ => bail!("The download was incomplete. Try again."),
        }
    }
    bail!(ADDRESS)
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
struct Handle(*mut c_void);

#[cfg(windows)]
impl Handle {
    fn new(ptr: *mut c_void) -> io::Result<Self> {
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(ptr))
    }
}

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: each handle is owned by exactly one Handle.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn success(status: i32) -> io::Result<()> {
    if status == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Close in child-to-parent order. Never enable asynchronous callbacks.
#[cfg(windows)]
pub struct Response {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

#[cfg(windows)]
impl Read for Response {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut used = 0;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: buf has space for len bytes, handles outlive the call.
        unsafe {
            success(WinHttpReadData(
                self.request.0,
                buf.as_mut_ptr().cast(),
                len,
                &mut used,
            ))?;
        }
        Ok(used as usize)
    }
}

#[cfg(windows)]
pub fn open(url: &str, cancel: &AtomicBool) -> Result<Response> {
    let mut current = url.to_owned();
    // SAFETY: all strings are NUL-terminated, options and output pointers
    // reference live stack locals or owned buffers throughout each sync call.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("ShayFind-ModelSetup/2"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        success(WinHttpSetTimeouts(
            session.0, 10_000, 15_000, 25_000, 25_000,
        ))?;
        for _ in 0..=8 {
            super::check(cancel)?;
            let (host, path) = address(&current)?;
            let connection = Handle::new(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
            let request = Handle::new(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE,
            ))?;
            let flags = WINHTTP_DISABLE_COOKIES
                | WINHTTP_DISABLE_AUTHENTICATION
                | WINHTTP_DISABLE_REDIRECTS;
            success(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const flags).cast(),
                size_of_val(&flags) as u32,
            ))?;
            success(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
            success(WinHttpReceiveResponse(request.0, null_mut()))?;
            let mut status = 0u32;
            let mut len = size_of_val(&status) as u32;
            success(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut len,
                null_mut(),
            ))?;
            match status {
                200 => {
                    return Ok(Response {
                        request,
                        _connection: connection,
                        _session: session,
                    });
                }
                301 | 302 | 303 | 307 | 308 => {
                    let mut location = vec![0u16; 32 * 1024];
                    let mut bytes = size_of_val(&location[..]) as u32;
                    success(WinHttpQueryHeaders(
                        request.0,
                        WINHTTP_QUERY_LOCATION,
                        null(),
                        location.as_mut_ptr().cast(),
                        &mut bytes,
                        null_mut(),
                    ))?;
                    let target = String::from_utf16(&location[..bytes as usize / 2])?;
                    current = if target.starts_with('/') && !target.starts_with("//") {
                        format!("https://{host}{target}")
                    } else {
                        target
                    };
                }
                408 | 429 | 500..=599 => {
                    return Err(io::Error::other("Temporary download failure").into());
                }
                _ => bail!("The download was incomplete. Try again."),
            }
        }
    }
    bail!(ADDRESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_origin_and_request_target() {
        for url in [
            "http://github.com/x",
            "https://github.com.example.org/x",
            "https://github.com@x.hf.co/x",
            "https://user:pass@github.com/x",
            "https://github.com:8080/x",
            "file:///C:/x",
            "https://user\\@github.com/x",
            "https://github.com/x\r\ncookie: bad",
            "https://github.com//other",
            "https://.hf.co/x",
            "https://foo..hf.co/x",
            "https://evil.com/.hf.co/x",
        ] {
            assert!(address(url).is_err(), "{url}");
        }
        assert_eq!(
            address("https://cas-bridge.xethub.hf.co:443/ll?a=a%2F+b&x=3").unwrap(),
            ("cas-bridge.xethub.hf.co", "/ll?a=a%2F+b&x=3")
        );
    }
}
