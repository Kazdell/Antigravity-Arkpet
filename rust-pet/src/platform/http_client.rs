//! Low-level Windows HTTP (WinHTTP) client with strict host allowlist and DPAPI secret protection.
#![allow(dead_code)]

use std::ffi::c_void;
use std::ptr;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use windows_sys::Win32::Foundation::{GetLastError, LocalFree, HLOCAL};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEndpoint {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

fn parse_host_and_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if authority.is_empty() {
        return Err("missing URL host".to_string());
    }
    if authority.contains('@') {
        return Err("URL userinfo is not allowed".to_string());
    }
    let Some((h, p_str)) = authority.split_once(':') else {
        return Ok((authority.to_ascii_lowercase(), default_port));
    };
    if h.is_empty() || p_str.is_empty() || p_str.contains(':') {
        return Err("invalid host:port".to_string());
    }
    let parsed_port = p_str.parse::<u16>().map_err(|_| "invalid URL port".to_string())?;
    if parsed_port == 0 {
        return Err("port 0 is not allowed".to_string());
    }
    Ok((h.to_ascii_lowercase(), parsed_port))
}

fn validate_endpoint_host(is_https: bool, host: &str, path_and_query: &str) -> Result<(), String> {
    if !is_https {
        if host != "127.0.0.1" && host != "localhost" {
            return Err(format!("disallowed HTTP host: {host}"));
        }
        return Ok(());
    }
    if host != "generativelanguage.googleapis.com" {
        return Err(format!("disallowed HTTPS host: {host}"));
    }
    if let Some((_, query)) = path_and_query.split_once('?') {
        let q_lower = query.to_ascii_lowercase();
        if q_lower.starts_with("key=") || q_lower.contains("&key=") {
            return Err("API key query parameter is not allowed in URL".to_string());
        }
    }
    Ok(())
}

/// Validate and parse a URL against the strict host allowlist.
pub fn validate_allowed_url(raw_url: &str) -> Result<ParsedEndpoint, String> {
    if raw_url.is_empty() {
        return Err("empty URL".to_string());
    }
    if raw_url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains control or whitespace characters".to_string());
    }
    if raw_url.contains('#') {
        return Err("URL fragments are not allowed".to_string());
    }

    let (is_https, default_port, rest) = if let Some(r) = raw_url.strip_prefix("https://") {
        (true, 443u16, r)
    } else if let Some(r) = raw_url.strip_prefix("http://") {
        (false, 80u16, r)
    } else {
        return Err("unsupported URL scheme".to_string());
    };

    let (authority, path_and_query) = if let Some(slash) = rest.find('/') {
        (&rest[..slash], rest[slash..].to_string())
    } else if let Some(q) = rest.find('?') {
        (&rest[..q], format!("/{}", &rest[q..]))
    } else {
        (rest, "/".to_string())
    };

    let (host, port) = parse_host_and_port(authority, default_port)?;
    validate_endpoint_host(is_https, &host, &path_and_query)?;

    Ok(ParsedEndpoint {
        is_https,
        host,
        port,
        path_and_query,
    })
}

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(handle: *mut c_void, context: &str) -> Result<Self, String> {
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            Err(format!("{context} failed (Win32 error {err})"))
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct LocalAllocGuard(*mut u8);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0 as HLOCAL);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn add_request_headers(
    request: &WinHttpHandle,
    headers: &[(&str, &str)],
    default_json_content_type: bool,
) -> Result<(), String> {
    let mut has_content_type = false;
    for &(name, value) in headers {
        if name.contains(['\r', '\n', '\0']) || value.contains(['\r', '\n', '\0']) {
            return Err("header contains invalid control characters".to_string());
        }
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        let line = format!("{name}: {value}\r\n");
        let line_w = to_wide_null(&line);
        let ok = unsafe {
            WinHttpAddRequestHeaders(
                request.0,
                line_w.as_ptr(),
                (line_w.len() - 1) as u32,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("WinHttpAddRequestHeaders failed (Win32 error {err})"));
        }
    }
    if default_json_content_type && !has_content_type {
        let ct_w = to_wide_null("Content-Type: application/json; charset=utf-8\r\n");
        let ok = unsafe {
            WinHttpAddRequestHeaders(
                request.0,
                ct_w.as_ptr(),
                (ct_w.len() - 1) as u32,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("WinHttpAddRequestHeaders(Content-Type) failed (Win32 error {err})"));
        }
    }
    Ok(())
}

fn read_winhttp_response_body(request: &WinHttpHandle, max_resp_bytes: usize) -> Result<String, String> {
    let mut resp_bytes = Vec::new();
    loop {
        let mut avail: u32 = 0;
        let ok_avail = unsafe { WinHttpQueryDataAvailable(request.0, &mut avail) };
        if ok_avail == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("WinHttpQueryDataAvailable failed (Win32 error {err})"));
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(65_536);
        if resp_bytes.len().saturating_add(to_read) > max_resp_bytes {
            return Err(format!("response exceeded max_resp_bytes ({max_resp_bytes})"));
        }
        let mut chunk = vec![0u8; to_read];
        let mut read_len: u32 = 0;
        let ok_read = unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut c_void,
                to_read as u32,
                &mut read_len,
            )
        };
        if ok_read == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("WinHttpReadData failed (Win32 error {err})"));
        }
        if read_len == 0 {
            break;
        }
        if resp_bytes.len().saturating_add(read_len as usize) > max_resp_bytes {
            return Err(format!("response exceeded max_resp_bytes ({max_resp_bytes})"));
        }
        resp_bytes.extend_from_slice(&chunk[..read_len as usize]);
    }
    String::from_utf8(resp_bytes).map_err(|e| format!("response is not valid UTF-8: {e}"))
}

fn send_http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body_json: Option<&str>,
    timeout_ms: u32,
    max_resp_bytes: usize,
) -> Result<(u16, String), String> {
    let endpoint = validate_allowed_url(url)?;
    let body_bytes = body_json.map(str::as_bytes).unwrap_or(&[]);
    let body_len = u32::try_from(body_bytes.len())
        .map_err(|_| "request body exceeds u32::MAX bytes".to_string())?;

    let ua_w = to_wide_null("rust-pet/0.1");
    let session = WinHttpHandle::new(
        unsafe { WinHttpOpen(ua_w.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0) },
        "WinHttpOpen",
    )?;

    let timeout_i32 = timeout_ms.min(i32::MAX as u32) as i32;
    if unsafe { WinHttpSetTimeouts(session.0, timeout_i32, timeout_i32, timeout_i32, timeout_i32) } == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("WinHttpSetTimeouts failed (Win32 error {err})"));
    }

    let host_w = to_wide_null(&endpoint.host);
    let connect = WinHttpHandle::new(
        unsafe { WinHttpConnect(session.0, host_w.as_ptr(), endpoint.port, 0) },
        "WinHttpConnect",
    )?;

    let verb_w = to_wide_null(method);
    let path_w = to_wide_null(&endpoint.path_and_query);
    let flags = if endpoint.is_https { WINHTTP_FLAG_SECURE } else { 0 };
    let request = WinHttpHandle::new(
        unsafe { WinHttpOpenRequest(connect.0, verb_w.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), ptr::null(), flags) },
        "WinHttpOpenRequest",
    )?;

    add_request_headers(&request, headers, body_json.is_some())?;

    let body_ptr = if body_bytes.is_empty() { ptr::null_mut() } else { body_bytes.as_ptr() as *mut c_void };
    if unsafe { WinHttpSendRequest(request.0, ptr::null(), 0, body_ptr, body_len, body_len, 0) } == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("WinHttpSendRequest failed (Win32 error {err})"));
    }
    if unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) } == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("WinHttpReceiveResponse failed (Win32 error {err})"));
    }

    let mut status_code: u32 = 0;
    let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
    let ok_status = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status_code as *mut u32 as *mut c_void,
            &mut status_size,
            ptr::null_mut(),
        )
    };
    if ok_status == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("WinHttpQueryHeaders failed (Win32 error {err})"));
    }

    let body = read_winhttp_response_body(&request, max_resp_bytes)?;
    Ok((status_code as u16, body))
}

/// Perform a synchronous HTTP/HTTPS GET request using WinHTTP.
pub fn get_json(
    url: &str,
    headers: &[(&str, &str)],
    timeout_ms: u32,
    max_resp_bytes: usize,
) -> Result<(u16, String), String> {
    send_http_request("GET", url, headers, None, timeout_ms, max_resp_bytes)
}

/// Perform a synchronous HTTP/HTTPS POST with JSON body using WinHTTP.
pub fn post_json(
    url: &str,
    headers: &[(&str, &str)],
    body_json: &str,
    timeout_ms: u32,
    max_resp_bytes: usize,
) -> Result<(u16, String), String> {
    send_http_request("POST", url, headers, Some(body_json), timeout_ms, max_resp_bytes)
}

/// Protect a UTF-8 string with Windows DPAPI (current user scope) and return `"dpapi:<base64>"`.
pub fn dpapi_protect_str(plain: &str) -> Result<String, String> {
    let plain_bytes = plain.as_bytes();
    let cb_data = u32::try_from(plain_bytes.len())
        .map_err(|_| "plaintext exceeds u32::MAX bytes".to_string())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: if plain_bytes.is_empty() {
            ptr::null_mut()
        } else {
            plain_bytes.as_ptr() as *mut u8
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("CryptProtectData failed (Win32 error {err})"));
    }
    let _guard = LocalAllocGuard(out_blob.pbData);
    let cipher = if out_blob.cbData == 0 || out_blob.pbData.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }
    };
    Ok(format!("dpapi:{}", STANDARD.encode(cipher)))
}

/// Unprotect a `"dpapi:<base64>"` token encrypted by `dpapi_protect_str`.
pub fn dpapi_unprotect_str(token: &str) -> Result<String, String> {
    let b64 = token
        .strip_prefix("dpapi:")
        .ok_or_else(|| "token must start with 'dpapi:'".to_string())?;
    let cipher = STANDARD
        .decode(b64)
        .map_err(|e| format!("invalid base64 in dpapi token: {e}"))?;
    let cb_data = u32::try_from(cipher.len())
        .map_err(|_| "ciphertext exceeds u32::MAX bytes".to_string())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: if cipher.is_empty() {
            ptr::null_mut()
        } else {
            cipher.as_ptr() as *mut u8
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(format!("CryptUnprotectData failed (Win32 error {err})"));
    }
    let _guard = LocalAllocGuard(out_blob.pbData);
    let plain_bytes = if out_blob.cbData == 0 || out_blob.pbData.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec()
    };
    String::from_utf8(plain_bytes).map_err(|e| format!("decrypted bytes are not valid UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_allowed_url_allows_gemini_and_localhost() {
        let ep1 = validate_allowed_url(
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent",
        )
        .unwrap();
        assert!(ep1.is_https);
        assert_eq!(ep1.host, "generativelanguage.googleapis.com");
        assert_eq!(ep1.port, 443);
        assert_eq!(
            ep1.path_and_query,
            "/v1beta/models/gemini-2.5-flash:generateContent"
        );

        let ep2 = validate_allowed_url("http://127.0.0.1:11434/api/chat").unwrap();
        assert!(!ep2.is_https);
        assert_eq!(ep2.host, "127.0.0.1");
        assert_eq!(ep2.port, 11434);
        assert_eq!(ep2.path_and_query, "/api/chat");

        let ep3 = validate_allowed_url("http://localhost/v1/chat/completions").unwrap();
        assert!(!ep3.is_https);
        assert_eq!(ep3.host, "localhost");
        assert_eq!(ep3.port, 80);
        assert_eq!(ep3.path_and_query, "/v1/chat/completions");
    }

    #[test]
    fn test_validate_allowed_url_blocks_disallowed_and_query_key() {
        assert!(validate_allowed_url("https://evil.com/v1beta").is_err());
        assert!(validate_allowed_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_allowed_url("http://generativelanguage.googleapis.com/v1beta").is_err());
        assert!(
            validate_allowed_url("https://generativelanguage.googleapis.com/v1beta?key=abc")
                .is_err()
        );
        assert!(
            validate_allowed_url("https://generativelanguage.googleapis.com/v1beta?foo=1&key=abc")
                .is_err()
        );
        assert!(validate_allowed_url("https://user@generativelanguage.googleapis.com/v1").is_err());
        assert!(validate_allowed_url("http://localhost:8080/chat#frag").is_err());
        assert!(validate_allowed_url("").is_err());
    }

    #[test]
    fn test_dpapi_roundtrip() {
        let secret = "AIzaSyDummySecretValue_12345!";
        let protected = dpapi_protect_str(secret).expect("dpapi_protect_str should succeed");
        assert!(protected.starts_with("dpapi:"));
        assert_ne!(protected, format!("dpapi:{secret}"));
        let recovered = dpapi_unprotect_str(&protected).expect("dpapi_unprotect_str should succeed");
        assert_eq!(recovered, secret);
        assert!(dpapi_unprotect_str("plain-not-dpapi").is_err());
    }
}
