use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gtk4::gdk::{self, ContentProvider};
use gtk4::gio::{Cancellable, InputStream};
use gtk4::glib::{Bytes, Priority};
use gtk4::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config;
use crate::error::AppResult;
use crate::files::{ClipboardMode, ClipboardState};
use crate::log_warn;

const MIME_MATE_COPIED: &str = "x-special/mate-copied-files";
const MIME_GNOME_COPIED: &str = "x-special/gnome-copied-files";
const MIME_URI_LIST: &str = "text/uri-list";
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
const READ_CHUNK_SIZE: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedClipboard {
    mode: ClipboardMode,
    paths: Vec<PathBuf>,
}

type ClipFileStamp = (Option<SystemTime>, u64);

thread_local! {
    /// Remembers the exact GTK `ContentProvider` MintShell last published so
    /// Cut cleanup never wipes unrelated clipboard data or a newer Copy/Cut.
    static LAST_PUBLISHED: RefCell<Option<(ClipboardState, ContentProvider)>> = const { RefCell::new(None) };
    /// Lightweight stat-based cache for `file_clipboard.json` so status updates
    /// never re-read/re-parse JSON on every keypress while still seeing writes
    /// made by other MintShell windows immediately.
    static FILE_CACHE: RefCell<Option<(PathBuf, Option<ClipFileStamp>, Option<ClipboardState>)>> = const { RefCell::new(None) };
}

pub fn file_clipboard_path() -> PathBuf {
    config::config_dir().join("file_clipboard.json")
}

fn file_stamp(path: &Path) -> Option<ClipFileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

pub fn save_clipboard(state: &ClipboardState) -> AppResult<()> {
    let path = file_clipboard_path();
    save_clipboard_to(&path, state)?;
    let stamp = file_stamp(&path);
    FILE_CACHE.with(|c| {
        *c.borrow_mut() = Some((path, stamp, Some(state.clone())));
    });
    Ok(())
}

pub fn save_clipboard_to(path: &Path, state: &ClipboardState) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = PersistedClipboard {
        mode: state.mode,
        paths: state.paths.clone(),
    };
    let json = serde_json::to_string_pretty(&data)?;
    config::write_private_file(path, json.as_bytes())
}

pub fn load_clipboard() -> Option<ClipboardState> {
    let path = file_clipboard_path();
    let stamp = file_stamp(&path);
    let cached = FILE_CACHE.with(|c| {
        let borrow = c.borrow();
        if let Some((ref cp, ref cstamp, ref val)) = *borrow
            && *cp == path
            && *cstamp == stamp
        {
            return Some(val.clone());
        }
        None
    });
    if let Some(hit) = cached {
        return hit;
    }
    let loaded = load_clipboard_from(&path);
    FILE_CACHE.with(|c| {
        *c.borrow_mut() = Some((path, stamp, loaded.clone()));
    });
    loaded
}

pub fn load_clipboard_from(path: &Path) -> Option<ClipboardState> {
    let raw = fs::read_to_string(path).ok()?;
    let data = serde_json::from_str::<PersistedClipboard>(&raw).ok()?;
    if data.paths.is_empty() {
        return None;
    }
    Some(ClipboardState {
        mode: data.mode,
        paths: data.paths,
    })
}

pub fn clear_clipboard() {
    let p = file_clipboard_path();
    if p.exists() {
        let _ = fs::remove_file(&p);
    }
    FILE_CACHE.with(|c| {
        *c.borrow_mut() = Some((p, None, None));
    });
}

/// Encodes a local path as a `file://` URI using RFC 3986 path escaping while
/// preserving raw non-UTF-8 Unix path bytes.
pub fn path_to_file_uri(path: &Path) -> String {
    #[cfg(unix)]
    let raw_bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes()
    };
    #[cfg(not(unix))]
    let raw_bytes = path.to_string_lossy().into_owned().into_bytes();

    let mut out = String::with_capacity(7 + raw_bytes.len());
    out.push_str("file://");
    for &b in raw_bytes {
        let safe = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if safe {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

pub fn format_copied_files(mode: ClipboardMode, paths: &[PathBuf]) -> String {
    let verb = match mode {
        ClipboardMode::Copy => "copy",
        ClipboardMode::Cut => "cut",
    };
    let mut lines = Vec::with_capacity(1 + paths.len());
    lines.push(verb.to_string());
    for p in paths {
        lines.push(path_to_file_uri(p));
    }
    lines.join("\n")
}

pub fn format_uri_list(paths: &[PathBuf]) -> String {
    let mut lines = Vec::with_capacity(paths.len());
    for p in paths {
        lines.push(path_to_file_uri(p));
    }
    let mut joined = lines.join("\r\n");
    if !joined.is_empty() {
        joined.push_str("\r\n");
    }
    joined
}

pub fn parse_copied_files(text: &str) -> Option<ClipboardState> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let verb = lines.next()?;
    let mode = match verb {
        "copy" => ClipboardMode::Copy,
        "cut" => ClipboardMode::Cut,
        _ => return None,
    };
    let paths: Vec<PathBuf> = lines
        .filter_map(crate::files::parse_file_uri_strict)
        .collect();
    if paths.is_empty() {
        None
    } else {
        Some(ClipboardState { mode, paths })
    }
}

pub fn parse_uri_list(text: &str) -> Option<ClipboardState> {
    let paths: Vec<PathBuf> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(crate::files::parse_file_uri_strict)
        .collect();
    if paths.is_empty() {
        None
    } else {
        Some(ClipboardState {
            mode: ClipboardMode::Copy,
            paths,
        })
    }
}

/// Checks quickly whether the system clipboard advertises desktop file MIME formats.
pub fn has_system_file_clipboard() -> bool {
    gdk::Display::default()
        .map(|d| {
            let fmts = d.clipboard().formats();
            fmts.contain_mime_type(MIME_MATE_COPIED)
                || fmts.contain_mime_type(MIME_GNOME_COPIED)
                || fmts.contain_mime_type(MIME_URI_LIST)
        })
        .unwrap_or(false)
}

/// Publishes Copy/Cut file paths to the GTK4/X11 clipboard using Caja (`mate`),
/// GNOME/Nautilus (`gnome`), and `text/uri-list` formats.
pub fn publish_system_file_clipboard(state: &ClipboardState) -> bool {
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let copied_payload = format_copied_files(state.mode, &state.paths).into_bytes();
    let uri_payload = format_uri_list(&state.paths).into_bytes();
    let copied_bytes = Bytes::from_owned(copied_payload);

    let mate_provider = ContentProvider::for_bytes(MIME_MATE_COPIED, &copied_bytes);
    let gnome_provider = ContentProvider::for_bytes(MIME_GNOME_COPIED, &copied_bytes);
    let uri_provider = ContentProvider::for_bytes(MIME_URI_LIST, &Bytes::from_owned(uri_payload));
    let union = ContentProvider::new_union(&[mate_provider, gnome_provider, uri_provider]);

    match display.clipboard().set_content(Some(&union)) {
        Ok(()) => {
            LAST_PUBLISHED.with(|slot| {
                *slot.borrow_mut() = Some((state.clone(), union));
            });
            true
        }
        Err(e) => {
            log_warn!("clipboard", "Failed to publish file clipboard to X11: {e}");
            false
        }
    }
}

/// Writes to both the X11 clipboard and MintShell's persistent `file_clipboard.json`.
/// Always publishes to X11 even if disk persistence fails; returns the disk error
/// so the caller can warn the user instead of silently failing to copy.
pub fn write_file_clipboard(state: &ClipboardState) -> AppResult<()> {
    let _ = publish_system_file_clipboard(state);
    save_clipboard(state)
}

/// Clears MintShell's clipboard after a Cut paste **only if** it still holds
/// the exact `expected` state — never wipes unrelated text or a newer Copy/Cut.
pub fn clear_file_clipboard_if_matches(expected: &ClipboardState) {
    if load_clipboard().as_ref() == Some(expected) {
        clear_clipboard();
    }
    let maybe_provider = LAST_PUBLISHED.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some((ref st, ref provider)) = *borrow
            && st == expected
        {
            let p = provider.clone();
            *borrow = None;
            return Some(p);
        }
        None
    });
    if let Some(provider) = maybe_provider
        && let Some(display) = gdk::Display::default()
    {
        let cb = display.clipboard();
        if cb.is_local() && cb.content().as_ref() == Some(&provider) {
            let _ = cb.set_content(None::<&ContentProvider>);
        }
    }
}

/// Removes already-moved paths from a Cut clipboard after a partial move error,
/// keeping remaining unmoved items ready for retry.
pub fn remove_moved_from_cut_clipboard(expected: &ClipboardState, moved_sources: &[PathBuf]) {
    if moved_sources.is_empty() {
        return;
    }
    let remaining: Vec<PathBuf> = expected
        .paths
        .iter()
        .filter(|p| !moved_sources.contains(*p))
        .cloned()
        .collect();
    if remaining.is_empty() {
        clear_file_clipboard_if_matches(expected);
        return;
    }
    if load_clipboard().as_ref() == Some(expected) {
        let updated = ClipboardState {
            mode: ClipboardMode::Cut,
            paths: remaining,
        };
        let _ = write_file_clipboard(&updated);
    }
}

fn read_stream_all_async<F>(stream: InputStream, mut buf: Vec<u8>, on_done: F)
where
    F: FnOnce(Option<Vec<u8>>) + 'static,
{
    let remaining = MAX_CLIPBOARD_BYTES.saturating_sub(buf.len());
    if remaining == 0 {
        on_done(None);
        return;
    }
    let to_read = remaining.min(READ_CHUNK_SIZE);
    let stream_next = stream.clone();
    stream.read_bytes_async(to_read, Priority::DEFAULT, Cancellable::NONE, move |res| {
        match res {
            Ok(chunk) if chunk.is_empty() => on_done(Some(buf)),
            Ok(chunk) => {
                if buf.len().saturating_add(chunk.len()) > MAX_CLIPBOARD_BYTES {
                    on_done(None);
                    return;
                }
                buf.extend_from_slice(&chunk);
                read_stream_all_async(stream_next, buf, on_done);
            }
            Err(e) => {
                log_warn!("clipboard", "Clipboard stream read failed: {e}");
                on_done(None);
            }
        }
    });
}

/// Reads the active file clipboard asynchronously (never blocking the GTK main loop).
/// Prefers Caja (`x-special/mate-copied-files`), then `x-special/gnome-copied-files`,
/// then `text/uri-list`. Falls back to MintShell's single cross-window `file_clipboard.json`
/// only when the system clipboard does not advertise desktop file formats or fails to parse.
pub fn read_file_clipboard_async<F>(on_done: F)
where
    F: FnOnce(Option<ClipboardState>) + 'static,
{
    let Some(display) = gdk::Display::default() else {
        on_done(load_clipboard());
        return;
    };

    let cb = display.clipboard();
    let formats = cb.formats();
    let mime = if formats.contain_mime_type(MIME_MATE_COPIED) {
        Some(MIME_MATE_COPIED)
    } else if formats.contain_mime_type(MIME_GNOME_COPIED) {
        Some(MIME_GNOME_COPIED)
    } else if formats.contain_mime_type(MIME_URI_LIST) {
        Some(MIME_URI_LIST)
    } else {
        None
    };

    let Some(target_mime) = mime else {
        on_done(load_clipboard());
        return;
    };

    cb.read_async(
        &[target_mime],
        Priority::DEFAULT,
        Cancellable::NONE,
        move |res| match res {
            Ok((stream, found_mime)) => {
                let mime_owned = found_mime.to_string();
                read_stream_all_async(stream, Vec::new(), move |maybe_bytes| {
                    let parsed = maybe_bytes.and_then(|buf| {
                        let text = String::from_utf8_lossy(&buf);
                        if mime_owned == MIME_MATE_COPIED || mime_owned == MIME_GNOME_COPIED {
                            parse_copied_files(&text)
                        } else {
                            parse_uri_list(&text)
                        }
                    });
                    on_done(parsed.or_else(load_clipboard));
                });
            }
            Err(e) => {
                log_warn!("clipboard", "Clipboard read_async failed: {e}");
                on_done(load_clipboard());
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_mate_gnome_copied_files_and_uri_list() {
        let paths = vec![
            PathBuf::from("/tmp/My Docs/file 1.txt"),
            PathBuf::from("/tmp/100% done#2?x"),
        ];
        let payload = format_copied_files(ClipboardMode::Cut, &paths);
        assert!(payload.starts_with("cut\nfile:///tmp/My%20Docs/file%201.txt"));
        let parsed = parse_copied_files(&payload).unwrap();
        assert_eq!(parsed.mode, ClipboardMode::Cut);
        assert_eq!(parsed.paths, paths);

        let uris = format_uri_list(&paths);
        let parsed_uris = parse_uri_list(&uris).unwrap();
        assert_eq!(parsed_uris.mode, ClipboardMode::Copy);
        assert_eq!(parsed_uris.paths, paths);
    }

    #[test]
    fn rejects_non_local_and_non_file_uris() {
        let text = "copy\nhttps://example.com/a\nsmb://server/share\nfile://otherhost/tmp/x\n/relative/path\nfile:///tmp/good%00bad\nfile://localhost/tmp/ok.txt\n";
        let parsed = parse_copied_files(text).unwrap();
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/ok.txt")]);
        assert!(parse_uri_list("https://example.com/a\n# comment\n").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn roundtrips_non_utf8_unix_path_bytes() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let raw = PathBuf::from(OsString::from_vec(b"/tmp/bad\xffname.txt".to_vec()));
        let uri = path_to_file_uri(&raw);
        assert_eq!(uri, "file:///tmp/bad%FFname.txt");
        let parsed = crate::files::parse_file_uri_strict(&uri).unwrap();
        assert_eq!(parsed, raw);
    }

    #[test]
    fn persists_and_rejects_invalid_mode() {
        let p = std::env::temp_dir().join(format!(
            "mintshell_file_clip_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&p);
        let state = ClipboardState {
            mode: ClipboardMode::Copy,
            paths: vec![PathBuf::from("/tmp/a b.txt")],
        };
        save_clipboard_to(&p, &state).unwrap();
        let loaded = load_clipboard_from(&p).unwrap();
        assert_eq!(loaded, state);

        fs::write(&p, r#"{"mode":"bogus","paths":["/tmp/a"]}"#).unwrap();
        assert!(load_clipboard_from(&p).is_none());
        let _ = fs::remove_file(p);
    }
}
