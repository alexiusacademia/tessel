//! Windows that remember where they were (`autosave:` on `app` and
//! `Window`): each one's frame is kept by name in a small file in the app's
//! data folder, and a window that opens again takes it back, moved onto a
//! screen if the one it was on is gone.
//!
//! The file, `window-frames` (one window per line, tab-separated):
//!
//! ```text
//! name  x  y  width  height  maximized
//! ```
//!
//! `x` and `y` are where the window's outer top-left corner was, in the
//! desktop's pixels (as the system gives them), or `-` when the system
//! doesn't say (Wayland). `width` and `height` are its content's size in
//! points; `maximized` is 1 or 0.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Where a window was, and how big.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// The outer top-left corner, in desktop pixels, if known.
    pub position: Option<(i32, i32)>,
    /// The content's size, in points.
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

/// A screen, in desktop pixels, with its scale (pixels per point).
#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

struct Store {
    path: Option<PathBuf>,
    frames: BTreeMap<String, Frame>,
    /// Changed since it was last written.
    changed: bool,
}

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
}

/// The file the frames are kept in: `TESSEL_WINDOW_FRAMES` when set (for
/// tests), otherwise `window-frames` in the app's data folder (named by its
/// id). None in headless runs, which have no windows to remember.
fn file() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TESSEL_WINDOW_FRAMES") {
        return Some(PathBuf::from(p));
    }
    if std::env::var_os("TESSEL_SCRIPT").is_some() {
        return None;
    }
    let info = crate::stdlib::app_info();
    let name = [info.get(1), info.get(0)].into_iter().flatten().find(|s| !s.is_empty()).cloned().or_else(|| {
        std::env::current_exe().ok().and_then(|e| e.file_stem().map(|s| s.to_string_lossy().into_owned()))
    })?;
    let home = || std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| home()))
    } else if cfg!(target_os = "macos") {
        PathBuf::from(home()).join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(home()).join(".local").join("share"))
    };
    Some(base.join(name).join("window-frames"))
}

/// Reads the file's lines; lines that don't make sense are left out.
pub fn parse(text: &str) -> BTreeMap<String, Frame> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 6 || f[0].is_empty() {
            continue;
        }
        let position = match (f[1].parse::<i32>(), f[2].parse::<i32>()) {
            (Ok(x), Ok(y)) => Some((x, y)),
            _ => None,
        };
        let (Ok(width), Ok(height)) = (f[3].parse::<f64>(), f[4].parse::<f64>()) else { continue };
        if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
            continue;
        }
        out.insert(f[0].to_string(), Frame { position, width, height, maximized: f[5] == "1" });
    }
    out
}

/// The file's text for `frames`.
pub fn format(frames: &BTreeMap<String, Frame>) -> String {
    let mut out = String::new();
    for (name, f) in frames {
        let (x, y) = match f.position {
            Some((x, y)) => (x.to_string(), y.to_string()),
            None => ("-".to_string(), "-".to_string()),
        };
        out.push_str(&format!("{name}\t{x}\t{y}\t{}\t{}\t{}\n", f.width.round(), f.height.round(), u8::from(f.maximized)));
    }
    out
}

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        let store = s.get_or_insert_with(|| {
            let path = file();
            let frames = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default();
            Store { path, frames, changed: false }
        });
        f(store)
    })
}

/// The frame saved for `name`.
pub fn load(name: &str) -> Option<Frame> {
    with_store(|s| s.frames.get(name).copied())
}

/// Keeps `frame` for `name` (written by `save`). A maximized window keeps
/// the frame it had before, to go back to.
pub fn record(name: &str, frame: Frame) {
    with_store(|s| {
        let frame = match (frame.maximized, s.frames.get(name)) {
            (true, Some(before)) => Frame { maximized: true, ..*before },
            _ => frame,
        };
        if s.frames.get(name) != Some(&frame) {
            s.frames.insert(name.to_string(), frame);
            s.changed = true;
        }
    });
}

/// Writes the frames, if they changed.
pub fn save() {
    with_store(|s| {
        let Some(path) = &s.path else { return };
        if !s.changed {
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // (Written whole and then moved, so a crash leaves the old file.)
        let partial = path.with_extension("partial");
        if std::fs::write(&partial, format(&s.frames)).is_ok() && std::fs::rename(&partial, path).is_ok() {
            s.changed = false;
        }
    });
}

/// Where to put a window with `frame` on these screens: its saved position
/// when enough of its title bar is still on one of them to take hold of,
/// otherwise None (the system places it, on a screen that's there). Also
/// the size, made to fit the screen it'll be on.
pub fn place(frame: &Frame, monitors: &[Monitor]) -> (Option<(i32, i32)>, (f64, f64)) {
    let fit = |m: &Monitor| {
        let (w, h) = (m.width as f64 / m.scale, m.height as f64 / m.scale);
        (frame.width.min(w).max(1.0), frame.height.min(h).max(1.0))
    };
    if let Some((x, y)) = frame.position {
        for m in monitors {
            // The title bar: the top 30 points of the window. At least 60
            // by 20 points of it must be on the screen.
            let w = frame.width * m.scale;
            let bar = (x as f64, y as f64, x as f64 + w, y as f64 + 30.0 * m.scale);
            let screen = (m.x as f64, m.y as f64, m.x as f64 + m.width as f64, m.y as f64 + m.height as f64);
            let across = bar.2.min(screen.2) - bar.0.max(screen.0);
            let down = bar.3.min(screen.3) - bar.1.max(screen.1);
            if across >= 60.0 * m.scale && down >= 20.0 * m.scale {
                return (Some((x, y)), fit(m));
            }
        }
    }
    let size = monitors.first().map(fit).unwrap_or((frame.width, frame.height));
    (None, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: i32, y: i32) -> Frame {
        Frame { position: Some((x, y)), width: 400.0, height: 300.0, maximized: false }
    }

    const LAPTOP: Monitor = Monitor { x: 0, y: 0, width: 2880, height: 1800, scale: 2.0 };
    const SECOND: Monitor = Monitor { x: 2880, y: 0, width: 1920, height: 1080, scale: 1.0 };

    #[test]
    fn round_trip() {
        let mut frames = BTreeMap::new();
        frames.insert("app".to_string(), frame(120, 80));
        frames.insert("window:table".to_string(), Frame { position: None, width: 640.0, height: 480.0, maximized: true });
        let text = format(&frames);
        assert_eq!(text, "app\t120\t80\t400\t300\t0\nwindow:table\t-\t-\t640\t480\t1\n");
        assert_eq!(parse(&text), frames);
    }

    #[test]
    fn bad_lines_are_left_out() {
        let frames = parse("a\t1\t2\t300\t200\t0\nb\t1\t2\tbig\t200\t0\nc\t1\t2\t0\t200\t0\nshort\n\t1\t2\t3\t4\t0\n");
        assert_eq!(frames.keys().collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn stays_where_it_was_on_a_screen_that_is_there() {
        assert_eq!(place(&frame(3000, 100), &[LAPTOP, SECOND]), (Some((3000, 100)), (400.0, 300.0)));
        // Partly off the edge, its title bar still on the screen.
        assert_eq!(place(&frame(-500, 10), &[LAPTOP]).0, Some((-500, 10)));
    }

    #[test]
    fn a_screen_that_is_gone_lets_the_system_place_it() {
        // It was on the second screen, which was unplugged.
        assert_eq!(place(&frame(3000, 100), &[LAPTOP]), (None, (400.0, 300.0)));
        // Its title bar is above the screen, or barely on it.
        assert_eq!(place(&frame(100, -200), &[LAPTOP]).0, None);
        assert_eq!(place(&frame(2860, 100), &[LAPTOP]).0, None);
    }

    #[test]
    fn too_big_for_its_screen_is_made_to_fit() {
        let big = Frame { position: Some((2900, 0)), width: 3000.0, height: 2000.0, maximized: false };
        assert_eq!(place(&big, &[LAPTOP, SECOND]), (Some((2900, 0)), (1920.0, 1080.0)));
        assert_eq!(place(&big, &[LAPTOP]), (None, (1440.0, 900.0)));
    }

    #[test]
    fn maximized_keeps_the_frame_to_go_back_to() {
        let path = std::env::temp_dir().join(format!("tessel-frames-{}", std::process::id()));
        STORE.with(|s| *s.borrow_mut() = Some(Store { path: Some(path.clone()), frames: BTreeMap::new(), changed: false }));
        record("w", frame(10, 20));
        record("w", Frame { position: Some((0, 0)), width: 1440.0, height: 900.0, maximized: true });
        assert_eq!(load("w"), Some(Frame { maximized: true, ..frame(10, 20) }));
        save();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "w\t10\t20\t400\t300\t1\n");
        let _ = std::fs::remove_file(path);
    }
}
