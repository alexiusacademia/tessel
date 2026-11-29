mod android;
mod debug;
mod icon;
mod assets;
mod linux_bundle;
mod hot;
mod lsp;
mod manifest;
mod new;
mod packages;
mod setup;
mod pin;
mod preview;
mod query;
mod repl;
mod telemetry;
mod test;
mod update;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use tessel_compiler::codegen;
use tessel_compiler::diag::{render, Diagnostic};
use tessel_compiler::source::SourceMap;

const USAGE: &str = "usage: tessel [command]

With no command, opens the Tessel IDE on the current folder.

commands:
  ide [folder]   open the Tessel IDE on a folder (default: the current one)
  new <folder> [--template app|blank|cli|library]
                 start a project in a new folder: a program to build on, its
                 tessel.toml, a README and a .gitignore. Templates: app (the
                 default; a to-do list app), blank (one window), cli and
                 library (one to publish for other programs)
  check <path> [--format lines]
                 check a program for errors; <path> is a .tsl file or a folder.
                 With --format lines, prints one error per line for tools:
                 file, line, column, end line, end column, message (tab-separated)
  build <path> [-o <output>] [--bundle]
                 compile a program to a native executable; with --bundle,
                 an app bundle you can double-click (macOS: Name.app).
                 An icon.png next to the program is the app's icon
  build <path> --windows [-o <output>]
                 on a Mac: a Windows app (.exe), for 64-bit Windows 10 and 11.
                 What it's built with is downloaded the first time
  build <path> --android [--bundle] [-o <output>]
                 an app as an Android package: an .apk to install, or with
                 --bundle an .aab for Google Play (needs the Android SDK and NDK)
  android doctor
                 check that what building for Android needs is installed
  test [path] [--filter <text>] [--timeout <seconds>]
                 run the program's tests (`test \"name\" { … }` blocks), each in a
                 process of its own; with --filter, those whose name has <text>
  run <path> [--hot]
                 build and run a program; with --hot, an app takes its new
                 code when its files change, and keeps its state
  debug <path>   run a program in the debugger: stop at lines, step through
                 the code, and look at its variables (`help` in it lists its
                 commands). --lines and --dap are for editors
  repl           type code and see what it does, a line at a time
  complete <file> <offset> [--text <path>]
                 completion suggestions at byte <offset> of <file> (with the
                 other .tsl files in its folder); --text reads the file's
                 current, unsaved text from <path>. Prints `start <offset>`,
                 then one suggestion per line: kind, label, detail (tab-separated)
  query errors <path>
  query hover|definition|uses|highlights <file> <offset>
  query rename <file> <offset> [<new name>]
                 for editors: a program's errors, or about the name at byte
                 <offset> of <file>: what it is, where it's declared, where
                 it's used (all, or in <file>), and the places a rename
                 changes. --text <file> <from> (any number of times) reads a
                 file's current, unsaved text from <from>
  preview <path> --out <prefix> [--dark] [--text <file> <from>]...
                 a picture of an app's window as it first appears, for
                 editors: writes <prefix>.png, and what's where in it and in
                 the code (<prefix>.layout.json, <prefix>.views.json); --dark
                 for the dark appearance; --text
                 reads a file's current, unsaved text from <from>
  add <library>[@<version>]
                 use a published library: adds it to [dependencies] in
                 tessel.toml, works out its version (and those of the
                 libraries it uses) into tessel.lock, and downloads it. Then
                 `import <library>` in the code. --git <url> --tag <tag> takes
                 it from a git repository; --path <folder> from a folder
  remove <library>
                 stop using a library
  deps [update [library...]]
                 list the libraries the project uses; with update, move them
                 (or the ones named) to the newest versions tessel.toml allows
  search [words] list the published libraries (that match the words)
  publish [--dry-run]
                 publish the library in this folder (its tessel.toml has a
                 [library] table): checks it, tags its git commit v<version>,
                 pushes the tag and proposes it to the library index
  update [version] [--check]
                 update Tessel to the latest release (or to <version>, like
                 v0.1.2); with --check, only say whether there's a newer one
  telemetry [on|off]
                 say what Tessel reports (that it's installed, and in use), or
                 turn that on or off
  pin [version]  make this project use this version of Tessel (or <version>),
                 written in its tessel.toml: then check, build, run, preview,
                 complete, repl and lsp use that version, installing it once
  lsp            start the language server (used by editors)
  help           show this help
  version        print the compiler version

Run a command with another version of Tessel with `tessel +0.1.30 <command>`,
or with the TESSEL_VERSION environment variable set.";

/// The IDE's source, built into `tessel` so it works wherever `tessel` is installed.
const IDE_SOURCES: &[(&str, &str)] = &[
    ("code.tsl", include_str!("../../../ide/code.tsl")),
    ("design.tsl", include_str!("../../../ide/design.tsl")),
    ("help.tsl", include_str!("../../../ide/help.tsl")),
    ("inspector.tsl", include_str!("../../../ide/inspector.tsl")),
    ("main.tsl", include_str!("../../../ide/main.tsl")),
    ("navigate.tsl", include_str!("../../../ide/navigate.tsl")),
    ("preview.tsl", include_str!("../../../ide/preview.tsl")),
    ("project.tsl", include_str!("../../../ide/project.tsl")),
    ("widgets.tsl", include_str!("../../../ide/widgets.tsl")),
];

// The documentation that comes with `tessel`: `DOCS`, (path, bytes).
include!(concat!(env!("OUT_DIR"), "/docs.rs"));

/// Writes the documentation to `folder` (for the IDE's Docs panel, which
/// reads it from there).
fn write_docs(folder: &Path) -> std::io::Result<()> {
    // (The contents last: its being there means everything is.)
    let contents = |name: &str| name == "index.txt";
    for (name, bytes) in DOCS.iter().filter(|(n, _)| !contents(n)).chain(DOCS.iter().filter(|(n, _)| contents(n))) {
        let file = folder.join(name);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, bytes)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // A project's `tessel.toml` (or `+version`) may ask for another version.
    if let Some(code) = pin::hand_on(&mut args) {
        return code;
    }
    // `import name` finds the libraries a project lists in its tessel.toml.
    tessel_compiler::set_package_finder(packages::find);
    // (Once a day, when Tessel is used, the count of installations in use
    // is told: see `telemetry`. Not by what editors run on every key.)
    if !matches!(args.first().map(String::as_str), Some("telemetry" | "complete" | "query" | "preview" | "help" | "--help" | "-h" | "version" | "--version" | "-V")) {
        telemetry::used();
    }
    match (args.first().map(String::as_str), args.get(1)) {
        (None, _) => ide(Path::new(".")),
        (Some("telemetry"), _) => telemetry::run(&args[1..]),
        (Some("ide"), folder) => ide(Path::new(folder.map_or(".", String::as_str))),
        (Some("help" | "--help" | "-h"), _) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        (Some("version" | "--version" | "-V"), _) => {
            // (With what the project here uses, if that's another version.)
            println!("tessel {}{}", tessel_compiler::VERSION, pin::version_note());
            ExitCode::SUCCESS
        }
        (Some("android"), Some(what)) if what == "doctor" => android::doctor(),
        (Some("check"), Some(path)) => {
            let lines = args.windows(2).any(|w| w[0] == "--format" && w[1] == "lines");
            check(Path::new(path), lines)
        }
        (Some("build"), Some(path)) => {
            let rest = &args[2..];
            let out = rest.iter().position(|a| a == "-o").and_then(|i| rest.get(i + 1)).map(PathBuf::from);
            let bundle = rest.iter().any(|a| a == "--bundle");
            // The files that come with the app: checked before building.
            let assets = match manifest::find(Path::new(path)).and_then(|f| assets::of_program(Some(Path::new(path)), f.as_ref())) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("tessel: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if rest.iter().any(|a| a == "--android") {
                // (`--bundle`: the package Google Play takes.)
                let kind = if bundle { "aab" } else { "apk" };
                let out = out.unwrap_or_else(|| default_output(Path::new(path)).with_extension(kind));
                return match android::build(Path::new(path), &out) {
                    Ok(()) => {
                        println!("built {}", out.display());
                        ExitCode::SUCCESS
                    }
                    Err(code) => code,
                };
            }
            // `--windows`: a Windows app, built on a Mac.
            let windows = rest.iter().any(|a| a == "--windows");
            if windows && !cfg!(windows) {
                if !cfg!(target_os = "macos") {
                    eprintln!("tessel: --windows builds Windows apps on a Mac");
                    return ExitCode::FAILURE;
                }
                if !cfg!(feature = "bundled-linker") {
                    eprintln!("tessel: --windows needs Tessel's built-in linker, which the installed Tessel has (this is a development build)");
                    return ExitCode::FAILURE;
                }
                WINDOWS_BUILD.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            // `--linux`, `--linux-arm`: a Linux program (x86-64 or ARM64),
            // built anywhere.
            let linux = if rest.iter().any(|a| a == "--linux-arm") {
                Some(LinuxArch::Arm64)
            } else if rest.iter().any(|a| a == "--linux") {
                Some(LinuxArch::X64)
            } else {
                None
            };
            if let Some(arch) = linux {
                if windows {
                    eprintln!("tessel: build for Windows or for Linux, not both");
                    return ExitCode::FAILURE;
                }
                if !cfg!(feature = "bundled-linker") {
                    eprintln!("tessel: --linux needs Tessel's built-in linker, which the installed Tessel has (this is a development build)");
                    return ExitCode::FAILURE;
                }
                LINUX_BUILD.store(arch as u8, std::sync::atomic::Ordering::Relaxed);
            }
            let stem = || {
                let full = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
                let stem = if full.is_dir() { full.file_name() } else { full.file_stem() };
                stem.unwrap_or_else(|| "app".as_ref()).to_string_lossy().into_owned()
            };
            let mut out = out.unwrap_or_else(|| match (windows, linux) {
                // (`todos.exe` can sit next to the folder `todos`.)
                (true, _) => PathBuf::from(stem()).with_extension("exe"),
                // (And `todos-linux` next to it and to the Mac's `todos`.)
                (_, Some(arch)) => PathBuf::from(format!("{}-{}", stem(), arch.suffix())),
                _ => default_output(Path::new(path)),
            });
            if (cfg!(windows) || windows) && out.extension().is_none() {
                out.set_extension("exe");
            }
            // (For `tessel debug`: the program says where it is as it runs.)
            DEBUG_BUILD.store(rest.iter().any(|a| a == "--debug"), std::sync::atomic::Ordering::Relaxed);
            match build(Path::new(path), &out) {
                Ok(app) if bundle => match make_bundle(&out, app.as_ref(), Some(Path::new(path))) {
                    Ok(bundles) => {
                        for bundle in bundles {
                            println!("built {}", bundle.display());
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("tessel: {e}");
                        ExitCode::FAILURE
                    }
                },
                Ok(_) => {
                    println!("built {}", out.display());
                    // (Next to it, where `appFolder()` finds them.)
                    let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                    match assets::copy_into(&assets, dir) {
                        Ok(0) => {}
                        Ok(_) => println!("with {} next to it", assets::summary(&assets)),
                        Err(e) => {
                            eprintln!("tessel: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(code) => code,
            }
        }
        (Some("run"), Some(path)) if args[2..].iter().any(|a| a == "--hot") => {
            let rest: Vec<String> = args[2..].iter().filter(|a| *a != "--hot").cloned().collect();
            hot::run(Path::new(path), &rest)
        }
        (Some("run"), Some(path)) => run(Path::new(path), &args[2..]),
        (Some("debug"), _) => debug::run(&args[1..]),
        (Some("repl"), _) => repl::run(),
        (Some("complete"), Some(file)) => {
            let offset = args.get(2).and_then(|o| o.parse().ok());
            let text = args.windows(2).find(|w| w[0] == "--text").map(|w| PathBuf::from(&w[1]));
            match offset {
                Some(offset) => complete(Path::new(file), offset, text.as_deref()),
                None => {
                    eprintln!("{USAGE}");
                    ExitCode::FAILURE
                }
            }
        }
        (Some("query"), _) => query::run(&args[1..]),
        (Some("preview"), Some(path)) => {
            let rest = &args[2..];
            let out = rest.iter().position(|a| a == "--out").and_then(|i| rest.get(i + 1));
            let texts: Vec<(PathBuf, PathBuf)> = rest
                .windows(3)
                .filter(|w| w[0] == "--text")
                .map(|w| (PathBuf::from(&w[1]), PathBuf::from(&w[2])))
                .collect();
            match out {
                Some(out) => preview::run(Path::new(path), out, &texts, rest.iter().any(|a| a == "--dark")),
                None => {
                    eprintln!("{USAGE}");
                    ExitCode::FAILURE
                }
            }
        }
        (Some("update"), _) => update::run(&args[1..]),
        (Some("test"), _) => test::run(&args[1..]),
        (Some("add"), _) => packages::add(&args[1..]),
        (Some("remove"), _) => packages::remove(&args[1..]),
        (Some("deps"), _) => packages::deps(&args[1..]),
        (Some("search"), _) => packages::search(&args[1..]),
        (Some("publish"), _) => packages::publish(&args[1..]),
        (Some("pin"), _) => pin::run(&args[1..]),
        (Some("new"), _) => new::run(&args[1..]),
        (Some("lsp"), _) => match lsp::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("tessel lsp: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// A program is one `.tsl` file, or every `.tsl` file in a folder.
fn program_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(path)
            .map_err(|e| format!("can't read folder `{}`: {e}", path.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "tsl"))
            .collect();
        files.sort();
        if files.is_empty() {
            return Err(format!("no .tsl files in `{}`", path.display()));
        }
        Ok(files)
    } else if path.exists() {
        Ok(vec![path.to_path_buf()])
    } else {
        Err(format!("`{}` doesn't exist", path.display()))
    }
}

fn plural(k: usize, word: &str) -> String {
    format!("{k} {word}{}", if k == 1 { "" } else { "s" })
}

/// Reads the program's `tessel.toml` (a mistake in it is an error) and gives
/// the compiler its app information.
fn use_manifest(path: &Path) -> Result<Option<manifest::Found>, ExitCode> {
    match manifest::find(path) {
        Ok(found) => {
            tessel_compiler::set_app_info(manifest::app_info(found.as_ref(), path));
            Ok(found)
        }
        Err(e) => {
            eprintln!("tessel: {e}");
            Err(ExitCode::FAILURE)
        }
    }
}

fn load(path: &Path) -> Result<(SourceMap, usize), ExitCode> {
    use_manifest(path)?;
    let files = program_files(path).map_err(|msg| {
        eprintln!("tessel: {msg}");
        ExitCode::FAILURE
    })?;
    let mut sources = SourceMap::new();
    for file in &files {
        let text = std::fs::read_to_string(file).map_err(|e| {
            eprintln!("tessel: can't read `{}`: {e}", file.display());
            ExitCode::FAILURE
        })?;
        sources.add(file.display().to_string(), text);
    }
    Ok((sources, files.len()))
}

/// `tessel complete`: suggestions for the IDE's editor.
fn complete(file: &Path, offset: usize, text_from: Option<&Path>) -> ExitCode {
    let Ok(text) = std::fs::read_to_string(text_from.unwrap_or(file)) else {
        eprintln!("tessel: can't read `{}`", text_from.unwrap_or(file).display());
        return ExitCode::FAILURE;
    };
    let same = |p: &Path| p.canonicalize().ok().is_some_and(|p| Some(p) == file.canonicalize().ok());
    let folder = file.parent().filter(|f| !f.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut sources = SourceMap::new();
    let id = sources.add(file.display().to_string(), text);
    for other in program_files(folder).unwrap_or_default() {
        if !same(&other)
            && let Ok(t) = std::fs::read_to_string(&other)
        {
            sources.add(other.display().to_string(), t);
        }
    }
    let c = tessel_compiler::complete(&sources, id, offset);
    let mut out = format!("start {}\n", c.start);
    for item in c.items {
        out += &format!("{}\t{}\t{}\n", item.kind.name(), item.label, item.detail);
    }
    print!("{out}");
    ExitCode::SUCCESS
}

fn report(diags: &[Diagnostic], sources: &SourceMap) {
    let color = std::io::stderr().is_terminal();
    for d in diags {
        eprintln!("{}", render(d, sources, color));
    }
    eprintln!("{} found", plural(diags.len(), "error"));
}

fn check(path: &Path, lines: bool) -> ExitCode {
    let (mut sources, count) = match load(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    // (A library has no `main` or `app`: the programs that use it do.)
    let library = manifest::find(path).ok().flatten().is_some_and(|f| f.manifest.library.is_some());
    let analysis = tessel_compiler::analyze(&mut sources, !library);
    if lines {
        for d in &analysis.diags.list {
            let file = sources.file(d.span().file);
            let (line, col) = file.line_col(d.span().lo as usize);
            let (end_line, end_col) = file.line_col(d.span().hi as usize);
            let mut message = d.message.replace(['\t', '\n'], " ");
            if let Some(help) = &d.help {
                message += &format!(" (help: {})", help.replace(['\t', '\n'], " "));
            }
            println!("{}\t{line}\t{col}\t{end_line}\t{end_col}\t{message}", file.name);
        }
        return if analysis.diags.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if analysis.diags.is_empty() {
        println!("ok: {} checked, no errors", plural(count, "file"));
        ExitCode::SUCCESS
    } else {
        report(&analysis.diags.list, &sources);
        ExitCode::FAILURE
    }
}

/// `todos/` or `todos.tsl` → `todos` in the current folder. If that's a
/// folder (building `todos/` from its parent), `todos-app` instead.
fn default_output(path: &Path) -> PathBuf {
    // `tessel build .` is named after the folder, not `.`.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let stem = if path.is_dir() { path.file_name() } else { path.file_stem() };
    let stem = stem.unwrap_or_else(|| "app".as_ref()).to_os_string();
    let mut name = stem.clone();
    name.push(std::env::consts::EXE_SUFFIX);
    if Path::new(&name).is_dir() {
        name = stem;
        name.push("-app");
        name.push(std::env::consts::EXE_SUFFIX);
    }
    PathBuf::from(name)
}

/// Whether `build` compiles for the debugger (`tessel build --debug`).
static DEBUG_BUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `build` makes a Windows app on a Mac (`tessel build --windows`).
static WINDOWS_BUILD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn cross_windows() -> bool {
    WINDOWS_BUILD.load(std::sync::atomic::Ordering::Relaxed)
}

/// The kinds of Linux computers programs are built for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum LinuxArch {
    X64 = 1,
    Arm64 = 2,
}

impl LinuxArch {
    /// This computer's, when it's a Linux one.
    fn host() -> Option<LinuxArch> {
        match (cfg!(target_os = "linux"), cfg!(target_arch = "aarch64")) {
            (false, _) => None,
            (true, true) => Some(LinuxArch::Arm64),
            (true, false) => Some(LinuxArch::X64),
        }
    }
    fn triple(self) -> &'static str {
        match self {
            LinuxArch::X64 => "x86_64-unknown-linux-gnu",
            LinuxArch::Arm64 => "aarch64-unknown-linux-gnu",
        }
    }
    /// As in the names of Tessel's packages (`tessel-v1.0.0-linux-x64.tar.gz`).
    fn package(self) -> &'static str {
        match self {
            LinuxArch::X64 => "linux-x64",
            LinuxArch::Arm64 => "linux-arm64",
        }
    }
    /// The end of a built program's name (`todos-linux`), as the option.
    fn suffix(self) -> &'static str {
        match self {
            LinuxArch::X64 => "linux",
            LinuxArch::Arm64 => "linux-arm",
        }
    }
}

/// Which Linux `build` makes a program for (`tessel build --linux` or
/// `--linux-arm`): 0 for none, or a `LinuxArch`.
static LINUX_BUILD: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn cross_linux() -> Option<LinuxArch> {
    match LINUX_BUILD.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(LinuxArch::X64),
        2 => Some(LinuxArch::Arm64),
        _ => None,
    }
}

/// The Linux a program is linked for with the built-in linker: the one
/// asked for, or this computer's when it's a Linux one with Tessel's parts.
#[cfg_attr(not(feature = "bundled-linker"), allow(dead_code))]
fn linux_target() -> Option<LinuxArch> {
    cross_linux().or_else(|| LinuxArch::host().filter(|_| bundled_sdk().is_some()))
}

/// What building Windows apps on a Mac needs from the Windows build of
/// Tessel: its runtime library (MinGW) and the Windows libraries it links
/// with (`sdk/`). They aren't in the Mac's package (most people never need
/// them): they're downloaded the first time, once for each version of
/// Tessel, into `windows/<version>/` in Tessel's folder. TESSEL_WINDOWS_PARTS
/// names a folder that has them instead.
fn windows_parts() -> Result<PathBuf, String> {
    let has = |d: &Path| d.join("libtessel_runtime.a").is_file() && d.join("sdk").join("crt2.o").is_file();
    if let Some(d) = std::env::var_os("TESSEL_WINDOWS_PARTS").map(PathBuf::from) {
        return if has(&d) { Ok(d) } else { Err(format!("TESSEL_WINDOWS_PARTS: `{}` has no libtessel_runtime.a and sdk/", d.display())) };
    }
    let package = format!("tessel-v{}-windows-x64-parts.tar.gz", tessel_compiler::VERSION);
    download_parts("Windows apps", &PathBuf::from("windows"), &package, has)
}

/// What building Linux programs needs: the runtime library and, in `sdk/`,
/// the C library's files programs are linked against (see
/// install/linux-parts.sh). Downloaded the first time, like the Windows
/// parts, into `linux-x64/<version>/` (or `linux-arm64/`) in Tessel's
/// folder; on Linux, Tessel's own package has them for its kind of computer.
/// TESSEL_LINUX_PARTS names a folder that has them instead.
fn linux_parts(arch: LinuxArch) -> Result<PathBuf, String> {
    let has = |d: &Path| d.join("libtessel_runtime.a").is_file() && d.join("sdk").join("Scrt1.o").is_file();
    if let Some(d) = std::env::var_os("TESSEL_LINUX_PARTS").map(PathBuf::from) {
        return if has(&d) { Ok(d) } else { Err(format!("TESSEL_LINUX_PARTS: `{}` has no libtessel_runtime.a and sdk/", d.display())) };
    }
    if LinuxArch::host() == Some(arch) {
        if let Some(dir) = bundled_sdk().as_deref().and_then(Path::parent).filter(|d| has(d)) {
            return Ok(dir.to_path_buf());
        }
    }
    let package = format!("tessel-v{}-{}-parts.tar.gz", tessel_compiler::VERSION, arch.package());
    download_parts("Linux programs", &PathBuf::from(arch.package()), &package, has)
}

/// Downloads `package` from this version's release, once, into
/// `<folder>/<version>/` in Tessel's folder. `what` says what it's for.
fn download_parts(what: &str, folder: &Path, package: &str, has: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    let dir = update::home()?.join(folder).join(tessel_compiler::VERSION);
    if has(&dir) {
        return Ok(dir);
    }
    eprintln!("Getting what {what} are built with (once for each version of Tessel)…");
    let version = format!("v{}", tessel_compiler::VERSION);
    let staging = dir.with_extension("download");
    let _ = std::fs::remove_dir_all(&staging);
    update::fetch_part(&version, package, &staging).map_err(|e| format!("can't get what {what} are built with: {e}"))?;
    let _ = std::fs::remove_file(staging.join(package));
    if !has(&staging) {
        return Err(format!("`{package}` doesn't have what {what} are built with"));
    }
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // (Another `tessel` may have put them there meanwhile: as good.)
    if std::fs::rename(&staging, &dir).is_err() && !has(&dir) {
        return Err(format!("can't write {}", dir.display()));
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(dir)
}

/// File name of the runtime static library on this platform.
const RUNTIME_LIB: &str = if cfg!(target_env = "msvc") { "tessel_runtime.lib" } else { "libtessel_runtime.a" };

/// The runtime library, found next to the `tessel` executable.
fn runtime_lib() -> Result<PathBuf, String> {
    if cross_windows() {
        return Ok(windows_parts()?.join("libtessel_runtime.a"));
    }
    if let Some(arch) = cross_linux() {
        return Ok(linux_parts(arch)?.join("libtessel_runtime.a"));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // `tessel` may be a symlink (e.g. in /usr/local/bin) to the real one.
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    // With the built-in linker, Windows apps use the MinGW build of the runtime.
    let name = if cfg!(windows) && bundled_sdk().is_some() { "libtessel_runtime.a" } else { RUNTIME_LIB };
    let lib = exe.with_file_name(name);
    if lib.exists() {
        Ok(lib)
    } else {
        Err(format!("can't find the runtime library at `{}`; run `cargo build` in the tessel repository", lib.display()))
    }
}

/// Compiles and links a program. Returns the `app`'s name, if it has one.
fn build(path: &Path, out: &Path) -> Result<Option<AppInfo>, ExitCode> {
    let (mut sources, _) = load(path)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("tessel: can't create `{}`: {e}", parent.display());
            return Err(ExitCode::FAILURE);
        }
    }
    build_sources(&mut sources, out, Some(path))
}

/// What a bundle says about the app: its name, and the file extensions it
/// opens (`app Name(documentTypes: […])`).
struct AppInfo {
    name: String,
    document_types: Vec<String>,
}

impl AppInfo {
    fn of(program: &tessel_compiler::ast::Program) -> Option<AppInfo> {
        use tessel_compiler::ast::{ExprKind, Item, StrPart};
        let app = program.items.iter().find_map(|i| match i {
            Item::App(a) => Some(a),
            _ => None,
        })?;
        // (The checker makes sure the list is written out.)
        let types = app.args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "documentTypes"));
        let document_types = match types.map(|a| &a.value.kind) {
            Some(ExprKind::List(items)) => items
                .iter()
                .filter_map(|e| match &e.kind {
                    ExprKind::Str(parts) => match parts.as_slice() {
                        [StrPart::Text(t)] => Some(t.clone()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(AppInfo { name: app.name.name.clone(), document_types })
    }
}

/// `program` is where the sources are from, for the app's icon (see `icon::Icon::of`).
fn build_sources(sources: &mut SourceMap, out: &Path, program: Option<&Path>) -> Result<Option<AppInfo>, ExitCode> {
    let analysis = tessel_compiler::analyze(sources, true);
    if !analysis.diags.is_empty() {
        report(&analysis.diags.list, sources);
        return Err(ExitCode::FAILURE);
    }
    let fail = |msg: String| {
        eprintln!("tessel: {msg}");
        ExitCode::FAILURE
    };
    let runtime = runtime_lib().map_err(fail)?;
    let obj = std::env::temp_dir().join(format!("tessel-{}.o", std::process::id()));
    let compiled = if DEBUG_BUILD.load(std::sync::atomic::Ordering::Relaxed) {
        codegen::compile_debug(&analysis.program, &analysis.checked, sources, &obj, target_triple().as_deref())
    } else {
        codegen::compile(&analysis.program, &analysis.checked, sources, &obj, true, target_triple().as_deref())
    };
    if let Err(diags) = compiled {
        report(&diags, sources);
        return Err(ExitCode::FAILURE);
    }
    let app = AppInfo::of(&analysis.program);
    let app_name = app.as_ref().map(|a| a.name.clone());
    let found = program.and_then(|p| manifest::find(p).ok().flatten());
    // On Windows, an app's icon and details are linked into its .exe (a
    // program's too, when its manifest has them).
    let windows = target_triple().map_or(cfg!(windows), |t| t.contains("windows"));
    let resources = (windows && (app_name.is_some() || found.is_some())).then(|| obj.with_extension("res"));
    let linked = match &resources {
        Some(res) => icon::Icon::of_program(program, manifest::icon_path(found.as_ref()).as_deref())
            .and_then(|icon| {
                let mut bytes = icon.windows_resources();
                // The icons of the app's own document types (see `document_icon_group`).
                let info = found.as_ref().map(|f| f.manifest.app.clone()).unwrap_or_default();
                for (i, d) in documents(&info, app.as_ref()).iter().enumerate() {
                    if let (Some(group), Some(file)) = (document_icon_group(i, d), manifest::document_icon(found.as_ref(), d)) {
                        icon::Icon::of_document(&file)?.windows_icon(&mut bytes, group);
                    }
                }
                bytes.extend(icon::version_resource(&version_info(found.as_ref(), app_name.as_deref(), program, out)));
                std::fs::write(res, bytes).map_err(|e| format!("can't write `{}`: {e}", res.display()))
            })
            .and_then(|()| link(&obj, &runtime, out, app_name.is_some(), Some(res))),
        None => link(&obj, &runtime, out, app_name.is_some(), None),
    };
    let _ = std::fs::remove_file(&obj);
    if let Some(res) = &resources {
        let _ = std::fs::remove_file(res);
    }
    linked.map_err(fail)?;
    Ok(app)
}

/// The target to compile for: this computer (`None`), except that Windows
/// apps linked by the built-in linker use the MinGW runtime. TESSEL_TARGET
/// overrides it, for cross-compiling tests.
fn target_triple() -> Option<String> {
    if let Ok(t) = std::env::var("TESSEL_TARGET") {
        return Some(t);
    }
    if cross_windows() {
        return Some("x86_64-pc-windows-gnu".to_string());
    }
    if let Some(arch) = cross_linux() {
        return Some(arch.triple().to_string());
    }
    (cfg!(windows) && bundled_sdk().is_some()).then(|| "x86_64-pc-windows-gnu".to_string())
}

/// Links a compiled program with the runtime: with the built-in linker when
/// this `tessel` has one, otherwise with the system's. `resources` is a
/// Windows resource file (the app's icon) to link in.
fn link(obj: &Path, runtime: &Path, out: &Path, gui: bool, resources: Option<&Path>) -> Result<(), String> {
    if cross_windows() {
        return bundled::link(obj, runtime, out, &windows_parts()?.join("sdk"), gui, resources);
    }
    if let Some(arch) = cross_linux() {
        return bundled::link(obj, runtime, out, &linux_parts(arch)?.join("sdk"), gui, resources);
    }
    if let Some(sdk) = bundled_sdk() {
        return bundled::link(obj, runtime, out, &sdk, gui, resources);
    }
    let output = linker(obj, runtime, out, gui, resources)?.output().map_err(|e| format!("can't run the system linker: {e}"))?;
    if !output.status.success() {
        // MSVC's link.exe reports errors on stdout.
        let details = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return Err(format!("linking failed ({}):\n{}", output.status, details.trim()));
    }
    Ok(())
}

/// The system library stubs the built-in linker links against (`sdk/`, next
/// to `tessel` in release packages). `None` if this `tessel` has no built-in
/// linker, the stubs are missing, or TESSEL_LINKER=system asks for the system's.
fn bundled_sdk() -> Option<PathBuf> {
    if !cfg!(feature = "bundled-linker") || std::env::var_os("TESSEL_LINKER").is_some_and(|v| v == "system") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let sdk = exe.with_file_name("sdk");
    sdk.is_dir().then_some(sdk)
}

#[cfg(not(feature = "bundled-linker"))]
mod bundled {
    use std::path::Path;

    pub fn link(_: &Path, _: &Path, _: &Path, _: &Path, _: bool, _: Option<&Path>) -> Result<(), String> {
        unreachable!("bundled_sdk() is None without the bundled-linker feature")
    }
}

/// LLVM's linker, lld, built into `tessel` (see build.rs and lld.cpp).
#[cfg(feature = "bundled-linker")]
mod bundled {
    use std::ffi::{CStr, CString, c_char, c_int};
    use std::path::Path;

    unsafe extern "C" {
        fn tessel_lld_link(args: *const *const c_char, count: c_int, output: *mut *mut c_char) -> c_int;
        fn tessel_lld_free(output: *mut c_char);
    }

    pub fn link(obj: &Path, runtime: &Path, out: &Path, sdk: &Path, gui: bool, resources: Option<&Path>) -> Result<(), String> {
        // (On a Mac, a Windows app for `tessel build --windows`.)
        let args = if let Some(arch) = super::linux_target() {
            elf_args(obj, runtime, out, sdk, arch)
        } else if super::cross_windows() || cfg!(windows) {
            mingw_args(obj, runtime, out, sdk, gui, resources)
        } else {
            #[cfg(target_os = "macos")]
            let args = macos_args(obj, runtime, out, sdk)?;
            #[cfg(not(target_os = "macos"))]
            let args = Vec::new();
            args
        };
        let args: Vec<CString> = args.into_iter().map(|a| CString::new(a).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
        let ptrs: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        let mut output: *mut c_char = std::ptr::null_mut();
        let code = unsafe { tessel_lld_link(ptrs.as_ptr(), ptrs.len() as c_int, &mut output) };
        let messages = if output.is_null() {
            String::new()
        } else {
            let text = unsafe { CStr::from_ptr(output) }.to_string_lossy().into_owned();
            unsafe { tessel_lld_free(output) };
            text
        };
        if code != 0 {
            return Err(format!("linking failed:\n{}", messages.trim()));
        }
        Ok(())
    }

    /// ld64.lld arguments: the program, the runtime, and every system
    /// library in the stub SDK (their stubs list only what Tessel apps use).
    #[cfg(target_os = "macos")]
    fn macos_args(obj: &Path, runtime: &Path, out: &Path, sdk: &Path) -> Result<Vec<String>, String> {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let sdk_version = std::fs::read_to_string(sdk.join("SDKVersion")).unwrap_or_else(|_| "11.0".into());
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
        let mut args: Vec<String> = ["ld64.lld", "-arch", arch, "-platform_version", "macos", "11.0", sdk_version.trim()]
            .map(String::from)
            .to_vec();
        args.extend(["-syslibroot".into(), path(sdk), "-o".into(), path(out), path(obj), path(runtime)]);
        // No local symbol names or debug information: smaller apps.
        args.extend(["-dead_strip", "-x", "-S"].map(String::from));
        let list = |dir: &Path| -> Result<Vec<String>, String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .map_err(|e| format!("can't read the linker stubs in `{}`: {e}", dir.display()))?
                .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect();
            names.sort();
            Ok(names)
        };
        for lib in list(&sdk.join("usr/lib"))? {
            if let Some(name) = lib.strip_prefix("lib").and_then(|l| l.strip_suffix(".tbd")) {
                args.push(format!("-l{name}"));
            }
        }
        for framework in list(&sdk.join("System/Library/Frameworks"))? {
            if let Some(name) = framework.strip_suffix(".framework") {
                args.extend(["-framework".into(), name.into()]);
            }
        }
        Ok(args)
    }

    /// ld.lld arguments for a Linux program: the program and the runtime
    /// with glibc's and GCC's files from `sdk/` (see install/linux-parts.sh),
    /// in the order gcc uses. The program runs with the system's glibc,
    /// 2.28 or newer.
    fn elf_args(obj: &Path, runtime: &Path, out: &Path, sdk: &Path, arch: super::LinuxArch) -> Vec<String> {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let file = |name: &str| path(&sdk.join(name));
        let (emulation, loader) = match arch {
            super::LinuxArch::X64 => ("elf_x86_64", "/lib64/ld-linux-x86-64.so.2"),
            super::LinuxArch::Arm64 => ("aarch64linux", "/lib/ld-linux-aarch64.so.1"),
        };
        let mut args: Vec<String> = ["ld.lld", "-m", emulation, "-pie", "--hash-style=gnu", "--build-id", "--eh-frame-hdr"]
            .map(String::from)
            .to_vec();
        args.extend(["-z", "relro", "-z", "now", "-z", "noexecstack", "-dynamic-linker", loader].map(String::from));
        // No symbols or debug information, and none of the runtime the
        // program doesn't use: much smaller programs.
        args.extend(["--strip-all".into(), "--gc-sections".into()]);
        args.extend(["-o".into(), path(out), file("Scrt1.o"), file("crti.o"), file("crtbeginS.o")]);
        args.extend([path(obj), path(runtime)]);
        // Shared libraries only where something is used from them.
        args.push("--as-needed".into());
        for lib in ["libgcc_s.so.1", "libutil.so.1", "librt.so.1", "libpthread.so.0", "libm.so.6", "libdl.so.2", "libc.so.6"] {
            args.push(file(lib));
        }
        let loader_file = Path::new(loader).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        args.extend([file("libc_nonshared.a"), file("libpthread_nonshared.a"), file(&loader_file), file("libgcc.a")]);
        args.extend([file("crtendS.o"), file("crtn.o")]);
        args
    }

    /// ld.lld arguments in MinGW mode (Windows): the program and the runtime
    /// with MinGW-w64's C runtime and Windows import libraries from `sdk/`,
    /// in the order clang's MinGW driver uses.
    fn mingw_args(obj: &Path, runtime: &Path, out: &Path, sdk: &Path, gui: bool, resources: Option<&Path>) -> Vec<String> {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let file = |name: &str| path(&sdk.join(name));
        let mut args: Vec<String> = vec!["ld.lld".into(), "-m".into(), "i386pep".into()];
        args.extend(["--subsystem".into(), if gui { "windows" } else { "console" }.into()]);
        // No debug information, and none of the runtime the app doesn't
        // use (as -dead_strip on macOS): much smaller apps.
        args.extend(["--strip-all".into(), "--gc-sections".into()]);
        args.extend(["-o".into(), path(out), file("crt2.o"), file("crtbegin.o")]);
        args.push(format!("-L{}", path(sdk)));
        args.extend([path(obj), path(runtime)]);
        args.extend(resources.map(path));
        args.extend(super::WINDOWS_LIBS.iter().map(|l| format!("-l{l}")));
        let builtins = file("libclang_rt.builtins-x86_64.a");
        for _ in 0..2 {
            args.extend(["-lunwind", "-lmingw32"].map(String::from));
            args.push(builtins.clone());
            args.extend(["-lunwind", "-lmoldname", "-lmingwex", "-lmsvcrt", "-lkernel32"].map(String::from));
        }
        args.push(file("crtend.o"));
        args
    }
}

/// Wraps a built app in a platform app bundle. On macOS: `Name.app`, next
/// to the executable (which moves inside it), with the icon of `program`
/// (see `icon::Icon::of`). Returns the bundle's path.
/// What a Windows `.exe` tells of itself: the manifest's `[app]`, with the
/// same defaults as `appInfo()`.
fn version_info(found: Option<&manifest::Found>, app_name: Option<&str>, program: Option<&Path>, out: &Path) -> icon::VersionInfo {
    let app = found.map(|f| f.manifest.app.clone()).unwrap_or_default();
    let stem = program.and_then(|p| p.canonicalize().ok()).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));
    icon::VersionInfo {
        name: app.name.or(app_name.map(str::to_string)).or(stem).unwrap_or_default(),
        version: app.version.unwrap_or_else(|| "1.0".into()),
        description: app.description.unwrap_or_default(),
        author: app.author.unwrap_or_default(),
        copyright: app.copyright.unwrap_or_default(),
        file_name: out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

/// The app's bundles: on macOS, `Name.app`; on Windows, its installer; on
/// Linux, its AppImage and .deb.
fn make_bundle(exe: &Path, app: Option<&AppInfo>, program: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    if cfg!(windows) && cross_linux().is_none() || cross_windows() {
        return make_installer(exe, app, program).map(|p| vec![p]);
    }
    if let Some(arch) = cross_linux().or_else(LinuxArch::host) {
        return make_linux_packages(exe, app, program, arch);
    }
    if !cfg!(target_os = "macos") {
        return Ok(vec![exe.to_path_buf()]);
    }
    let found = program.and_then(|p| manifest::find(p).ok().flatten());
    let info = found.as_ref().map(|f| f.manifest.app.clone()).unwrap_or_default();
    let icon = icon::Icon::of_program(program, manifest::icon_path(found.as_ref()).as_deref())?;
    let files = assets::of_program(program, found.as_ref())?;
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let name = info.name.as_deref().unwrap_or(app.map_or(stem, |a| a.name.as_str()));
    let bundle = exe.with_file_name(format!("{name}.app"));
    let contents = bundle.join("Contents");
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle).map_err(|e| format!("can't replace `{}`: {e}", bundle.display()))?;
    }
    for folder in ["MacOS", "Resources"] {
        std::fs::create_dir_all(contents.join(folder)).map_err(|e| format!("can't create `{}`: {e}", bundle.display()))?;
    }
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let id = escape(&info.id.clone().unwrap_or_else(|| tessel_compiler::default_app_id(name)));
    let version = escape(info.version.as_deref().unwrap_or("1.0"));
    let build = info.build.as_deref().map_or(version.clone(), escape);
    // Each owned type's icon: its own, or the app's.
    let mut kinds = Vec::new();
    for (i, d) in documents(&info, app).into_iter().enumerate() {
        let icon = match manifest::document_icon(found.as_ref(), &d).filter(|_| d.owned) {
            Some(file) => {
                let icns = icon::Icon::of_document(&file)?.icns();
                let name = format!("Document{}", i + 1);
                std::fs::write(contents.join("Resources").join(format!("{name}.icns")), icns)
                    .map_err(|e| format!("can't write a document icon: {e}"))?;
                name
            }
            None => "AppIcon".to_string(),
        };
        kinds.push((d, icon));
    }
    let mut extra = document_types_plist(&kinds, &id);
    if let Some(c) = &info.copyright {
        extra.push_str(&format!("\n    <key>NSHumanReadableCopyright</key><string>{}</string>", escape(c)));
    }
    if let Some(c) = info.category_type() {
        extra.push_str(&format!("\n    <key>LSApplicationCategoryType</key><string>{}</string>", escape(&c)));
    }
    let name_xml = escape(name);
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>{name_xml}</string>
    <key>CFBundleDisplayName</key><string>{name_xml}</string>
    <key>CFBundleExecutable</key><string>{name_xml}</string>
    <key>CFBundleIdentifier</key><string>{id}</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>CFBundleVersion</key><string>{build}</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>{extra}
</dict>
</plist>
"#
    );
    std::fs::write(contents.join("Info.plist"), plist).map_err(|e| format!("can't write Info.plist: {e}"))?;
    std::fs::write(contents.join("Resources/AppIcon.icns"), icon.icns()).map_err(|e| format!("can't write the app's icon: {e}"))?;
    // The files that come with it, where `appFolder()` is in an app.
    assets::copy_into(&files, &contents.join("Resources"))?;
    // Last, so a bundle with its executable is a complete one.
    std::fs::rename(exe, contents.join("MacOS").join(name)).map_err(|e| format!("can't move the executable into the bundle: {e}"))?;
    Ok(vec![bundle])
}

/// A Linux app's AppImage and .deb, next to its program, which is removed
/// once they hold it.
fn make_linux_packages(exe: &Path, app: Option<&AppInfo>, program: Option<&Path>, arch: LinuxArch) -> Result<Vec<PathBuf>, String> {
    let found = program.and_then(|p| manifest::find(p).ok().flatten());
    let info = found.as_ref().map(|f| f.manifest.app.clone()).unwrap_or_default();
    let icon = icon::Icon::of_program(program, manifest::icon_path(found.as_ref()).as_deref())?;
    let mut files = Vec::new();
    for a in assets::of_program(program, found.as_ref())? {
        let bytes = std::fs::read(&a.source).map_err(|e| format!("can't read `{}`: {e}", a.source.display()))?;
        files.push((a.path, bytes));
    }
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let name = info.name.clone().unwrap_or_else(|| app.map_or(stem, |a| a.name.as_str()).to_string());
    let id = info.id.clone().unwrap_or_else(|| tessel_compiler::default_app_id(&name));
    let mut types = Vec::new();
    for d in documents(&info, app) {
        let icon = match manifest::document_icon(found.as_ref(), &d).filter(|_| d.owned) {
            Some(file) => Some(icon::Icon::of_document(&file)?),
            None => None,
        };
        types.push((d, icon));
    }
    let packaged = linux_bundle::App {
        name: &name,
        id: &id,
        version: info.version.as_deref().unwrap_or("1.0"),
        description: info.description.as_deref().unwrap_or(""),
        author: info.author.as_deref().unwrap_or(""),
        email: info.email.as_deref().unwrap_or(""),
        category: info.category.as_deref(),
        icon: &icon,
        documents: types,
        assets: files,
        arch: match arch {
            LinuxArch::X64 => "x86_64",
            LinuxArch::Arm64 => "aarch64",
        },
    };
    let runtime = linux_parts(arch)?.join("sdk").join("appimage-runtime");
    let made = linux_bundle::make(exe, &packaged, &runtime)?;
    let _ = std::fs::remove_file(exe);
    Ok(made)
}

/// The installer of a Windows app: `<Name> Setup.exe` next to the
/// executable, which moves inside it (see `setup`). Returns its path.
fn make_installer(exe: &Path, app: Option<&AppInfo>, program: Option<&Path>) -> Result<PathBuf, String> {
    let found = program.and_then(|p| manifest::find(p).ok().flatten());
    let info = found.as_ref().map(|f| f.manifest.app.clone()).unwrap_or_default();
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let name = info.name.clone().unwrap_or_else(|| app.map_or(stem, |a| a.name.as_str()).to_string());
    let setup_exe = exe.with_file_name(setup::file_name(&name));
    let package = setup::Package {
        id: info.id.clone().unwrap_or_else(|| tessel_compiler::default_app_id(&name)),
        version: info.version.clone().unwrap_or_else(|| "1.0".into()),
        publisher: info.author.clone().unwrap_or_default(),
        exe: format!("{}.exe", setup::file_name(&name).trim_end_matches(" Setup.exe")),
        documents: documents(&info, app)
            .iter()
            .enumerate()
            .map(|(i, d)| setup::DocumentType {
                name: document_name(d),
                extensions: d.extensions.clone(),
                owned: d.owned,
                icon: document_icon_group(i, d),
            })
            .collect(),
        license: manifest::license_text(found.as_ref())?,
        name,
    };
    let bytes = std::fs::read(exe).map_err(|e| format!("can't read `{}`: {e}", exe.display()))?;
    let mut files = Vec::new();
    for a in assets::of_program(program, found.as_ref())? {
        let bytes = std::fs::read(&a.source).map_err(|e| format!("can't read `{}`: {e}", a.source.display()))?;
        files.push((a.path, bytes));
    }
    let icon = icon::Icon::of_program(program, manifest::icon_path(found.as_ref()).as_deref())?;
    let mut version = version_info(found.as_ref(), Some(&package.name), program, &setup_exe);
    version.description = format!("{} Setup", package.name);
    let mut resources = icon.windows_resources();
    resources.extend(icon::version_resource(&version));
    resources.extend(setup::resources(&package, &bytes, &files));

    let obj = std::env::temp_dir().join(format!("tessel-setup-{}.o", std::process::id()));
    let res = obj.with_extension("res");
    let linked = codegen::compile_entry(setup::ENTRY, &obj, target_triple().as_deref())
        .and_then(|()| std::fs::write(&res, resources).map_err(|e| format!("can't write `{}`: {e}", res.display())))
        .and_then(|()| link(&obj, &runtime_lib()?, &setup_exe, true, Some(&res)));
    let _ = std::fs::remove_file(&obj);
    let _ = std::fs::remove_file(&res);
    linked.map_err(|e| format!("can't make the installer: {e}"))?;
    // (The app is inside the installer now.)
    let _ = std::fs::remove_file(exe);
    Ok(setup_exe)
}

/// The kinds of documents an app opens: the manifest's, and the code's
/// `documentTypes:`.
fn documents(info: &manifest::App, app: Option<&AppInfo>) -> Vec<manifest::Document> {
    let mut documents: Vec<manifest::Document> = info.documents.clone();
    for ext in app.map_or(&[][..], |a| a.document_types.as_slice()) {
        if !documents.iter().any(|d| d.extensions.contains(ext)) {
            documents.push(manifest::Document { name: None, extensions: vec![ext.clone()], role: None, owned: false, icon: None });
        }
    }
    documents
}

/// A document type's name: its `name`, or "NOTE file" for `.note`.
fn document_name(d: &manifest::Document) -> String {
    d.name.clone().unwrap_or_else(|| format!("{} file", d.extensions.first().map_or(String::new(), |e| e.to_uppercase())))
}

/// The icon group of document type `i` in a Windows app's `.exe`, when it
/// has an icon of its own (the app's icon is group 1).
fn document_icon_group(i: usize, d: &manifest::Document) -> Option<u16> {
    (d.owned && d.icon.is_some()).then(|| 2 + i as u16)
}

/// The identifier macOS knows an owned document type by: the app's, and
/// the type's first extension (`com.example.notes.note`).
fn document_uti(app_id: &str, d: &manifest::Document) -> String {
    let ext: String = d.extensions.first().map_or("document".into(), |e| {
        e.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '-' }).collect()
    });
    format!("{app_id}.{ext}")
}

/// `CFBundleDocumentTypes` for an app that opens these kinds of files, each
/// with the name of its icon file in the bundle's Resources (for the owned
/// ones): Finder offers it in "Open With". The owned types are declared as
/// the app's (`UTExportedTypeDeclarations`), with their icons, so their
/// files open with it and look like its documents.
fn document_types_plist(documents: &[(manifest::Document, String)], app_id: &str) -> String {
    if documents.is_empty() {
        return String::new();
    }
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::from("\n    <key>CFBundleDocumentTypes</key>\n    <array>");
    let mut exported = String::new();
    for (d, icon) in documents {
        let name = escape(&document_name(d));
        let role = if d.role.as_deref() == Some("viewer") { "Viewer" } else { "Editor" };
        let extensions: String = d.extensions.iter().map(|e| format!("<string>{}</string>", escape(e))).collect();
        let owned = if d.owned {
            let uti = escape(&document_uti(app_id, d));
            let icon = escape(icon);
            exported.push_str(&format!(
                "\n        <dict>\n            <key>UTTypeIdentifier</key><string>{uti}</string>\n            <key>UTTypeDescription</key><string>{name}</string>\n            <key>UTTypeConformsTo</key><array><string>public.data</string><string>public.content</string></array>\n            <key>UTTypeIconFile</key><string>{icon}</string>\n            <key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array>{extensions}</array></dict>\n        </dict>"
            ));
            format!("\n            <key>LSItemContentTypes</key><array><string>{uti}</string></array>\n            <key>CFBundleTypeIconFile</key><string>{icon}</string>")
        } else {
            String::new()
        };
        let rank = if d.owned { "Owner" } else { "Alternate" };
        out.push_str(&format!(
            "\n        <dict>\n            <key>CFBundleTypeName</key><string>{name}</string>\n            <key>CFBundleTypeRole</key><string>{role}</string>\n            <key>LSHandlerRank</key><string>{rank}</string>\n            <key>CFBundleTypeExtensions</key><array>{extensions}</array>{owned}\n        </dict>"
        ));
    }
    out.push_str("\n    </array>");
    if !exported.is_empty() {
        out.push_str(&format!("\n    <key>UTExportedTypeDeclarations</key>\n    <array>{exported}\n    </array>"));
    }
    out
}

/// The command that links the program's object file with the runtime.
fn linker(obj: &Path, runtime: &Path, out: &Path, gui: bool, resources: Option<&Path>) -> Result<Command, String> {
    if cfg!(target_env = "msvc") {
        // MSVC's link.exe, found the way Rust finds it (Visual Studio Build Tools).
        let target = if cfg!(target_arch = "aarch64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" };
        let mut cmd = cc::windows_registry::find(target, "link.exe")
            .ok_or("can't find the MSVC linker (link.exe); install Visual Studio Build Tools with the C++ workload")?;
        cmd.arg("/NOLOGO").arg(obj).arg(runtime).args(resources).args(platform_link_args());
        if gui {
            // A window app: no console window next to it.
            cmd.args(["/SUBSYSTEM:WINDOWS", "/ENTRY:mainCRTStartup"]);
        }
        cmd.arg(format!("/OUT:{}", out.display()));
        Ok(cmd)
    } else {
        let mut cmd = Command::new("cc");
        cmd.arg(obj).arg(runtime).args(platform_link_args()).arg("-o").arg(out);
        Ok(cmd)
    }
}

/// Windows libraries the runtime needs (windowing, drawing, fonts, networking).
const WINDOWS_LIBS: &[&str] = &[
    "kernel32", "advapi32", "bcrypt", "ntdll", "userenv", "ws2_32", "synchronization", "user32", "gdi32", "ole32",
    "oleaut32", "shell32", "uuid", "dwmapi", "uxtheme", "imm32", "comctl32", "winmm", "dxgi", "d3d12", "d3dcompiler",
    "opengl32", "propsys", "runtimeobject", "secur32", "crypt32", "ncrypt", "dbghelp", "pathcch",
    // Network interfaces (localAddresses, through if-addrs).
    "iphlpapi",
    // The Windows renderer: Direct2D, DirectWrite, WIC.
    "d2d1", "dwrite", "windowscodecs",
];

/// System libraries the runtime needs (windowing, GPU, fonts, networking).
fn platform_link_args() -> Vec<String> {
    if cfg!(windows) {
        return WINDOWS_LIBS.iter().map(|l| format!("{l}.lib")).collect();
    }
    if cfg!(target_os = "macos") {
        let frameworks = [
            "AppKit", "ApplicationServices", "Carbon", "CoreFoundation", "CoreGraphics", "CoreText", "CoreVideo",
            "Foundation", "ImageIO", "Metal", "QuartzCore",
        ];
        let mut args: Vec<String> = frameworks.iter().flat_map(|f| ["-framework".to_string(), f.to_string()]).collect();
        args.extend(["-lobjc", "-liconv", "-Wl,-dead_strip", "-Wl,-x", "-Wl,-S", "-mmacosx-version-min=11.0"].map(String::from));
        args
    } else {
        LINUX_LINK_ARGS.iter().map(|a| a.to_string()).collect()
    }
}

/// What a Linux program links with besides the runtime: glibc's parts, and
/// libgcc_s for unwinding. (Windows, the GPU and fonts are loaded as the
/// program runs, so a command-line program needs nothing more.)
const LINUX_LINK_ARGS: &[&str] =
    &["-Wl,--gc-sections", "-Wl,--as-needed", "-lgcc_s", "-lutil", "-lrt", "-lpthread", "-lm", "-ldl", "-lc"];

/// Opens the IDE on `folder`, compiling it first if this version of Tessel
/// hasn't yet (it's cached until the IDE or `tessel` itself changes).
fn ide(folder: &Path) -> ExitCode {
    let Ok(folder) = folder.canonicalize() else {
        eprintln!("tessel: `{}` doesn't exist", folder.display());
        return ExitCode::FAILURE;
    };
    let me = std::env::current_exe().ok();
    let stamp = me.as_ref().and_then(|m| m.metadata().ok()?.modified().ok());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&(IDE_SOURCES, tessel_compiler::VERSION, stamp), &mut h);
    let dir = std::env::temp_dir().join(format!("tessel-ide-{:016x}", std::hash::Hasher::finish(&h)));
    // On macOS the IDE is an app bundle, which gives it its icon in the Dock;
    // on Windows the icon is in the .exe.
    let exe = if cfg!(target_os = "macos") {
        dir.join("Tessel.app/Contents/MacOS/Tessel")
    } else {
        dir.join(format!("Tessel{}", std::env::consts::EXE_SUFFIX))
    };
    if !exe.exists() {
        eprintln!("tessel: preparing the IDE (first run only)…");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("tessel: can't create `{}`: {e}", dir.display());
            return ExitCode::FAILURE;
        }
        let mut sources = SourceMap::new();
        for (name, text) in IDE_SOURCES {
            sources.add(format!("ide/{name}"), *text);
        }
        let tmp = dir.join(format!("building{}", std::env::consts::EXE_SUFFIX));
        if let Err(code) = build_sources(&mut sources, &tmp, None) {
            return code;
        }
        let installed = if cfg!(target_os = "macos") {
            let app = AppInfo { name: "Tessel".into(), document_types: Vec::new() };
            make_bundle(&tmp, Some(&app), None).map(drop)
        } else {
            std::fs::rename(&tmp, &exe).map_err(|e| e.to_string())
        };
        if let Err(e) = installed {
            eprintln!("tessel: can't install the IDE: {e}");
            return ExitCode::FAILURE;
        }
    }
    // The documentation, next to the IDE.
    let docs = dir.join("docs");
    if !docs.join("index.txt").exists() {
        if let Err(e) = write_docs(&docs) {
            eprintln!("tessel: can't write the documentation to `{}`: {e}", docs.display());
        }
    }
    let mut cmd = Command::new(&exe);
    cmd.env("TESSEL_PROJECT", &folder);
    cmd.env("TESSEL_DOCS", &docs);
    if let Some(me) = me {
        cmd.env("TESSEL_EXE", me);
    }
    match cmd.status() {
        Ok(s) => ExitCode::from(s.code().unwrap_or(0) as u8),
        Err(e) => {
            eprintln!("tessel: can't start the IDE: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Tells a program `tessel` builds and starts where its source is, for
/// `appPath()` and `appFolder()`: `exe` is the executable that runs it.
pub(crate) fn program_env(cmd: &mut Command, exe: &Path, path: &Path) {
    cmd.env("TESSEL_RUN_EXE", exe);
    cmd.env("TESSEL_RUN_SOURCE", source_path(path));
}

/// The program's source as a full path. (Not `canonicalize`, which on
/// Windows gives `\\?\C:\…`.)
pub(crate) fn source_path(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // `run ../proj` and `run .`: without the `..` and `.` parts.
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn run(path: &Path, program_args: &[String]) -> ExitCode {
    let exe = std::env::temp_dir().join(format!("tessel-run-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX));
    if let Err(code) = build(path, &exe) {
        return code;
    }
    // Programs can find the `tessel` command through TESSEL_EXE (the IDE does).
    let mut cmd = Command::new(&exe);
    cmd.args(program_args);
    if let Ok(me) = std::env::current_exe() {
        cmd.env("TESSEL_EXE", me);
    }
    program_env(&mut cmd, &exe, path);
    let status = cmd.spawn().and_then(|mut child| {
        pass_signals_to(child.id());
        child.wait()
    });
    let _ = std::fs::remove_file(&exe);
    match status {
        Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("tessel: can't start the program: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The program `tessel run` started, for `pass_signal`.
#[cfg(unix)]
static RUNNING: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn kill(pid: i32, signal: i32) -> i32;
}

#[cfg(unix)]
extern "C" fn pass_signal(signal: i32) {
    let pid = RUNNING.load(std::sync::atomic::Ordering::SeqCst);
    if pid > 0 {
        unsafe { kill(pid, signal) };
    }
}

/// Stopping `tessel run` (kill, a timeout, a closed terminal) stops the
/// program it runs too, instead of leaving it running on its own.
#[cfg(unix)]
fn pass_signals_to(child: u32) {
    const SIGHUP: i32 = 1;
    const SIGALRM: i32 = 14;
    const SIGTERM: i32 = 15;
    RUNNING.store(child as i32, std::sync::atomic::Ordering::SeqCst);
    let handler = pass_signal as extern "C" fn(i32) as usize;
    for s in [SIGHUP, SIGALRM, SIGTERM] {
        unsafe { signal(s, handler) };
    }
}

#[cfg(not(unix))]
fn pass_signals_to(_child: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every file of the IDE is built into `tessel`, and together they check.
    #[test]
    fn document_types_say_which_are_the_apps() {
        let doc = |ext: &str, owned: bool, icon: Option<&str>| manifest::Document {
            name: None,
            extensions: vec![ext.into()],
            role: None,
            owned,
            icon: icon.map(str::to_string),
        };
        let kinds = [
            (doc("note", true, Some("note.png")), "Document1".to_string()),
            (doc("csv", false, None), "AppIcon".to_string()),
        ];
        let plist = document_types_plist(&kinds, "com.example.notes");
        // The owned type: declared as the app's, with its icon.
        assert!(plist.contains("<key>LSHandlerRank</key><string>Owner</string>"));
        assert!(plist.contains("<key>LSItemContentTypes</key><array><string>com.example.notes.note</string></array>"));
        assert!(plist.contains("<key>CFBundleTypeIconFile</key><string>Document1</string>"));
        assert!(plist.contains("<key>UTTypeIdentifier</key><string>com.example.notes.note</string>"));
        assert_eq!(plist.matches("<key>UTTypeIdentifier</key>").count(), 1);
        // The other: only offered.
        assert!(plist.contains("<key>LSHandlerRank</key><string>Alternate</string>"));
        assert_eq!(document_icon_group(0, &kinds[0].0), Some(2));
        assert_eq!(document_icon_group(1, &kinds[1].0), None);
        assert_eq!(document_uti("a.b", &doc("my file", true, None)), "a.b.my-file");
    }

    #[test]
    fn ide_sources_are_complete() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ide");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tsl"))
            .collect();
        on_disk.sort();
        let mut embedded: Vec<String> = IDE_SOURCES.iter().map(|(n, _)| n.to_string()).collect();
        embedded.sort();
        assert_eq!(embedded, on_disk, "add new ide/ files to IDE_SOURCES");

        let mut sources = SourceMap::new();
        for (name, text) in IDE_SOURCES {
            sources.add(format!("ide/{name}"), *text);
        }
        let analysis = tessel_compiler::analyze(&mut sources, true);
        assert!(analysis.diags.is_empty(), "the IDE doesn't check: {:?}", analysis.diags.list);
    }
}
