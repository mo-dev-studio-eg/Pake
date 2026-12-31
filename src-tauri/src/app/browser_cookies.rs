//! One-click browser cookie sync for the Windows tray menu.
//!
//! The user presses the button; we read the cookie stores of installed
//! browsers, keep only the cookies for this app's registrable domain, and
//! inject them into the app's own webview profile so the page opens already
//! signed in. Nothing runs at startup and nothing is read silently: the
//! click is the consent.
//!
//! Firefox-family browsers (Firefox, Zen, LibreWolf, Floorp, Waterfox,
//! Pale Moon, SeaMonkey and friends) store cookies unencrypted in
//! `cookies.sqlite`. Chromium browsers (Chrome, Edge, Brave, Vivaldi, Opera,
//! Yandex, Arc and others) encrypt theirs: pre-v20 profiles decrypt with a
//! DPAPI-protected AES key from `Local State`, while current versions
//! (App-Bound Encryption, v20) can only be decrypted by the browser process
//! itself, so those surface a clear "protected" message instead of a fake
//! success.

/// One cookie read from a browser store, ready to hand to the webview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// Unix seconds; 0 means a session cookie.
    pub expires_unix: i64,
    pub http_only: bool,
    pub secure: bool,
    /// `Lax` / `Strict` / `None` when the source store records one.
    pub same_site: Option<String>,
}

/// One supported browser found on this device, offered in the picker
/// window. `id` is `firefox:<n>` or `chromium:<n>` over the detected lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub id: String,
    pub label: String,
}

/// Outcome of one sync press: cookies applied plus one human line per
/// browser tried (plain text for the page toast; never cookie values).
#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub imported: usize,
    pub lines: Vec<String>,
}

pub fn normalize_domain(domain: &str) -> String {
    domain.trim().trim_start_matches('.').to_ascii_lowercase()
}

/// Whether a cookie found in another browser's store belongs to this app:
/// its domain is the app's registrable domain or a parent of the app host.
///
/// Google sign-in is the special case that motivates the sync: the session
/// cookies YouTube Music actually reads live on `.google.com`, not on
/// `youtube.com`, so the two registrable domains are one family for this
/// check (in both directions).
pub fn cookie_matches_domain(cookie_domain: &str, app_domain: Option<&str>) -> bool {
    let cookie_domain = normalize_domain(cookie_domain);
    if cookie_domain.is_empty() {
        return false;
    }
    let Some(app) = app_domain
        .map(normalize_domain)
        .filter(|d| !d.is_empty())
    else {
        return false;
    };
    if app == cookie_domain || app.ends_with(&format!(".{cookie_domain}")) {
        return true;
    }
    const GOOGLE_FAMILY: [&str; 2] = ["google.com", "youtube.com"];
    GOOGLE_FAMILY.contains(&app.as_str())
        && (cookie_domain == "google.com"
            || cookie_domain.ends_with(".google.com")
            || cookie_domain == "youtube.com"
            || cookie_domain.ends_with(".youtube.com"))
}

pub fn is_expired(expires_unix: i64, now_unix: i64) -> bool {
    expires_unix != 0 && expires_unix <= now_unix
}

/// Chromium stores expiry as microseconds since 1601-01-01.
pub fn chrome_expiry_to_unix(expires_utc_us: i64) -> i64 {
    if expires_utc_us <= 0 {
        return 0;
    }
    let unix = expires_utc_us / 1_000_000 - 11_644_473_600;
    if unix < 0 {
        0
    } else {
        unix
    }
}

/// Current Chromium values start `v20` when App-Bound Encryption protects
/// them; no external program can decrypt those.
pub fn is_app_bound_value(encrypted: &[u8]) -> bool {
    encrypted.starts_with(b"v20")
}

/// After AES-GCM decryption, newer Chromium prepends the 32-byte SHA-256 of
/// the cookie host. Strip it when the remainder is valid UTF-8 value text.
pub fn strip_decrypted_prefix(plain: &[u8]) -> Vec<u8> {
    if plain.len() > 32 {
        if let Ok(text) = std::str::from_utf8(&plain[32..]) {
            if !text.is_empty() && text.chars().all(|c| !c.is_control()) {
                return plain[32..].to_vec();
            }
        }
    }
    plain.to_vec()
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{
        chrome_expiry_to_unix, cookie_matches_domain, is_app_bound_value, is_expired,
        strip_decrypted_prefix, BrowserCookie, SyncReport,
    };
    use std::path::{Path, PathBuf};
    use tauri::WebviewWindow;

    fn now_unix() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn temp_copy(source: &Path, label: &str) -> Option<PathBuf> {
        let unique = format!(
            "pake-cookie-sync-{}-{label}-{}",
            std::process::id(),
            now_unix()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).ok()?;
        let dest = dir.join(source.file_name()?);
        std::fs::copy(source, &dest).ok()?;
        // SQLite WAL content lives in the sidecar; copy it alongside so the
        // snapshot includes recently-written cookies.
        for suffix in ["-wal", "-shm"] {
            let side = PathBuf::from(format!("{}{suffix}", source.display()));
            if side.exists() {
                let _ = std::fs::copy(&side, PathBuf::from(format!("{}{suffix}", dest.display())));
            }
        }
        Some(dest)
    }

    fn cleanup_copy(db_path: &Path) {
        if let Some(dir) = db_path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn filter(cookies: Vec<BrowserCookie>, app_domain: Option<&str>, now: i64) -> Vec<BrowserCookie> {
        cookies
            .into_iter()
            .filter(|c| {
                !c.name.is_empty()
                    && cookie_matches_domain(&c.domain, app_domain)
                    && !is_expired(c.expires_unix, now)
            })
            .collect()
    }

    /// Firefox-family browsers share the same `profiles.ini` +
    /// `cookies.sqlite` layout; only the roaming root differs.
    fn firefox_roots() -> Vec<(&'static str, PathBuf)> {
        let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) else {
            return Vec::new();
        };
        let candidates: Vec<(&'static str, PathBuf)> = vec![
            ("Firefox", roaming.join("Mozilla").join("Firefox")),
            (
                "Firefox Developer Edition",
                roaming
                    .join("Mozilla")
                    .join("Firefox Developer Edition"),
            ),
            (
                "Firefox Nightly",
                roaming.join("Mozilla").join("Firefox Nightly"),
            ),
            ("Zen", roaming.join("zen")),
            ("LibreWolf", roaming.join("librewolf")),
            ("Floorp", roaming.join("Floorp")),
            ("Mercury", roaming.join("Mercury")),
            ("Waterfox", roaming.join("Waterfox")),
            (
                "Waterfox",
                roaming.join("Waterfox Ltd").join("Waterfox"),
            ),
            (
                "Pale Moon",
                roaming
                    .join("Moonchild Productions")
                    .join("Pale Moon"),
            ),
            ("SeaMonkey", roaming.join("Mozilla").join("SeaMonkey")),
        ];
        candidates
            .into_iter()
            .filter(|(_, root)| root.join("profiles.ini").exists())
            .collect()
    }

    fn read_firefox_store(
        label: &str,
        firefox_dir: &Path,
        app_domain: Option<&str>,
    ) -> Result<Vec<BrowserCookie>, String> {
        let ini = std::fs::read_to_string(firefox_dir.join("profiles.ini"))
            .map_err(|_| format!("{label} profiles.ini unreadable"))?;
        let profile = firefox_profile_path(firefox_dir, &ini)
            .ok_or_else(|| format!("{label} profile not found"))?;
        let db = profile.join("cookies.sqlite");
        if !db.exists() {
            return Err(format!("{label} cookie store not found"));
        }
        let copy = temp_copy(&db, "firefox")
            .ok_or_else(|| format!("Cannot copy {label} cookie store"))?;
        let result = read_firefox_db(&copy, app_domain);
        cleanup_copy(&copy);
        result
    }

    fn read_firefox_family(
        app_domain: Option<&str>,
    ) -> Vec<(String, Result<Vec<BrowserCookie>, String>)> {
        let roots = firefox_roots();
        if roots.is_empty() {
            return vec![(
                "Firefox-family".to_string(),
                Err("not found (Firefox, Zen, LibreWolf, Floorp, Waterfox, Pale Moon, SeaMonkey, Mercury, Nightly)".to_string()),
            )];
        }
        roots
            .into_iter()
            .map(|(label, root)| {
                (
                    label.to_string(),
                    read_firefox_store(label, &root, app_domain),
                )
            })
            .collect()
    }

    fn firefox_profile_path(firefox_dir: &Path, ini: &str) -> Option<PathBuf> {
        let mut default_path: Option<PathBuf> = None;
        let mut first_path: Option<PathBuf> = None;
        let mut in_install = false;
        for line in ini.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_install = line.to_ascii_lowercase().contains("install");
                continue;
            }
            if let Some(value) = line.strip_prefix("Default=") {
                if in_install {
                    default_path = Some(resolve_profile_path(firefox_dir, value.trim()));
                }
            } else if let Some(value) = line.strip_prefix("Path=") {
                let resolved = resolve_profile_path(firefox_dir, value.trim());
                if first_path.is_none() {
                    first_path = Some(resolved);
                }
            }
        }
        default_path.or(first_path)
    }

    fn resolve_profile_path(firefox_dir: &Path, value: &str) -> PathBuf {
        let path = PathBuf::from(value.replace('/', "\\"));
        if path.is_absolute() {
            path
        } else {
            firefox_dir.join(path)
        }
    }

    fn read_firefox_db(db: &Path, app_domain: Option<&str>) -> Result<Vec<BrowserCookie>, String> {
        let conn = rusqlite::Connection::open(db).map_err(|e| format!("Firefox store: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT name, value, host, path, expiry, isHttpOnly, isSecure FROM moz_cookies",
            )
            .map_err(|e| format!("Firefox query: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(BrowserCookie {
                    name: row.get::<_, String>(0)?,
                    value: row.get::<_, String>(1)?,
                    domain: row.get::<_, String>(2)?,
                    path: row.get::<_, String>(3)?,
                    expires_unix: row.get::<_, i64>(4).unwrap_or(0),
                    http_only: row.get::<_, i64>(5).unwrap_or(0) != 0,
                    secure: row.get::<_, i64>(6).unwrap_or(0) != 0,
                    same_site: None,
                })
            })
            .map_err(|e| format!("Firefox query: {e}"))?;
        let mut cookies = Vec::new();
        for row in rows {
            match row {
                Ok(cookie) => cookies.push(cookie),
                Err(_) => continue,
            }
        }
        Ok(filter(cookies, app_domain, now_unix()))
    }

    struct ChromiumBrowser {
        label: &'static str,
        user_data: PathBuf,
    }

    fn chromium_browsers() -> Vec<ChromiumBrowser> {
        let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
            return Vec::new();
        };
        let mut browsers = vec![
            ChromiumBrowser {
                label: "Chrome",
                user_data: local.join("Google").join("Chrome").join("User Data"),
            },
            ChromiumBrowser {
                label: "Edge",
                user_data: local.join("Microsoft").join("Edge").join("User Data"),
            },
            ChromiumBrowser {
                label: "Brave",
                user_data: local
                    .join("BraveSoftware")
                    .join("Brave-Browser")
                    .join("User Data"),
            },
            ChromiumBrowser {
                label: "Chromium",
                user_data: local.join("Chromium").join("User Data"),
            },
            ChromiumBrowser {
                label: "Vivaldi",
                user_data: local.join("Vivaldi").join("User Data"),
            },
            ChromiumBrowser {
                label: "Yandex",
                user_data: local
                    .join("Yandex")
                    .join("YandexBrowser")
                    .join("User Data"),
            },
            ChromiumBrowser {
                label: "Arc",
                user_data: local.join("Arc").join("User Data"),
            },
            ChromiumBrowser {
                label: "SRWare Iron",
                user_data: local
                    .join("SRWare Iron")
                    .join("User Data"),
            },
        ];
        // Opera keeps its profile (and Local State) in the roaming root
        // itself instead of a Default subdirectory.
        if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
            browsers.push(ChromiumBrowser {
                label: "Opera",
                user_data: roaming
                    .join("Opera Software")
                    .join("Opera Stable"),
            });
            browsers.push(ChromiumBrowser {
                label: "Opera GX",
                user_data: roaming
                    .join("Opera Software")
                    .join("Opera GX Stable"),
            });
        }
        browsers
            .into_iter()
            .filter(|browser| browser.user_data.exists())
            .collect()
    }

    fn chromium_key(user_data: &Path) -> Result<Vec<u8>, String> {
        use base64::Engine;
        let local_state = std::fs::read_to_string(user_data.join("Local State"))
            .map_err(|_| "Local State not found".to_string())?;
        let value: serde_json::Value =
            serde_json::from_str(&local_state).map_err(|_| "Local State unreadable".to_string())?;
        let encoded = value
            .get("os_crypt")
            .and_then(|v| v.get("encrypted_key"))
            .and_then(|v| v.as_str())
            .ok_or("No DPAPI key in Local State".to_string())?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "Local State key is not base64".to_string())?;
        let Some(encrypted) = raw.strip_prefix(b"DPAPI") else {
            return Err("Local State key has unexpected prefix".to_string());
        };
        dpapi_unprotect(encrypted)
    }

    fn dpapi_unprotect(encrypted: &[u8]) -> Result<Vec<u8>, String> {
        use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
        let input = CRYPT_INTEGER_BLOB {
            cbData: encrypted.len() as u32,
            pbData: encrypted.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: input describes the borrowed DPAPI blob bytes, which stay
        // alive for the call; output is freed with LocalFree after copying.
        let result = unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                0,
                &mut output,
            )
        };
        result.map_err(|_| "DPAPI decrypt failed".to_string())?;
        if output.pbData.is_null() || output.cbData == 0 {
            return Err("DPAPI returned no key".to_string());
        }
        // SAFETY: CryptUnprotectData allocated cbData bytes at pbData (freed
        // below with LocalFree, matching its allocation contract).
        let plain = unsafe {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        // SAFETY: pbData came from CryptUnprotectData, whose memory LocalFree
        // releases; this runs once for this call's output.
        unsafe {
            use windows::Win32::Foundation::{LocalFree, HLOCAL};
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
        }
        Ok(plain)
    }

    fn decrypt_chromium(key: &[u8], encrypted: &[u8]) -> Result<String, String> {
        use aes_gcm::aead::Aead;
        use aes_gcm::{Aes256Gcm, KeyInit};
        if is_app_bound_value(encrypted) {
            return Err("protected by App-Bound Encryption".to_string());
        }
        if let Some(rest) = encrypted.strip_prefix(b"v10") {
            if rest.len() < 12 {
                return Err("truncated v10 value".to_string());
            }
            let cipher = Aes256Gcm::new_from_slice(key)
                .map_err(|_| "invalid Chromium key length".to_string())?;
            let plain = cipher
                .decrypt(aes_gcm::Nonce::from_slice(&rest[..12]), &rest[12..])
                .map_err(|_| "AES decrypt failed".to_string())?;
            return Ok(String::from_utf8_lossy(&strip_decrypted_prefix(&plain)).into_owned());
        }
        // Pre-v10 profiles stored plaintext values.
        Ok(String::from_utf8_lossy(encrypted).into_owned())
    }

    fn read_chromium(browser: &ChromiumBrowser, app_domain: Option<&str>) -> Result<Vec<BrowserCookie>, String> {
        let key = chromium_key(&browser.user_data)?;
        let mut profiles: Vec<PathBuf> = Vec::new();
        // Opera's profile is the User Data root itself.
        if browser.user_data.join("Cookies").exists() {
            profiles.push(browser.user_data.clone());
        }
        for entry in std::fs::read_dir(&browser.user_data).map_err(|e| e.to_string())? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir()
                && (name == "Default" || name.starts_with("Profile "))
                && path.join("Cookies").exists()
            {
                profiles.push(path);
            }
        }
        if profiles.is_empty() {
            return Err("no cookie store in any profile".to_string());
        }
        let mut cookies = Vec::new();
        let mut protected = false;
        for profile in profiles {
            let db = profile.join("Cookies");
            let Some(copy) = temp_copy(&db, "chromium") else {
                continue;
            };
            let read = read_chromium_db(&copy, &key, app_domain, &mut protected);
            cleanup_copy(&copy);
            match read {
                Ok(mut found) => cookies.append(&mut found),
                Err(_) => continue,
            }
        }
        if cookies.is_empty() && protected {
            return Err(format!(
                "protected by App-Bound Encryption in current {}",
                browser.label
            ));
        }
        Ok(cookies)
    }

    fn read_chromium_db(
        db: &Path,
        key: &[u8],
        app_domain: Option<&str>,
        protected: &mut bool,
    ) -> Result<Vec<BrowserCookie>, String> {
        let conn = rusqlite::Connection::open(db).map_err(|e| format!("cookie store: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT name, encrypted_value, host_key, path, expires_utc, is_httponly, is_secure, has_expires FROM cookies",
            )
            .map_err(|e| format!("cookie query: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4).unwrap_or(0),
                    row.get::<_, i64>(5).unwrap_or(0) != 0,
                    row.get::<_, i64>(6).unwrap_or(0) != 0,
                    row.get::<_, i64>(7).unwrap_or(0) != 0,
                ))
            })
            .map_err(|e| format!("cookie query: {e}"))?;
        let mut cookies = Vec::new();
        for row in rows.flatten() {
            let (name, encrypted, host, path, expires_utc, http_only, secure, has_expires) = row;
            if !cookie_matches_domain(&host, app_domain) {
                continue;
            }
            let value = match decrypt_chromium(key, &encrypted) {
                Ok(value) => value,
                Err(err) => {
                    if err.contains("App-Bound") {
                        *protected = true;
                    }
                    continue;
                }
            };
            cookies.push(BrowserCookie {
                name,
                value,
                domain: host,
                path,
                expires_unix: if has_expires {
                    chrome_expiry_to_unix(expires_utc)
                } else {
                    0
                },
                http_only,
                secure,
                same_site: None,
            });
        }
        Ok(filter(cookies, app_domain, now_unix()))
    }

    fn apply_cookies(window: &WebviewWindow, cookies: &[BrowserCookie]) -> usize {
        let now = now_unix();
        let mut applied = 0;
        for cookie in cookies {
            let mut header = format!(
                "{}={}; Domain={}; Path={}",
                cookie.name,
                cookie.value,
                cookie.domain.trim_start_matches('.'),
                if cookie.path.is_empty() { "/" } else { &cookie.path }
            );
            if cookie.secure {
                header.push_str("; Secure");
            }
            if cookie.http_only {
                header.push_str("; HttpOnly");
            }
            if cookie.expires_unix > now {
                header.push_str(&format!("; Max-Age={}", cookie.expires_unix - now));
            }
            if let Some(same_site) = &cookie.same_site {
                header.push_str(&format!("; SameSite={same_site}"));
            }
            if let Ok(parsed) = tauri::webview::Cookie::parse(&header) {
                if window.set_cookie(parsed).is_ok() {
                    applied += 1;
                }
            }
        }
        applied
    }

    /// Read every installed browser's store for this app's domain and inject
    /// the matches into the app window's profile.
    pub fn sync_now(window: &WebviewWindow, app_domain: Option<&str>) -> SyncReport {
        let mut report = SyncReport::default();
        let mut all: Vec<BrowserCookie> = Vec::new();

        for (label, result) in read_firefox_family(app_domain) {
            match result {
                Ok(mut found) => {
                    report
                        .lines
                        .push(format!("{label}: {} cookies", found.len()));
                    all.append(&mut found);
                }
                Err(err) => report.lines.push(format!("{label}: {err}")),
            }
        }

        for browser in chromium_browsers() {
            match read_chromium(&browser, app_domain) {
                Ok(mut found) => {
                    report
                        .lines
                        .push(format!("{}: {} cookies", browser.label, found.len()));
                    all.append(&mut found);
                }
                Err(err) => report.lines.push(format!("{}: {err}", browser.label)),
            }
        }
        if chromium_browsers().is_empty() {
            report
                .lines
                .push("Chromium browsers: not found".to_string());
        }

        // Several Firefox-family browsers can share one profile layout; drop
        // exact duplicates so the toast count matches what is injected.
        let mut seen = std::collections::HashSet::new();
        all.retain(|cookie| {
            seen.insert((
                cookie.name.clone(),
                cookie.domain.clone(),
                cookie.path.clone(),
            ))
        });

        report.imported = apply_cookies(window, &all);
        if report.imported > 0 {
            crate::app::navigation::reload_window(window);
        }
        report
    }

    /// Supported browsers actually present on this device, in detection
    /// order. The picker window offers exactly these.
    pub fn detected_browsers() -> Vec<super::DetectedBrowser> {
        let mut detected = Vec::new();
        for (index, (label, _)) in firefox_roots().iter().enumerate() {
            detected.push(super::DetectedBrowser {
                id: format!("firefox:{index}"),
                label: (*label).to_string(),
            });
        }
        for (index, browser) in chromium_browsers().iter().enumerate() {
            detected.push(super::DetectedBrowser {
                id: format!("chromium:{index}"),
                label: browser.label.to_string(),
            });
        }
        detected
    }

    /// Sync from one previously detected browser only.
    pub fn sync_from_source(
        window: &WebviewWindow,
        source: &str,
        app_domain: Option<&str>,
    ) -> SyncReport {
        let mut report = SyncReport::default();
        let (kind, raw_index) = source.split_once(':').unwrap_or((source, ""));
        let index: usize = raw_index.parse().unwrap_or(usize::MAX);
        let result = match kind {
            "firefox" => {
                let roots = firefox_roots();
                match roots.get(index) {
                    Some((label, root)) => {
                        let label = *label;
                        (label.to_string(), read_firefox_store(label, root, app_domain))
                    }
                    None => ("Firefox".to_string(), Err("browser no longer found".to_string())),
                }
            }
            "chromium" => {
                let browsers = chromium_browsers();
                match browsers.get(index) {
                    Some(browser) => (
                        browser.label.to_string(),
                        read_chromium(browser, app_domain),
                    ),
                    None => (
                        "Chromium".to_string(),
                        Err("browser no longer found".to_string()),
                    ),
                }
            }
            _ => (kind.to_string(), Err("unknown browser source".to_string())),
        };
        match result.1 {
            Ok(found) => {
                report
                    .lines
                    .push(format!("{}: {} cookies", result.0, found.len()));
                report.imported = apply_cookies(window, &found);
            }
            Err(err) => report.lines.push(format!("{}: {err}", result.0)),
        }
        if report.imported > 0 {
            crate::app::navigation::reload_window(window);
        }
        report
    }

    /// The picker keeps the single-instance-friendly `pake-` label prefix so
    /// the built-in capability ("pake", "pake-*") grants its one command.
    const PICKER_LABEL: &str = "pake-cookie-sync";

    /// Show the browser picker window: one button per supported browser
    /// found on this device; picking one syncs only that browser and closes
    /// the picker. With nothing detected, say so on the main window instead.
    pub fn open_picker(app: &tauri::AppHandle) {
        use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
        let detected = detected_browsers();
        let Some(main) = app
            .get_webview_window("pake")
            .or_else(|| app.webview_windows().values().next().cloned())
        else {
            return;
        };
        if detected.is_empty() {
            crate::util::show_toast(&main, "No supported browser found on this device");
            return;
        }
        if let Some(existing) = app.get_webview_window(PICKER_LABEL) {
            let _ = existing.set_focus();
            return;
        }
        let url = match tauri::Url::parse("about:blank") {
            Ok(parsed) => WebviewUrl::CustomProtocol(parsed),
            Err(_) => return,
        };
        let window = match WebviewWindowBuilder::new(app, PICKER_LABEL, url)
            .title("Sync cookies from browser")
            .inner_size(380.0, 420.0)
            .min_inner_size(300.0, 220.0)
            .initialization_script(crate::app::page_request::bridge_script())
            .build()
        {
            Ok(window) => window,
            Err(_) => return,
        };
        let mut items = String::new();
        for browser in &detected {
            items.push_str(&format!(
                "<button data-browser=\"{}\" style=\"display:block;width:100%;text-align:left;padding:10px 12px;margin:0 0 8px;border:1px solid #8884;border-radius:8px;background:transparent;cursor:pointer;font:inherit;\">{}</button>",
                browser.id, browser.label
            ));
        }
        let html = format!(
            "<div style=\"font-family:system-ui,sans-serif;padding:16px;\"><h3 style=\"margin:0 0 4px;font-size:15px;\">Sync cookies from browser</h3><p style=\"margin:0 0 14px;font-size:12px;opacity:.75;\">Choose a browser signed in on this device. Only that browser is read.</p>{items}</div>"
        );
        let script = format!(
            "document.body.innerHTML = {}; \
             document.querySelectorAll('[data-browser]').forEach((b) => \
               b.addEventListener('click', async () => {{ \
                 try {{ await window.__PAKE_NATIVE__.core.invoke('sync_cookies_from', {{ source: b.dataset.browser }}); }} catch (e) {{}} \
                 window.__PAKE_NATIVE__.window.getCurrentWindow().close(); \
               }}));",
            serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".to_string())
        );
        let _ = window.eval(script);
        let _ = window.set_focus();
    }
}

#[cfg(target_os = "windows")]
pub use windows_impl::{open_picker, sync_from_source, sync_now};

#[cfg(not(target_os = "windows"))]
pub fn sync_now(_window: &tauri::WebviewWindow, _app_domain: Option<&str>) -> SyncReport {
    SyncReport {
        imported: 0,
        lines: vec!["Cookie sync is available on Windows only".to_string()],
    }
}

#[cfg(not(target_os = "windows"))]
pub fn sync_from_source(
    _window: &tauri::WebviewWindow,
    _source: &str,
    _app_domain: Option<&str>,
) -> SyncReport {
    sync_now(_window, _app_domain)
}

#[cfg(not(target_os = "windows"))]
pub fn open_picker(_app: &tauri::AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_matching_covers_subdomain_and_parent() {
        let app = Some("www.example.com");
        assert!(cookie_matches_domain(".example.com", app));
        assert!(cookie_matches_domain("example.com", app));
        assert!(cookie_matches_domain("www.example.com", app));
        assert!(!cookie_matches_domain("other.com", app));
        assert!(!cookie_matches_domain("ample.com", app));
        assert!(!cookie_matches_domain("sub.www.example.com", app));
        assert!(!cookie_matches_domain(".example.com", None));
        assert!(!cookie_matches_domain("", app));
        // Google sign-in: youtube.com apps need the .google.com session
        // cookies (and vice versa), but unrelated domains still fail.
        let music = Some("youtube.com");
        assert!(cookie_matches_domain(".google.com", music));
        assert!(cookie_matches_domain("accounts.google.com", Some("google.com")));
        assert!(cookie_matches_domain(".youtube.com", Some("google.com")));
        assert!(!cookie_matches_domain(".google.com", app));
        assert!(!cookie_matches_domain("evilgoogle.com", music));
        assert!(!cookie_matches_domain(".google.com.evil.com", music));
    }

    #[test]
    fn expiry_rules_treat_zero_as_session() {
        assert!(!is_expired(0, 100));
        assert!(is_expired(50, 100));
        assert!(!is_expired(150, 100));
        assert!(is_expired(100, 100));
    }

    #[test]
    fn chrome_expiry_converts_epoch_and_clamps() {
        // 2026-01-01T00:00:00Z in Chrome microseconds.
        assert_eq!(chrome_expiry_to_unix(13_418_419_200_000_000), 1_767_225_600);
        assert_eq!(chrome_expiry_to_unix(0), 0);
        assert_eq!(chrome_expiry_to_unix(-5), 0);
    }

    #[test]
    fn app_bound_values_are_detected_by_prefix() {
        assert!(is_app_bound_value(b"v20abcdef"));
        assert!(!is_app_bound_value(b"v10abcdef"));
        assert!(!is_app_bound_value(b""));
    }

    #[test]
    fn decrypted_prefix_strips_only_a_valid_hash() {
        let mut plain = vec![7u8; 32];
        plain.extend_from_slice(b"session-value");
        assert_eq!(strip_decrypted_prefix(&plain), b"session-value".to_vec());
        // Remainder with control bytes is not a value/prefix split.
        let control = vec![0u8; 40];
        assert_eq!(strip_decrypted_prefix(&control), control);
        assert_eq!(strip_decrypted_prefix(b"short"), b"short".to_vec());
    }
}
