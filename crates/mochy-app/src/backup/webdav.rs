//! Backups in a "Mochy Backups" folder on any WebDAV server (Nextcloud,
//! ownCloud, pCloud, Koofr, Yandex Disk, a NAS …) — port of Android
//! `backup/WebDavCloud.kt` + `BackupNames` (8b007fcf). WebDAV needs nothing
//! but the address and login the user types in, so unlike Android's Dropbox
//! and OneDrive (which need Mochy's own registered app keys) it works on the
//! desktop without shipping any secret. The login is stored DPAPI-encrypted
//! (`webdav_backup.bin`), never in settings.json.

use std::time::Duration;

use serde::{Deserialize, Serialize};

const FOLDER: &str = "Mochy Backups";
const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/><d:getlastmodified/><d:resourcetype/></d:prop></d:propfind>"#;
pub const SECRET: &str = "webdav_backup";

/// The saved WebDAV login (secret as a whole: it holds the password).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavAccount {
    /// Normalised `https://…/` address.
    pub url: String,
    pub username: String,
    pub password: String,
}

impl WebDavAccount {
    pub fn load() -> Option<Self> {
        serde_json::from_str(&mochy_storage::secrets::load_secret(SECRET)?).ok()
    }

    pub fn save(&self) -> Result<(), String> {
        mochy_storage::secrets::save_secret(SECRET, &serde_json::to_string(self).map_err(|e| e.to_string())?)
    }

    pub fn forget() {
        mochy_storage::secrets::delete_secret(SECRET);
    }

    /// Host to show in the settings ("Connected to cloud.example.com").
    pub fn host(&self) -> String {
        self.url.split("://").nth(1).unwrap_or(&self.url).split('/').next().unwrap_or_default().to_string()
    }
}

/// What can go wrong, each with its own message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudProblem {
    Offline,
    WrongLogin,
    BadAddress,
    NotFound,
    NotWebDav,
    Full,
    Busy,
}

impl CloudProblem {
    pub fn message(self) -> &'static str {
        match self {
            CloudProblem::Offline => "Couldn't reach the server. Check your connection.",
            CloudProblem::WrongLogin => "The server didn't accept that username and password.",
            CloudProblem::BadAddress => "That doesn't look like an https:// server address.",
            CloudProblem::NotFound => "Nothing was found at that address.",
            CloudProblem::NotWebDav => "That address isn't a WebDAV server.",
            CloudProblem::Full => "The server is out of space.",
            CloudProblem::Busy => "The server is having trouble right now. Try again later.",
        }
    }

    /// The codes every request shares.
    pub fn of_status(code: u16) -> Self {
        match code {
            401 | 403 => CloudProblem::WrongLogin,
            404 | 409 => CloudProblem::NotFound,
            507 => CloudProblem::Full,
            _ => CloudProblem::Busy,
        }
    }
}

/// One backup zip on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudBackupFile {
    pub name: String,
    pub bytes: u64,
    /// Unix seconds (0 when the server didn't say).
    pub modified: i64,
}

impl CloudBackupFile {
    pub fn device(&self) -> String {
        names::device_of(&self.name)
    }
}

/// What the user typed as a server address: https added when left off and a
/// slash at the end; None unless it is an https URL with a host.
pub fn address_of(typed: &str) -> Option<String> {
    let t = typed.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let rest = with_scheme.strip_prefix("https://").or_else(|| with_scheme.strip_prefix("HTTPS://"))?;
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || host.starts_with(':') || host.contains('@') {
        return None;
    }
    Some(if with_scheme.ends_with('/') { with_scheme } else { format!("{with_scheme}/") })
}

/// Percent-encode one path segment.
fn segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn folder_url(address: &str) -> String {
    format!("{address}{}/", segment(FOLDER))
}

fn basic(user: &str, pass: &str) -> String {
    format!("Basic {}", base64(format!("{user}:{pass}").as_bytes()))
}

/// Standard base64 with padding (no extra dependency for one header).
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Mochy")
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        // never follow a redirect away with the login attached
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

fn method(name: &str) -> reqwest::Method {
    reqwest::Method::from_bytes(name.as_bytes()).expect("valid method")
}

pub struct WebDavCloud {
    folder: String,
    login: String,
    http: reqwest::Client,
}

impl WebDavCloud {
    pub fn new(account: &WebDavAccount) -> Self {
        Self { folder: folder_url(&account.url), login: basic(&account.username, &account.password), http: http() }
    }

    /// Check the address and login, then make the backup folder.
    pub async fn connect(address: &str, username: &str, password: &str) -> Result<WebDavAccount, CloudProblem> {
        let url = address_of(address).ok_or(CloudProblem::BadAddress)?;
        let http = http();
        let login = basic(username, password);
        let r = http
            .request(method("PROPFIND"), &url)
            .header("Authorization", &login)
            .header("Depth", "0")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .send()
            .await
            .map_err(|_| CloudProblem::Offline)?;
        match r.status().as_u16() {
            401 | 403 => return Err(CloudProblem::WrongLogin),
            404 => return Err(CloudProblem::NotFound),
            207 => {}
            // a plain web page answers PROPFIND with an error or a page
            _ => return Err(CloudProblem::NotWebDav),
        }
        let account = WebDavAccount { url, username: username.to_string(), password: password.to_string() };
        Self::new(&account).make_folder().await?;
        Ok(account)
    }

    fn file_url(&self, name: &str) -> String {
        format!("{}{}", self.folder, segment(name))
    }

    /// 405 means it is already there, which is just as good.
    async fn make_folder(&self) -> Result<(), CloudProblem> {
        let r = self.http.request(method("MKCOL"), &self.folder).header("Authorization", &self.login).send().await.map_err(|_| CloudProblem::Offline)?;
        let code = r.status().as_u16();
        if (200..300).contains(&code) || code == 405 { Ok(()) } else { Err(CloudProblem::of_status(code)) }
    }

    pub async fn upload(&self, bytes: Vec<u8>, name: &str) -> Result<(), CloudProblem> {
        // the folder may have been deleted on the server since connecting
        self.make_folder().await?;
        let r = self
            .http
            .put(self.file_url(name))
            .header("Authorization", &self.login)
            .header("Content-Type", "application/zip")
            .body(bytes)
            .send()
            .await
            .map_err(|_| CloudProblem::Offline)?;
        let code = r.status().as_u16();
        if (200..300).contains(&code) { Ok(()) } else { Err(CloudProblem::of_status(code)) }
    }

    /// Every Mochy backup in the folder, from any device, newest first.
    pub async fn list(&self) -> Result<Vec<CloudBackupFile>, CloudProblem> {
        let r = self
            .http
            .request(method("PROPFIND"), &self.folder)
            .header("Authorization", &self.login)
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .send()
            .await
            .map_err(|_| CloudProblem::Offline)?;
        let code = r.status().as_u16();
        if code == 404 {
            return Ok(Vec::new());
        }
        if !(200..300).contains(&code) {
            return Err(CloudProblem::of_status(code));
        }
        let body = r.text().await.map_err(|_| CloudProblem::Offline)?;
        let mut files: Vec<CloudBackupFile> = parse_listing(&body).into_iter().filter(|f| names::is_backup(&f.name)).collect();
        files.sort_by(|a, b| b.name.cmp(&a.name).then(b.modified.cmp(&a.modified)));
        Ok(files)
    }

    pub async fn download(&self, name: &str) -> Result<Vec<u8>, CloudProblem> {
        let r = self.http.get(self.file_url(name)).header("Authorization", &self.login).send().await.map_err(|_| CloudProblem::Offline)?;
        let code = r.status().as_u16();
        if !(200..300).contains(&code) {
            return Err(CloudProblem::of_status(code));
        }
        r.bytes().await.map(|b| b.to_vec()).map_err(|_| CloudProblem::Offline)
    }

    pub async fn delete(&self, name: &str) -> Result<(), CloudProblem> {
        let r = self.http.delete(self.file_url(name)).header("Authorization", &self.login).send().await.map_err(|_| CloudProblem::Offline)?;
        let code = r.status().as_u16();
        if (200..300).contains(&code) || code == 404 { Ok(()) } else { Err(CloudProblem::of_status(code)) }
    }

    /// Only this device's own backups past `keep` are deleted; a hiccup here
    /// never fails the backup that just worked.
    pub async fn trim(&self, device: &str, keep: usize) {
        let Ok(files) = self.list().await else { return };
        let mine: Vec<&CloudBackupFile> = files.iter().filter(|f| names::is_from(&f.name, device)).collect();
        for f in mine.into_iter().skip(keep.max(1)) {
            if let Err(e) = self.delete(&f.name).await {
                tracing::debug!("couldn't trim old backup {}: {e:?}", f.name);
            }
        }
    }
}

/// Local name of an XML tag (`d:href` → `href`), lowercased.
fn local(tag: &str) -> String {
    let name = tag.split(|c: char| c.is_whitespace() || c == '/' || c == '>').next().unwrap_or_default();
    name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Files in a PROPFIND multistatus reply (folders left out). Tolerant of any
/// namespace prefix the server picks.
pub fn parse_listing(xml: &str) -> Vec<CloudBackupFile> {
    let mut out = Vec::new();
    let (mut href, mut bytes, mut modified, mut is_folder) = (String::new(), 0u64, 0i64, false);
    let mut reading = String::new();
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let text = &rest[..lt];
        if !text.trim().is_empty() {
            let t = xml_unescape(text.trim());
            match reading.as_str() {
                "href" => href.push_str(&t),
                "getcontentlength" => bytes = t.parse().unwrap_or(0),
                "getlastmodified" => modified = parse_http_date(&t).unwrap_or(0),
                _ => {}
            }
        }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(close) = tag.strip_prefix('/') {
            let name = local(close);
            reading.clear();
            if name == "response" {
                if !is_folder {
                    let name = percent_decode(href.trim_end_matches('/').rsplit('/').next().unwrap_or_default());
                    if !name.is_empty() {
                        out.push(CloudBackupFile { name, bytes, modified });
                    }
                }
                href.clear();
                bytes = 0;
                modified = 0;
                is_folder = false;
            }
            continue;
        }
        let name = local(tag);
        let self_closing = tag.ends_with('/');
        match name.as_str() {
            "response" => {
                href.clear();
                bytes = 0;
                modified = 0;
                is_folder = false;
            }
            "collection" => is_folder = true,
            _ if !self_closing => reading = name,
            _ => {}
        }
    }
    out
}

/// RFC 1123 date (`Tue, 01 Dec 2026 14:43:39 GMT`) → unix seconds.
pub fn parse_http_date(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 5 {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| parts[2].to_ascii_lowercase().starts_with(m))? as i64
        + 1;
    let year: i64 = parts[3].parse().ok()?;
    let hms: Vec<i64> = parts[4].split(':').filter_map(|x| x.parse().ok()).collect();
    if hms.len() != 3 {
        return None;
    }
    Some(names::days_from_civil(year, month, day) * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2])
}

/// Backup file names: `mochy-backup-<device>-<yyyyMMdd>-<HHmmss>.zip` (same
/// scheme as Android, so each device keeps and trims only its own).
pub mod names {
    const PREFIX: &str = "mochy-backup-";
    const SUFFIX: &str = ".zip";

    pub fn new_name(device: &str, unix_secs: i64) -> String {
        format!("{PREFIX}{device}-{}{SUFFIX}", stamp(unix_secs))
    }

    /// `yyyyMMdd-HHmmss` (UTC).
    pub fn stamp(unix_secs: i64) -> String {
        let days = unix_secs.div_euclid(86_400);
        let secs = unix_secs.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
    }

    fn has_stamp(stem: &str) -> bool {
        // "-" + 8 digits + "-" + 6 digits at the end
        let b = stem.as_bytes();
        if b.len() < 16 {
            return false;
        }
        let tail = &b[b.len() - 16..];
        tail[0] == b'-' && tail[9] == b'-' && tail[1..9].iter().all(u8::is_ascii_digit) && tail[10..].iter().all(u8::is_ascii_digit)
    }

    pub fn is_backup(name: &str) -> bool {
        name.starts_with(PREFIX) && name.ends_with(SUFFIX) && has_stamp(&name[..name.len() - SUFFIX.len()])
    }

    pub fn device_of(name: &str) -> String {
        let stem = name.strip_prefix(PREFIX).unwrap_or(name).strip_suffix(SUFFIX).unwrap_or(name);
        if has_stamp(stem) { stem[..stem.len() - 16].to_string() } else { stem.to_string() }
    }

    pub fn is_from(name: &str, device: &str) -> bool {
        is_backup(name) && device_of(name) == device
    }

    /// Howard Hinnant's days → (year, month, day).
    pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (if m <= 2 { y + 1 } else { y }, m, d)
    }

    pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(address_of("cloud.example.com/remote.php/dav/files/me").as_deref(), Some("https://cloud.example.com/remote.php/dav/files/me/"));
        assert_eq!(address_of(" https://nas.local:5006/ ").as_deref(), Some("https://nas.local:5006/"));
        assert_eq!(address_of("http://plain.example.com"), None, "https only: the password goes along");
        assert_eq!(address_of(""), None);
        assert_eq!(address_of("https://"), None);
        assert_eq!(address_of("https://user@host/"), None);
        assert_eq!(folder_url("https://h/dav/"), "https://h/dav/Mochy%20Backups/");
        let a = WebDavAccount { url: "https://cloud.example.com/dav/".into(), username: "u".into(), password: "p".into() };
        assert_eq!(a.host(), "cloud.example.com");
        assert_eq!(basic("Aladdin", "open sesame"), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(percent_decode("a%20b%zz%"), "a b%zz%");

    }

    #[test]
    fn names_roundtrip() {
        // 2026-12-01 14:43:39 UTC
        let t = 1_796_136_219;
        assert_eq!(names::stamp(t), "20261201-144339");
        let n = names::new_name("desktop-ab12", t);
        assert_eq!(n, "mochy-backup-desktop-ab12-20261201-144339.zip");
        assert!(names::is_backup(&n));
        assert_eq!(names::device_of(&n), "desktop-ab12");
        assert!(names::is_from(&n, "desktop-ab12"));
        assert!(!names::is_from(&n, "desktop"));
        assert!(names::is_backup("mochy-backup-redmi-note-11-20250101-000000.zip"), "Android backups are listed too");
        assert!(!names::is_backup("mochy-backup-x.zip"));
        assert!(!names::is_backup("notes.txt"));
        assert_eq!(names::days_from_civil(1970, 1, 1), 0);
        assert_eq!(names::civil_from_days(names::days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(parse_http_date("Tue, 01 Dec 2026 14:43:39 GMT"), Some(t));
        assert_eq!(parse_http_date("garbage"), None);
    }

    #[test]
    fn listing_parses_any_prefix() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
 <d:response><d:href>/dav/Mochy%20Backups/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
 <d:response><d:href>/dav/Mochy%20Backups/mochy-backup-pc-20261201-144339.zip</d:href><d:propstat><d:prop>
   <d:getcontentlength>12345</d:getcontentlength><d:getlastmodified>Tue, 01 Dec 2026 14:43:39 GMT</d:getlastmodified><d:resourcetype/>
 </d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let files = parse_listing(xml);
        assert_eq!(files, vec![CloudBackupFile { name: "mochy-backup-pc-20261201-144339.zip".into(), bytes: 12345, modified: 1_796_136_219 }]);
        assert_eq!(files[0].device(), "pc");
        let upper = r#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>https://h/x/a%20b.zip</D:href><D:propstat><D:prop><lp1:getcontentlength xmlns:lp1="DAV:">7</lp1:getcontentlength><D:resourcetype></D:resourcetype></D:prop></D:propstat></D:response></D:multistatus>"#;
        let f = parse_listing(upper);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].name, "a b.zip");
        assert_eq!(f[0].bytes, 7);
        assert_eq!(CloudProblem::of_status(507), CloudProblem::Full);
        assert_eq!(CloudProblem::of_status(401), CloudProblem::WrongLogin);
    }
}
