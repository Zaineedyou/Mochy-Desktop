//! The signed-in Google session: the youtube.com cookies the sign-in window captured,
//! plus which signed-in account and channel they are for, and its `SAPISIDHASH`
//! authorization, as the web clients send it.
//!
//! Ported from BitChord Desktop Revived's `webmusic::Session` (without its listening
//! scoping): same hash scheme, same cookie rotation rules, same validation. The session
//! is kept in one plain file in the profile's data folder, written owner-only where the
//! platform allows it — BitChord keeps its copy in the OS credential store, which a
//! proot/container session usually cannot reach.

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "account.json";
pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountSession {
    pub cookie: String,
    #[serde(default)]
    pub session_index: u32,
    /// Brand channel to act as (X-Goog-PageId), when it isn't the account's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// The signed-in browser's visitor ID: signed-in requests carry it, as the site's do,
    /// not an anonymous visitor's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visitor_data: Option<String>,
}

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl AccountSession {
    pub fn new(cookie: String, session_index: u32, page_id: Option<String>) -> Self {
        Self { cookie, session_index, page_id, visitor_data: None }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.cookie.split(';').find_map(|kv| kv.trim().strip_prefix(name)?.strip_prefix('='))
    }

    /// `SAPISIDHASH` authorization, as the web clients send it.
    pub fn authorization(&self, origin: &str) -> Option<String> {
        let ts = now_s();
        let parts: Vec<String> = [("SAPISIDHASH", "SAPISID"), ("SAPISID1PHASH", "__Secure-1PAPISID"), ("SAPISID3PHASH", "__Secure-3PAPISID")]
            .iter()
            .filter_map(|(scheme, cookie)| {
                let sid = self.get(cookie)?;
                let hash = Sha1::digest(format!("{ts} {sid} {origin}"));
                Some(format!("{scheme} {ts}_{hash:x}"))
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// The signed-in headers for a request to `origin`.
    pub fn headers(&self, origin: &str) -> Vec<(String, String)> {
        let mut out = vec![("Cookie".into(), self.cookie.clone()), ("X-Goog-AuthUser".into(), self.session_index.to_string())];
        if let Some(auth) = self.authorization(origin) {
            out.push(("Authorization".into(), auth));
        }
        if let Some(p) = &self.page_id {
            out.push(("X-Goog-PageId".into(), p.clone()));
        }
        out
    }

    /// Google keeps a signed-in session alive by replacing its cookies as it's used
    /// (`__Secure-1PSIDTS`, `SIDCC`, …), and treats a copy that never takes the new
    /// ones as stolen. The session with these `Set-Cookie` headers applied, when they
    /// change anything. Only youtube.com-wide cookies count, and deletions are left out:
    /// a revoked session is noticed by the signed-out answers instead.
    pub fn updated<'a>(&self, set_cookies: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let year = 1970 + now_s() / 31_556_952;
        let mut jar: Vec<(String, String)> = self
            .cookie
            .split(';')
            .filter_map(|kv| kv.trim().split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
            .collect();
        let mut changed = false;
        for line in set_cookies {
            let mut parts = line.split(';');
            let Some((name, value)) = parts.next().and_then(|kv| kv.trim().split_once('=')) else { continue };
            let attr = |key: &str| parts.clone().find_map(|a| a.trim().split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.trim()));
            let wide = attr("domain").is_some_and(|d| d.trim_start_matches('.').eq_ignore_ascii_case("youtube.com"));
            let gone = value.is_empty()
                || attr("max-age").is_some_and(|a| a.parse::<i64>().is_ok_and(|a| a <= 0))
                || attr("expires").and_then(|e| e.split(|c: char| !c.is_ascii_digit()).find(|t| t.len() == 4)?.parse::<u64>().ok()).is_some_and(|y| y < year);
            if !wide || gone {
                continue;
            }
            match jar.iter_mut().find(|(k, _)| k == name) {
                Some((_, v)) if v == value => {}
                Some((_, v)) => {
                    *v = value.to_owned();
                    changed = true;
                }
                None => {
                    jar.push((name.to_owned(), value.to_owned()));
                    changed = true;
                }
            }
        }
        changed.then(|| Self {
            cookie: jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "),
            ..self.clone()
        })
    }

    /// Ask Google for fresh session cookies, as an open YouTube tab does every few
    /// minutes: the `Set-Cookie` headers it answers with.
    pub async fn rotate(&self, http: &reqwest::Client) -> Result<Vec<String>, String> {
        const ACCOUNTS: &str = "https://accounts.youtube.com";
        let resp = http
            .post(format!("{ACCOUNTS}/RotateCookies"))
            .header("User-Agent", UA)
            .header("Origin", ACCOUNTS)
            .header("Content-Type", "application/json")
            .header("Cookie", &self.cookie)
            .body(r#"[000,"-0000000000000000000"]"#)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err("signed out".into());
        }
        let resp = resp.error_for_status().map_err(|e| e.to_string())?;
        Ok(resp.headers().get_all("set-cookie").iter().filter_map(|c| c.to_str().ok().map(str::to_owned)).collect())
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(FILE);
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        let mut f = opts.open(&path).map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn load(dir: &Path) -> Option<Self> {
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    pub fn remove(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(FILE));
    }
}

fn between<'a>(hay: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let start = hay.find(from)? + from.len();
    let end = hay[start..].find(to)? + start;
    Some(&hay[start..end])
}

/// Checks a captured cookie jar the way BitChord does: youtube.com loaded with it must
/// show a signed-in page (`USER_SESSION_ID`), which also names the session index, the
/// brand channel (`datasyncId` is "<page>||<user>" for a brand channel and "<user>||"
/// for the account's own) and the browser's visitor ID.
pub async fn session_from_cookie(http: &reqwest::Client, cookie: &str) -> Result<AccountSession, String> {
    let cookie = cookie.trim();
    if cookie.is_empty() {
        return Err("no youtube.com cookies found".into());
    }
    let resp = http
        .get("https://www.youtube.com/results?search_query=")
        .header("User-Agent", UA)
        .header("Cookie", cookie)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let set_cookies: Vec<String> = resp.headers().get_all("set-cookie").iter().filter_map(|c| c.to_str().ok().map(str::to_owned)).collect();
    let html = resp.error_for_status().map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    if !html.contains("\"USER_SESSION_ID\":\"") {
        let names: Vec<&str> = cookie.split(';').filter_map(|kv| kv.trim().split('=').next()).take(40).collect();
        return Err(format!("the sign-in didn't take (cookies: {})", names.join(", ")));
    }
    let page_id = between(&html, "\"datasyncId\":\"", "\"").and_then(|d| {
        let (page, user) = d.split_once("||")?;
        (!user.is_empty()).then(|| page.to_owned())
    });
    let session_index = between(&html, "\"SESSION_INDEX\":\"", "\"").and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut session = AccountSession::new(cookie.to_owned(), session_index, page_id);
    session.visitor_data = between(&html, "\"VISITOR_DATA\":\"", "\"").filter(|v| !v.is_empty()).map(str::to_owned);
    // keep what Google replaced while answering, like an open tab would
    if let Some(rotated) = session.updated(set_cookies.iter().map(String::as_str)) {
        session = rotated;
    }
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_uses_each_sapisid_cookie() {
        let s = AccountSession::new("SID=a; SAPISID=k".into(), 0, None);
        let auth = s.authorization("https://music.youtube.com").expect("sapisid present");
        assert!(auth.starts_with("SAPISIDHASH "));
        assert!(AccountSession::new("SID=a".into(), 0, None).authorization("https://music.youtube.com").is_none());
    }

    #[test]
    fn rotation_takes_wide_cookies_and_leaves_deletions() {
        let s = AccountSession::new("SID=a; SAPISID=k; __Secure-1PSIDTS=old".into(), 0, None);
        let lines = [
            "__Secure-1PSIDTS=new; Domain=.youtube.com; Path=/",
            "SIDCC=xyz; Domain=.youtube.com; Path=/",
            "SID=; Domain=.youtube.com; Max-Age=0",
            "OTHER=no; Domain=.google.com; Path=/",
        ];
        let updated = s.updated(lines).expect("changed");
        assert!(updated.cookie.contains("__Secure-1PSIDTS=new"), "{}", updated.cookie);
        assert!(updated.cookie.contains("SIDCC=xyz"));
        assert!(updated.cookie.contains("SID=a"), "deletion left out: {}", updated.cookie);
        assert!(!updated.cookie.contains("OTHER="));
    }
}
