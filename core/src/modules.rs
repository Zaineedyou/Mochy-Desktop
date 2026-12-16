// web and zip-packaged modules (docs/notes/modules.md in the phone repo), services or local archives providing songs, lyrics, metadata or shaders

use crate::link::cloud::zip_entries;
use crate::lyrics::models::{Lyrics, LyricsProvider};
use crate::lyrics::parser::LyricsParser;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const ASK_TIMEOUT: Duration = Duration::from_secs(10);

// a setting a module asks people for, every value goes along as a query parameter on each call
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub key: String,
    pub label: String,
    // select, toggle or text
    pub kind: String,
    pub default: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    // web. or zip. plus the manifest's id, so a module can never stand in for a built in one
    pub id: String,
    pub base: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    // what it does, search and stream for songs, lyrics, metadata, shader
    pub resources: Vec<String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    // optional per-resource endpoint overrides (for zip manifests with explicit URLs per resource)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub endpoints: BTreeMap<String, String>,
    // extracted directory on disk for zip-packaged modules
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    // bundled .agsl shader path inside dir, when the zip supplies one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shader: Option<String>,
    pub enabled: bool,
    pub added_at: i64,
    // the built-in monochrome module's own state (its added servers and quick-check session), none for web/zip modules
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monochrome: Option<MonochromeState>,
}

// one server monochrome can play from: its own track streamer, or the audio relay some forks run
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonoServer {
    pub url: String,
    // "Streamer" or "Relay"
    pub kind: String,
    pub name: String,
}

// what monochrome's api handed out after its quick check: the value streams carry as s (blank when it says none is needed) and when it runs out, in unix seconds
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonoSession {
    pub value: String,
    pub expires_at: i64,
}

// why a monochrome server is being left alone, and when it was marked
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonoDown {
    pub reason: String,
    pub at_ms: i64,
}

// the built-in monochrome module's saved state, kept on the module so the one modules.json holds all of it
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonochromeState {
    #[serde(default)]
    pub servers: Vec<MonoServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<MonoSession>,
    #[serde(default)]
    pub failed_checks: u32,
    #[serde(default)]
    pub last_failed_ms: i64,
    #[serde(default)]
    pub down: BTreeMap<String, MonoDown>,
}

impl Module {
    pub fn plays_songs(&self) -> bool {
        (self.has_http_endpoint("search") || self.has_http_endpoint("stream"))
            && self.resources.iter().any(|r| r == "search" || r == "stream")
    }

    pub fn has_lyrics(&self) -> bool {
        self.has_http_endpoint("lyrics") && self.resources.iter().any(|r| r == "lyrics")
    }

    pub fn has_shader(&self) -> bool {
        self.shader.is_some()
    }

    fn has_http_endpoint(&self, resource: &str) -> bool {
        self.endpoints.get(resource).is_some_and(|u| is_http(u)) || is_http(&self.base)
    }

    // every setting's value (or its default), sent with each call
    fn params(&self) -> Vec<(String, String)> {
        self.settings.iter().map(|s| (s.key.clone(), self.values.get(&s.key).cloned().unwrap_or_else(|| s.default.clone()))).collect()
    }

    fn url(&self, resource: &str, path: &str) -> Option<String> {
        if let Some(ep) = self.endpoints.get(resource).filter(|u| is_http(u)) {
            if path == resource || path.is_empty() {
                return Some(ep.trim_end_matches('/').to_string());
            }
            let suffix = path.strip_prefix(&format!("{resource}/")).unwrap_or(path).trim_start_matches('/');
            return Some(format!("{}/{suffix}", ep.trim_end_matches('/')));
        }
        if is_http(&self.base) {
            return Some(format!("{}/{}", self.base.trim_end_matches('/'), path.trim_start_matches('/')));
        }
        None
    }
}

fn is_http(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

// the song mochy wants, as a module is asked about it
#[derive(Clone, Debug)]
pub struct Track {
    pub title: String,
    pub artist: String,
    // every credited artist by name, what monochrome's matcher scores against; artist is the first of these
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_secs: Option<i64>,
}

fn track_artists(track: &Track) -> Vec<String> {
    if track.artists.is_empty() {
        if track.artist.is_empty() { Vec::new() } else { vec![track.artist.clone()] }
    } else {
        track.artists.clone()
    }
}

// a stream a module found, ready to download and play
#[derive(Clone, Debug)]
pub struct Found {
    pub url: String,
    pub module: String,
    pub format: String,
    // headers the download has to carry (monochrome's stream identifies as mochy, and its relay link plays without the relay's header)
    pub headers: Vec<(String, String)>,
    // the file's sample rate when the module read it out of the file itself, for the player's stream info
    pub sample_rate: Option<u32>,
}

fn store_path(dir: &Path) -> PathBuf {
    dir.join("modules.json")
}

fn modules_dir(dir: &Path) -> PathBuf {
    dir.join("modules")
}

pub fn load(dir: &Path) -> Vec<Module> {
    let mut list: Vec<Module> = std::fs::read_to_string(store_path(dir)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // monochrome is built in, like on the phone: it is always in the list (switchable, never removable), ahead of the added modules since it plays flac
    if !list.iter().any(|m| m.id == MONO_ID) {
        list.insert(0, builtin_monochrome());
    }
    list
}

pub fn save(dir: &Path, modules: &[Module]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(modules).map_err(|_| "Couldn't save the modules.".to_string())?;
    let tmp = store_path(dir).with_extension("json.tmp");
    std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, store_path(dir))).map_err(|_| "Couldn't save the modules.".to_string())
}

// cleans up extracted zip files when a module is removed or replaced
pub fn remove_files(module: &Module) {
    if let Some(dir) = &module.dir {
        let _ = std::fs::remove_dir_all(dir);
    }
}

// a pasted link (manifest URL, service base, .zip URL) or a local .zip/.json file path, read into a module ready to add
pub async fn fetch(http: &reqwest::Client, data_dir: &Path, link: &str) -> Result<Module, String> {
    let trimmed = link.trim();
    if trimmed.is_empty() {
        return Err("Paste a module link or pick a .zip archive.".into());
    }
    let as_path = Path::new(trimmed);
    if !is_http(trimmed) && as_path.is_file() {
        return install_file(data_dir, as_path);
    }
    let link = trimmed.trim_end_matches('/');
    if !is_http(link) {
        return Err("That isn't a link. Paste an https:// URL or import a .zip file.".into());
    }
    let looks_zip = link.split('?').next().unwrap_or(link).to_ascii_lowercase().ends_with(".zip")
        || link.split('?').next().unwrap_or(link).to_ascii_lowercase().ends_with(".mochy");
    if looks_zip {
        let response = http.get(link).timeout(Duration::from_secs(30)).send().await.map_err(|_| "Couldn't download that module archive.".to_string())?;
        if !response.status().is_success() {
            return Err("That link didn't return a module archive.".into());
        }
        let bytes = response.bytes().await.map_err(|_| "Couldn't read that module archive.".to_string())?;
        return install_zip(data_dir, &bytes, Some(link));
    }
    let (manifest_url, base) = match link.strip_suffix("/manifest.json") {
        Some(base) => (link.to_string(), base.to_string()),
        None => (format!("{link}/manifest.json"), link.to_string()),
    };
    let response = http.get(&manifest_url).timeout(ASK_TIMEOUT).send().await.map_err(|_| "Couldn't reach that module. Check the link and your connection.".to_string())?;
    if !response.status().is_success() {
        return Err("That link doesn't have a module behind it.".into());
    }
    let bytes = response.bytes().await.map_err(|_| "Couldn't read that module.".to_string())?;
    if bytes.starts_with(b"PK\x03\x04") {
        return install_zip(data_dir, &bytes, Some(link));
    }
    let m: Value = serde_json::from_slice(&bytes).map_err(|_| "That link doesn't have a module manifest.".to_string())?;
    parse_manifest(&m, &base, None, None)
}

// installs a module from a local .zip/.mochy archive or standalone manifest.json
pub fn install_file(data_dir: &Path, path: &Path) -> Result<Module, String> {
    let bytes = std::fs::read(path).map_err(|_| "Couldn't read that file.".to_string())?;
    let label = path.file_name().and_then(|n| n.to_str());
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if bytes.starts_with(b"PK\x03\x04") || ext == "zip" || ext == "mochy" {
        return install_zip(data_dir, &bytes, label);
    }
    let m: Value = serde_json::from_slice(&bytes).map_err(|_| "That file isn't a valid module archive or manifest.json.".to_string())?;
    let base = manifest_base(&m).unwrap_or_default();
    parse_manifest(&m, &base, None, label)
}

// unpacks a .zip module archive into <data_dir>/modules/<id>/ and parses its manifest.json
pub fn install_zip(data_dir: &Path, zip_bytes: &[u8], source_label: Option<&str>) -> Result<Module, String> {
    let raw_entries = zip_entries(zip_bytes).ok_or("That file isn't a valid .zip archive (or it's too large).")?;
    // filter macOS resource forks, normalize slashes, and drop any unsafe zip-slip paths up front
    let mut entries: Vec<(String, Vec<u8>)> = raw_entries
        .into_iter()
        .map(|(name, data)| (name.replace('\\', "/"), data))
        .filter(|(name, _)| {
            !name.starts_with("__MACOSX/")
                && !name.ends_with("/.DS_Store")
                && name != ".DS_Store"
                && safe_join(Path::new("."), name).is_some()
        })
        .collect();
    if entries.is_empty() {
        return Err("That .zip archive is empty.".into());
    }
    // strip a single shared top-level folder (e.g. my-module/manifest.json -> manifest.json)
    if let Some(prefix) = common_root_prefix(&entries) {
        for (name, _) in &mut entries {
            if let Some(rest) = name.strip_prefix(&prefix) {
                *name = rest.to_string();
            }
        }
        entries.retain(|(name, _)| !name.is_empty());
    }
    let manifest_bytes = entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("manifest.json"))
        .map(|(_, data)| data.as_slice())
        .ok_or("This .zip archive has no manifest.json.")?;
    let m: Value = serde_json::from_slice(manifest_bytes).map_err(|_| "The manifest.json inside this .zip isn't valid JSON.".to_string())?;
    let raw_id = m
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("This module's manifest.json has no id.")?;
    let safe_id = sanitize_id(raw_id);
    let dest = modules_dir(data_dir).join(&safe_id);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).map_err(|_| "Couldn't create the module folder.".to_string())?;

    let mut extracted_files = Vec::new();
    for (rel, data) in &entries {
        let Some(target) = safe_join(&dest, rel) else { continue };
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&target, data).is_ok() {
            extracted_files.push((rel.clone(), target));
        }
    }

    let bundled_shader = find_bundled_shader(&m, &dest, &extracted_files);
    let base = manifest_base(&m).unwrap_or_default();
    let module = match parse_manifest(&m, &base, Some(&dest), source_label.or(Some("zip"))) {
        Ok(mut module) => {
            module.dir = Some(dest.to_string_lossy().into_owned());
            if let Some(shader) = bundled_shader {
                module.shader = Some(shader.to_string_lossy().into_owned());
                if !module.resources.iter().any(|r| r == "shader") {
                    module.resources.push("shader".into());
                }
            }
            module
        }
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dest);
            return Err(err);
        }
    };
    Ok(module)
}

fn common_root_prefix(entries: &[(String, Vec<u8>)]) -> Option<String> {
    let first = entries.first()?.0.split_once('/')?.0;
    if first.is_empty() {
        return None;
    }
    let prefix = format!("{first}/");
    entries.iter().all(|(n, _)| n.starts_with(&prefix)).then_some(prefix)
}

fn sanitize_id(id: &str) -> String {
    let clean: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "module".into()
    } else {
        clean
    }
}

fn safe_join(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') || part.contains('\0') {
            return None;
        }
        out.push(part);
    }
    (out != base).then_some(out)
}

fn find_bundled_shader(m: &Value, dest: &Path, extracted: &[(String, PathBuf)]) -> Option<PathBuf> {
    let explicit = m
        .get("shader")
        .and_then(Value::as_str)
        .or_else(|| m.pointer("/look/shader").and_then(Value::as_str))
        .or_else(|| m.pointer("/background/shader").and_then(Value::as_str));
    if let Some(rel) = explicit {
        if let Some(p) = safe_join(dest, rel.trim_start_matches('/')) {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    extracted
        .iter()
        .find(|(rel, _)| rel.to_ascii_lowercase().ends_with(".agsl"))
        .map(|(_, path)| path.clone())
}

fn manifest_base(m: &Value) -> Option<String> {
    for key in ["base", "baseUrl", "url", "api", "apiUrl", "endpoint", "server"] {
        if let Some(s) = m.get(key).and_then(Value::as_str).map(str::trim).filter(|s| is_http(s)) {
            return Some(s.trim_end_matches('/').to_string());
        }
    }
    None
}

fn parse_manifest(m: &Value, base: &str, extracted_dir: Option<&Path>, source_label: Option<&str>) -> Result<Module, String> {
    let text = |k: &str| m.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let mut endpoints = BTreeMap::new();
    if let Some(obj) = m.get("endpoints").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(u) = v.as_str().map(str::trim).filter(|u| is_http(u)) {
                endpoints.insert(k.to_lowercase(), u.to_string());
            }
        }
    }
    let mut resources: Vec<String> = Vec::new();
    for r in m.get("resources").and_then(Value::as_array).into_iter().flatten() {
        if let Some(s) = r.as_str() {
            resources.push(s.to_lowercase());
        } else if let Some(name) = r.get("name").and_then(Value::as_str) {
            let lower = name.to_lowercase();
            if let Some(u) = r.get("url").or_else(|| r.get("endpoint")).and_then(Value::as_str).map(str::trim).filter(|u| is_http(u)) {
                endpoints.insert(lower.clone(), u.to_string());
            }
            resources.push(lower);
        }
    }
    let has_look = m.get("look").is_some_and(|l| l.as_object().is_some_and(|o| !o.is_empty()))
        || m.get("player").is_some()
        || m.get("players").is_some()
        || m.get("shader").is_some();
    let has_zip_shader = extracted_dir.is_some_and(|dir| {
        std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("agsl")))
    }) || m.get("shader").is_some()
        || m.pointer("/look/shader").is_some();
    // a website's own install manifest has a name too, but nothing a music app can use
    let pwa = ["start_url", "display", "short_name", "icons"].iter().any(|k| m.get(*k).is_some());
    if pwa && resources.is_empty() && !has_look {
        return Err("That's a website, not a Mochy module.".into());
    }
    if resources.is_empty() && has_look && !has_zip_shader {
        return Err("This module only changes how the app looks, which the desktop app doesn't do.".into());
    }
    let raw_id = text("id").ok_or("This module's manifest has no id.")?;
    let name = text("name").unwrap_or_else(|| raw_id.clone());
    // a manifest that lists nothing is taken as a song source when it has an HTTP base, like the phone does
    if resources.is_empty() {
        if is_http(base) || !endpoints.is_empty() {
            resources = vec!["search".into(), "stream".into()];
        } else if has_zip_shader {
            resources = vec!["shader".into()];
        }
    }
    if !is_http(base) && endpoints.is_empty() && !has_zip_shader {
        return Err("This zip module's manifest has no base URL, endpoints, or shader.".into());
    }
    let settings = m
        .get("settings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let key = s.get("key")?.as_str()?.to_string();
            let options: Vec<String> = s
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str().map(str::to_string).or_else(|| o.get("value").and_then(|v| v.as_str().map(str::to_string).or_else(|| Some(v.to_string())))))
                .collect();
            let default = s.get("default").map(|d| d.as_str().map(str::to_string).unwrap_or_else(|| d.to_string())).or_else(|| options.first().cloned()).unwrap_or_default();
            let kind = match s.get("type").and_then(Value::as_str).map(str::to_lowercase).as_deref() {
                Some("select" | "list" | "choice") => "select",
                Some("toggle" | "switch" | "bool" | "boolean") => "toggle",
                Some(_) => "text",
                None if !options.is_empty() => "select",
                None if default == "true" || default == "false" => "toggle",
                None => "text",
            };
            let label = s.get("label").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| key.clone());
            Some(Setting { key, label, kind: kind.into(), default, options })
        })
        .collect();
    let icon = text("icon").and_then(|i| {
        if is_http(&i) {
            Some(i)
        } else if let Some(dir) = extracted_dir {
            safe_join(dir, i.trim_start_matches('/')).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
        } else if is_http(base) {
            Some(format!("{}/{}", base.trim_end_matches('/'), i.trim_start_matches('/')))
        } else {
            None
        }
    });
    let prefix = if extracted_dir.is_some() { "zip" } else { "web" };
    let display_base = if !base.is_empty() {
        base.to_string()
    } else if let Some(label) = source_label {
        label.to_string()
    } else {
        "local archive".into()
    };
    Ok(Module {
        id: format!("{prefix}.{raw_id}"),
        base: display_base,
        name,
        version: text("version").unwrap_or_else(|| "1.0".into()),
        description: text("description").unwrap_or_default(),
        author: text("author"),
        icon,
        resources,
        settings,
        values: BTreeMap::new(),
        endpoints,
        dir: None,
        shader: None,
        enabled: true,
        added_at: chrono::Utc::now().timestamp_millis(),
        monochrome: None,
    })
}

// asks a lyrics module about a song, timed lyrics come as lrc and plain ones as text
pub async fn lyrics(http: &reqwest::Client, module: &Module, track: &Track) -> Option<Lyrics> {
    let url = module.url("lyrics", "lyrics")?;
    let mut query = vec![("title".to_string(), track.title.clone()), ("artist".to_string(), track.artist.clone())];
    if let Some(a) = &track.album {
        query.push(("album".into(), a.clone()));
    }
    if let Some(d) = track.duration_secs {
        query.push(("duration".into(), d.to_string()));
    }
    query.extend(module.params());
    let response = http.get(url).query(&query).timeout(ASK_TIMEOUT).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let (synced, plain) = match serde_json::from_str::<Value>(&body) {
        Ok(v) => {
            let pick = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string));
            (pick(&["syncedLyrics", "lrc"]), pick(&["plainLyrics", "lyrics"]))
        }
        Err(_) => (None, Some(body)),
    };
    let mut found = match (synced, plain) {
        (Some(lrc), _) => LyricsParser::parse(&lrc, LyricsProvider::Module),
        (None, Some(text)) => LyricsParser::parse(&text, LyricsProvider::Module).or_else(|| LyricsParser::plain(&text, LyricsProvider::Module)),
        _ => None,
    }?;
    if found.lines.is_empty() {
        return None;
    }
    found.provider_name = module.name.clone();
    Some(found)
}

// asks a song module for the same recording, a search, the closest match by name and length, then its stream
pub async fn find_stream(http: &reqwest::Client, module: &Module, track: &Track) -> Option<Found> {
    let search_url = module.url("search", "search")?;
    let q = format!("{} {}", track.artist, track.title);
    let mut query = vec![("q".to_string(), q)];
    query.extend(module.params());
    let found: Value = http.get(search_url).query(&query).timeout(ASK_TIMEOUT).send().await.ok()?.json().await.ok()?;
    let tracks = found.get("tracks").or_else(|| found.get("results")).and_then(Value::as_array)?;
    let wanted = norm(&track.title);
    let best = tracks.iter().filter_map(|t| {
        let title = norm(t.get("title")?.as_str()?);
        let artist = norm(t.get("artist").and_then(Value::as_str).unwrap_or(""));
        if !(title.contains(&wanted) || wanted.contains(&title)) {
            return None;
        }
        // a live take or a remix runs a different length, so the length has to agree too
        let length = t.get("duration").and_then(Value::as_f64);
        if let (Some(have), Some(want)) = (length, track.duration_secs) {
            if (have - want as f64).abs() > 4.0 {
                return None;
            }
        }
        let artist_ok = artist.is_empty() || norm(&track.artist).split(' ').any(|w| w.len() > 1 && artist.contains(w));
        artist_ok.then_some(t)
    }).next()?;
    let direct = best.get("streamURL").or_else(|| best.get("streamUrl")).and_then(Value::as_str).map(str::to_string);
    let (url, format) = match direct {
        Some(u) => (u, String::new()),
        None => {
            let id = best.get("id").map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))?;
            let stream_url = module.url("stream", &format!("stream/{id}"))?;
            let stream: Value = http.get(stream_url).query(&module.params()).timeout(ASK_TIMEOUT).send().await.ok()?.json().await.ok()?;
            if stream.get("encrypted").and_then(Value::as_bool) == Some(true) {
                return None;
            }
            let format = stream.get("format").or_else(|| stream.get("codec")).and_then(Value::as_str).unwrap_or("").to_lowercase();
            // dash manifests go to the backend's segment downloader; other segmented forms (hls) have no player here yet
            if ["hls", "m3u8"].iter().any(|f| format.contains(f)) {
                return None;
            }
            (stream.get("url")?.as_str()?.to_string(), format)
        }
    };
    Some(Found { url, module: module.name.clone(), format, headers: Vec::new(), sample_rate: None })
}

// ---- monochrome, the built-in module from the phone (modules/monochrome in the phone repo) --------
// lossless flac from monochrome's own track streamer, and from any server people add off a monochrome site.
// the phone's module runs its quick check in a webview; the desktop's host gives this code a function that
// does the same on the ui thread (see the backend's web check bridge) and hands back cloudflare's token.

pub const MONO_ID: &str = "builtin.monochrome";
pub const MONO_CHECK_URL: &str = "https://monochrome.st/challenge";
pub const MONO_TURNSTILE_FIELD: &str = "cf-turnstile-response";
pub const MONO_DONATE_URL: &str = "https://apiv2.monochrome.st/donate/?message=From%20Mochy";
pub const MONO_SITE_URL: &str = "https://monochrome.st";

const MONO_DEFAULT_URL: &str = "https://tracks.monochrome.st";
const MONO_SESSION_URL: &str = "https://apiv2.monochrome.st/session";
// the hosts monochrome's own site adds the session to
const MONO_SESSION_HOSTS: &[&str] = &["apiv2.monochrome.st", "apiv2n2.monochrome.st", "search-api.monochrome.st", "tracks.monochrome.st", "senl.monochrome.st"];
// renewed this long before it runs out, the same as monochrome's site, so a song never starts on one about to end
const MONO_RENEW_AHEAD_S: i64 = 30 * 60;
const MONO_NO_SESSION_S: i64 = 40 * 60;
// a song waits at least this long for a first check (the phone's test page waits longer, there is no test page here); it must outlast the webview's own quiet timeout, or a failed check is never observed as failed and every song starts a fresh one
const MONO_CHECK_WAIT: Duration = Duration::from_secs(12);
// how long a check that didn't pass rests before the next, by how many in a row didn't
const MONO_CHECK_REST_MS: &[i64] = &[0, 60_000, 5 * 60_000, 15 * 60_000];
const MONO_SEARCH_LIMIT: usize = 8;
const MONO_MISS_MS: i64 = 30 * 60 * 1000;
// how long a server that didn't answer is left alone before it's tried again
const MONO_DOWN_MS: i64 = 10 * 60 * 1000;
// a site has a script or two of its own, and only a handful of its links look like servers
const MONO_MAX_SCRIPTS: usize = 4;
const MONO_MAX_CANDIDATES: usize = 8;

// runs the site's bot check and returns its token, or none when it didn't pass in time; the desktop host's webview
pub type WebCheckFn = std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub fn is_monochrome(module: &Module) -> bool {
    module.id == MONO_ID
}

pub fn builtin_monochrome() -> Module {
    Module {
        id: MONO_ID.into(),
        base: MONO_DEFAULT_URL.into(),
        name: "Monochrome".into(),
        version: "2.3".into(),
        description: "Lossless FLAC for every song Monochrome has, no account needed, with every Audio Lab effect".into(),
        author: None,
        icon: None,
        resources: vec!["search".into(), "stream".into()],
        settings: Vec::new(),
        values: BTreeMap::new(),
        endpoints: BTreeMap::new(),
        dir: None,
        shader: None,
        enabled: true,
        added_at: 0,
        monochrome: Some(MonochromeState::default()),
    }
}

fn mono_default_server() -> MonoServer {
    MonoServer { url: MONO_DEFAULT_URL.into(), kind: "Streamer".into(), name: "tracks.monochrome.st".into() }
}

// every server, the ones people added first since they were added for a reason, then the built-in one
pub fn mono_all_servers(state: &MonochromeState) -> Vec<MonoServer> {
    let mut all = state.servers.clone();
    all.push(mono_default_server());
    all
}

pub fn mono_is_default_server(server: &MonoServer) -> bool {
    server.url == MONO_DEFAULT_URL
}

// every request says it's mochy, under mochy's own name and version; monochrome asked for that rather than a borrowed browser's
fn mono_headers(ua: &str) -> Vec<(String, String)> {
    vec![("Accept".into(), "application/json".into()), ("User-Agent".into(), ua.into())]
}

fn mono_stream_headers(ua: &str) -> Vec<(String, String)> {
    vec![("User-Agent".into(), ua.into())]
}

// the relay only answers clients that say which version of its api they speak
fn mono_relay_headers(ua: &str) -> Vec<(String, String)> {
    let mut h = mono_headers(ua);
    h.push(("X-Relay-Client".into(), "relay/2".into()));
    h
}

fn mono_now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

fn mono_now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn enc(text: &str) -> String {
    // the phone's URLEncoder with + as %20 for spaces
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

fn origin_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => u.origin().ascii_serialization(),
        Err(_) => url.trim_end_matches('/').to_string(),
    }
}

// a json value as the phone's string() reads it: text, or a number's own digits (monochrome's ids are numbers)
fn vstr(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

// a song in a server's catalog, as its search returns it
#[derive(Clone, Debug)]
struct MonoTrack {
    id: String,
    title: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<i64>,
}

// the matches and misses remembered across songs, so a song monochrome doesn't have isn't searched for again for half an hour
fn mono_caches() -> &'static std::sync::Mutex<(std::collections::HashMap<String, MonoTrack>, std::collections::HashMap<String, i64>)> {
    static CACHES: std::sync::OnceLock<std::sync::Mutex<(std::collections::HashMap<String, MonoTrack>, std::collections::HashMap<String, i64>)>> = std::sync::OnceLock::new();
    CACHES.get_or_init(|| std::sync::Mutex::new((std::collections::HashMap::new(), std::collections::HashMap::new())))
}

// asks each usable server in turn, like the phone's diagnose; a server that just failed waits its turn, unless every one of them did.
// the error says why the last server didn't give a stream, for the log: falling back to youtube silently is how a broken check hides.
pub async fn find_stream_mono(http: &reqwest::Client, module: &mut Module, track: &Track, ua: &str, check: &WebCheckFn) -> Result<Found, String> {
    let all = {
        let state = module.monochrome.get_or_insert_with(MonochromeState::default);
        mono_all_servers(state)
    };
    let usable: Vec<MonoServer> = {
        let state = module.monochrome.as_ref().expect("monochrome state just ensured");
        all.iter().filter(|s| mono_down_reason(state, s).is_none()).cloned().collect()
    };
    let usable = if usable.is_empty() { all } else { usable };
    let mut reason = "no monochrome server to ask".to_string();
    for server in &usable {
        let state = module.monochrome.get_or_insert_with(MonochromeState::default);
        match mono_resolve_on(http, state, server, track, ua, check).await {
            Ok(found) => return Ok(found),
            Err(why) => reason = why,
        }
    }
    Err(reason)
}

async fn mono_resolve_on(http: &reqwest::Client, state: &mut MonochromeState, server: &MonoServer, track: &Track, ua: &str, check: &WebCheckFn) -> Result<Found, String> {
    let artists = track_artists(track);
    let key = format!("{}|{}|{}", server.url, track.title, artists.join(","));
    if let Ok(caches) = mono_caches().lock() {
        if let Some(missed_at) = caches.1.get(&key) {
            if mono_now_ms() - *missed_at < MONO_MISS_MS {
                return Err(format!("not on {} (recently checked)", server.name));
            }
        }
    }
    let found_track = {
        let hit = mono_caches().lock().ok().and_then(|c| c.0.get(&key).cloned());
        match hit {
            Some(t) => t,
            None => {
                let query = format!("{} {}", artists.first().map(String::as_str).unwrap_or(""), mono_match::core(&track.title)).trim().to_string();
                let (url, params, headers) = mono_search_request(server, &query, ua);
                let response = http.get(url).query(&params).headers(header_map(&headers)).timeout(ASK_TIMEOUT).send().await;
                let response = match response {
                    Ok(r) => r,
                    Err(_) => {
                        mono_mark_down(state, server, format!("{} didn't answer", server.name));
                        return Err(format!("{} didn't answer its search", server.name));
                    }
                };
                if !response.status().is_success() {
                    // answered, but not usable this time; the phone doesn't mark it down for this either
                    return Err(format!("{} answered {} to its search", server.name, response.status().as_u16()));
                }
                mono_clear_down(state, server);
                let text = response.text().await.map_err(|_| format!("{}'s search answer couldn't be read", server.name))?;
                let candidates = mono_tracks_in(&server.kind, &text);
                let best = mono_match::ranked(track, &artists, &candidates).into_iter().next();
                let Some(best) = best else {
                    if let Ok(mut caches) = mono_caches().lock() {
                        caches.1.insert(key.clone(), mono_now_ms());
                    }
                    return Err(format!("no matching recording on {} ({} candidates)", server.name, candidates.len()));
                };
                let best = best.track.clone();
                if let Ok(mut caches) = mono_caches().lock() {
                    caches.0.insert(key.clone(), best.clone());
                }
                best
            }
        }
    };
    // the head of the file: it should open as flac, and its streaminfo says how fine it is
    let opened = mono_open(http, state, server, &found_track.id, ua, check).await?;
    let info = mono_flac_info(&opened.head).ok_or_else(|| "Monochrome's stream isn't FLAC".to_string())?;
    Ok(Found {
        url: opened.url,
        module: "Monochrome".into(),
        format: "flac".into(),
        headers: opened.headers,
        sample_rate: Some(info.1),
    })
}

fn header_map(headers: &[(String, String)]) -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        if let (Ok(name), Ok(value)) = (reqwest::header::HeaderName::from_bytes(k.as_bytes()), reqwest::header::HeaderValue::from_str(v)) {
            map.insert(name, value);
        }
    }
    map
}

fn mono_search_request(server: &MonoServer, query: &str, ua: &str) -> (String, Vec<(String, String)>, Vec<(String, String)>) {
    if server.kind == "Relay" {
        (format!("{}/search", server.url.trim_end_matches('/')), vec![("q".into(), query.into()), ("n".into(), MONO_SEARCH_LIMIT.to_string())], mono_relay_headers(ua))
    } else {
        (format!("{}/search/tracks", server.url.trim_end_matches('/')), vec![("q".into(), query.into()), ("limit".into(), MONO_SEARCH_LIMIT.to_string())], mono_headers(ua))
    }
}

// the streamer's answer: playable tracks, ids as numbers or text, durations in milliseconds (older answers gave seconds)
fn mono_tracks_in(kind: &str, text: &str) -> Vec<MonoTrack> {
    if kind == "Relay" {
        return mono_relay_tracks_in(text);
    }
    let Ok(root) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(tracks) = root.get("tracks").and_then(Value::as_array) else { return Vec::new() };
    tracks
        .iter()
        .filter_map(|t| {
            if t.get("playable").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            let id = t.get("trackId").and_then(vstr).or_else(|| t.get("id").and_then(vstr))?;
            let artists: Vec<String> = t.get("artistNames").and_then(Value::as_array).map(|a| a.iter().filter_map(vstr).collect()).unwrap_or_default();
            let duration_ms = t.get("duration").and_then(Value::as_i64).map(|d| if d > 10_000 { d } else { d * 1000 });
            Some(MonoTrack {
                id,
                title: vstr(t.get("title")?)?,
                artist: artists.join(", "),
                album: t.get("albumTitle").and_then(vstr).or_else(|| t.get("releaseTitle").and_then(vstr)),
                duration_ms,
            })
        })
        .collect()
}

// the relay's search: every artist on one line joined by a bare &, and seconds
fn mono_relay_tracks_in(text: &str) -> Vec<MonoTrack> {
    let Ok(root) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(rows) = root.get("data").and_then(Value::as_array) else { return Vec::new() };
    rows.iter()
        .filter_map(|t| {
            let artist = t.get("artist").and_then(vstr).unwrap_or_default();
            let joined = split_bare_ampersand(&artist).join(", ");
            let duration_ms = t.get("duration").and_then(Value::as_i64).map(|d| if d > 10_000 { d } else { d * 1000 });
            Some(MonoTrack {
                id: vstr(t.get("id")?)?,
                title: vstr(t.get("title")?)?,
                artist: joined,
                album: t.get("album").and_then(vstr).filter(|s| !s.trim().is_empty()),
                duration_ms,
            })
        })
        .collect()
}

// a bare & between artists, so a name like Simon & Garfunkel keeps its spaced one
fn split_bare_ampersand(s: &str) -> Vec<String> {
    let bytes: Vec<char> = s.chars().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for i in 0..bytes.len() {
        if bytes[i] == '&' && (i == 0 || bytes[i - 1] != ' ') && (i + 1 >= bytes.len() || bytes[i + 1] != ' ') {
            parts.push(bytes[start..i].iter().collect::<String>().trim().to_string());
            start = i + 1;
        }
    }
    parts.push(bytes[start..].iter().collect::<String>().trim().to_string());
    parts.into_iter().filter(|p| !p.is_empty()).collect()
}

// where a song streams from, and the file's first bytes to check it by
struct MonoOpened {
    url: String,
    head: Vec<u8>,
    headers: Vec<(String, String)>,
}

async fn mono_read_head(mut response: reqwest::Response, max: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < max {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let take = (max - out.len()).min(chunk.len());
                out.extend_from_slice(&chunk[..take]);
            }
            _ => break,
        }
    }
    out
}

async fn mono_open(http: &reqwest::Client, state: &mut MonochromeState, server: &MonoServer, id: &str, ua: &str, check: &WebCheckFn) -> Result<MonoOpened, String> {
    if server.kind == "Relay" {
        // the relay finds the file on the first ask and hands back a link of its own, which plays without the relay's header
        let mut headers = mono_relay_headers(ua);
        headers.push(("Range".into(), "bytes=0-41".into()));
        let url = format!("{}/s/{}?q=flac", server.url.trim_end_matches('/'), enc(id));
        let response = http
            .get(&url)
            .headers(header_map(&headers))
            .timeout(ASK_TIMEOUT)
            .send()
            .await
            .map_err(|_| format!("{} didn't answer its stream ask", server.name))?;
        if !response.status().is_success() {
            return Err(format!("{} answered {} to its stream ask", server.name, response.status().as_u16()));
        }
        let link = response
            .headers()
            .get("X-Relay-Stream")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .filter(|l| l.starts_with(&format!("{}/", origin_of(&server.url))))
            .ok_or_else(|| format!("{} gave no stream link", server.name))?;
        let head = mono_read_head(response, 42).await;
        return Ok(MonoOpened { url: link, head, headers: mono_stream_headers(ua) });
    }
    // monochrome's own servers only stream to a session from its quick check, one they turn down is dropped and the check runs once more
    let base = format!("{}/track/{}", server.url.trim_end_matches('/'), id);
    let gated = MONO_SESSION_HOSTS.contains(&host_of(&server.url).as_str());
    let mut held = if gated {
        Some(mono_session_value(http, state, ua, check).await.ok_or_else(|| "Monochrome's quick check hasn't passed yet".to_string())?)
    } else {
        None
    };
    let mut headers = mono_stream_headers(ua);
    headers.push(("Range".into(), "bytes=0-41".into()));
    for attempt in 0..2 {
        let url = mono_with_session(&base, held.as_deref());
        let response = http.get(&url).headers(header_map(&headers)).timeout(ASK_TIMEOUT).send().await;
        let Some(response) = response.ok() else {
            return Err(format!("{} didn't answer its stream ask", server.name));
        };
        if response.status().is_success() {
            let head = mono_read_head(response, 42).await;
            return Ok(MonoOpened { url, head, headers: mono_stream_headers(ua) });
        }
        let code = response.status().as_u16();
        if !gated || code != 401 || attempt == 1 {
            return Err(format!("{} answered {code} to its stream ask", server.name));
        }
        mono_forget_session(state);
        held = Some(mono_session_value(http, state, ua, check).await.ok_or_else(|| "Monochrome's quick check hasn't passed yet".to_string())?);
    }
    Err(format!("{} gave no stream", server.name))
}

fn mono_with_session(url: &str, value: Option<&str>) -> String {
    match value {
        Some(v) if !v.is_empty() => format!("{url}{}{}", if url.contains('?') { "&" } else { "?" }, format!("s={}", enc(v))),
        _ => url.to_string(),
    }
}

// ---- monochrome's quick check ---------------------------------------------------------------

// a session a background check finished with, waiting for the next song to adopt it (the phone's running future, as a slot)
fn mono_fresh() -> &'static std::sync::Mutex<Option<MonoSession>> {
    static FRESH: std::sync::OnceLock<std::sync::Mutex<Option<MonoSession>>> = std::sync::OnceLock::new();
    FRESH.get_or_init(|| std::sync::Mutex::new(None))
}

static MONO_CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// cloudflare's check runs on monochrome's own page in the host's webview, and its token is traded for a session at monochrome's api
fn mono_start_check(http: reqwest::Client, ua: String, check: WebCheckFn) {
    if MONO_CHECKING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        let token = tokio::task::spawn_blocking(move || check()).await.ok().flatten();
        let session = match token {
            Some(t) if !t.is_empty() => mono_exchange(&http, &ua, &t).await,
            _ => None,
        };
        if let Some(s) = session {
            if let Ok(mut slot) = mono_fresh().lock() {
                *slot = Some(s);
            }
        }
        MONO_CHECKING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

async fn mono_exchange(http: &reqwest::Client, ua: &str, token: &str) -> Option<MonoSession> {
    let response = http
        .post(MONO_SESSION_URL)
        .headers(header_map(&mono_headers(ua)))
        .json(&serde_json::json!({ "token": token }))
        .timeout(ASK_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let root: Value = response.json().await.ok()?;
    let value = root.get("session").and_then(vstr).unwrap_or_default();
    let now = mono_now_s();
    // like monochrome's own site, no session back means none is needed for a while, and one without an end gets the same while
    let expires_at = root
        .get("expires")
        .and_then(Value::as_i64)
        .filter(|e| !value.is_empty() && *e > now)
        .unwrap_or(now + MONO_NO_SESSION_S);
    Some(MonoSession { value, expires_at })
}

fn mono_take_fresh(state: &mut MonochromeState) {
    let now = mono_now_s();
    let fresh = mono_fresh().lock().ok().and_then(|mut slot| slot.take());
    if let Some(fresh) = fresh {
        if fresh.expires_at > now {
            state.session = Some(fresh);
            state.failed_checks = 0;
        }
    }
}

// a session with time left plays straight away and one near its end is renewed alongside, with none the song waits a few seconds for the check
async fn mono_session_value(http: &reqwest::Client, state: &mut MonochromeState, ua: &str, check: &WebCheckFn) -> Option<String> {
    let now = mono_now_s();
    mono_take_fresh(state);
    if let Some(s) = &state.session {
        if s.expires_at > now {
            let value = s.value.clone();
            if s.expires_at - now > MONO_RENEW_AHEAD_S {
                return Some(value);
            }
            mono_start_check(http.clone(), ua.to_string(), check.clone());
            return Some(value);
        }
    }
    // a check that didn't pass rests longer each time, so a player nobody's looking at doesn't open a webview for every song
    let rest = MONO_CHECK_REST_MS[(state.failed_checks as usize).min(MONO_CHECK_REST_MS.len() - 1)];
    if state.failed_checks > 0 && mono_now_ms() - state.last_failed_ms < rest {
        return None;
    }
    mono_start_check(http.clone(), ua.to_string(), check.clone());
    let deadline = std::time::Instant::now() + MONO_CHECK_WAIT;
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        mono_take_fresh(state);
        if let Some(s) = &state.session {
            if s.expires_at > mono_now_s() {
                return Some(s.value.clone());
            }
        }
        if !MONO_CHECKING.load(std::sync::atomic::Ordering::SeqCst) {
            // the check finished without a session; rest before the next one
            state.failed_checks += 1;
            state.last_failed_ms = mono_now_ms();
            return None;
        }
        if std::time::Instant::now() >= deadline {
            // still running in the background, like the phone's future: the next song adopts it, and no failure is recorded yet
            return None;
        }
    }
}

fn mono_forget_session(state: &mut MonochromeState) {
    state.session = None;
    if let Ok(mut slot) = mono_fresh().lock() {
        *slot = None;
    }
}

// ---- servers people add ---------------------------------------------------------------------

// a pasted link as its own base and its site's origin, spaces and a missing https:// forgiven
fn mono_link_parts(link: &str) -> Option<(String, String)> {
    let text = link.trim().replace(' ', "%20");
    let text = if text.contains("://") { text } else { format!("https://{text}") };
    let uri = url::Url::parse(&text).ok()?;
    if !matches!(uri.scheme(), "https" | "http") || uri.host_str().is_none_or(|h| h.is_empty()) {
        return None;
    }
    let origin = uri.origin().ascii_serialization();
    let base = format!("{origin}{}", uri.path()).trim_end_matches('/').to_string();
    Some((base, origin))
}

fn mono_answers_search(kind: &str, text: &str) -> bool {
    let Ok(root) = serde_json::from_str::<Value>(text) else { return false };
    root.get(if kind == "Relay" { "data" } else { "tracks" }).is_some_and(Value::is_array)
}

// which kind of server answers a search at this link, if either does
async fn mono_identify(http: &reqwest::Client, ua: &str, base: &str) -> Option<MonoServer> {
    for kind in ["Streamer", "Relay"] {
        let server = MonoServer { url: base.trim_end_matches('/').to_string(), kind: kind.into(), name: host_of(base) };
        let (url, params, headers) = mono_search_request(&server, "test", ua);
        // the identify search asks for one result, like the phone's
        let params: Vec<(String, String)> = params.into_iter().map(|(k, v)| (k, if v == MONO_SEARCH_LIMIT.to_string() { "1".into() } else { v })).collect();
        let response = http.get(url).query(&params).headers(header_map(&headers)).timeout(ASK_TIMEOUT).send().await.ok()?;
        if response.status().is_success() {
            let text = response.text().await.ok()?;
            if mono_answers_search(kind, &text) {
                return Some(server);
            }
        }
    }
    None
}

// a monochrome site names its server in its own scripts, so each server-looking link in them gets tried
async fn mono_server_in_site(http: &reqwest::Client, ua: &str, origin: &str, html: &str) -> Option<MonoServer> {
    use std::sync::OnceLock;
    static SCRIPT_SRC: OnceLock<regex::Regex> = OnceLock::new();
    static SERVER_LINK: OnceLock<regex::Regex> = OnceLock::new();
    let script_src = SCRIPT_SRC.get_or_init(|| regex::Regex::new(r#"(?i)<script[^>]+src=["']([^"']+)["']"#).expect("script src pattern"));
    let server_link = SERVER_LINK.get_or_init(|| regex::Regex::new(r"https://[a-z0-9-]+(?:\.[a-z0-9-]+)+").expect("server link pattern"));
    let base = url::Url::parse(&format!("{origin}/")).ok()?;
    let mut scripts = Vec::new();
    for cap in script_src.captures_iter(html) {
        if let Ok(u) = base.join(&cap[1]) {
            let s = u.to_string();
            if s.starts_with(&format!("{origin}/")) {
                scripts.push(s);
            }
        }
        if scripts.len() >= MONO_MAX_SCRIPTS {
            break;
        }
    }
    let mut candidates: Vec<String> = Vec::new();
    for script in scripts {
        let Ok(response) = http.get(&script).headers(header_map(&mono_stream_headers(ua))).timeout(ASK_TIMEOUT).send().await else { continue };
        if !response.status().is_success() {
            continue;
        }
        let Ok(text) = response.text().await else { continue };
        for m in server_link.find_iter(&text) {
            let link = m.as_str().to_string();
            let host = host_of(&link);
            if (host.starts_with("tracks.") || host.contains("relay")) && !candidates.contains(&link) {
                candidates.push(link);
            }
        }
    }
    candidates.truncate(MONO_MAX_CANDIDATES);
    for candidate in candidates {
        if let Some(mut server) = mono_identify(http, ua, &candidate).await {
            server.name = host_of(origin);
            return Some(server);
        }
    }
    None
}

// adds a server from a pasted link (a server's own link, or a monochrome site naming one), returning its name
pub async fn mono_add_server(http: &reqwest::Client, ua: &str, state: &mut MonochromeState, link: &str) -> Result<String, String> {
    let (base, origin) = mono_link_parts(link).ok_or_else(|| "That isn't a link. Paste a server or monochrome site link.".to_string())?;
    // a server's own link answers a search, a site's doesn't, so then its scripts get read for the server it plays from
    let mut found = None;
    for candidate in [base.clone(), origin.clone()] {
        if found.is_some() {
            break;
        }
        found = mono_identify(http, ua, &candidate).await;
    }
    if found.is_none() {
        let response = http.get(&origin).headers(header_map(&mono_stream_headers(ua))).timeout(ASK_TIMEOUT).send().await.map_err(|_| "Couldn't reach that site.".to_string())?;
        if !response.status().is_success() {
            return Err("That link isn't a Monochrome server.".into());
        }
        let text = response.text().await.map_err(|_| "Couldn't read that site.".to_string())?;
        found = mono_server_in_site(http, ua, &origin, &text).await;
    }
    let Some(server) = found else {
        return Err("That link isn't a Monochrome server.".into());
    };
    if mono_all_servers(state).iter().any(|s| s.url == server.url) {
        return Err("That server is already added.".into());
    }
    let name = server.name.clone();
    state.servers.push(server.clone());
    state.down.remove(&server.url);
    Ok(name)
}

pub fn mono_remove_server(state: &mut MonochromeState, url: &str) {
    state.servers.retain(|s| s.url != url);
    state.down.remove(url);
    if let Ok(mut caches) = mono_caches().lock() {
        caches.0.retain(|k, _| !k.starts_with(&format!("{url}|")));
        caches.1.retain(|k, _| !k.starts_with(&format!("{url}|")));
    }
}

// ---- servers that didn't answer ---------------------------------------------------------------

fn mono_mark_down(state: &mut MonochromeState, server: &MonoServer, reason: String) {
    state.down.insert(server.url.clone(), MonoDown { reason, at_ms: mono_now_ms() });
}

fn mono_clear_down(state: &mut MonochromeState, server: &MonoServer) {
    state.down.remove(&server.url);
}

// why the server is being left alone right now, null once its time is up
fn mono_down_reason(state: &MonochromeState, server: &MonoServer) -> Option<String> {
    let down = state.down.get(&server.url)?;
    (mono_now_ms() - down.at_ms < MONO_DOWN_MS).then(|| down.reason.clone())
}

/** what a FLAC file's STREAMINFO says: its bit depth and sample rate */
fn mono_flac_info(bytes: &[u8]) -> Option<(u32, u32)> {
    // the flac marker then the streaminfo block: 4 bytes of header, then after the block and frame sizes 20 bits of sample rate, 3 of channels minus 1 and 5 of bits per sample minus 1
    if bytes.len() < 4 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    if bytes.len() < 26 {
        return Some((16, 44_100));
    }
    let b = &bytes[8..26];
    let sample_rate = ((b[10] as u32) << 12) | ((b[11] as u32) << 4) | (b[12] as u32 >> 4);
    let bits = (((b[12] as u32 & 0x01) << 4) | (b[13] as u32 >> 4)) + 1;
    Some(if (8_000..=768_000).contains(&sample_rate) && (8..=32).contains(&bits) { (bits, sample_rate) } else { (16, 44_100) })
}

// the phone's TrackMatcher (modules/api): diacritic folding, fuzzy title matching, multi-artist splits, album boost, gaussian duration decay
mod mono_match {
    use super::{MonoTrack, Track};
    use std::sync::OnceLock;

    // words that mark a genuinely different recording rather than catalog decoration
    const VERSION_WORDS: &[&str] = &[
        "remix", "live", "acoustic", "instrumental", "karaoke", "sped up", "speed up", "slowed", "nightcore", "demo", "cover", "edit", "mix", "version",
        "unplugged", "orchestral", "piano", "acapella", "a cappella", "mashup", "reverb", "8d", "lofi", "lo-fi", "stripped", "commentary", "interview",
        "intro", "outro", "skit", "extended", "radio edit",
    ];
    // subtle release-edition words carry a much smaller penalty than a full remix/live mismatch
    const EDITION_WORDS: &[&str] = &["clean", "explicit", "censored", "single", "deluxe"];
    const STOP_WORDS: &[&str] = &["the", "and", "a", "an"];

    fn pattern(p: &str) -> String {
        format!(r"\b{}\b", regex::escape(p))
    }

    fn version_patterns() -> &'static [regex::Regex] {
        static P: OnceLock<Vec<regex::Regex>> = OnceLock::new();
        P.get_or_init(|| VERSION_WORDS.iter().map(|w| regex::Regex::new(&pattern(w)).expect("version word pattern")).collect())
    }

    fn edition_patterns() -> &'static [regex::Regex] {
        static P: OnceLock<Vec<regex::Regex>> = OnceLock::new();
        P.get_or_init(|| EDITION_WORDS.iter().map(|w| regex::Regex::new(&pattern(w)).expect("edition word pattern")).collect())
    }

    fn artist_split() -> &'static regex::Regex {
        static P: OnceLock<regex::Regex> = OnceLock::new();
        P.get_or_init(|| regex::Regex::new(r"(?i)\s*(?:,|&|\+|/|×|\bx\b|\bfeat\.?\b|\bft\.?\b|\bfeaturing\b|\bwith\b|\band\b)\s*").expect("artist split pattern"))
    }

    fn feat_extract() -> &'static regex::Regex {
        static P: OnceLock<regex::Regex> = OnceLock::new();
        P.get_or_init(|| regex::Regex::new(r"(?i)[(\[](?:feat|ft|featuring|with)\.?\s+([^)\]]+)[)\]]|\b(?:feat|ft|featuring)\.?\s+(.+)$").expect("feat extract pattern"))
    }

    pub struct Scored {
        pub track: MonoTrack,
        pub score: f32,
    }

    /** every acceptable match, best first, so callers can fall through near-equal editions if one lacks a playable stream */
    pub fn ranked(track: &Track, artists: &[String], candidates: &[MonoTrack]) -> Vec<Scored> {
        let mut scored: Vec<Scored> = candidates
            .iter()
            .map(|song| Scored { track: song.clone(), score: score(track, artists, song) })
            .filter(|s| s.score >= 0.68)
            .collect();
        scored.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        scored
    }

    pub fn score(track: &Track, artists: &[String], song: &MonoTrack) -> f32 {
        let q_title = core(&track.title);
        let s_title = core(&song.title);
        let title = title_similarity(&q_title, &s_title);
        if title < 0.52 {
            return 0.0;
        }
        let query_artists = extract_artists(artists, &track.title);
        let song_artists = extract_artists(std::slice::from_ref(&song.artist), &song.title);
        let artist = artist_similarity(&query_artists, &song_artists);
        if artist < 0.45 {
            return 0.0;
        }
        let duration = duration_score(track.duration_secs.map(|s| s * 1000), song.duration_ms);
        let album_bonus = album_bonus(track.album.as_deref(), song.album.as_deref());
        let q_raw = fold_text(&track.title);
        let s_raw = fold_text(&song.title);
        let version_mismatch = version_patterns().iter().filter(|p| p.is_match(&q_raw) != p.is_match(&s_raw)).count() as f32;
        let edition_mismatch = edition_patterns().iter().filter(|p| p.is_match(&q_raw) != p.is_match(&s_raw)).count() as f32;
        let penalty = 0.24 * version_mismatch + 0.04 * edition_mismatch;
        let base = 0.48 * title + 0.30 * artist + 0.18 * duration + 0.04 * album_bonus;
        (base - penalty).clamp(0.0, 1.0)
    }

    /** normalizes accents, smart quotes, fullwidth forms, and catalog decorations down to the song's real title */
    pub fn core(title: &str) -> String {
        use std::sync::OnceLock;
        static FEAT_BRACKET: OnceLock<regex::Regex> = OnceLock::new();
        static DASH_SUFFIX: OnceLock<regex::Regex> = OnceLock::new();
        static NOISE_BRACKET: OnceLock<regex::Regex> = OnceLock::new();
        static FEAT_TAIL: OnceLock<regex::Regex> = OnceLock::new();
        let feat_bracket = FEAT_BRACKET.get_or_init(|| regex::Regex::new(r"[(\[](?:feat|ft|featuring|with|prod)\.?\s[^)\]]*[)\]]").expect("feat bracket pattern"));
        let dash_suffix = DASH_SUFFIX.get_or_init(|| regex::Regex::new(r"\s[-–—]\s.*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv|m/v|hd|4k|hq|topic)\b.*$").expect("dash suffix pattern"));
        let noise_bracket = NOISE_BRACKET.get_or_init(|| regex::Regex::new(r"[(\[][^)\]]*\b(?:remaster(?:ed)?|official|video|audio|lyrics?|visuali[sz]er|mv|m/v|explicit|clean|hd|4k|hq|bonus\s+track|deluxe(?:\s+edition)?)\b[^)\]]*[)\]]").expect("noise bracket pattern"));
        let feat_tail = FEAT_TAIL.get_or_init(|| regex::Regex::new(r"\b(?:feat|ft|featuring)\.?\s.*$").expect("feat tail pattern"));
        let mut t = fold_text(title);
        t = feat_bracket.replace_all(&t, " ").into_owned();
        t = dash_suffix.replace_all(&t, " ").into_owned();
        t = noise_bracket.replace_all(&t, " ").into_owned();
        t = feat_tail.replace_all(&t, " ").into_owned();
        words(&t).join(" ")
    }

    /** strips accents, converts fullwidth chars, and folds case so international artist and title names match reliably */
    pub fn fold_text(text: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        let no_marks: String = text.nfkd().filter(|c| !matches!(c, '\u{0300}'..='\u{036F}')).collect();
        no_marks
            .replace('\u{2018}', "'")
            .replace('\u{2019}', "'")
            .replace('\u{201C}', "\"")
            .replace('\u{201D}', "\"")
            .replace('\u{2013}', "-")
            .replace('\u{2014}', "-")
            .replace('\u{00A0}', " ")
            .to_lowercase()
            .trim()
            .to_string()
    }

    /** multi-signal title similarity combining token overlap, bigram dice, and edit distance */
    fn title_similarity(a: &str, b: &str) -> f32 {
        if a.is_empty() || b.is_empty() {
            return 0.0;
        }
        if a == b {
            return 1.0;
        }
        let token = token_f1(a, b);
        let dice = bigram_dice(a, b);
        let edit = levenshtein_similarity(a, b);
        // exact containment when one title has a short subtitle still scores well without beating exact matches
        let containment = if a.len() >= 4 && b.len() >= 4 && (a.contains(b) || b.contains(a)) {
            (a.len().min(b.len()) as f32 / a.len().max(b.len()) as f32) * 0.94
        } else {
            0.0
        };
        (0.55f32 * token + 0.25 * dice + 0.20 * edit).max(containment).max(0.7 * dice + 0.3 * edit)
    }

    /** scores artist agreement with extra weight on the lead artist and partial credit for featured credits */
    fn artist_similarity(query_artists: &[String], candidate_artists: &[String]) -> f32 {
        if query_artists.is_empty() || candidate_artists.is_empty() {
            return 0.0;
        }
        let best_lead = candidate_artists.iter().map(|c| single_artist_similarity(&query_artists[0], c)).fold(0.0f32, f32::max);
        if query_artists.len() == 1 {
            return best_lead;
        }
        let others: Vec<f32> = query_artists[1..].iter().map(|qa| candidate_artists.iter().map(|c| single_artist_similarity(qa, c)).fold(0.0f32, f32::max)).collect();
        let avg_others = others.iter().sum::<f32>() / others.len() as f32;
        (0.72 * best_lead + 0.28 * avg_others).clamp(0.0, 1.0)
    }

    fn single_artist_similarity(a: &str, b: &str) -> f32 {
        if a == b {
            return 1.0;
        }
        let wa = words(a);
        let wb = words(b);
        if wa.is_empty() || wb.is_empty() {
            return 0.0;
        }
        let set_a: std::collections::HashSet<&str> = wa.iter().map(String::as_str).collect();
        let set_b: std::collections::HashSet<&str> = wb.iter().map(String::as_str).collect();
        let overlap = set_a.intersection(&set_b).count() as f32;
        let recall_a = overlap / set_a.len() as f32;
        let recall_b = overlap / set_b.len() as f32;
        let f1 = if recall_a + recall_b == 0.0 { 0.0 } else { 2.0 * recall_a * recall_b / (recall_a + recall_b) };
        let edit = levenshtein_similarity(&wa.join(" "), &wb.join(" "));
        f1.max(edit * 0.92)
    }

    fn extract_artists(raw_artists: &[String], raw_title: &str) -> Vec<String> {
        use std::sync::OnceLock;
        static TOPIC: OnceLock<regex::Regex> = OnceLock::new();
        let topic = TOPIC.get_or_init(|| regex::Regex::new(r"\s*-\s*topic$").expect("topic pattern"));
        let mut out: Vec<String> = Vec::new();
        let push_parts = |text: &str, out: &mut Vec<String>| {
            for part in artist_split().split(text) {
                let norm = words(part).join(" ");
                if !norm.is_empty() && !out.contains(&norm) {
                    out.push(norm);
                }
            }
        };
        for a in raw_artists {
            let folded = fold_text(a);
            let cleaned = topic.replace_all(&folded, "");
            push_parts(&cleaned, &mut out);
        }
        let folded_title = fold_text(raw_title);
        for cap in feat_extract().captures_iter(&folded_title) {
            let first = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let featured = if !first.is_empty() { first } else { cap.get(2).map(|m| m.as_str()).unwrap_or("") };
            push_parts(featured, &mut out);
        }
        out
    }

    // gaussian-like decay keeps a tight tolerance around 0-3s while smoothly rejecting 20s+ mismatches
    fn duration_score(want_ms: Option<i64>, have_ms: Option<i64>) -> f32 {
        let (Some(want), Some(have)) = (want_ms, have_ms) else { return 0.65 };
        if want <= 0 || have <= 0 {
            return 0.65;
        }
        let diff_sec = (want - have).abs() as f64 / 1000.0;
        if diff_sec <= 2.5 {
            return 1.0;
        }
        if diff_sec >= 25.0 {
            return 0.0;
        }
        let shifted = diff_sec - 2.5;
        (-(shifted * shifted) / (2.0 * 7.5 * 7.5)).exp() as f32
    }

    fn album_bonus(want: Option<&str>, have: Option<&str>) -> f32 {
        let (Some(want), Some(have)) = (want, have) else { return 0.5 };
        if want.trim().is_empty() || have.trim().is_empty() {
            return 0.5;
        }
        let a = core(want);
        let b = core(have);
        if a.is_empty() || b.is_empty() {
            return 0.5;
        }
        title_similarity(&a, &b)
    }

    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !STOP_WORDS.contains(w)).map(str::to_string).collect()
    }

    fn token_f1(a: &str, b: &str) -> f32 {
        let wa: std::collections::HashSet<&str> = a.split(' ').filter(|w| !w.is_empty()).collect();
        let wb: std::collections::HashSet<&str> = b.split(' ').filter(|w| !w.is_empty()).collect();
        if wa.is_empty() || wb.is_empty() {
            return 0.0;
        }
        let shared = wa.intersection(&wb).count() as f32;
        (2.0 * shared) / (wa.len() + wb.len()) as f32
    }

    fn bigram_dice(a: &str, b: &str) -> f32 {
        let ca: Vec<char> = a.chars().filter(|c| *c != ' ').collect();
        let cb: Vec<char> = b.chars().filter(|c| *c != ' ').collect();
        if ca.len() < 2 || cb.len() < 2 {
            return if ca == cb { 1.0 } else { 0.0 };
        }
        let mut ba: std::collections::HashMap<(char, char), usize> = std::collections::HashMap::new();
        for w in ca.windows(2) {
            *ba.entry((w[0], w[1])).or_insert(0) += 1;
        }
        let mut total_b = 0usize;
        let mut shared = 0usize;
        for w in cb.windows(2) {
            total_b += 1;
            if let Some(n) = ba.get_mut(&(w[0], w[1])) {
                if *n > 0 {
                    shared += 1;
                    *n -= 1;
                }
            }
        }
        let total_a = ca.len() - 1;
        (2.0 * shared as f32) / (total_a + total_b) as f32
    }

    fn levenshtein_similarity(a: &str, b: &str) -> f32 {
        let ca: Vec<char> = a.chars().collect();
        let cb: Vec<char> = b.chars().collect();
        let max_len = ca.len().max(cb.len());
        if max_len == 0 {
            return 1.0;
        }
        if max_len > 120 {
            return 0.0;
        }
        let mut prev: Vec<usize> = (0..cb.len() + 1).collect();
        let mut curr = vec![0usize; cb.len() + 1];
        for i in 1..=ca.len() {
            curr[0] = i;
            for j in 1..=cb.len() {
                let cost = if ca[i - 1] == cb[j - 1] { 0 } else { 1 };
                curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            }
            std::mem::swap(&mut prev, &mut curr);
        }
        (1.0 - prev[cb.len()] as f32 / max_len as f32).clamp(0.0, 1.0)
    }
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = zip.len() as u32;
            let nb = name.as_bytes();
            zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(nb);
            zip.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(nb);
        }
        let cd_offset = zip.len() as u32;
        let cd_size = central.len() as u32;
        zip.extend_from_slice(&central);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[0, 0, 0, 0]);
        zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip
    }

    #[test]
    fn manifests_turn_into_modules() {
        let m = serde_json::json!({ "id": "my-flac", "name": "My FLAC", "version": "1.2", "resources": ["search", "stream", "lyrics"], "settings": [{ "key": "quality", "options": ["LOSSLESS", "HIGH"] }] });
        let module = parse_manifest(&m, "https://example.com/api", None, None).unwrap();
        assert_eq!(module.id, "web.my-flac");
        assert!(module.plays_songs() && module.has_lyrics());
        assert_eq!(module.settings[0].kind, "select");
        assert_eq!(module.settings[0].default, "LOSSLESS");
    }

    #[test]
    fn websites_and_looks_are_turned_away() {
        let site = serde_json::json!({ "name": "Some site", "start_url": "/", "display": "standalone" });
        assert!(parse_manifest(&site, "https://x.y", None, None).is_err());
        let look = serde_json::json!({ "id": "pink", "name": "Pink", "look": { "accentColor": "#ff00aa" } });
        assert!(parse_manifest(&look, "https://x.y", None, None).is_err());
    }

    #[test]
    fn installs_zip_module_with_nested_root_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("mochy-mod-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = serde_json::json!({
            "id": "demo-zip",
            "name": "Demo Zip",
            "version": "2.0",
            "base": "https://example.com/mod",
            "resources": ["search", "stream", "lyrics"],
            "icon": "icon.png"
        });
        let zip = make_stored_zip(&[
            ("demo-zip/manifest.json", manifest.to_string().as_bytes()),
            ("demo-zip/icon.png", b"png"),
            ("demo-zip/glow.agsl", b"half4 main(float2 p) { return half4(1.0); }"),
            ("../escape.txt", b"nope"),
        ]);
        let module = install_zip(&dir, &zip, Some("demo-zip.zip")).unwrap();
        assert_eq!(module.id, "zip.demo-zip");
        assert!(module.plays_songs() && module.has_lyrics() && module.has_shader());
        assert!(module.icon.as_deref().is_some_and(|p| Path::new(p).is_file()));
        assert!(!dir.join("escape.txt").exists());
        remove_files(&module);
        assert!(module.dir.as_deref().is_some_and(|p| !Path::new(p).exists()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monochrome_is_built_in_and_stays_switchable() {
        let dir = std::env::temp_dir().join(format!("mochy-mod-mono-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let list = load(&dir);
        assert_eq!(list[0].id, MONO_ID);
        assert!(list[0].plays_songs());
        assert_eq!(list[0].base, MONO_DEFAULT_URL);
        // a saved, switched-off monochrome comes back switched off, not duplicated
        let mut off = list.clone();
        off[0].enabled = false;
        save(&dir, &off).unwrap();
        let list = load(&dir);
        assert_eq!(list.iter().filter(|m| m.id == MONO_ID).count(), 1);
        assert!(!list[0].enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monochrome_search_answers_parse_like_the_phone() {
        // tracks.monochrome.st's own answer shape: numeric ids, millisecond durations, artistNames
        let text = r#"{"tracks":[{"trackId":154012568153755648,"title":"BIRDS OF A FEATHER","artistNames":["Billie Eilish"],"albumTitle":"HIT ME HARD AND SOFT","duration":210373,"playable":true},{"trackId":99,"title":"Nope","artistNames":["X"],"duration":200,"playable":false}]}"#;
        let tracks = mono_tracks_in("Streamer", text);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "154012568153755648");
        assert_eq!(tracks[0].artist, "Billie Eilish");
        assert_eq!(tracks[0].duration_ms, Some(210373));
        // the relay's answer: data rows, bare-& artists, second durations
        let relay = r#"{"data":[{"id":"abc","title":"Song","artist":"Simon & Garfunkel&Someone","album":"","duration":275}]}"#;
        let tracks = mono_relay_tracks_in(relay);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Simon & Garfunkel, Someone");
        assert_eq!(tracks[0].duration_ms, Some(275_000));
    }

    #[test]
    fn monochrome_matcher_takes_the_recording_and_not_the_remix() {
        let track = Track {
            title: "BIRDS OF A FEATHER".into(),
            artist: "Billie Eilish".into(),
            artists: vec!["Billie Eilish".into()],
            album: Some("HIT ME HARD AND SOFT".into()),
            duration_secs: Some(210),
        };
        let studio = MonoTrack {
            id: "1".into(),
            title: "BIRDS OF A FEATHER".into(),
            artist: "Billie Eilish".into(),
            album: Some("HIT ME HARD AND SOFT".into()),
            duration_ms: Some(210_373),
        };
        let remix = MonoTrack { title: "BIRDS OF A FEATHER - Remix".into(), duration_ms: Some(240_000), ..studio.clone() };
        let ranked = mono_match::ranked(&track, &track.artists, &[remix, studio]);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].track.id, "1");
        assert!(ranked[0].score >= 0.68);
    }

    #[test]
    fn monochrome_flac_head_and_link_parts() {
        // fLaC + STREAMINFO header (4+4) + 18 bytes: 44100 Hz, 2ch, 16 bit packed at streaminfo offset 10
        let mut head = b"fLaC".to_vec();
        head.extend_from_slice(&[0, 0, 0, 34]);
        let mut info = [0u8; 18];
        info[10] = 0x0A;
        info[11] = 0xC4;
        info[12] = 0x40;
        head.extend_from_slice(&info);
        assert_eq!(mono_flac_info(&head), Some((16, 44_100)));
        assert_eq!(mono_flac_info(b"RIFF...."), None);
        assert_eq!(mono_link_parts(" tracks.example.com/x "), Some(("https://tracks.example.com/x".into(), "https://tracks.example.com".into())));
        assert_eq!(mono_link_parts("not a url at all ::"), None);
    }
}
