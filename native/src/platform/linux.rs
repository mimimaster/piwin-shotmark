//! Linux capture & clipboard: xdg-desktop-portal Screenshot (10s call / 600s pick)
//! with grim+slurp, gnome-screenshot, spectacle, maim, scrot fallback, and
//! wl-copy / xclip clipboard delivery checking child exit status.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::Connection;
use dbus::message::MatchRule;

use super::file_uri::file_uri_to_path;
use super::{collect_capture_file, CaptureAttempt};

const PORTAL_DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENSHOT_INTERFACE: &str = "org.freedesktop.portal.Screenshot";
const REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
const PORTAL_CALL_TIMEOUT: Duration = Duration::from_secs(10);
const PORTAL_PICK_TIMEOUT: Duration = Duration::from_secs(600);

const REGION_TOOLS: &[(&str, &[&str])] = &[
    ("gnome-screenshot", &["-a", "-f"]),
    ("spectacle", &["-b", "-n", "-r", "-o"]),
    ("maim", &["-s"]),
    ("scrot", &["-s"]),
];

pub fn capture_interactive(output: &Path) -> CaptureAttempt {
    match capture_with_portal() {
        Ok(Some(png)) => CaptureAttempt::SystemPickerPng {
            png,
            backend: "xdg_desktop_portal",
        },
        Ok(None) => CaptureAttempt::Cancelled,
        Err(PortalError::Unavailable(reason)) => {
            eprintln!("[shotmark] screenshot portal unavailable ({reason}); trying region tools");
            capture_with_region_tool(output)
        }
        Err(PortalError::Failed(reason)) => CaptureAttempt::Failed(reason),
    }
}

enum PortalError {
    Unavailable(String),
    Failed(String),
}

struct PortalResponse {
    path: String,
    code: u32,
    uri: Option<String>,
}

fn capture_with_portal() -> Result<Option<Vec<u8>>, PortalError> {
    let unavailable = |error: dbus::Error| PortalError::Unavailable(error.to_string());
    let connection = Connection::new_session().map_err(unavailable)?;

    let responses: Arc<Mutex<Vec<PortalResponse>>> = Arc::default();
    let sink = Arc::clone(&responses);
    connection
        .add_match(
            MatchRule::new_signal(REQUEST_INTERFACE, "Response"),
            move |(code, results): (u32, PropMap), _connection, message| {
                let path = message
                    .path()
                    .map(|path| path.to_string())
                    .unwrap_or_default();
                let uri = results
                    .get("uri")
                    .and_then(|value| value.0.as_str())
                    .map(str::to_string);
                if let Ok(mut list) = sink.lock() {
                    list.push(PortalResponse { path, code, uri });
                }
                true
            },
        )
        .map_err(unavailable)?;

    let mut options = PropMap::new();
    options.insert("handle_token".into(), Variant(Box::new(request_token())));
    options.insert("interactive".into(), Variant(Box::new(true)));
    let proxy = connection.with_proxy(PORTAL_DESTINATION, PORTAL_PATH, PORTAL_CALL_TIMEOUT);
    let (handle,): (dbus::Path<'static>,) = proxy
        .method_call(SCREENSHOT_INTERFACE, "Screenshot", ("", options))
        .map_err(unavailable)?;
    let handle = handle.to_string();

    let deadline = Instant::now() + PORTAL_PICK_TIMEOUT;
    loop {
        if let Some(response) = take_response(&responses, &handle) {
            return read_portal_response(response);
        }
        if Instant::now() >= deadline {
            return Err(PortalError::Failed(
                "screenshot portal did not answer".into(),
            ));
        }
        connection
            .process(Duration::from_millis(250))
            .map_err(|error| PortalError::Failed(error.to_string()))?;
    }
}

fn take_response(responses: &Mutex<Vec<PortalResponse>>, handle: &str) -> Option<PortalResponse> {
    let mut list = responses.lock().ok()?;
    let index = list.iter().position(|response| response.path == handle)?;
    Some(list.swap_remove(index))
}

fn read_portal_response(response: PortalResponse) -> Result<Option<Vec<u8>>, PortalError> {
    match response.code {
        0 => {
            let path = response
                .uri
                .as_deref()
                .and_then(file_uri_to_path)
                .ok_or_else(|| PortalError::Failed("portal reply has no file uri".into()))?;
            let bytes = std::fs::read(&path)
                .map_err(|error| PortalError::Failed(format!("{}: {error}", path.display())))?;
            Ok(if bytes.is_empty() { None } else { Some(bytes) })
        }
        1 => Ok(None),
        code => Err(PortalError::Failed(format!(
            "screenshot portal returned {code}"
        ))),
    }
}

fn request_token() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("piwin_{}_{millis}", std::process::id())
}

fn capture_with_region_tool(output: &Path) -> CaptureAttempt {
    if let (Some(slurp), Some(grim)) = (find_program("slurp"), find_program("grim")) {
        let selection = match Command::new(slurp).output() {
            Ok(s) => s,
            Err(e) => return CaptureAttempt::Failed(e.to_string()),
        };
        let geometry = String::from_utf8_lossy(&selection.stdout)
            .trim()
            .to_string();
        if !selection.status.success() || geometry.is_empty() {
            return CaptureAttempt::Cancelled;
        }
        if let Err(e) = Command::new(grim)
            .arg("-g")
            .arg(&geometry)
            .arg(output)
            .status()
        {
            return CaptureAttempt::Failed(e.to_string());
        }
        return match collect_capture_file(output) {
            Ok(Some(png)) => CaptureAttempt::SystemPickerPng {
                png,
                backend: "grim_slurp",
            },
            Ok(None) => CaptureAttempt::Cancelled,
            Err(e) => CaptureAttempt::Failed(e.to_string()),
        };
    }
    for (program, arguments) in REGION_TOOLS {
        if let Some(path) = find_program(program) {
            if let Err(e) = Command::new(path).args(*arguments).arg(output).status() {
                return CaptureAttempt::Failed(e.to_string());
            }
            return match collect_capture_file(output) {
                Ok(Some(png)) => CaptureAttempt::SystemPickerPng {
                    png,
                    backend: program,
                },
                Ok(None) => CaptureAttempt::Cancelled,
                Err(e) => CaptureAttempt::Failed(e.to_string()),
            };
        }
    }
    CaptureAttempt::Unsupported
}

fn find_program(name: &str) -> Option<PathBuf> {
    let search_path = std::env::var_os("PATH")?;
    std::env::split_paths(&search_path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

pub fn write_png_to_child(mut child: Child, program: &str, png: &[u8]) -> Result<(), String> {
    let write_result = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(png).map_err(|error| error.to_string()),
        None => Err(format!("{program} produced no stdin")),
    };
    let wait_result = child.wait().map_err(|error| error.to_string());
    write_result?;
    let status = wait_result?;
    if !status.success() {
        return Err(format!("{program} exited with {status}"));
    }
    Ok(())
}

pub fn copy_png_linux(png: &[u8]) -> Result<(), String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (program, args): (&str, &[&str]) = if wayland {
        ("wl-copy", &["--type", "image/png"])
    } else {
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-i"],
        )
    };
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{program} unavailable: {error}"))?;
    write_png_to_child(child, program, png)
}

#[cfg(test)]
mod tests {
    use super::write_png_to_child;
    use std::process::{Command, Stdio};

    fn spawn_shell(script: &str) -> std::process::Child {
        Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test child")
    }

    #[test]
    fn accepts_successful_clipboard_writer() {
        let child = spawn_shell("cat >/dev/null; exit 0");
        assert!(write_png_to_child(child, "fake-copy", b"png").is_ok());
    }

    #[test]
    fn rejects_nonzero_clipboard_writer() {
        let child = spawn_shell("cat >/dev/null; exit 7");
        let error = write_png_to_child(child, "fake-copy", b"png").unwrap_err();
        assert!(error.contains("fake-copy"));
        assert!(error.contains('7'));
    }
}
