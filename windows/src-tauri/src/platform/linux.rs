// Linux: XDG directories for files, xdg-open for links and folders, and
// gtk-layer-shell for the island window.
//
// Wayland gives an app no global cursor position and no say over where its
// window goes, so the island works differently from Windows:
//   * it is a layer-shell surface anchored to the top edge, above everything,
//     on compositors that support it (COSMIC, KDE, wlroots — not GNOME);
//   * click-through is the window's input region, set to the island shape, so
//     the compositor itself sends every other click to whatever is underneath;
//   * the cursor comes from the page's own mouse events, which only fire over
//     the island — Mochi's eyes follow the pointer there, not across the screen.
//     Hyprland is the exception: its instance socket tells any client where the
//     pointer is, so there the eyes follow it over the whole desktop (`hypr`,
//     `spawn_look_feed`). Hover and click-through stay the compositor's own.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use tauri::{AppHandle, WebviewWindow};

use super::{home_dir, LocalTime};

/// File name of the Claude Code relay.
pub const HOOK_EXE: &str = "coucou-hook";

/// Environment variable holding the home directory.
pub const HOME_VAR: &str = "HOME";

// ── Files ─────────────────────────────────────────────────────────────────────

/// An XDG base directory (`$XDG_CONFIG_HOME` …), or its fallback under the home
/// directory when it is unset or not absolute.
fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home_dir().join(fallback))
}

/// ~/.config/coucou — preferences.
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("coucou")
}

/// ~/.local/share/coucou — where coucou-hook, the inbox and the log live. The
/// relay has to sit at a stable path: an AppImage is mounted somewhere new on
/// every launch.
pub fn local_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("coucou")
}

/// Where a saved image goes, best first: the XDG pictures folder named in
/// ~/.config/user-dirs.dirs, then ~/Pictures, ~/Downloads and the home folder.
/// The caller takes the first one that exists.
pub fn picture_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    let mut dirs = Vec::new();
    let user_dirs = xdg("XDG_CONFIG_HOME", ".config").join("user-dirs.dirs");
    if let Ok(text) = std::fs::read_to_string(user_dirs) {
        if let Some(dir) = xdg_user_dir(&text, "XDG_PICTURES_DIR", &home) {
            dirs.push(dir);
        }
    }
    dirs.push(home.join("Pictures"));
    dirs.push(home.join("Downloads"));
    dirs.push(home);
    dirs
}

/// `XDG_PICTURES_DIR="$HOME/Pictures"` → /home/me/Pictures. Only the two forms
/// xdg-user-dirs writes are understood: "$HOME/…" and an absolute path.
fn xdg_user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with(key))?;
    let value = line.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
    let value = value.strip_prefix('"')?.strip_suffix('"')?;
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // "$HOME/" alone means "no pictures folder", by the spec.
    (path.is_absolute() && path != home).then_some(path)
}

/// Environment the webview must inherit, set before any thread or process
/// starts.
///
/// Inside an AppImage, WebKit uses the GStreamer bundled with it, and GStreamer
/// keeps its plugin registry in ~/.cache/gstreamer-1.0 by default — the same
/// file the system's GStreamer uses. The AppImage is mounted somewhere new on
/// every launch, so each launch would rewrite the system's registry with
/// plugin paths that vanish once Coucou quits. Give ours its own file.
pub fn prepare_environment() {
    let _ = INHERITED.set(OWN_OVERRIDES.iter().map(|k| (*k, std::env::var_os(k))).collect());
    prefer_x11_on_gnome();
    follow_gnome_text_scaling();
    if std::env::var_os("APPIMAGE").is_none() || std::env::var_os("GST_REGISTRY").is_some() {
        return;
    }
    let cache = xdg("XDG_CACHE_HOME", ".cache").join("coucou");
    if std::fs::create_dir_all(&cache).is_ok() {
        std::env::set_var("GST_REGISTRY", cache.join("gstreamer-registry.bin"));
    }
}

/// GNOME on Wayland has no layer-shell and ignores where a regular window asks
/// to go, so the island lands in the middle of the screen. Through XWayland it
/// can be placed, and a Dock window survives "show desktop" (Super+D).
/// An inherited GDK_BACKEND=wayland is overridden too: editors and terminals
/// pass theirs down to every child. COUCOU_X11=0 keeps the Wayland window.
fn prefer_x11_on_gnome() {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    if should_prefer_x11(
        &env("XDG_SESSION_TYPE"),
        &env("XDG_CURRENT_DESKTOP"),
        &env("COUCOU_X11"),
        &env("DISPLAY"),
    ) {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

/// Only with XWayland actually there (`DISPLAY` set): forcing x11 without it
/// would leave GTK with no display at all.
fn should_prefer_x11(session: &str, desktop: &str, opt: &str, display: &str) -> bool {
    session.eq_ignore_ascii_case("wayland")
        && desktop.split(':').any(|d| d.eq_ignore_ascii_case("gnome"))
        && opt != "0"
        && !display.trim().is_empty()
}

fn is_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|d| d.eq_ignore_ascii_case("gnome"))
}

/// GNOME's "Large text" (text-scaling-factor > 1) makes WebKitGTK draw every
/// font larger inside a window sized in fixed pixels, so the island's content
/// was cut off (#122). The island's layout is its own, so it asks GDK to undo
/// that factor for this process only. An explicit GDK_DPI_SCALE always wins.
fn follow_gnome_text_scaling() {
    if std::env::var_os("GDK_DPI_SCALE").is_some()
        || !is_gnome(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
    {
        return;
    }
    let Ok(out) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "text-scaling-factor"])
        .output()
    else {
        return;
    };
    if let Some(scale) = dpi_scale_for(&String::from_utf8_lossy(&out.stdout)) {
        std::env::set_var("GDK_DPI_SCALE", scale);
    }
}

/// `"1.25\n"` → `Some("0.8")`; `None` for 1.0 or anything unreadable.
fn dpi_scale_for(gsettings_output: &str) -> Option<String> {
    let factor: f64 = gsettings_output.trim().parse().ok()?;
    if !(0.5..=3.0).contains(&factor) || (factor - 1.0).abs() < 0.01 {
        return None;
    }
    Some(format!("{:.4}", 1.0 / factor).trim_end_matches('0').trim_end_matches('.').to_string())
}

pub fn local_time() -> LocalTime {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        libc::localtime_r(&now, &mut tm);
    }
    LocalTime {
        year: (tm.tm_year + 1900) as u32,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

/// Creates `dir` and closes it to other users. The log, the inbox of dropped
/// files and the relay binary live under these directories; with the default
/// umask they would come out 0755 and readable by anyone on the machine.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// True when `dir` is a real directory (not a symlink), owned by us, with no
/// access for group or others: what `$XDG_RUNTIME_DIR` promises, checked
/// rather than assumed, since the socket in it decides who can answer a
/// permission request.
fn is_private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir)
        .map(|m| {
            m.file_type().is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0
        })
        .unwrap_or(false)
}

/// Where coucou-hook finds us: `$XDG_RUNTIME_DIR/coucou.sock`, or
/// `/run/user/<uid>/coucou.sock` when the variable is missing. A directory
/// that is not ours and private means no relay at all — never a fallback to a
/// shared place like /tmp. Must match `socket_path()` in hook/src/unix.rs
/// exactly.
pub fn relay_socket_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    is_private_dir(&dir).then(|| dir.join("coucou.sock"))
}

// ── Who we are ────────────────────────────────────────────────────────────────

/// The account's full name: the first field of the passwd GECOS entry
/// ("Louis Raille,,,"), or nothing when it is unset.
pub fn user_full_name() -> Option<String> {
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let rc = libc::getpwuid_r(libc::getuid(), &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result);
        if rc != 0 || result.is_null() || pwd.pw_gecos.is_null() {
            return None;
        }
        let gecos = std::ffi::CStr::from_ptr(pwd.pw_gecos).to_string_lossy().into_owned();
        let name = gecos.split(',').next().unwrap_or("").trim().to_string();
        (!name.is_empty()).then_some(name)
    }
}

// ── Processes ─────────────────────────────────────────────────────────────────

/// Outlook (the Mail pill) is a Windows program: nothing to look for here.
pub fn process_running(_exe: &str) -> bool {
    false
}

/// What the variables Coucou sets for itself (prepare_environment) were when it
/// started, so its children get the user's own values back.
static INHERITED: std::sync::OnceLock<Vec<(&'static str, Option<std::ffi::OsString>)>> = std::sync::OnceLock::new();
/// Set or changed by prepare_environment for this process only.
const OWN_OVERRIDES: [&str; 3] = ["GDK_BACKEND", "GDK_DPI_SCALE", "GST_REGISTRY"];
/// Set by the AppImage's launcher for its bundled GStreamer: dropped when they
/// point inside the AppImage, which a child cannot use.
const APPIMAGE_GST: [&str; 3] = ["GST_REGISTRY_1_0", "GST_PLUGIN_SYSTEM_PATH", "GST_PLUGIN_SYSTEM_PATH_1_0"];

/// The changes a child's environment needs: `Some` sets the value back, `None`
/// removes the variable. Nothing for a variable Coucou left as it found it.
fn child_env(
    inherited: &[(&str, Option<std::ffi::OsString>)],
    current: impl Fn(&str) -> Option<std::ffi::OsString>,
    appdir: Option<&std::ffi::OsStr>,
) -> Vec<(String, Option<std::ffi::OsString>)> {
    let mut out = Vec::new();
    for (key, was) in inherited {
        if current(key) != *was {
            out.push((key.to_string(), was.clone()));
        }
    }
    if let Some(dir) = appdir.and_then(|d| d.to_str()).filter(|d| !d.is_empty()) {
        for key in APPIMAGE_GST {
            if current(key).is_some_and(|v| v.to_string_lossy().contains(dir)) {
                out.push((key.to_string(), None));
            }
        }
    }
    out
}

/// Prepares a command to launch a child process: Coucou's own GDK and
/// GStreamer settings (GDK_BACKEND=x11 on GNOME, GDK_DPI_SCALE, the AppImage's
/// GStreamer paths) go back to what the user had, so they do not leak into the
/// browser, the editor or the apps it opens (#859).
pub fn no_console(cmd: &mut Command) -> &mut Command {
    let inherited = INHERITED.get().map(Vec::as_slice).unwrap_or(&[]);
    let appdir = std::env::var_os("APPDIR");
    for (key, value) in child_env(inherited, |k| std::env::var_os(k), appdir.as_deref()) {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }
    cmd
}

pub fn open_url(url: &str) {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url);
    let _ = no_console(&mut cmd).spawn();
}

/// Whether a desktop app handles the URL scheme (`whatsapp`…): the default
/// `x-scheme-handler` xdg-mime knows for it.
pub fn handles_scheme(scheme: &str) -> bool {
    let handler = format!("x-scheme-handler/{scheme}");
    let mut cmd = Command::new("xdg-mime");
    cmd.arg("query").arg("default").arg(&handler);
    no_console(&mut cmd)
        .output()
        .is_ok_and(|out| out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

pub fn reveal_folder(path: &str) {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    let _ = no_console(&mut cmd).spawn();
}

/// "Choose a folder…" for a new Claude Code session: the desktop's own folder
/// picker, through zenity (GNOME and most desktops) or kdialog (KDE). None
/// when it was cancelled or neither is installed.
pub fn pick_folder(_app: &AppHandle, start: Option<&str>, title: &str) -> Option<String> {
    let start = start.map(str::to_string).unwrap_or_else(|| home_dir().to_string_lossy().to_string());
    let pickers: [(&str, Vec<String>); 2] = [
        (
            "zenity",
            vec!["--file-selection".into(), "--directory".into(), format!("--title={title}"), format!("--filename={start}/")],
        ),
        ("kdialog", vec!["--title".into(), title.into(), "--getexistingdirectory".into(), start.clone()]),
    ];
    for (name, args) in pickers {
        let Some(program) = find_on_path(name) else { continue };
        let mut cmd = Command::new(program);
        cmd.args(&args);
        let out = no_console(&mut cmd).output().ok()?;
        // Cancelled: no other picker after it.
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string();
        return (!path.is_empty()).then_some(path);
    }
    None
}

/// Our own `which`: the first executable file named `stem` on $PATH.
pub fn find_on_path(stem: &str) -> Option<PathBuf> {
    let dirs = std::env::var_os("PATH")?;
    std::env::split_paths(&dirs)
        .map(|dir| dir.join(stem))
        .find(|p| {
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

// ── Session windows ("Open terminal") ─────────────────────────────────────────
//
// Finding and raising a session's window lives in linux_focus.rs.

/// The Claude desktop app on Linux: launched via its desktop entry
/// (installed by Anthropic's official .deb package as claude-desktop.desktop),
/// directly by executable, or via its registered claude:// scheme handler.
pub fn open_claude_desktop() -> bool {
    open_claude_with(
        || {
            // gtk-launch itself starts fine whether the entry exists or not:
            // look for the entry first, or the fallbacks below never run.
            desktop_entry_exists("claude-desktop.desktop")
                && no_console(Command::new("gtk-launch").arg("claude-desktop")).spawn().is_ok()
        },
        || {
            let candidates = [
                find_on_path("claude-desktop"),
                Some(PathBuf::from("/usr/bin/claude-desktop")),
                Some(PathBuf::from("/opt/Claude/claude-desktop")),
                Some(PathBuf::from("/opt/Claude/claude")),
                Some(home_dir().join(".local/bin/claude-desktop")),
            ];
            for path in candidates.into_iter().flatten() {
                if path.is_file() && no_console(&mut Command::new(path)).spawn().is_ok() {
                    return true;
                }
            }
            false
        },
        || no_console(Command::new("xdg-open").arg("claude://")).spawn().is_ok(),
    )
}

// ── The Hermes desktop app ────────────────────────────────────────────────────
//
// An Electron app that runs once: a second copy started with a `hermes://open/<session>`
// link hands it to the running one and exits at once, and the running one shows that
// session. So the binary of the running app, started again with its own flags and the
// link, is how a session is opened in the window the user already has.

/// The app id of the Hermes desktop app's windows.
const HERMES_CLASS: &str = "com.nousresearch.hermes";
/// Its small floating bar has the same app id and this title: never the window to bring forward.
const HERMES_HUD_TITLE: &str = "Hermes HUD";
/// Its main window's title.
const HERMES_TITLE: &str = "Hermes";
const HERMES_DESKTOP_ENTRY: &str = "com.nousresearch.hermes.desktop";

/// The link that opens a session in the app. A session id is 1 to 128 characters,
/// each a letter, a digit, '-' or '_': nothing that could change the link's path or
/// be read as an option, whatever a hook payload carried. Anything else has no link.
fn hermes_link(session: &str) -> Option<String> {
    let valid = (1..=128).contains(&session.len())
        && session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then(|| format!("hermes://open/{session}"))
}

/// Whether this command line (the arguments after the program's name) is the app's main
/// process. Electron's helpers (zygote, GPU, renderer…) all carry `--type=…`.
fn is_hermes_main(args: &[String]) -> bool {
    !args.iter().any(|a| a.starts_with("--type="))
}

/// The flags of a running copy to repeat on the second one, so it reads the same
/// way (`--ozone-platform=wayland` decides how its window is made).
fn hermes_flags(args: &[String]) -> Vec<String> {
    args.iter().filter(|a| a.starts_with("--") && !a.starts_with("--type=")).cloned().collect()
}

/// The flags to repeat when `args` is the app's main process; `None` for a helper.
fn hermes_main_flags(args: &[String]) -> Option<Vec<String>> {
    is_hermes_main(args).then(|| hermes_flags(args))
}

/// The window to bring forward among those the compositor lists: the app's own, never
/// its floating bar. One titled exactly "Hermes" first, else the first that is not the bar.
fn pick_hermes_window(clients: &[hypr::Client]) -> Option<&hypr::Client> {
    let ours = || clients.iter().filter(|c| c.class == HERMES_CLASS && c.title != HERMES_HUD_TITLE);
    ours().find(|c| c.title == HERMES_TITLE).or_else(|| ours().next())
}

/// A running copy of the app: the binary and flags to start again, and its window when
/// the compositor showed one (Hyprland).
struct HermesApp {
    exe: PathBuf,
    flags: Vec<String>,
    window: Option<String>,
}

/// The arguments of a process, without its name.
fn process_args(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(raw.split(|b| *b == 0).skip(1).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

/// The app's main process, found in /proc: a program named exactly "Hermes", with its
/// "resources" folder beside it (Electron's layout), and no `--type=` argument. The app
/// can run as a pair of such processes, the first one started without the flags it passes
/// on to the one that really runs; the one with the most flags is the one to copy.
fn find_hermes_process() -> Option<HermesApp> {
    let mut best: Option<HermesApp> = None;
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) else { continue };
        if exe.file_name().and_then(|n| n.to_str()) != Some("Hermes") || !exe.parent().is_some_and(|d| d.join("resources").is_dir()) {
            continue;
        }
        let Some(flags) = process_args(pid).and_then(|args| hermes_main_flags(&args)) else { continue };
        if best.as_ref().is_none_or(|b| flags.len() > b.flags.len()) {
            best = Some(HermesApp { exe, flags, window: None });
        }
    }
    best
}

/// The running app: its window on Hyprland, else its process.
fn find_hermes_app() -> Option<HermesApp> {
    if hypr::available() {
        let clients = hypr::clients();
        if let Some(client) = pick_hermes_window(&clients) {
            let exe = std::fs::read_link(format!("/proc/{}/exe", client.pid)).ok();
            let args = process_args(client.pid);
            if let (Some(exe), Some(args)) = (exe, args) {
                return Some(HermesApp { exe, flags: hermes_flags(&args), window: Some(client.address.clone()) });
            }
        }
    }
    find_hermes_process()
}

/// Starts a program on its own: no terminal, its own process group, and reaped when it
/// exits so it never lingers as a zombie.
fn spawn_detached(program: &Path, args: &[String]) -> bool {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    match no_console(&mut cmd).spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("coucou-hermes-child".into()).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(err) => {
            crate::log::line(format!("hermes app: could not start {}: {err}", program.file_name().and_then(|n| n.to_str()).unwrap_or("it")));
            false
        }
    }
}

/// The Hermes desktop app, with `session` shown when it is already running.
///
/// Running: a second copy of its binary, started with the same flags and the session's
/// link, hands the link to the running one and exits. On Hyprland the window is then
/// focused here: the compositor ignores the app's own request to come forward. Elsewhere
/// the second copy's activation is what brings the window forward, so with no link it is
/// started with the flags alone.
///
/// Not running: the app is started through its desktop entry, else `hermes desktop`. A
/// cold start does not carry the session: the app opens on its own last view.
///
/// True when the app was brought forward or started.
pub fn open_hermes_desktop(session: Option<&str>) -> bool {
    show_hermes(session.and_then(hermes_link))
}

/// The link of the app's new session. Its new-session page is the route "/", and its
/// link reader refuses a link with no path: "?" (written %3F) is the one path that reads
/// as "/" with nothing after it.
const HERMES_NEW_SESSION: &str = "hermes://open/%3F";

/// The Hermes desktop app on a new session: the running app goes to its new-session
/// page and comes forward; one that was not running starts, on whatever it opens with.
pub fn new_hermes_session() -> bool {
    show_hermes(Some(HERMES_NEW_SESSION.to_string()))
}

/// Ctrl+V in the app's window: what is on the clipboard goes into its text field (a
/// paste anywhere in that window lands there). Hyprland only, where the compositor
/// sends the keys to that one window whatever has the focus, so they can never land in
/// another. Elsewhere nothing is sent (a keystroke for "the app in front" could), and
/// the answer is false: the clipboard is all there is.
pub fn paste_in_hermes() -> bool {
    if !hypr::available() {
        return false;
    }
    let clients = hypr::clients();
    pick_hermes_window(&clients).is_some_and(|w| hypr::send_paste(&w.address))
}

fn show_hermes(link: Option<String>) -> bool {
    let (done, what) = match find_hermes_app() {
        Some(app) => {
            let mut args = app.flags.clone();
            let spawned = match (&link, &app.window) {
                (Some(link), _) => {
                    args.push(link.clone());
                    spawn_detached(&app.exe, &args)
                }
                (None, None) => spawn_detached(&app.exe, &args),
                (None, Some(_)) => false,
            };
            let focused = app.window.as_deref().is_some_and(hypr::focus);
            let done = spawned || focused;
            (done, if done { "brought forward" } else { "running, but could not be brought forward" })
        }
        None if desktop_entry_exists(HERMES_DESKTOP_ENTRY) => {
            let started = spawn_detached(Path::new("gtk-launch"), &["com.nousresearch.hermes".to_string()]);
            (started, if started { "started" } else { "could not be started" })
        }
        None => match find_on_path("hermes") {
            Some(hermes) => {
                let started = spawn_detached(&hermes, &["desktop".to_string()]);
                (started, if started { "started" } else { "could not be started" })
            }
            None => (false, "not found"),
        },
    };
    crate::log::line(format!("hermes app: {what}"));
    done
}

/// A desktop entry with this file name in the system's or the user's
/// applications folders (XDG_DATA_HOME, then XDG_DATA_DIRS).
fn desktop_entry_exists(file: &str) -> bool {
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = if dirs.trim().is_empty() { "/usr/local/share:/usr/share".to_string() } else { dirs };
    std::iter::once(xdg("XDG_DATA_HOME", ".local/share"))
        .chain(std::env::split_paths(&system))
        .any(|dir| dir.join("applications").join(file).is_file())
}

fn open_claude_with(
    desktop: impl FnOnce() -> bool,
    binary: impl FnOnce() -> bool,
    protocol: impl FnOnce() -> bool,
) -> bool {
    desktop() || binary() || protocol()
}

/// Where a CLI such as `codex` or `claude` may be, best first: $PATH, then the
/// usual per-user install folders, which a desktop launch often leaves out of
/// $PATH (the native installers' ~/.local/bin, npm's global prefix, Volta, Bun,
/// pnpm, and nvm with its newest Node first).
pub fn cli_candidates(name: &str) -> Vec<PathBuf> {
    let home = home_dir();
    let mut out: Vec<PathBuf> = find_on_path(name).into_iter().collect();
    for dir in [".local/bin", ".npm-global/bin", ".volta/bin", ".bun/bin", ".local/share/pnpm"] {
        out.push(home.join(dir).join(name));
    }
    out.push(PathBuf::from("/usr/local/bin").join(name));
    out.push(PathBuf::from("/usr/bin").join(name));
    let nvm = home.join(".nvm/versions/node");
    if let Ok(entries) = std::fs::read_dir(&nvm) {
        let mut versions: Vec<String> =
            entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
        versions.sort_by(|a, b| crate::codex_plan::compare_versions(b, a));
        out.extend(versions.iter().map(|v| nvm.join(v).join("bin").join(name)));
    }
    out.retain(|p| {
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    });
    out
}

// ── Cursor ────────────────────────────────────────────────────────────────────

/// Nothing polls the cursor here: the page reports it over the island, and the
/// input region decides click-through (see the top of this file).
pub const CURSOR_POLL: bool = false;

pub fn cursor_physical() -> Option<(f64, f64)> {
    None
}

// ── Hyprland: the pointer, the layers and the windows, from its socket ──────────
//
// Wayland tells a client nothing about the pointer outside its own surfaces,
// nor where a layer surface was put. Hyprland answers both on its instance
// socket (`$XDG_RUNTIME_DIR/hypr/<signature>/.socket.sock`): one request per
// connection, plain text or JSON back. Everything is in the compositor's
// layout coordinates, which are logical pixels — the ones the page draws in.
pub(crate) mod hypr {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    /// The socket found last, kept while it answers.
    static SOCKET: Mutex<Option<PathBuf>> = Mutex::new(None);

    fn runtime_dir() -> Option<PathBuf> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
        dir.or_else(|| Some(PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }))))
    }

    /// Our compositor's socket: the one `HYPRLAND_INSTANCE_SIGNATURE` names. A
    /// process started by the compositor itself (`exec`, an autostart line)
    /// can come up without that variable; then the newest instance that still
    /// accepts a connection is the one (a crashed Hyprland leaves its
    /// directory behind, with a socket nobody listens on).
    fn find() -> Option<PathBuf> {
        let base = runtime_dir()?.join("hypr");
        if let Some(sig) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty()) {
            let path = base.join(sig).join(".socket.sock");
            if UnixStream::connect(&path).is_ok() {
                return Some(path);
            }
        }
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&base)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let path = e.path().join(".socket.sock");
                let at = std::fs::metadata(&path).ok()?.modified().ok()?;
                Some((at, path))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, p)| p).find(|p| UnixStream::connect(p).is_ok())
    }

    fn socket() -> Option<PathBuf> {
        let mut cached = SOCKET.lock().unwrap();
        if cached.is_none() {
            *cached = find();
        }
        cached.clone()
    }

    /// True on a Hyprland session whose socket answers.
    pub fn available() -> bool {
        socket().is_some()
    }

    /// One request, its whole answer. A socket that stopped answering is
    /// forgotten, so the next call looks for the compositor again.
    pub fn request(req: &str) -> Option<Vec<u8>> {
        let path = socket()?;
        let answer = (|| {
            let mut sock = UnixStream::connect(&path).ok()?;
            sock.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
            sock.set_write_timeout(Some(Duration::from_millis(250))).ok()?;
            sock.write_all(req.as_bytes()).ok()?;
            let mut buf = Vec::with_capacity(256);
            sock.read_to_end(&mut buf).ok()?;
            Some(buf)
        })();
        if answer.is_none() {
            *SOCKET.lock().unwrap() = None;
        }
        answer
    }

    fn json(req: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(&request(req)?).ok()
    }

    /// The pointer, in layout coordinates.
    pub fn cursor() -> Option<(f64, f64)> {
        cursor_from(&json("j/cursorpos")?)
    }

    pub(super) fn cursor_from(v: &serde_json::Value) -> Option<(f64, f64)> {
        Some((v.get("x")?.as_f64()?, v.get("y")?.as_f64()?))
    }

    /// Where our layer surface `namespace` really is: x, y, width, height.
    pub fn layer_rect(namespace: &str, pid: u32) -> Option<(f64, f64, f64, f64)> {
        layer_rect_from(&json("j/layers")?, namespace, pid)
    }

    pub(super) fn layer_rect_from(v: &serde_json::Value, namespace: &str, pid: u32) -> Option<(f64, f64, f64, f64)> {
        v.as_object()?.values().find_map(|output| {
            output.get("levels")?.as_object()?.values().find_map(|level| {
                level.as_array()?.iter().find_map(|l| {
                    let ours = l.get("namespace")?.as_str()? == namespace
                        && l.get("pid")?.as_u64()? == pid as u64;
                    if !ours {
                        return None;
                    }
                    let n = |k: &str| l.get(k)?.as_f64();
                    Some((n("x")?, n("y")?, n("w")?, n("h")?))
                })
            })
        })
    }

    /// A window as `j/clients` lists it.
    pub struct Client {
        pub address: String,
        pub pid: u32,
        pub title: String,
        /// The app id the window announced (`com.nousresearch.hermes`), empty when it sent none.
        pub class: String,
    }

    /// Ctrl+V sent to one window, by its address, whether or not it has the focus.
    pub fn send_paste(address: &str) -> bool {
        if !is_address(address) {
            return false;
        }
        let said_ok = |req: String| {
            request(&req).is_some_and(|a| {
                let a = String::from_utf8_lossy(&a);
                let a = a.trim();
                a.is_empty() || a == "ok"
            })
        };
        said_ok(format!("/eval hl.dispatch(hl.dsp.send_shortcut({{ mods = \"CTRL\", key = \"V\", window = \"address:{address}\" }}))"))
            || said_ok(format!("/dispatch sendshortcut CTRL, V, address:{address}"))
    }

    pub fn clients() -> Vec<Client> {
        json("j/clients").map(|v| clients_from(&v)).unwrap_or_default()
    }

    pub(super) fn clients_from(v: &serde_json::Value) -> Vec<Client> {
        v.as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|c| {
                        if c.get("mapped").and_then(|m| m.as_bool()) == Some(false) {
                            return None;
                        }
                        Some(Client {
                            address: c.get("address")?.as_str()?.to_string(),
                            pid: c.get("pid")?.as_u64()? as u32,
                            title: c.get("title").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
                            class: c.get("class").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// An address as Hyprland writes it, and nothing else: it goes into a
    /// request the compositor evaluates.
    pub(super) fn is_address(s: &str) -> bool {
        s.strip_prefix("0x").is_some_and(|h| !h.is_empty() && h.len() <= 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    /// Brings a window forward, on its workspace. Hyprland 0.57 made its
    /// dispatchers Lua (`hl.dsp.focus`); before, it was `focuswindow`.
    pub fn focus(address: &str) -> bool {
        if !is_address(address) {
            return false;
        }
        let said_ok = |req: String| {
            request(&req).is_some_and(|a| {
                let a = String::from_utf8_lossy(&a);
                let a = a.trim();
                a.is_empty() || a == "ok"
            })
        };
        said_ok(format!("/eval hl.dispatch(hl.dsp.focus({{ window = \"address:{address}\" }}))"))
            || said_ok(format!("/dispatch focuswindow address:{address}"))
    }
}

/// Whether Mochi's eyes can follow the pointer across the whole desktop.
pub fn global_look() -> bool {
    hypr::available()
}

/// Namespace of the island's layer surface (`hyprctl layers`, layer rules).
const ISLAND_NAMESPACE: &str = "coucou";

/// While the pointer moves, how often it is read (ms): the island's own frame
/// rate, so the eyes glide instead of stepping.
const LOOK_PERIOD_MS: u64 = 16;
/// Once it has been still for a second: often enough that the first frame of a
/// new movement is not felt, rare enough to cost nothing.
const LOOK_IDLE_PERIOD_MS: u64 = 100;
/// With no island on screen, or no compositor answering.
const LOOK_PARKED_PERIOD_MS: u64 = 1000;

/// What the page is told: the pointer measured from the middle of the island
/// window's top edge, in logical pixels. That point is where the layer surface
/// is anchored, so it does not move when the window grows from the closed
/// island to the full panel — an origin at the window's corner would jump by
/// hundreds of pixels on every resize, before anyone could measure it again.
#[derive(serde::Serialize, Clone, Copy)]
struct Look {
    x: f64,
    y: f64,
}

fn look_from(cursor: (f64, f64), layer: (f64, f64, f64, f64)) -> Look {
    Look { x: cursor.0 - (layer.0 + layer.2 / 2.0), y: cursor.1 - layer.1 }
}

/// Hyprland only: feeds the island the pointer wherever it is, as `look`
/// events, so Mochi's eyes follow it over the whole desktop as they do on the
/// Mac. Only the eyes: hover, clicks and click-through stay with the page's
/// own mouse events and the input region, which the compositor gets exactly
/// right. A pointer at rest sends nothing, and the page draws nothing.
pub fn spawn_look_feed(app: AppHandle) {
    if !hypr::available() {
        return;
    }
    crate::log::line("eyes follow the pointer across the desktop (Hyprland)");
    std::thread::spawn(move || {
        use tauri::Emitter;
        let pid = std::process::id();
        let mut layer: Option<(f64, f64, f64, f64)> = None;
        let mut last: Option<(f64, f64)> = None;
        let mut still: u32 = 0;
        let mut since_layer = std::time::Instant::now() - std::time::Duration::from_secs(60);
        loop {
            let period = if layer.is_none() {
                LOOK_PARKED_PERIOD_MS
            } else if still > 60 {
                LOOK_IDLE_PERIOD_MS
            } else {
                LOOK_PERIOD_MS
            };
            std::thread::sleep(std::time::Duration::from_millis(period));

            // The island moves when the display layout changes, and is gone
            // while it is hidden: asked again twice a second, not every tick.
            if since_layer.elapsed() >= std::time::Duration::from_millis(500) {
                since_layer = std::time::Instant::now();
                let now = hypr::layer_rect(ISLAND_NAMESPACE, pid);
                let anchor = |l: Option<(f64, f64, f64, f64)>| l.map(|l| (l.0 + l.2 / 2.0, l.1));
                if anchor(now) != anchor(layer) {
                    // Same pointer, another origin: the page must hear again.
                    last = None;
                }
                layer = now;
            }
            let Some(rect) = layer else { continue };
            let Some(cursor) = hypr::cursor() else { continue };
            if last.is_some_and(|l| (l.0 - cursor.0).abs() < 0.5 && (l.1 - cursor.1).abs() < 0.5) {
                still = still.saturating_add(1);
                continue;
            }
            still = 0;
            last = Some(cursor);
            let _ = app.emit_to(crate::island::WINDOW_LABEL, "look", look_from(cursor, rect));
        }
    });
}

pub fn left_button_down() -> bool {
    false
}

// ── Island window ─────────────────────────────────────────────────────────────

/// The few gtk-layer-shell calls we need, straight from the C library.
mod layer {
    use gtk::ffi::GtkWindow;
    use std::os::raw::{c_char, c_int};

    pub const LAYER_TOP: c_int = 2;
    pub const LAYER_OVERLAY: c_int = 3;
    pub const EDGE_LEFT: c_int = 0;
    pub const EDGE_RIGHT: c_int = 1;
    pub const EDGE_TOP: c_int = 2;
    pub const EDGE_BOTTOM: c_int = 3;
    pub const KEYBOARD_NONE: c_int = 0;
    pub const KEYBOARD_ON_DEMAND: c_int = 2;

    #[link(name = "gtk-layer-shell")]
    extern "C" {
        pub fn gtk_layer_is_supported() -> c_int;
        pub fn gtk_layer_init_for_window(window: *mut GtkWindow);
        pub fn gtk_layer_set_namespace(window: *mut GtkWindow, name_space: *const c_char);
        pub fn gtk_layer_set_layer(window: *mut GtkWindow, layer: c_int);
        pub fn gtk_layer_set_anchor(window: *mut GtkWindow, edge: c_int, anchor: c_int);
        pub fn gtk_layer_set_margin(window: *mut GtkWindow, edge: c_int, margin: c_int);
        pub fn gtk_layer_set_monitor(window: *mut GtkWindow, monitor: *mut gtk::gdk::ffi::GdkMonitor);
        pub fn gtk_layer_set_exclusive_zone(window: *mut GtkWindow, zone: c_int);
        pub fn gtk_layer_set_keyboard_mode(window: *mut GtkWindow, mode: c_int);
    }
}

/// COUCOU_LAYER_SHELL=0 is the way out on a compositor where it misbehaves.
fn layer_shell_wanted() -> bool {
    std::env::var("COUCOU_LAYER_SHELL").map(|v| v != "0").unwrap_or(true)
}

/// True once the island window is a layer-shell surface.
static LAYER_SURFACE: AtomicBool = AtomicBool::new(false);

/// The input region last asked for, re-applied whenever the window is mapped:
/// GTK resets it to the whole window on map. Until the page reports the island
/// shape it is empty, so nothing takes the mouse.
type Region = Option<(f64, f64, f64, f64)>;
static INPUT_REGION: Mutex<Region> = Mutex::new(Some((0.0, 0.0, 0.0, 0.0)));

fn gtk_window_ptr(win: &gtk::ApplicationWindow) -> *mut gtk::ffi::GtkWindow {
    let w: &gtk::Window = win.upcast_ref();
    w.to_glib_none().0
}

/// WebKitGTK has no competing drop target to remove.
pub fn unblock_webview_drops(_app: &AppHandle) {}

/// Turns the island into an overlay surface on the top edge that never takes
/// the keyboard. Must run before the window is first shown: a layer surface
/// cannot be made out of a window the compositor already knows.
///
/// Without layer-shell (GNOME, X11, or COUCOU_LAYER_SHELL=0) the window stays
/// an ordinary always-on-top window that refuses focus; where it lands is then
/// up to the window manager.
pub fn make_non_activating(win: &WebviewWindow) {
    let Ok(gw) = win.gtk_window() else { return };
    // The pointer watch reports the pointer leaving on every kind of window:
    // a regular one (GNOME, X11) misses `mouseout` just as a layer surface does.
    ISLAND_GTK.with(|cell| *cell.borrow_mut() = Some(gw.clone()));
    watch_pointer_leave(win);
    let wanted = layer_shell_wanted();
    let supported = unsafe { layer::gtk_layer_is_supported() } != 0;
    if !wanted || !supported || gw.is_realized() {
        let why = if !wanted {
            "COUCOU_LAYER_SHELL=0"
        } else if supported {
            "window already shown"
        } else {
            "compositor has no layer-shell"
        };
        crate::log::line(format!("island is a regular window ({why})"));
        gw.set_accept_focus(false);
        if !gw.is_realized() {
            // On X11 a Dock is kept above everything and is the only kind of
            // window, besides the desktop, that "show desktop" leaves alone.
            // COUCOU_DOCK=0 falls back to a utility window.
            let dock = std::env::var("COUCOU_DOCK").map(|v| v != "0").unwrap_or(true);
            gw.set_type_hint(if dock {
                gtk::gdk::WindowTypeHint::Dock
            } else {
                gtk::gdk::WindowTypeHint::Utility
            });
        }
        gw.set_keep_above(true);
        return;
    }
    // tao gives undecorated Wayland windows an empty titlebar to force
    // client-side decorations. A layer surface has none, and a client-decorated
    // GtkWindow recomputes its own input region (shadow margins included) on
    // every map, over ours.
    gw.set_titlebar(None::<&gtk::Widget>);
    let ptr = gtk_window_ptr(&gw);
    unsafe {
        layer::gtk_layer_init_for_window(ptr);
        layer::gtk_layer_set_namespace(ptr, c"coucou".as_ptr());
        layer::gtk_layer_set_layer(ptr, layer::LAYER_OVERLAY);
        // Top edge only: the compositor centres the surface horizontally.
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_TOP, 1);
        // -1: sit right against the screen edge, over any top panel, the way
        // the Mac island sits in the notch.
        layer::gtk_layer_set_exclusive_zone(ptr, -1);
        layer::gtk_layer_set_keyboard_mode(ptr, layer::KEYBOARD_NONE);
    }
    // WebKitGTK in a freshly mapped layer surface never paints its first frame
    // (seen on COSMIC, and reproduced with a bare GTK window + WebKitGTK, no
    // Tauri involved): the surface stays empty. Unmapping and mapping it once,
    // right after the first map, gets it drawing for good.
    let remapped = std::cell::Cell::new(false);
    gw.connect_map_event(move |w, _| {
        apply_input_region(w, *INPUT_REGION.lock().unwrap());
        if !remapped.replace(true) {
            let w = w.clone();
            gtk::glib::idle_add_local_once(move || {
                w.hide();
                w.show_all();
                apply_input_region(&w, *INPUT_REGION.lock().unwrap());
            });
        }
        gtk::glib::Propagation::Proceed
    });
    LAYER_SURFACE.store(true, Ordering::Relaxed);
    crate::log::line("island is a layer-shell overlay");
}

thread_local! {
    /// The island's GTK window, for the pointer watch (GTK main thread only).
    static ISLAND_GTK: std::cell::RefCell<Option<gtk::ApplicationWindow>> =
        const { std::cell::RefCell::new(None) };
}

/// Reports the pointer leaving the island, which the page cannot see by itself.
///
/// On a layer surface WebKitGTK does not send `mouseout` when the pointer leaves
/// for good, and GTK's leave-notify fires spuriously while the pointer is still
/// over the island (each followed by a re-enter), so neither tells "really
/// gone". GDK's pointer focus does: it follows the compositor's wl_pointer
/// enter/leave. It is read every 100 ms while the island is shown; both edges go
/// to the page as `pointer-inside`, and leaving also emits the far-away cursor
/// the page uses. While the island is hidden the timer is removed altogether
/// (set_pointer_watch), so a hidden island costs nothing.
static POINTER_WIN: std::sync::OnceLock<WebviewWindow> = std::sync::OnceLock::new();
static WATCH_WANTED: AtomicBool = AtomicBool::new(true);
static WATCH_RUNNING: AtomicBool = AtomicBool::new(false);

fn watch_pointer_leave(win: &WebviewWindow) {
    let _ = POINTER_WIN.set(win.clone());
    start_pointer_watch();
}

/// Starts or parks the pointer watch. Called with the island's collapsed state;
/// safe from any thread (the timer itself lives on the GTK main loop).
pub fn set_pointer_watch(active: bool) {
    WATCH_WANTED.store(active, Ordering::Relaxed);
    if active {
        gtk::glib::MainContext::default().invoke(start_pointer_watch);
    }
}

/// Main thread only.
fn start_pointer_watch() {
    if !WATCH_WANTED.load(Ordering::Relaxed) || WATCH_RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    use tauri::Emitter;
    let Some(win) = POINTER_WIN.get().cloned() else {
        WATCH_RUNNING.store(false, Ordering::Relaxed);
        return;
    };
    let inside = std::cell::Cell::new(false);
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        if !WATCH_WANTED.load(Ordering::Relaxed) {
            WATCH_RUNNING.store(false, Ordering::Relaxed);
            return gtk::glib::ControlFlow::Break;
        }
        let now_inside = ISLAND_GTK
            .with(|cell| {
                let gw = cell.borrow().clone()?;
                let ours = gw.window()?;
                let pointer = gtk::gdk::Display::default()?.default_seat()?.pointer()?;
                let (under, _, _) = pointer.window_at_position();
                Some(under?.toplevel() == ours.toplevel())
            })
            .unwrap_or(false);
        if inside.replace(now_inside) != now_inside {
            // The page gates its own (late, sometimes stale) mouse events on
            // this state, so a mousemove queued before the pointer left cannot
            // pull the island back to "inside".
            let _ = win.emit("pointer-inside", now_inside);
            if !now_inside {
                let _ = win.emit("cursor", crate::island::CursorPayload { x: -10_000.0, y: -10_000.0 });
            }
        }
        gtk::glib::ControlFlow::Continue
    });
}

/// Puts the layer surface on the display whose logical origin is (`x`, `y`).
///
/// A layer surface ignores `set_position`: without an explicit output the
/// compositor maps it on whichever display has focus at that moment, so on a
/// multi-monitor Hyprland or Sway desktop the island wandered from one screen
/// to the other every time it was remapped. A no-op for a regular window, which
/// `set_position` already places.
pub fn pin_to_monitor(win: &WebviewWindow, x: i32, y: i32) {
    if !LAYER_SURFACE.load(Ordering::Relaxed) {
        return;
    }
    let Ok(gw) = win.gtk_window() else { return };
    let display = gw.display();
    let monitor = (0..display.n_monitors())
        .filter_map(|i| display.monitor(i))
        .find(|m| {
            let g = m.geometry();
            g.x() == x && g.y() == y
        });
    let Some(monitor) = monitor else { return };
    let mon_ptr: *mut gtk::gdk::ffi::GdkMonitor = monitor.to_glib_none().0;
    unsafe { layer::gtk_layer_set_monitor(gtk_window_ptr(&gw), mon_ptr) };
}

/// Gives the island's layer surface its size, in logical pixels.
///
/// `set_size` ends in `gtk_window_resize`, which a layer surface ignores once
/// it is mapped (gtk-layer-shell 0.8 and later size the surface from the
/// window's own size request): the island kept the full panel's 720×320 after
/// folding, with the closed island's input region in its top-left corner
/// instead of under the island drawn in its middle. The size request is what
/// the compositor is asked for, to grow and to shrink. A no-op for a regular
/// window, which `set_size` already sizes.
pub fn size_layer(win: &WebviewWindow, width: f64, height: f64) {
    if !LAYER_SURFACE.load(Ordering::Relaxed) {
        return;
    }
    let Ok(gw) = win.gtk_window() else { return };
    gw.set_size_request(width.round().max(1.0) as i32, height.round().max(1.0) as i32);
}

/// Temporarily allow keyboard focus so a text field inside the island can be
/// typed in.
pub fn set_activating(win: &WebviewWindow, activating: bool) {
    let Ok(gw) = win.gtk_window() else { return };
    // The island is created `focusable: false` (tauri.linux.conf.json), so GTK
    // refuses focus until we say otherwise — on a layer surface too.
    gw.set_accept_focus(activating);
    if LAYER_SURFACE.load(Ordering::Relaxed) {
        let mode = if activating { layer::KEYBOARD_ON_DEMAND } else { layer::KEYBOARD_NONE };
        unsafe { layer::gtk_layer_set_keyboard_mode(gtk_window_ptr(&gw), mode) };
    }
}

/// Only this rectangle (window-logical pixels) takes the mouse; `None` means
/// the whole window does. Everything outside goes to the window underneath.
pub fn set_input_region(win: &WebviewWindow, rect: Region) {
    *INPUT_REGION.lock().unwrap() = rect;
    let Ok(gw) = win.gtk_window() else { return };
    apply_input_region(&gw, rect);
}

fn apply_input_region(gw: &impl IsA<gtk::Widget>, rect: Region) {
    match rect {
        None => gw.input_shape_combine_region(None),
        Some((x, y, w, h)) => {
            let Some(gdk_window) = gw.window() else { return };
            let region = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
                x.floor() as i32,
                y.floor() as i32,
                w.ceil().max(0.0) as i32,
                h.ceil().max(0.0) as i32,
            ));
            gdk_window.input_shape_combine_region(&region, 0, 0);
        }
    }
}

// ── Frame rate ────────────────────────────────────────────────────────────────

/// Lets a window's page draw at the display's own rate.
///
/// WebKit holds `requestAnimationFrame` near 60 frames a second whatever the
/// display does (its `PreferPageRenderingUpdatesNear60FPS` feature, on by
/// default): 72 on a 144 Hz monitor, 60 on a 120 Hz one. Mochi and the island
/// then move at half the rate of everything around them, which reads as
/// stutter. The page draws nothing while nothing moves, so the display's rate
/// only costs while it shows.
///
/// The feature list came with WebKitGTK 2.42 and the bindings do not know it:
/// the few functions are looked up at run time, and an older WebKitGTK simply
/// keeps its 60.
pub fn follow_display_refresh(win: &WebviewWindow) {
    use gtk::glib::object::ObjectType;
    use std::os::raw::{c_char, c_int, c_void};
    const FEATURE: &[u8] = b"PreferPageRenderingUpdatesNear60FPS";

    unsafe fn sym<T: Copy>(name: &std::ffi::CStr) -> Option<T> {
        let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        // A function pointer and `*mut c_void` are the same size here.
        (!p.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&p))
    }

    let label = win.label().to_string();
    let result = win.with_webview(move |webview| unsafe {
        type P = *mut c_void;
        let (Some(get_settings), Some(all), Some(len), Some(get), Some(id), Some(set), Some(unref)) = (
            sym::<unsafe extern "C" fn(P) -> P>(c"webkit_web_view_get_settings"),
            sym::<unsafe extern "C" fn() -> P>(c"webkit_settings_get_all_features"),
            sym::<unsafe extern "C" fn(P) -> usize>(c"webkit_feature_list_get_length"),
            sym::<unsafe extern "C" fn(P, usize) -> P>(c"webkit_feature_list_get"),
            sym::<unsafe extern "C" fn(P) -> *const c_char>(c"webkit_feature_get_identifier"),
            sym::<unsafe extern "C" fn(P, P, c_int)>(c"webkit_settings_set_feature_enabled"),
            sym::<unsafe extern "C" fn(P)>(c"webkit_feature_list_unref"),
        ) else {
            return; // WebKitGTK before 2.42
        };
        let settings = get_settings(webview.inner().as_ptr() as P);
        let list = all();
        if settings.is_null() || list.is_null() {
            return;
        }
        for i in 0..len(list) {
            let feature = get(list, i);
            let name = id(feature);
            if !name.is_null() && std::ffi::CStr::from_ptr(name).to_bytes() == FEATURE {
                set(settings, feature, 0);
                crate::log::line(format!("{label}: frames follow the display's refresh rate"));
                break;
            }
        }
        unref(list);
    });
    if let Err(err) = result {
        crate::log::line(format!("frame rate: with_webview failed: {err}"));
    }
}

// ── Global shortcuts ──────────────────────────────────────────────────────────

/// Global shortcuts are X11 key grabs. A Wayland session has no such thing: a
/// grab made through XWayland only sees keys typed into other X11 windows, so
/// it would look registered and never fire. On Wayland the shortcuts go to the
/// desktop through the XDG GlobalShortcuts portal instead (portal.rs), and
/// where there is none Settings explains how to bind `coucou --shortcut <id>`
/// in the desktop's own keyboard settings.
pub fn global_shortcuts_blocked() -> Option<&'static str> {
    let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    let wayland = set("WAYLAND_DISPLAY")
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"));
    if wayland {
        Some("wayland")
    } else if !set("DISPLAY") {
        Some("no-display")
    } else {
        None
    }
}

/// On X11, AltGr is a modifier of its own (ISO_Level3_Shift): Ctrl+Alt+key
/// never stands for it, so no combination takes a character away.
pub fn ctrl_alt_types(_vk: u16, _shift: bool) -> Option<String> {
    None
}

// ── Desktop Mochi window ──────────────────────────────────────────────────────
//
// Where the window may go decides everything here:
//   * X11 places any window where it is asked: an ordinary always-on-top
//     window, moved with set_position;
//   * a layer-shell compositor won't move a toplevel, but anchors a layer
//     surface wherever its margins say, on the island's display;
//   * GNOME on Wayland has neither, so the feature is off there.
// In every case the input region is Mochi's body, so clicks anywhere else go
// to the desktop underneath without any cursor polling.

/// Which of the three applies. Must run on the GTK main thread.
pub fn desktop_mode() -> super::DesktopMode {
    use gtk::glib::prelude::ObjectExt;
    let wayland = gtk::gdk::Display::default()
        .map(|d| d.type_().name().contains("Wayland"))
        .unwrap_or(false);
    let layer = layer_shell_wanted() && unsafe { layer::gtk_layer_is_supported() } != 0;
    if layer {
        super::DesktopMode::Layer
    } else if !wayland {
        super::DesktopMode::Window
    } else {
        super::DesktopMode::Off
    }
}

/// The input shape last asked for the desktop Mochi, re-applied on every map.
static MOCHI_SHAPE: Mutex<super::MouseShape> = Mutex::new(super::MouseShape::Empty);

/// Sets the window up for `mode` before it is ever shown. False means it can't
/// be used (a layer surface can't be made from a window already shown).
pub fn prepare_desktop_window(win: &WebviewWindow, mode: super::DesktopMode) -> bool {
    let Ok(gw) = win.gtk_window() else { return false };
    gw.set_accept_focus(false);
    match mode {
        super::DesktopMode::Layer => {
            if gw.is_realized() {
                crate::log::line("desktop Mochi: window already shown, no layer surface");
                return false;
            }
            gw.set_titlebar(None::<&gtk::Widget>);
            let ptr = gtk_window_ptr(&gw);
            unsafe {
                layer::gtk_layer_init_for_window(ptr);
                layer::gtk_layer_set_namespace(ptr, c"coucou-mochi".as_ptr());
                // Above windows, below fullscreen video — like a floating panel.
                layer::gtk_layer_set_layer(ptr, layer::LAYER_TOP);
                layer::gtk_layer_set_anchor(ptr, layer::EDGE_TOP, 1);
                layer::gtk_layer_set_anchor(ptr, layer::EDGE_LEFT, 1);
                // -1: margins count from the display's corner, panels or not,
                // the same origin the island uses.
                layer::gtk_layer_set_exclusive_zone(ptr, -1);
                layer::gtk_layer_set_keyboard_mode(ptr, layer::KEYBOARD_NONE);
            }
            // Same first-frame problem as the island (see make_non_activating).
            let remapped = std::cell::Cell::new(false);
            gw.connect_map_event(move |w, _| {
                apply_mouse_shape(w, *MOCHI_SHAPE.lock().unwrap());
                if !remapped.replace(true) {
                    let w = w.clone();
                    gtk::glib::idle_add_local_once(move || {
                        w.hide();
                        w.show_all();
                        apply_mouse_shape(&w, *MOCHI_SHAPE.lock().unwrap());
                    });
                }
                gtk::glib::Propagation::Proceed
            });
            true
        }
        super::DesktopMode::Window => {
            gw.connect_map_event(|w, _| {
                apply_mouse_shape(w, *MOCHI_SHAPE.lock().unwrap());
                gtk::glib::Propagation::Proceed
            });
            true
        }
        _ => false,
    }
}

/// Which part of the desktop Mochi takes the mouse. Main thread.
pub fn set_desktop_shape(win: &WebviewWindow, shape: super::MouseShape) {
    *MOCHI_SHAPE.lock().unwrap() = shape;
    let Ok(gw) = win.gtk_window() else { return };
    apply_mouse_shape(&gw, shape);
}

fn apply_mouse_shape(gw: &impl IsA<gtk::Widget>, shape: super::MouseShape) {
    use gtk::cairo::{RectangleInt, Region};
    if shape == super::MouseShape::Whole {
        gw.input_shape_combine_region(None);
        return;
    }
    let Some(gdk_window) = gw.window() else { return };
    match shape {
        super::MouseShape::Whole => {}
        super::MouseShape::Empty => {
            let region = Region::create_rectangle(&RectangleInt::new(0, 0, 0, 0));
            gdk_window.input_shape_combine_region(&region, 0, 0);
        }
        super::MouseShape::Disc { cx, cy, r } => {
            // A region is made of rectangles: stack 2 px rows into a disc.
            let region = Region::create_rectangle(&RectangleInt::new(0, 0, 0, 0));
            let mut y = (cy - r).floor();
            while y < cy + r {
                let mid = y + 1.0 - cy;
                let half = (r * r - mid * mid).max(0.0).sqrt();
                let row = RectangleInt::new(
                    (cx - half).floor() as i32,
                    y as i32,
                    (2.0 * half).ceil() as i32,
                    2,
                );
                let _ = region.union_rectangle(&row);
                y += 2.0;
            }
            gdk_window.input_shape_combine_region(&region, 0, 0);
        }
    }
}

/// Layer surface only: puts the top-left corner at (x, y), logical pixels from
/// the display's corner. Main thread.
pub fn set_layer_margins(win: &WebviewWindow, x: f64, y: f64) {
    let Ok(gw) = win.gtk_window() else { return };
    let ptr = gtk_window_ptr(&gw);
    unsafe {
        layer::gtk_layer_set_margin(ptr, layer::EDGE_LEFT, x.round() as i32);
        layer::gtk_layer_set_margin(ptr, layer::EDGE_TOP, y.round() as i32);
    }
}

/// Layer surface only: `on` stretches it over the whole display — how a drag
/// gets exact pointer positions on Wayland, where a surface that moves under
/// the pointer can't tell where it is — and `off` folds it back to Mochi's
/// size in the corner. Main thread.
pub fn set_layer_overlay(win: &WebviewWindow, on: bool) {
    let Ok(gw) = win.gtk_window() else { return };
    let ptr = gtk_window_ptr(&gw);
    unsafe {
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_RIGHT, on as i32);
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_BOTTOM, on as i32);
        if on {
            layer::gtk_layer_set_margin(ptr, layer::EDGE_LEFT, 0);
            layer::gtk_layer_set_margin(ptr, layer::EDGE_TOP, 0);
        }
    }
}

/// Layer surface only: puts the desktop Mochi on the island's display and
/// returns that display's logical size. Main thread.
pub fn layer_display(island: &WebviewWindow, mochi: &WebviewWindow) -> Option<(f64, f64)> {
    let island_gw = island.gtk_window().ok()?;
    let display = gtk::gdk::Display::default()?;
    let monitor = island_gw
        .window()
        .and_then(|w| display.monitor_at_window(&w))
        .or_else(|| display.primary_monitor())
        .or_else(|| display.monitor(0))?;
    if let Ok(gw) = mochi.gtk_window() {
        unsafe { layer::gtk_layer_set_monitor(gtk_window_ptr(&gw), monitor.to_glib_none().0) };
    }
    let g = monitor.geometry();
    Some((g.width() as f64, g.height() as f64))
}

/// Click-through on or off (Windows needs more; see platform/windows.rs).
pub fn set_click_through(win: &WebviewWindow, ignore: bool) {
    let _ = win.set_ignore_cursor_events(ignore);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyprland_answers_are_read() {
        let v: serde_json::Value = serde_json::from_str(r#"{"x": 798, "y": 417}"#).unwrap();
        assert_eq!(hypr::cursor_from(&v), Some((798.0, 417.0)));

        let layers: serde_json::Value = serde_json::from_str(
            r#"{"HDMI-A-1": {"levels": {"0": [], "2": [
                {"address": "0x1", "x": 0, "y": 0, "w": 1920, "h": 51, "namespace": "bar", "pid": 7}],
              "3": [
                {"address": "0x2", "x": 2840, "y": 0, "w": 80, "h": 24, "namespace": "coucou", "pid": 99},
                {"address": "0x3", "x": 920, "y": 0, "w": 80, "h": 24, "namespace": "coucou", "pid": 42}]}}}"#,
        )
        .unwrap();
        // Ours, not another Coucou's (a test build next to the installed one).
        assert_eq!(hypr::layer_rect_from(&layers, "coucou", 42), Some((920.0, 0.0, 80.0, 24.0)));
        assert_eq!(hypr::layer_rect_from(&layers, "coucou-pill", 42), None);

        let clients: serde_json::Value = serde_json::from_str(
            r#"[{"address": "0x55aa", "mapped": true, "pid": 11622, "title": "nvim", "class": "kitty"},
                {"address": "0x55bb", "mapped": false, "pid": 5, "title": "gone", "class": "kitty"},
                {"address": "0x55cc", "mapped": true, "pid": 6, "title": "no class here"}]"#,
        )
        .unwrap();
        let list = hypr::clients_from(&clients);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].address.as_str(), list[0].pid, list[0].title.as_str()), ("0x55aa", 11622, "nvim"));
        assert_eq!(list[0].class, "kitty");
        assert_eq!(list[1].class, "", "a window that sent no app id has an empty class");
    }

    #[test]
    fn the_new_session_link_is_one_the_app_reads_as_its_first_page() {
        // "hermes://open/" alone is refused by the app (no path); "%3F" is "?", which
        // it reads as the route "/" with an empty query: its new-session page.
        assert_eq!(HERMES_NEW_SESSION, "hermes://open/%3F");
        // And it is not something a session id could ever produce.
        assert_eq!(hermes_link("?"), None);
        assert_eq!(hermes_link("%3F"), None);
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn client(address: &str, title: &str, class: &str) -> hypr::Client {
        hypr::Client { address: address.into(), pid: 1, title: title.into(), class: class.into() }
    }

    #[test]
    fn a_session_id_makes_a_link_and_nothing_else_does() {
        assert_eq!(
            hermes_link("local-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").as_deref(),
            Some("hermes://open/local-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(hermes_link("a_B-9").as_deref(), Some("hermes://open/a_B-9"));
        assert_eq!(hermes_link(&"x".repeat(128)).map(|l| l.len()), Some("hermes://open/".len() + 128));
        assert_eq!(hermes_link(""), None);
        assert_eq!(hermes_link(&"x".repeat(129)), None);
        for bad in ["a/b", "a:b", "..", "a..b", "a b", "a%2Fb", "a?x=1", "a#b", "é", "a\n"] {
            assert_eq!(hermes_link(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_the_main_process_of_the_hermes_app_is_started_again_with_its_flags() {
        let main = args(&["--disable-setuid-sandbox", "--ozone-platform=wayland"]);
        assert!(is_hermes_main(&main));
        assert_eq!(hermes_main_flags(&main), Some(main.clone()));

        let helper = args(&["--type=zygote", "--no-zygote-sandbox"]);
        assert!(!is_hermes_main(&helper));
        assert_eq!(hermes_main_flags(&helper), None);

        // A bare start has no flags; what is not a flag (a link, a path) is never repeated.
        assert_eq!(hermes_main_flags(&[]), Some(Vec::new()));
        assert_eq!(hermes_main_flags(&args(&["--a=1", "hermes://open/x", "file", "--b"])), Some(args(&["--a=1", "--b"])));
        // The flags of a window's own process, whatever it is, never repeat a --type.
        assert_eq!(hermes_flags(&args(&["--type=gpu-process", "--x"])), args(&["--x"]));
    }

    #[test]
    fn the_hermes_window_is_the_apps_own_never_its_floating_bar() {
        let list = [
            client("0x1", "Hermes", "kitty"),
            client("0x2", "Hermes HUD", "com.nousresearch.hermes"),
            client("0x3", "Hermes - project", "com.nousresearch.hermes"),
            client("0x4", "Hermes", "com.nousresearch.hermes"),
        ];
        // Titled exactly "Hermes" wins over an earlier window of the app.
        assert_eq!(pick_hermes_window(&list).map(|c| c.address.as_str()), Some("0x4"));
        // Without one, the first that is not the bar.
        assert_eq!(pick_hermes_window(&list[1..3]).map(|c| c.address.as_str()), Some("0x3"));
        // The bar alone, another program's window of the same title, or nothing: none.
        assert!(pick_hermes_window(&list[1..2]).is_none());
        assert!(pick_hermes_window(&list[..1]).is_none());
        assert!(pick_hermes_window(&[]).is_none());
    }

    #[test]
    fn only_an_address_goes_into_a_hyprland_request() {
        assert!(hypr::is_address("0x561baf0899d0"));
        for bad in ["", "0x", "561baf", "0x12\")) os.exit((\"", "0xZZ", "0x11112222333344445"] {
            assert!(!hypr::is_address(bad), "{bad}");
        }
    }

    #[test]
    fn the_look_is_measured_from_the_top_centre_of_the_island() {
        // Closed (80 wide) or open (720 wide), the same pointer reads the same.
        let closed = look_from((1000.0, 300.0), (920.0, 0.0, 80.0, 24.0));
        let open = look_from((1000.0, 300.0), (600.0, 0.0, 720.0, 320.0));
        assert_eq!((closed.x, closed.y), (40.0, 300.0));
        assert_eq!((open.x, open.y), (40.0, 300.0));
    }

    #[test]
    fn only_a_private_directory_of_ours_can_hold_the_relay_socket() {
        let base = std::env::temp_dir().join(format!("coucou-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("runtime");
        std::fs::create_dir_all(&dir).unwrap();
        let set = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();

        set(0o700);
        assert!(is_private_dir(&dir));

        // Readable or reachable by group or others: no.
        for open in [0o750, 0o705, 0o755, 0o777, 0o1777] {
            set(open);
            assert!(!is_private_dir(&dir), "{open:o} must be refused");
        }

        // A symlink to a private directory: no, the link itself is what we got.
        set(0o700);
        let link = base.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(!is_private_dir(&link));

        // Missing: no.
        assert!(!is_private_dir(&base.join("missing")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn x11_is_only_preferred_on_gnome_wayland_unless_opted_out() {
        assert!(should_prefer_x11("wayland", "ubuntu:GNOME", "", ":0"));
        assert!(!should_prefer_x11("x11", "ubuntu:GNOME", "", ":0"));
        assert!(!should_prefer_x11("wayland", "KDE", "", ":0"));
        assert!(!should_prefer_x11("wayland", "GNOME", "0", ":0"));
        // No XWayland: keep the Wayland window rather than no display at all.
        assert!(!should_prefer_x11("wayland", "GNOME", "", ""));
    }

    #[test]
    fn text_scaling_is_undone_for_the_island() {
        assert_eq!(dpi_scale_for("1.25\n").as_deref(), Some("0.8"));
        assert_eq!(dpi_scale_for("1.5").as_deref(), Some("0.6667"));
        assert_eq!(dpi_scale_for("1.0").as_deref(), None);
        assert_eq!(dpi_scale_for("").as_deref(), None);
        assert_eq!(dpi_scale_for("nonsense").as_deref(), None);
        assert_eq!(dpi_scale_for("40").as_deref(), None);
    }

    #[test]
    fn private_dirs_are_closed_to_everyone_else() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("coucou-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pictures_folder_comes_from_user_dirs() {
        let home = Path::new("/home/me");
        let text = "# written by xdg-user-dirs-update\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Images\"\n";
        assert_eq!(xdg_user_dir(text, "XDG_PICTURES_DIR", home), Some(PathBuf::from("/home/me/Images")));
        let absolute = "XDG_PICTURES_DIR=\"/data/pics\"";
        assert_eq!(xdg_user_dir(absolute, "XDG_PICTURES_DIR", home), Some(PathBuf::from("/data/pics")));
        // "$HOME/" means the folder is disabled; relative paths are not paths.
        assert_eq!(xdg_user_dir("XDG_PICTURES_DIR=\"$HOME/\"", "XDG_PICTURES_DIR", home), None);
        assert_eq!(xdg_user_dir("XDG_PICTURES_DIR=\"pics\"", "XDG_PICTURES_DIR", home), None);
        assert_eq!(xdg_user_dir("", "XDG_PICTURES_DIR", home), None);
    }

    #[test]
    fn children_get_the_users_own_gdk_and_gstreamer_settings_back() {
        use std::ffi::{OsStr, OsString};
        let current = |k: &str| -> Option<OsString> {
            match k {
                "GDK_BACKEND" => Some("x11".into()),
                "GDK_DPI_SCALE" => Some("0.8".into()),
                "GST_REGISTRY" => Some("/home/u/.cache/coucou/gstreamer-registry.bin".into()),
                "GST_PLUGIN_SYSTEM_PATH_1_0" => Some("/tmp/.mount_CoucouX/usr/lib/gstreamer-1.0".into()),
                "GST_PLUGIN_SYSTEM_PATH" => Some("/usr/lib/gstreamer-1.0".into()),
                _ => None,
            }
        };
        // Coucou forced x11 over the user's wayland, and set the other two itself.
        let inherited = [("GDK_BACKEND", Some(OsString::from("wayland"))), ("GDK_DPI_SCALE", None), ("GST_REGISTRY", None)];
        let fixes = child_env(&inherited, current, Some(OsStr::new("/tmp/.mount_CoucouX")));
        assert_eq!(fixes, vec![
            ("GDK_BACKEND".to_string(), Some(OsString::from("wayland"))),
            ("GDK_DPI_SCALE".to_string(), None),
            ("GST_REGISTRY".to_string(), None),
            ("GST_PLUGIN_SYSTEM_PATH_1_0".to_string(), None),
        ]);
        // Values the user set and Coucou kept (an explicit GDK_DPI_SCALE) stay.
        let kept = [("GDK_BACKEND", Some(OsString::from("x11"))), ("GDK_DPI_SCALE", Some(OsString::from("0.8")))];
        assert!(child_env(&kept, current, None).is_empty());
    }
}

// ── Flow dictation's pill ─────────────────────────────────────────────────────
//
// The pill rests at the bottom (or on the left or right edge) of the screen.
// On X11 it is an ordinary always-on-top window placed with set_position; on a
// layer-shell compositor a layer surface anchored to that edge. Either way the
// input region is the pill and its bubble, so clicks anywhere else go through.

/// The pill's input rectangles, re-applied on every map.
static PILL_SHAPE: Mutex<Vec<(f64, f64, f64, f64)>> = Mutex::new(Vec::new());

/// Sets the pill's window up before it is ever shown. Main thread.
pub fn prepare_pill_window(win: &WebviewWindow, mode: super::DesktopMode) -> bool {
    let Ok(gw) = win.gtk_window() else { return false };
    gw.set_accept_focus(false);
    let reapply = |w: &gtk::ApplicationWindow| apply_rects(w, &PILL_SHAPE.lock().unwrap());
    match mode {
        super::DesktopMode::Layer => {
            if gw.is_realized() {
                return false;
            }
            gw.set_titlebar(None::<&gtk::Widget>);
            let ptr = gtk_window_ptr(&gw);
            unsafe {
                layer::gtk_layer_init_for_window(ptr);
                layer::gtk_layer_set_namespace(ptr, c"coucou-pill".as_ptr());
                layer::gtk_layer_set_layer(ptr, layer::LAYER_OVERLAY);
                layer::gtk_layer_set_anchor(ptr, layer::EDGE_BOTTOM, 1);
                layer::gtk_layer_set_exclusive_zone(ptr, 0);
                layer::gtk_layer_set_keyboard_mode(ptr, layer::KEYBOARD_NONE);
            }
            let remapped = std::cell::Cell::new(false);
            gw.connect_map_event(move |w, _| {
                reapply(w);
                if !remapped.replace(true) {
                    let w = w.clone();
                    gtk::glib::idle_add_local_once(move || {
                        w.hide();
                        w.show_all();
                        apply_rects(&w, &PILL_SHAPE.lock().unwrap());
                    });
                }
                gtk::glib::Propagation::Proceed
            });
            true
        }
        super::DesktopMode::Window => {
            if !gw.is_realized() {
                gw.set_type_hint(gtk::gdk::WindowTypeHint::Dock);
            }
            gw.set_keep_above(true);
            gw.connect_map_event(move |w, _| {
                reapply(w);
                gtk::glib::Propagation::Proceed
            });
            true
        }
        _ => false,
    }
}

/// Layer surface only: anchors the pill to its edge, centred along it. Main thread.
pub fn set_pill_edge(win: &WebviewWindow, edge: &str) {
    let Ok(gw) = win.gtk_window() else { return };
    let ptr = gtk_window_ptr(&gw);
    let bottom = edge == "bottom" || edge == "bottom-left" || edge == "bottom-right";
    let left = edge == "left" || edge == "bottom-left";
    let right = edge == "right" || edge == "bottom-right";
    unsafe {
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_BOTTOM, bottom as i32);
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_LEFT, left as i32);
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_RIGHT, right as i32);
        layer::gtk_layer_set_anchor(ptr, layer::EDGE_TOP, 0);
    }
}

/// The parts of the pill's window that take the mouse. Main thread.
pub fn set_pill_input(win: &WebviewWindow, rects: Vec<(f64, f64, f64, f64)>) {
    *PILL_SHAPE.lock().unwrap() = rects.clone();
    let Ok(gw) = win.gtk_window() else { return };
    apply_rects(&gw, &rects);
}

fn apply_rects(gw: &impl IsA<gtk::Widget>, rects: &[(f64, f64, f64, f64)]) {
    use gtk::cairo::{RectangleInt, Region};
    let Some(gdk_window) = gw.window() else { return };
    let region = Region::create_rectangle(&RectangleInt::new(0, 0, 0, 0));
    for &(x, y, w, h) in rects {
        let _ = region.union_rectangle(&RectangleInt::new(
            x.floor() as i32,
            y.floor() as i32,
            w.ceil().max(0.0) as i32,
            h.ceil().max(0.0) as i32,
        ));
    }
    gdk_window.input_shape_combine_region(&region, 0, 0);
}

#[cfg(test)]
mod claude_launch_tests {
    use super::open_claude_with;
    use std::cell::RefCell;

    #[test]
    fn tries_launchers_in_order_and_stops_after_success() {
        for (desktop, binary, protocol, expected, calls) in [
            (true, true, true, true, vec!["desktop"]),
            (false, true, true, true, vec!["desktop", "binary"]),
            (false, false, true, true, vec!["desktop", "binary", "protocol"]),
            (false, false, false, false, vec!["desktop", "binary", "protocol"]),
        ] {
            let seen = RefCell::new(Vec::new());
            let result = open_claude_with(
                || {
                    seen.borrow_mut().push("desktop");
                    desktop
                },
                || {
                    seen.borrow_mut().push("binary");
                    binary
                },
                || {
                    seen.borrow_mut().push("protocol");
                    protocol
                },
            );
            assert_eq!(result, expected);
            assert_eq!(seen.into_inner(), calls);
        }
    }
}
