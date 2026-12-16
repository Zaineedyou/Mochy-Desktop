//! "Sign in with Google" window, after BitChord's login.rs.
//!
//! Opens Google's normal sign-in page in the system webview (WebView2 on Windows,
//! WKWebView on macOS, WebKitGTK on Linux), waits until the flow lands on YouTube
//! Music, then hands the session cookies (HttpOnly ones included) to the app.
//!
//! The window runs in a child process (`mochy --login <dir>`): tao and winit crash
//! when both pump windows in one process, and a separate process also returns all
//! webview memory to the OS once sign-in ends.

use std::path::PathBuf;

use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::{PageLoadEvent, WebContext, WebViewBuilder};

/// Where the flow lands once signed in.
const HOME: &str = "https://music.youtube.com/";
/// The cookie that only a signed-in session has.
const SESSION_COOKIE: &str = "SAPISID";

/// Safari's user agent (macOS always reports 10_15_7 here, whatever the version).
#[cfg(target_os = "macos")]
const SAFARI_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// Command-line flag that makes the binary run only a sign-in window.
pub const FLAG: &str = "--login";

pub enum Outcome {
    /// The `Cookie` header value for youtube.com.
    Cookie(String),
    Cancelled,
    Failed(String),
}

/// On a compositor that only speaks text-input v3 (Bellatrix's does), GTK3's
/// input method speaks v2 and the sign-in page can never raise the on-screen
/// keyboard — no typing, no sign-in. XWayland's XIM bridge speaks v3 to the
/// compositor, so there the window goes through X11 instead. Detected once by
/// asking the compositor what it advertises (wayland-info), overridable with
/// MOCHY_LOGIN_X11=1/0.
#[cfg(target_os = "linux")]
fn x11_login_display() -> Option<String> {
    match std::env::var("MOCHY_LOGIN_X11").ok().as_deref() {
        Some("0") => return None,
        Some(_) => return ensure_xwayland(),
        None => {}
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    static ONLY_V3: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let only_v3 = *ONLY_V3.get_or_init(|| {
        let out = std::process::Command::new("wayland-info").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        out.contains("zwp_text_input_manager_v3") && !out.contains("zwp_text_input_manager_v2")
    });
    if only_v3 { ensure_xwayland() } else { None }
}

/// The display of a running Xwayland (-rootless), starting one on :99 first if
/// Xwayland is installed and none is up yet. Left running afterwards: other
/// sign-ins reuse it, and killing a shared X server under its clients is worse.
#[cfg(target_os = "linux")]
fn ensure_xwayland() -> Option<String> {
    for n in [99, 98, 97] {
        if std::path::Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() {
            return Some(format!(":{n}"));
        }
    }
    let mut cmd = std::process::Command::new("Xwayland");
    cmd.arg(":99").arg("-rootless").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn().ok()?;
    for _ in 0..30 {
        if std::path::Path::new("/tmp/.X11-unix/X99").exists() {
            return Some(":99".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

/// Show the sign-in window in a child process; `done` is called exactly once.
pub fn spawn(profile_dir: PathBuf, done: impl FnOnce(Outcome) + Send + 'static) {
    #[cfg(target_os = "linux")]
    let x11_display = x11_login_display();
    // the child's stderr goes to a sibling log file instead of the void: when the
    // sign-in window dies unexpectedly its last lines are the only explanation there is
    let stderr_path = profile_dir.with_extension("login-stderr.log");
    std::thread::Builder::new()
        .name("login".into())
        .spawn(move || {
            let stderr_file = |p: &std::path::Path| std::fs::File::create(p).ok().map(std::process::Stdio::from);
            let res = std::env::current_exe().and_then(|exe| {
                let mut cmd = std::process::Command::new(exe);
                // WebKitGTK renders a blank page (or none) on some Linux drivers, NVIDIA
                // and Wayland most of all, unless its accelerated path is switched off,
                // and its bubblewrap sandbox can't run inside a proot. The sign-in page
                // needs no speed, so the safe path is always the one.
                #[cfg(target_os = "linux")]
                {
                    cmd.env("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1")
                        .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1")
                        .env("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
                    if let Some(display) = &x11_display {
                        cmd.env("DISPLAY", display).env("GDK_BACKEND", "x11");
                    }
                }
                cmd.arg(FLAG)
                    .arg(&profile_dir)
                    .stdin(std::process::Stdio::null())
                    .stderr(stderr_file(&stderr_path).unwrap_or(std::process::Stdio::null()))
                    .output()
            });
            done(match res {
                Err(e) => Outcome::Failed(format!("could not start sign-in window: {e}")),
                Ok(out) => {
                    let text = String::from_utf8_lossy(&out.stdout);
                    let line = text.lines().last().unwrap_or_default();
                    if let Some(c) = line.strip_prefix("cookie ") {
                        Outcome::Cookie(c.to_owned())
                    } else if let Some(e) = line.strip_prefix("failed ") {
                        Outcome::Failed(e.to_owned())
                    } else if line == "cancelled" {
                        Outcome::Cancelled
                    } else {
                        let tail = std::fs::read_to_string(&stderr_path)
                            .map(|t| t.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().chars().take(200).collect::<String>())
                            .unwrap_or_default();
                        Outcome::Failed(if tail.is_empty() {
                            format!("sign-in window exited unexpectedly ({})", out.status)
                        } else {
                            format!("sign-in window exited unexpectedly ({}): {tail}", out.status)
                        })
                    }
                }
            })
        })
        .expect("spawn login thread");
}

/// Entry point of the child process: run the window and report on stdout.
pub fn child_main(profile_dir: PathBuf) {
    match run(profile_dir) {
        Ok(Outcome::Cookie(c)) => println!("cookie {c}"),
        Ok(Outcome::Cancelled) => println!("cancelled"),
        Ok(Outcome::Failed(e)) => println!("failed {e}"),
        Err(e) => println!("failed {e}"),
    }
    // leave at once: running the destructors from here is how a closing GTK/X11
    // window turns an ordinary cancel into an abort the parent sees instead
    use std::io::Write;
    let _ = std::io::stdout().flush();
    std::process::exit(0);
}

/// Put the webview in its window. On Linux it goes in the GTK box tao made for it:
/// wry's plain `build` only works with an X11 window that already exists, and these
/// start hidden (and Wayland has no such window at all).
pub fn build_in<'a>(builder: WebViewBuilder<'a>, window: &'a tao::window::Window) -> wry::Result<wry::WebView> {
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().expect("tao makes a vbox by default"))
    }
    #[cfg(not(target_os = "linux"))]
    builder.build(window)
}

/// The cookies the browser would send to `url`.
#[cfg(not(target_os = "macos"))]
fn cookies_for(webview: &wry::WebView, url: &str) -> wry::Result<Vec<wry::cookie::Cookie<'static>>> {
    webview.cookies_for_url(url)
}

/// On macOS wry's `cookies_for_url` keeps only cookies set for exactly the page's host, so
/// Google's, set for `.youtube.com`, never came back and signing in never finished.
#[cfg(target_os = "macos")]
fn cookies_for(webview: &wry::WebView, url: &str) -> wry::Result<Vec<wry::cookie::Cookie<'static>>> {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    Ok(webview.cookies()?.into_iter().filter(|c| c.domain().is_some_and(|d| domain_matches(&host, d))).collect())
}

/// Whether a cookie for `domain` (".youtube.com", "youtube.com", "music.youtube.com")
/// goes to `host`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn domain_matches(host: &str, domain: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

/// Delete the webview profile so the next sign-in starts fresh (on sign-out, and after
/// signing in). The browser processes can hold its files for a moment after the
/// window closes, so it tries again for a few seconds; blocks meanwhile.
pub fn forget(profile_dir: &std::path::Path) {
    for tries in 1..=10 {
        match std::fs::remove_dir_all(profile_dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if tries == 10 => return,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(500)),
        }
    }
}

/// WKWebView has no profile folder (wry ignores the context's on macOS), so each
/// profile gets a data store of its own (macOS 14+; older ones share the default),
/// named by an id kept in the folder. `forget` deletes the folder, so the next sign-in
/// starts from a fresh store.
#[cfg(target_os = "macos")]
fn store_id(profile_dir: &std::path::Path) -> [u8; 16] {
    use sha1::Digest;
    let file = profile_dir.join("store-id");
    if let Ok(saved) = std::fs::read(&file) {
        if let Ok(id) = <[u8; 16]>::try_from(saved.as_slice()) {
            return id;
        }
    }
    let seed = format!("{} {:?} {}", profile_dir.display(), std::time::SystemTime::now(), std::process::id());
    let mut id = [0u8; 16];
    id.copy_from_slice(&sha1::Sha1::digest(seed)[..16]);
    let _ = std::fs::create_dir_all(profile_dir);
    let _ = std::fs::write(&file, id);
    id
}

fn run(profile_dir: PathBuf) -> Result<Outcome, String> {
    let mut event_loop = EventLoopBuilder::<()>::with_user_event().build();

    let window = WindowBuilder::new()
        .with_title("Sign in to YouTube Music")
        .with_inner_size(tao::dpi::LogicalSize::new(480.0, 720.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;

    let proxy = event_loop.create_proxy();
    #[cfg(target_os = "macos")]
    let store = store_id(&profile_dir);
    let mut context = WebContext::new(Some(profile_dir));
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(target_os = "macos")]
    let builder = {
        use wry::WebViewBuilderExtDarwin;
        // WKWebView's own user agent has no "Version/… Safari/…", so YouTube Music takes it
        // for an unknown browser and shows "not optimized for your browser" instead of the
        // site. Say it's Safari, which is the engine it is.
        builder.with_data_store_identifier(store).with_user_agent(SAFARI_UA)
    };
    // Google binds a sign-in from a browser that offers device-bound sessions to a key
    // only that browser holds (`__Secure-1PSIDRTS`, renewed every 10 minutes), so the
    // copy the app takes stops working after some hours. Without them Google signs in
    // the way it does Firefox and Safari, and the copy lasts.
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,DeviceBoundSessions,EnableBoundSessionCredentials --no-proxy-server")
    };
    let webview = build_in(
        builder
            .with_url("https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F")
            .with_on_page_load_handler(move |ev, url| {
                if matches!(ev, PageLoadEvent::Finished) && url.starts_with(HOME) {
                    let _ = proxy.send_event(());
                }
            }),
        &window,
    )
    .map_err(|e| e.to_string())?;

    let mut outcome = Outcome::Cancelled;
    // The session cookie isn't always in the store the moment the page lands there:
    // WKWebView hands its cookies over asynchronously, so the session cookie (set well
    // after the page's own cookies) could miss the first check and the window would
    // sit there looking broken. After landing, the store is asked again for a few
    // seconds before the flow is left alone.
    let mut rechecking: Option<u32> = None;
    let mut reloaded = false;
    event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(()) => match cookies_for(&webview, HOME) {
                Ok(cookies) => {
                    // Landing there while signed out also fires this; only a signed-in
                    // session has the session cookie (SAPISID).
                    if cookies.iter().any(|c| c.name() == SESSION_COOKIE) {
                        outcome = Outcome::Cookie(cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; "));
                        *flow = ControlFlow::Exit;
                    } else {
                        rechecking = Some(0);
                        *flow = ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(300));
                    }
                }
                Err(e) => {
                    outcome = Outcome::Failed(format!("could not read cookies: {e}"));
                    *flow = ControlFlow::Exit;
                }
            },
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                // The store's turn again: the session cookie, or one more wait.
                if let Some(n) = rechecking {
                    match cookies_for(&webview, HOME) {
                        Ok(cookies) => {
                            if cookies.iter().any(|c| c.name() == SESSION_COOKIE) {
                                outcome = Outcome::Cookie(cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; "));
                                *flow = ControlFlow::Exit;
                            } else if n < 30 {
                                rechecking = Some(n + 1);
                                *flow = ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(300));
                            } else if !reloaded {
                                // A half-loaded sign-in page (its connect buttons still
                                // "unavailable") recovers more often from a reload than
                                // from waiting; try once, then leave the window to the user.
                                reloaded = true;
                                let _ = webview.reload();
                                rechecking = Some(0);
                                *flow = ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(300));
                            } else {
                                // Still signed out, whatever the page says: the user can
                                // keep trying in the window, or close it.
                                rechecking = None;
                            }
                        }
                        Err(e) => {
                            outcome = Outcome::Failed(format!("could not read cookies: {e}"));
                            *flow = ControlFlow::Exit;
                        }
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
    drop(webview);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_domain_cookies_go_to_subdomains() {
        assert!(domain_matches("music.youtube.com", ".youtube.com"));
        assert!(domain_matches("music.youtube.com", "youtube.com"));
        assert!(domain_matches("music.youtube.com", "music.youtube.com"));
        assert!(!domain_matches("music.youtube.com", "accounts.google.com"));
        assert!(!domain_matches("music.youtube.com", "tube.com"));
        assert!(!domain_matches("evilyoutube.com", ".youtube.com"));
    }
}
