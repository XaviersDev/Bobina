//! New versions from the releases page on GitHub.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

pub const REPO: &str = "XaviersDev/Bobina";
/// The installer is the program under another name. Versions before 0.5.1 look for `bobina.exe`.
const FILE: &str = "bobina-setup.exe";
/// Many times the size of the program: more than that is not it.
const MOST: usize = 64 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    /// SHA-256 of the file as GitHub computed it.
    sum: String,
}

type Fault = String;

/// A newer version, if there is one.
pub fn look(repo: &str) -> Result<Option<Update>, Fault> {
    let body = get(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    parse(&body, env!("CARGO_PKG_VERSION"))
}

fn parse(body: &[u8], own: &str) -> Result<Option<Update>, Fault> {
    let r: Release = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let version = r.tag_name.trim_start_matches('v').to_string();
    if r.draft || r.prerelease || number(&version) <= number(own) {
        return Ok(None);
    }
    let a = r.assets.into_iter().find(|a| a.name.eq_ignore_ascii_case(FILE)).ok_or("no file in the release")?;
    let sum = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).ok_or("no checksum")?.to_lowercase();
    if !a.browser_download_url.starts_with("https://github.com/") {
        return Err("a strange address".into());
    }
    Ok(Some(Update { version, url: a.browser_download_url, sum }))
}

/// "1.10.2" as numbers. Whatever is no number counts as older than everything.
fn number(v: &str) -> Vec<u32> {
    let v: Option<Vec<u32>> = v.split('.').map(|p| p.parse().ok()).collect();
    v.unwrap_or_default()
}

/// Loads the new version and puts it in the place of this one. The running file is only renamed, so
/// it works on until the program ends.
pub fn install(u: &Update) -> Result<PathBuf, Fault> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let data = get(&u.url)?;
    swap(&exe, &data, u)?;
    Ok(exe)
}

fn swap(exe: &Path, data: &[u8], u: &Update) -> Result<(), Fault> {
    if sha256(data)? != u.sum || !data.starts_with(b"MZ") {
        return Err("the file is damaged".into());
    }
    let (new, old) = (exe.with_extension("new"), exe.with_extension("old"));
    let text = |e: std::io::Error| e.to_string();
    std::fs::write(&new, data).map_err(text)?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(text)?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(e.to_string());
    }
    Ok(())
}

/// The previous version, left behind by `install`.
pub fn clean() {
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("old");
        if old.exists() {
            std::thread::spawn(move || {
                // It may still be closing.
                for _ in 0..20 {
                    if std::fs::remove_file(&old).is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
        }
    }
}

pub fn page() -> PathBuf {
    format!("https://github.com/{REPO}/releases/latest").into()
}

struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(p: *mut core::ffi::c_void) -> Result<Self, Fault> {
        if p.is_null() { Err(windows::core::Error::from_win32().to_string()) } else { Ok(Self(p)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn get(url: &str) -> Result<Vec<u8>, Fault> {
    let rest = url.strip_prefix("https://").ok_or("not https")?;
    let (host, path) = rest.split_once('/').ok_or("no path")?;
    let text = |e: windows::core::Error| e.to_string();
    unsafe {
        let agent = HSTRING::from(concat!("Bobina/", env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000).map_err(text)?;
        let c = Handle::new(WinHttpConnect(s.0, &HSTRING::from(host), 443, 0))?;
        let path = HSTRING::from(format!("/{path}"));
        let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &path, None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0).map_err(text)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(text)?;
        let (mut code, mut n) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(r.0, what, PCWSTR::null(), Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut()).map_err(text)?;
        if code != 200 {
            return Err(format!("answer {code}"));
        }
        let (mut out, mut buf) = (Vec::new(), vec![0u8; 64 << 10]);
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n).map_err(text)?;
            if n == 0 {
                return Ok(out);
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > MOST {
                return Err("too big".into());
            }
        }
    }
}

fn sha256(data: &[u8]) -> Result<String, Fault> {
    let mut h = [0u8; 32];
    let r = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut h) };
    r.ok().map_err(|e| e.to_string())?;
    Ok(h.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_releases_count() {
        let j = |tag: &str, extra: &str| {
            format!(r#"{{"tag_name":"{tag}"{extra},"assets":[{{"name":"Bobina-Setup.exe","browser_download_url":"https://github.com/a/b/x","digest":"sha256:AB"}}]}}"#)
        };
        let p = |s: String| parse(s.as_bytes(), "0.9.0");
        assert_eq!(p(j("v0.10.0", "")).unwrap().unwrap().version, "0.10.0");
        assert_eq!(p(j("v0.10.0", "")).unwrap().unwrap().sum, "ab");
        assert_eq!(p(j("v0.9.0", "")), Ok(None));
        assert_eq!(p(j("v1.0.0", r#","prerelease":true"#)), Ok(None));
        assert_eq!(p(j("nightly", "")), Ok(None));
        assert!(p(r#"{"tag_name":"v2.0.0","assets":[]}"#.into()).is_err());
        assert!(p(j("v2.0.0", "").replace("https://github.com", "https://example.com")).is_err());
    }

    #[test]
    fn a_damaged_file_never_replaces_the_program() {
        let d = std::env::temp_dir().join(format!("bobina-up-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("bobina.exe");
        std::fs::write(&exe, "old").unwrap();
        let u = Update { version: "9".into(), url: String::new(), sum: sha256(b"MZ new").unwrap() };
        assert!(swap(&exe, b"MZ bad", &u).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        swap(&exe, b"MZ new", &u).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new");
        assert_eq!(std::fs::read(d.join("bobina.old")).unwrap(), b"old");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_checksum_is_right() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
