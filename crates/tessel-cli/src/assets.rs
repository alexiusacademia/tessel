//! The files that come with an app (`assets` in `tessel.toml`'s `[app]`):
//! pictures, sounds, help pages and the like, which builds put where the
//! app finds them with `appFolder()`.
//!
//! ```toml
//! [app]
//! assets = ["assets", "help.md"]
//! ```
//!
//! Each entry is a file or a folder (with everything in it), relative to
//! `tessel.toml`. In the app, a file has the same path relative to
//! `appFolder()` as it has relative to the program's folder, which is what
//! `appFolder()` is under `tessel run`: so `joinPath(appFolder(),
//! "assets/logo.png")` finds the same picture as the program is run, and
//! once it's built and installed. Where builds put them:
//!
//! - an executable (`tessel build`): next to it;
//! - a macOS app (`--bundle`): in `Name.app/Contents/Resources`;
//! - a Windows installer: in it, and installed next to the app's `.exe`;
//! - Linux packages: in `usr/share/<name>` (the program is `usr/bin/<name>`);
//! - an Android package: in its `assets/app`, copied out to the app's own
//!   folder when it starts after being installed or updated.

use std::path::{Path, PathBuf};

use crate::manifest::Found;

/// A file that comes with the app.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    /// Where it goes, relative to `appFolder()`, with `/` between folders.
    pub path: String,
    /// Where it is now.
    pub source: PathBuf,
}

/// The program's folder: the program, when it's a folder, or the folder its
/// file is in.
fn program_folder(program: &Path) -> PathBuf {
    let full = program.canonicalize().unwrap_or_else(|_| program.to_path_buf());
    if full.is_dir() { full } else { full.parent().map(Path::to_path_buf).unwrap_or_default() }
}

/// The files that come with the program at `program`, as its manifest says
/// (none without one). An error names an entry that doesn't exist, or is
/// outside the program's folder.
pub fn of_program(program: Option<&Path>, found: Option<&Found>) -> Result<Vec<Asset>, String> {
    let (Some(program), Some(found)) = (program, found) else { return Ok(Vec::new()) };
    let entries = &found.manifest.app.assets;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let base = found.file.parent().unwrap_or(Path::new("."));
    let root = program_folder(program);
    let mut out: Vec<Asset> = Vec::new();
    for entry in entries {
        let said = || format!("`assets`: \"{entry}\"");
        let source = base.join(entry);
        let source = source.canonicalize().map_err(|_| format!("{}: there's no such file or folder next to tessel.toml", said()))?;
        let Ok(rel) = source.strip_prefix(&root) else {
            return Err(format!(
                "{}: it isn't in the program's folder ({}), so the app couldn't find it in the same place as it runs",
                said(),
                root.display()
            ));
        };
        if rel.as_os_str().is_empty() {
            return Err(format!("{}: that's the program's whole folder; name the folders and files that come with it", said()));
        }
        let mut files = Vec::new();
        if source.is_dir() {
            files_in(&source, &mut files);
        } else {
            files.push(source.clone());
        }
        for file in files {
            let rel = file.strip_prefix(&root).unwrap_or(&file);
            let path = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            if !out.iter().any(|a| a.path == path) {
                out.push(Asset { path, source: file });
            }
        }
    }
    Ok(out)
}

/// Every file in `dir` and the folders in it, in order, but not hidden ones
/// (`.DS_Store`, `.git`).
fn files_in(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for entry in entries {
        if entry.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        if entry.is_dir() {
            files_in(&entry, out);
        } else {
            out.push(entry);
        }
    }
}

/// Copies the assets into `dir` (each at its path in it). Files already in
/// place (when `dir` is the program's folder) are left as they are.
/// Returns how many were copied.
pub fn copy_into(assets: &[Asset], dir: &Path) -> Result<usize, String> {
    let mut copied = 0;
    for asset in assets {
        let to = dir.join(&asset.path);
        if to.canonicalize().is_ok_and(|t| t == asset.source) {
            continue;
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("can't create `{}`: {e}", parent.display()))?;
        }
        std::fs::copy(&asset.source, &to).map_err(|e| format!("can't copy `{}` to `{}`: {e}", asset.source.display(), to.display()))?;
        copied += 1;
    }
    Ok(copied)
}

/// The top-level files and folders the assets are in, as they're named in
/// the app (`assets/`, `help.md`), for telling what a build copied.
pub fn summary(assets: &[Asset]) -> String {
    let mut tops: Vec<String> = Vec::new();
    for a in assets {
        let top = match a.path.split_once('/') {
            Some((folder, _)) => format!("{folder}/"),
            None => a.path.clone(),
        };
        if !tops.contains(&top) {
            tops.push(top);
        }
    }
    tops.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tessel-assets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in [
            ("main.tsl", "print(1)"),
            ("assets/logo.png", "png"),
            ("assets/icons/a.svg", "svg"),
            ("assets/.DS_Store", "junk"),
            ("help.md", "# Help"),
        ] {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        dir.canonicalize().unwrap()
    }

    fn found(dir: &Path, assets: &str) -> Found {
        let manifest = crate::manifest::parse(&format!("[app]\nassets = {assets}\n")).unwrap();
        Found { file: dir.join("tessel.toml"), manifest }
    }

    #[test]
    fn folders_and_files() {
        let dir = project("list");
        let got = of_program(Some(&dir), Some(&found(&dir, r#"["assets", "help.md", "assets/logo.png"]"#))).unwrap();
        let paths: Vec<&str> = got.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(paths, ["assets/icons/a.svg", "assets/logo.png", "help.md"]);
        assert_eq!(got[2].source, dir.join("help.md"));
        assert_eq!(summary(&got), "assets/, help.md");
        // The program as its main file: the same folder.
        let again = of_program(Some(&dir.join("main.tsl")), Some(&found(&dir, r#"["assets"]"#))).unwrap();
        assert_eq!(again.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_next_to_an_executable() {
        let dir = project("copy");
        let assets = of_program(Some(&dir), Some(&found(&dir, r#"["assets", "help.md"]"#))).unwrap();
        let out = dir.join("out");
        assert_eq!(copy_into(&assets, &out).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(out.join("assets/icons/a.svg")).unwrap(), "svg");
        assert!(!out.join("assets/.DS_Store").exists());
        // Into the program's own folder: they're there already.
        assert_eq!(copy_into(&assets, &dir).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mistakes() {
        let dir = project("bad");
        let err = of_program(Some(&dir), Some(&found(&dir, r#"["pictures"]"#))).unwrap_err();
        assert!(err.contains("\"pictures\": there's no such file or folder"), "{err}");
        let err = of_program(Some(&dir.join("assets")), Some(&found(&dir, r#"["help.md"]"#))).unwrap_err();
        assert!(err.contains("isn't in the program's folder"), "{err}");
        let err = of_program(Some(&dir), Some(&found(&dir, r#"["."]"#))).unwrap_err();
        assert!(err.contains("the program's whole folder"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
