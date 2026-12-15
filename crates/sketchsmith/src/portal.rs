//! SketchSmith — the desktop portal | v1.1.0 | Tuesday 15 December 2026
//!
//! Open and Save dialogs through the XDG desktop portal
//! (`org.freedesktop.portal.FileChooser`), called directly over D-Bus, so
//! the reply's `current_filter` (the list entry the user left chosen) is
//! read: the file-dialog crates drop it.
//!
//! The dialog belongs to the portal's process, so SketchSmith learns the
//! choice only when the dialog closes.
//!
//! **Open With** ([`open_with`]): another suite
//! application's file is handed to the portal's
//! `org.freedesktop.portal.OpenURI.OpenFile` with `ask` set, so the desktop
//! shows its Open With chooser. The file goes as an open file descriptor,
//! as the portal takes it; no host-spawn permission is needed, which
//! Flathub refuses. `ask` came in version 3 of the interface.
//!
//! Each call blocks until the portal answers; `files.rs` runs it on a
//! worker thread. With no portal on the desktop, the call fails with
//! [`Failure::NoPortal`].

use std::collections::HashMap;
use std::path::PathBuf;

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// The portal's bus name and object.
const DESKTOP: &str = "org.freedesktop.portal.Desktop";
/// See [`DESKTOP`].
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
/// The file chooser interface.
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
/// The interface that opens files in another application.
const OPEN_URI: &str = "org.freedesktop.portal.OpenURI";
/// The interface of the request a portal call answers on.
const REQUEST: &str = "org.freedesktop.portal.Request";

/// One entry of the dialog's file-type list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// The entry as shown.
    pub label: String,
    /// Glob patterns, such as `*.stl`.
    pub patterns: Vec<String>,
}

impl Filter {
    /// An entry for files ending in any of `extensions`, in either case
    /// (the patterns match case).
    pub fn extensions(label: impl Into<String>, extensions: &[&str]) -> Self {
        Self {
            label: label.into(),
            patterns: extensions
                .iter()
                .flat_map(|e| [format!("*.{e}"), format!("*.{}", e.to_ascii_uppercase())])
                .collect(),
        }
    }

    /// As the portal takes it: a label and `(0, glob)` pairs.
    fn wire(&self) -> (String, Vec<(u32, String)>) {
        (
            self.label.clone(),
            self.patterns.iter().map(|p| (0, p.clone())).collect(),
        )
    }
}

/// What to ask the dialog for.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// The dialog's title.
    pub title: String,
    /// The file-type list, in order.
    pub filters: Vec<Filter>,
    /// The entry chosen when the dialog opens.
    pub current: usize,
    /// The suggested file name (Save only).
    pub name: Option<String>,
    /// The folder the dialog opens in.
    pub folder: Option<PathBuf>,
}

/// A file the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// The file.
    pub path: PathBuf,
    /// The list entry left chosen, if the portal said.
    pub filter: Option<usize>,
}

/// Why the dialog could not be shown.
#[derive(Debug)]
pub enum Failure {
    /// No portal answered on the session bus.
    NoPortal,
    /// Anything else, with the reason.
    Other(String),
}

impl From<zbus::Error> for Failure {
    fn from(e: zbus::Error) -> Self {
        match &e {
            zbus::Error::MethodError(name, _, _)
                if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
            {
                Failure::NoPortal
            }
            zbus::Error::InputOutput(_) | zbus::Error::Address(_) => Failure::NoPortal,
            _ => Failure::Other(e.to_string()),
        }
    }
}

impl From<zbus::zvariant::Error> for Failure {
    fn from(e: zbus::zvariant::Error) -> Self {
        Failure::Other(e.to_string())
    }
}

/// The portal's name for `window`, so the dialog stays over it: `x11:`
/// and the window's id in hex on X11; empty elsewhere (a Wayland window
/// needs an exported handle, not made yet).
pub fn parent_of(window: &Window) -> String {
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(h)) => format!("x11:{:x}", h.window),
        Ok(RawWindowHandle::Xcb(h)) => format!("x11:{:x}", h.window.get()),
        _ => String::new(),
    }
}

/// Shows the Open dialog for one file. `None` if it was cancelled.
pub fn open_file(parent: &str, request: &Request) -> Result<Option<Picked>, Failure> {
    run("OpenFile", parent, request, false)
}

/// Shows the Save dialog. `None` if it was cancelled.
pub fn save_file(parent: &str, request: &Request) -> Result<Option<Picked>, Failure> {
    run("SaveFile", parent, request, true)
}

/// Hands the file at `path` to the desktop's Open With chooser: the
/// portal's `OpenURI.OpenFile` with `ask`, so the user picks the
/// application. Returns once the portal has taken the request; the choice
/// itself is the desktop's.
pub fn open_with(parent: &str, path: &std::path::Path) -> Result<(), Failure> {
    let file = std::fs::File::open(path).map_err(|e| Failure::Other(e.to_string()))?;
    let conn = Connection::session()?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("ask", Value::from(true));
    conn.call_method(
        Some(DESKTOP),
        DESKTOP_PATH,
        Some(OPEN_URI),
        "OpenFile",
        &(parent, zbus::zvariant::Fd::from(&file), options),
    )?;
    Ok(())
}

/// Calls `method` and waits for its answer.
fn run(
    method: &str,
    parent: &str,
    request: &Request,
    save: bool,
) -> Result<Option<Picked>, Failure> {
    let conn = Connection::session()?;
    let token = format!(
        "sketchsmith{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    // The answer comes on a request object whose path is known before the
    // call; listening first means it cannot be missed.
    let sender = conn
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .ok_or_else(|| Failure::Other("no name on the session bus".into()))?;
    let expected = format!("{DESKTOP_PATH}/request/{sender}/{token}");
    let mut answers = listen(&conn, &expected)?;

    let filters: Vec<_> = request.filters.iter().map(Filter::wire).collect();
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("modal", Value::from(true));
    if !filters.is_empty() {
        options.insert("filters", Value::from(filters.clone()));
        if let Some(current) = filters.get(request.current) {
            options.insert("current_filter", Value::from(current.clone()));
        }
    }
    if save && let Some(name) = &request.name {
        options.insert("current_name", Value::from(name.as_str()));
    }
    if let Some(folder) = &request.folder {
        options.insert("current_folder", Value::from(nul_terminated(folder)));
    }
    let reply = conn.call_method(
        Some(DESKTOP),
        DESKTOP_PATH,
        Some(FILE_CHOOSER),
        method,
        &(parent, request.title.as_str(), options),
    )?;
    let handle: OwnedObjectPath = reply.body().deserialize()?;
    // An older portal may answer on another path than the one expected.
    if handle.as_str() != expected {
        answers = listen(&conn, handle.as_str())?;
    }
    let message = answers
        .next()
        .ok_or_else(|| Failure::Other("the file dialog closed without answering".into()))??;
    let (response, results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize()?;
    answer(response, &results, &request.filters)
}

/// The Response signals on the request object at `path`.
fn listen(conn: &Connection, path: &str) -> Result<MessageIterator, Failure> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(REQUEST)?
        .member("Response")?
        .path(path.to_owned())?
        .build();
    Ok(MessageIterator::for_match_rule(rule, conn, None)?)
}

/// The picked file from a Response: `response` 0 is success, 1 cancelled,
/// 2 anything else.
fn answer(
    response: u32,
    results: &HashMap<String, OwnedValue>,
    filters: &[Filter],
) -> Result<Option<Picked>, Failure> {
    if response != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results
        .get("uris")
        .map(|v| Vec::<String>::try_from(v.try_clone()?))
        .transpose()?
        .unwrap_or_default();
    let Some(path) = uris.first().and_then(|u| path_of(u)) else {
        return Ok(None);
    };
    let filter = results
        .get("current_filter")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| <(String, Vec<(u32, String)>)>::try_from(v).ok())
        .and_then(|(label, _)| filters.iter().position(|f| f.label == label));
    Ok(Some(Picked { path, filter }))
}

/// `folder` as the portal takes a path: its bytes and a closing nul.
fn nul_terminated(folder: &std::path::Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut bytes = folder.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// The local path of a `file://` URI, `%xx` escapes decoded.
fn path_of(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let rest = uri.strip_prefix("file://")?;
    // A host may come first: file://host/path.
    let path = &rest[rest.find('/')?..];
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_become_paths() {
        assert_eq!(
            path_of("file:///home/user/part%2001-26-24.glb"),
            Some(PathBuf::from("/home/user/part 01-26-24.glb"))
        );
        assert_eq!(
            path_of("file://localhost/a/%C3%A9.obj"),
            Some(PathBuf::from("/a/é.obj"))
        );
        assert_eq!(path_of("file:///a/100%"), Some(PathBuf::from("/a/100%")));
        assert_eq!(path_of("https://example.com/a.stl"), None);
    }

    #[test]
    fn filters_match_either_case() {
        let f = Filter::extensions("STL (.stl)", &["stl"]);
        assert_eq!(f.patterns, ["*.stl", "*.STL"]);
        assert_eq!(f.wire().1, [(0, "*.stl".into()), (0, "*.STL".into())]);
    }

    #[test]
    fn answers_name_the_file_and_the_entry() {
        let filters = vec![
            Filter::extensions("STL (.stl)", &["stl"]),
            Filter::extensions("GLB (.glb)", &["glb"]),
        ];
        let mut results = HashMap::new();
        results.insert(
            "uris".to_owned(),
            OwnedValue::try_from(Value::from(vec!["file:///t/ox.stl"])).unwrap(),
        );
        results.insert(
            "current_filter".to_owned(),
            OwnedValue::try_from(Value::from(filters[1].wire())).unwrap(),
        );
        let picked = answer(0, &results, &filters).unwrap().unwrap();
        assert_eq!(picked.path, PathBuf::from("/t/ox.stl"));
        assert_eq!(picked.filter, Some(1));
        assert_eq!(answer(1, &results, &filters).unwrap(), None);
        results.remove("current_filter");
        assert_eq!(answer(0, &results, &filters).unwrap().unwrap().filter, None);
    }
}
