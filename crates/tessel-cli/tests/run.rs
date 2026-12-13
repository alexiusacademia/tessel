//! Runs each `tests/run/*.tsl` program with `tessel run` and compares its
//! output with `<name>.out` (stdout) and `<name>.err` (stderr). A program
//! with a `.err` file must fail; one without must succeed with no stderr.
//! On macOS, every successful program is also checked for memory leaks.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

#[test]
fn run_programs() {
    let dir = repo().join("tests/run");
    let mut failures = Vec::new();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        // A program is a file, or a folder of files (with modules in it).
        .filter(|p| p.extension().is_some_and(|e| e == "tsl") || p.join("main.tsl").is_file())
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    for path in paths {
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        eprintln!("run_programs: {name}");
        let rel = if path.is_dir() { format!("tests/run/{name}") } else { format!("tests/run/{name}.tsl") };
        let exe = std::env::temp_dir().join(format!("tessel-test-{name}-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX));
        // (With TESSEL_TEST_DEBUG set, every program is built as `tessel
        // debug` builds it, and must do the same as otherwise.)
        let how: &[&str] = if std::env::var_os("TESSEL_TEST_DEBUG").is_some() { &["--debug"] } else { &[] };
        let built = Command::new(env!("CARGO_BIN_EXE_tessel"))
            .args(["build", &rel, "-o"])
            .arg(&exe)
            .args(how)
            .current_dir(repo())
            .output()
            .unwrap();
        if !built.status.success() {
            // A program meant not to build (a mistake in its tessel.toml) has
            // the error as its `.err`.
            if let Ok(expected) = std::fs::read_to_string(dir.join(format!("{name}.err"))) {
                let got = String::from_utf8_lossy(&built.stderr).replace('\\', "/").replace("\r\n", "\n");
                if got != expected {
                    failures.push(format!("{name}: the build's error differs\n--- expected\n{expected}--- got\n{got}"));
                }
                continue;
            }
            failures.push(format!(
                "{name}: build failed ({}):\n{}{}",
                built.status,
                String::from_utf8_lossy(&built.stdout),
                String::from_utf8_lossy(&built.stderr)
            ));
            continue;
        }
        let mut cmd = Command::new(&exe);
        cmd.current_dir(repo()).env("TESSEL_EXE", env!("CARGO_BIN_EXE_tessel"));
        // `<name>.env`: what the program finds in its environment (`NAME=value` lines).
        let env_file = std::fs::read_to_string(dir.join(format!("{name}.env"))).unwrap_or_default();
        let env: Vec<(&str, &str)> = env_file.lines().filter_map(|l| l.trim().split_once('=')).collect();
        cmd.envs(env.iter().copied());
        // UI apps run headless, driven by `<name>.script` (or
        // `<name>.linux.script` and the like, where what's on the screen
        // differs, as the fonts there).
        let own_script = dir.join(format!("{name}.{}.script", std::env::consts::OS));
        let script_file = if own_script.exists() { own_script } else { dir.join(format!("{name}.script")) };
        if let Ok(script) = std::fs::read_to_string(script_file) {
            cmd.env("TESSEL_SCRIPT", script);
        }
        // Programs that read input get `<name>.stdin` (and no input otherwise).
        let stdin = std::fs::read(dir.join(format!("{name}.stdin"))).unwrap_or_default();
        let out = run_with_input(&mut cmd, &stdin);
        // A GPU program (`gpu_…`) runs again on the CPU fallback, which must
        // print the same (see docs/gpu.md).
        if name.starts_with("gpu_") {
            // (and checks the WGSL made for the GPU, which a computer
            // without one, as CI, wouldn't otherwise).
            cmd.env("TESSEL_GPU", "cpu").env("TESSEL_GPU_CHECK", "1");
            let cpu = run_with_input(&mut cmd, &stdin);
            if cpu.stdout != out.stdout || cpu.status.code() != out.status.code() {
                failures.push(format!(
                    "{name}: the CPU fallback prints otherwise\n--- the GPU's\n{}--- the CPU's\n{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&cpu.stdout),
                    String::from_utf8_lossy(&cpu.stderr)
                ));
            }
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        // (Text is laid out by the system, so a program whose output has
        // text sizes in it may expect `<name>.macos.out` or
        // `<name>.windows.out` instead.)
        let own_out = dir.join(format!("{name}.{}.out", std::env::consts::OS));
        let out_file = if own_out.exists() { own_out } else { dir.join(format!("{name}.out")) };
        let expected_out = std::fs::read_to_string(out_file).unwrap_or_default();
        let expected_err = std::fs::read_to_string(dir.join(format!("{name}.err"))).ok();
        // `<name>.stderr`: what a program that succeeds writes to stderr.
        let expected_stderr = std::fs::read_to_string(dir.join(format!("{name}.stderr"))).unwrap_or_default();
        if stdout != expected_out {
            // (With TESSEL_TEST_ACTUAL set, what it printed is kept in
            // `<name>.actual`, to look at, or to become a new `.out`.)
            if std::env::var_os("TESSEL_TEST_ACTUAL").is_some() {
                let _ = std::fs::write(dir.join(format!("{name}.actual")), stdout.as_bytes());
            }
            failures.push(format!("{name}: stdout differs\n--- expected\n{expected_out}--- got\n{stdout}"));
        }
        match &expected_err {
            Some(err) if out.status.success() => failures.push(format!("{name}: expected failure, but it succeeded")),
            Some(err) if stderr != *err => {
                failures.push(format!("{name}: stderr differs\n--- expected\n{err}--- got\n{stderr}"))
            }
            None if !out.status.success() => failures.push(format!("{name}: failed ({}):\n{stderr}", out.status)),
            None if stderr != expected_stderr => {
                failures.push(format!("{name}: stderr differs\n--- expected\n{expected_stderr}--- got\n{stderr}"))
            }
            _ => {}
        }
        if cfg!(target_os = "macos") && expected_err.is_none() {
            let mut leaks = Command::new("leaks");
            leaks.args(["--atExit", "--"]).arg(&exe).current_dir(repo());
            leaks.envs(env.iter().copied());
            if let Ok(script) = std::fs::read_to_string(dir.join(format!("{name}.script"))) {
                leaks.env("TESSEL_SCRIPT", script);
            }
            let leaks = Some(run_with_input(&mut leaks, &stdin)).ok_or(());
            if let Ok(leaks) = leaks {
                let report = String::from_utf8_lossy(&leaks.stdout);
                if !report.contains(" 0 leaks for 0 total leaked bytes") {
                    let summary: Vec<&str> = report.lines().filter(|l| l.contains("leak")).take(12).collect();
                    failures.push(format!("{name}: memory leaks\n{}", summary.join("\n")));
                }
            }
        }
        let _ = std::fs::remove_file(&exe);
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n\n"));
}

/// Runs `cmd` with `input` on its standard input.
fn run_with_input(cmd: &mut Command, input: &[u8]) -> std::process::Output {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut out_pipe = child.stdout.take().unwrap();
    let mut err_pipe = child.stderr.take().unwrap();
    let out_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out_pipe.read_to_end(&mut v);
        v
    });
    let err_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err_pipe.read_to_end(&mut v);
        v
    });
    // A program that hangs is stopped after a while, and fails with a note
    // saying so, so that one stuck program doesn't stall the whole run.
    let limit = Duration::from_secs(180);
    let started = Instant::now();
    let mut killed = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            killed = true;
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = writer.join();
    let stdout = out_reader.join().unwrap();
    let mut stderr = err_reader.join().unwrap();
    if killed {
        stderr.extend_from_slice(format!("\n[stopped: still running after {} s]\n", limit.as_secs()).as_bytes());
    }
    std::process::Output { status, stdout, stderr }
}

/// Feeds `tests/repl/<name>.in` to `tessel repl` and compares what it prints
/// with `<name>.out` (stdout) and `<name>.err` (stderr).
#[test]
fn repl_sessions() {
    let dir = repo().join("tests/repl");
    let mut inputs: Vec<PathBuf> =
        std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "in")).collect();
    inputs.sort();
    assert!(!inputs.is_empty());
    for input in inputs {
        let name = input.file_stem().unwrap().to_string_lossy().to_string();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessel"));
        cmd.arg("repl").current_dir(repo());
        let out = run_with_input(&mut cmd, &std::fs::read(&input).unwrap());
        assert!(
            out.status.success(),
            "{name}: the REPL failed ({})\n--- stdout\n{}--- stderr\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for (kind, got) in [("out", &out.stdout), ("err", &out.stderr)] {
            let expected = std::fs::read_to_string(dir.join(format!("{name}.{kind}"))).unwrap_or_default();
            // (Paths in messages have the system's separators.)
            let got = String::from_utf8_lossy(got);
            let got = if cfg!(windows) { got.replace('\\', "/") } else { got.to_string() };
            assert!(got == expected, "{name}: std{kind} differs\n--- expected\n{expected}--- got\n{got}");
        }
    }
}

/// Answers one request to the HTTP server of `network_with_servers`.
fn serve_http(mut stream: std::net::TcpStream) {
    use std::io::{Read, Write};
    use std::time::Duration;
    let mut request = [0u8; 2048];
    let n = stream.read(&mut request).unwrap_or(0);
    let mut raw = request[..n].to_vec();
    let request = String::from_utf8_lossy(&request[..n]).to_string();
    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
    let header = |name: &str| {
        request
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
    };
    // A piece of a `Transfer-Encoding: chunked` body.
    let chunk = |stream: &mut std::net::TcpStream, text: &str| write!(stream, "{:x}\r\n{text}\r\n", text.len()).is_ok();
    match path.as_str() {
        // A file sent very slowly: 20 KB every 50 ms, over three minutes,
        // unless the other side gives up.
        "/slow" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4000000\r\nContent-Type: application/octet-stream\r\n\r\n");
            let piece = [7u8; 20_000];
            for _ in 0..200 {
                if stream.write_all(&piece).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // A short body that comes in five pieces, a while apart.
        "/pieces" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
            for i in 0..5 {
                if !chunk(&mut stream, &format!("piece {i}\n")) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            let _ = stream.write_all(b"0\r\n\r\n");
        }
        // A stream that doesn't end (for a few minutes), like internet radio.
        "/radio" => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nicy-name: Test Radio\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            );
            for i in 0..10_000 {
                if !chunk(&mut stream, &format!("sound {i}\n")) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        "/redirect" => {
            let _ = stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /hello\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        // Says what it was sent: the method, how many bytes, their sum, the
        // first few, and whether they came in chunks (then not read).
        "/echo" => {
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let mut more = [0u8; 4096];
                match stream.read(&mut more) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => raw.extend_from_slice(&more[..n]),
                }
            }
            let start = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let head = String::from_utf8_lossy(&raw[..start]).to_string();
            let field = |name: &str| {
                head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
            };
            let chunked = field("transfer-encoding").is_some_and(|v| v.contains("chunked"));
            let length: usize = field("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut body = raw[start..].to_vec();
            while !chunked && body.len() < length {
                let mut more = [0u8; 65536];
                match stream.read(&mut more) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => body.extend_from_slice(&more[..n]),
                }
            }
            let method = head.split_whitespace().next().unwrap_or("").to_string();
            let sum: u64 = body.iter().map(|&b| b as u64).sum();
            let first: Vec<u8> = body.iter().take(4).copied().collect();
            let answer = format!("{method} {} bytes, sum {sum}, first {first:?}, chunked {chunked}", body.len());
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
        "/hello" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        }
        // Sends back the request's `X-Token` header, as a header and in the body.
        "/token" => {
            let body = format!("token {}", header("x-token").unwrap_or_default());
            let token = header("x-token").unwrap_or_default();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nX-Token-Was: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        _ => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
}

/// Runs `tests/net/servers.tsl` against two servers on this computer: an
/// HTTP server (`serve_http`: a file sent very slowly, for cancelling a
/// download and a request; streams; a redirect; a header sent back), and a
/// WebSocket server that echoes (for binary messages). Then the app
/// `tests/net/stream_app.tsl`, headless, with the HTTP server.
#[test]
fn network_with_servers() {
    use std::net::TcpListener;
    let slow = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow_port = slow.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in slow.incoming().flatten() {
            std::thread::spawn(move || serve_http(stream));
        }
    });
    let echo = TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in echo.incoming().flatten() {
            std::thread::spawn(move || {
                let Ok(mut socket) = tungstenite::accept(stream) else { return };
                while let Ok(message) = socket.read() {
                    if (message.is_text() || message.is_binary()) && socket.send(message).is_err() {
                        break;
                    }
                }
            });
        }
    });

    let started = std::time::Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .args(["run", "tests/net/servers.tsl"])
        .current_dir(repo())
        .env("SLOW_PORT", slow_port.to_string())
        .env("ECHO_PORT", echo_port.to_string())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "failed ({}):\n{stdout}{}", out.status, String::from_utf8_lossy(&out.stderr));
    // (The order of the lines depends on timing.)
    let mut lines: Vec<&str> = stdout.lines().collect();
    lines.sort();
    let expected = [
        "bytes sent: 200 POST 4 bytes, sum 510, first [0, 1, 254, 255], chunked false",
        "closed: closed",
        "data: [0, 1, 254, 255]",
        "download headers: 200 abc true",
        "download under way: true",
        "downloaded with a header: true token abc",
        "file: false, part: false",
        "not redirected: true",
        "part right after cancelling: false",
        "pieces: headers 200 text/plain 0, in order: true, text: [\"piece 0\", \"piece 1\", \"piece 2\", \"piece 3\", \"piece 4\"], done: 200 true 0 true",
        "radio stopped: true",
        "radio: 200 Test Radio",
        "redirected: 200 hello true",
        "sent: true true",
        "text: hello",
        "upload of a missing file: 0 true",
        "upload progress: rising true, ends at 1.0 true, steps true",
        "uploaded: 200 PUT 300000 bytes, sum 38246416, first [0, 1, 2, 3], chunked false",
    ];
    assert_eq!(lines, expected, "got:\n{stdout}");
    // Cancelled, the program doesn't wait for the slow server.
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "took {:?}", started.elapsed());

    // An app, headless: a stream, stopped, and a redirect.
    let dir = repo().join("tests/net");
    let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .args(["run", "tests/net/stream_app.tsl"])
        .current_dir(repo())
        .env("SLOW_PORT", slow_port.to_string())
        .env("TESSEL_SCRIPT", std::fs::read_to_string(dir.join("stream_app.script")).unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "failed ({}):\n{stdout}{}", out.status, String::from_utf8_lossy(&out.stderr));
    let expected = std::fs::read_to_string(dir.join("stream_app.out")).unwrap();
    assert_eq!(stdout, expected);
}

/// Runs a copy of `tests/hot` with `tessel run --hot` and its script: the app
/// replaces its own source, and `reload` gives it the new code.
#[test]
fn hot_reload() {
    let from = repo().join("tests/hot");
    let dir = std::env::temp_dir().join(format!("tessel-hot-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["main.tsl", "next.txt", "broken.txt", "last.txt"] {
        std::fs::copy(from.join(name), dir.join(name)).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .args(["run", "main.tsl", "--hot"])
        .current_dir(&dir)
        .env("TESSEL_SCRIPT", std::fs::read_to_string(from.join("session.script")).unwrap())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "failed ({}):\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    for (kind, got) in [("out", &out.stdout), ("err", &out.stderr)] {
        let expected = std::fs::read_to_string(from.join(format!("session.{kind}"))).unwrap();
        let got = String::from_utf8_lossy(got);
        assert!(got == expected, "std{kind} differs\n--- expected\n{expected}--- got\n{got}");
    }
}

/// `appPath()` and `appFolder()`: the program's source under `tessel run`
/// (started from another folder), the executable once built, and a built
/// program's own when a program under `tessel run` starts it.
#[test]
fn app_path() {
    let dir = std::env::temp_dir().join(format!("tessel-app-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prog")).unwrap();
    // (Without links, as programs see it: /private/var on macOS. On
    // Windows, `canonicalize` would add `\\?\`.)
    let dir = if cfg!(windows) { dir } else { dir.canonicalize().unwrap() };
    let prog = dir.join("prog");
    std::fs::write(prog.join("main.tsl"), "fn main() {\n    print(appPath())\n    print(appFolder())\n}\n").unwrap();
    let exe = dir.join(format!("where{}", std::env::consts::EXE_SUFFIX));
    let lines = |out: std::process::Output| {
        assert!(out.status.success(), "failed ({}):\n{}", out.status, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect::<Vec<_>>()
    };

    // `tessel run`, with the program's path relative to another folder.
    let run = Command::new(env!("CARGO_BIN_EXE_tessel")).args(["run", "prog"]).current_dir(&dir).output().unwrap();
    let source = prog.display().to_string();
    assert_eq!(lines(run), [source.clone(), source.clone()]);

    // Built: the executable, and the folder it's in.
    let built = Command::new(env!("CARGO_BIN_EXE_tessel")).arg("build").arg(&prog).arg("-o").arg(&exe).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let own = [exe.display().to_string(), dir.display().to_string()];
    assert_eq!(lines(Command::new(&exe).current_dir("/").output().unwrap()), own);

    // Started by a program under `tessel run`: it has the variables that
    // program got, but they aren't about it.
    let parent = format!(
        "fn main() {{\n    runCommand(path: {:?}, onOutput: {{ line in print(line) }}, onExit: {{ code in }})\n}}\n",
        exe.display().to_string()
    );
    std::fs::write(dir.join("parent.tsl"), parent).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_tessel")).args(["run", "parent.tsl"]).current_dir(&dir).output().unwrap();
    assert_eq!(lines(run), own);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Builds the IDE (`ide/`) and drives it through `tests/ide/session.script`
/// on a copy of `tests/ide/project`, then compares its output and the
/// project's files with what's expected.
/// `tessel build --android`: an app as an `.apk` and as an `.aab`. Only
/// where Android's tools and Tessel's runtime for Android are (see
/// `tessel android doctor`): elsewhere there's nothing to test with.
#[test]
fn android_packages() {
    let tessel = env!("CARGO_BIN_EXE_tessel");
    let doctor = Command::new(tessel).args(["android", "doctor"]).output().unwrap();
    let report = String::from_utf8_lossy(&doctor.stdout);
    if !doctor.status.success() || !report.contains("ok       Tessel's runtime for Android") {
        eprintln!("skipped: not set up for Android\n{report}");
        return;
    }
    let dir = std::env::temp_dir().join(format!("tessel-test-android-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(repo().join("tests/run/app_await.tsl"), dir.join("main.tsl")).unwrap();
    std::fs::write(dir.join("tessel.toml"), "[app]\nname = \"Await\"\nid = \"dev.tessel.test-await\"\nversion = \"2.1.0\"\nassets = [\"assets\"]\n").unwrap();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("assets/note.txt"), "note").unwrap();
    for (flags, file) in [(vec!["--android"], "main.apk"), (vec!["--android", "--bundle"], "main.aab")] {
        let out = Command::new(tessel).arg("build").arg(".").args(&flags).args(["-o", file]).current_dir(&dir).output().unwrap();
        assert!(out.status.success(), "tessel build {flags:?} failed:\n{}", String::from_utf8_lossy(&out.stderr));
        // A zip with the app's library in it (stored whole or compressed,
        // its name is there).
        let bytes = std::fs::read(dir.join(file)).unwrap();
        assert!(bytes.starts_with(b"PK"), "{file} isn't a package");
        let has = |name: &str| bytes.windows(name.len()).any(|w| w == name.as_bytes());
        assert!(has("lib/arm64-v8a/libmain.so"), "{file} has no library");
        assert!(has("AndroidManifest.xml"), "{file} has no manifest");
        assert!(has("classes.dex"), "{file} has no Java part");
        assert!(has("assets/app/assets/note.txt"), "{file} doesn't have the app's assets");
        assert!(bytes.len() > 1_000_000, "{file} is only {} bytes", bytes.len());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `tessel debug`: each program in `tests/debug`, driven by the commands in
/// its `.in` file (an app also by its `.script`), prints what its `.out`
/// file says: where it stops, the calls that led there, and its variables.
#[test]
fn debugger_sessions() {
    let dir = repo().join("tests/debug");
    let mut failed = Vec::new();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_string_lossy().strip_suffix(".in").map(str::to_string))
        .collect();
    names.sort();
    assert!(!names.is_empty());
    for name in names {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessel"));
        cmd.current_dir(&dir).args(["debug", &format!("{name}.tsl")]);
        if let Ok(script) = std::fs::read_to_string(dir.join(format!("{name}.script"))) {
            cmd.env("TESSEL_SCRIPT", script);
        }
        let out = run_with_input(&mut cmd, &std::fs::read(dir.join(format!("{name}.in"))).unwrap());
        // (What the program and the debugger print, and the program's errors.)
        let got = format!("{}--- errors\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let expected = std::fs::read_to_string(dir.join(format!("{name}.out"))).unwrap_or_default();
        if got != expected {
            std::fs::write(dir.join(format!("{name}.actual")), &got).unwrap();
            failed.push(format!("debugger session `{name}` differs; see tests/debug/{name}.actual\n--- got\n{got}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `tessel debug --dap`: the debugger as editors drive it, with the Debug
/// Adapter Protocol. A breakpoint, the calls there, a variable and its
/// parts, a step, and the program's end.
#[test]
fn debug_adapter() {
    use std::io::{BufRead, BufReader, Read, Write};
    let dir = repo().join("tests/debug");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .current_dir(&dir)
        .args(["debug", "--dap"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let mut seq = 0;
    let mut send = |command: &str, arguments: serde_json::Value| {
        seq += 1;
        let body = serde_json::json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments }).to_string();
        write!(to, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        to.flush().unwrap();
    };
    // The next message that's the response to `command`, or the event `event`.
    let mut until = |kind: &str, name: &str| -> serde_json::Value {
        loop {
            let mut length = 0;
            loop {
                let mut header = String::new();
                assert!(from.read_line(&mut header).unwrap() > 0, "the adapter closed before `{name}`");
                match header.trim().strip_prefix("Content-Length:") {
                    Some(n) => length = n.trim().parse().unwrap(),
                    None if header.trim().is_empty() => break,
                    None => {}
                }
            }
            let mut body = vec![0; length];
            from.read_exact(&mut body).unwrap();
            let message: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if message["type"] == kind && (message["command"] == name || message["event"] == name) {
                return message;
            }
        }
    };
    let source = dir.join("values.tsl").canonicalize().unwrap();
    send("initialize", serde_json::json!({ "adapterID": "tessel" }));
    until("event", "initialized");
    send("launch", serde_json::json!({ "program": source }));
    send("setBreakpoints", serde_json::json!({ "source": { "path": source }, "breakpoints": [{ "line": 16 }] }));
    send("configurationDone", serde_json::json!({}));
    assert_eq!(until("event", "stopped")["body"]["reason"], "breakpoint");
    send("stackTrace", serde_json::json!({ "threadId": 1 }));
    let calls = until("response", "stackTrace");
    let calls = calls["body"]["stackFrames"].as_array().unwrap();
    assert_eq!((calls[0]["name"].as_str(), calls[0]["line"].as_i64()), (Some("total"), Some(16)));
    assert_eq!(calls[1]["name"], "main");
    assert_eq!(calls[0]["source"]["path"], serde_json::json!(source));
    send("scopes", serde_json::json!({ "frameId": 0 }));
    let scope = until("response", "scopes")["body"]["scopes"][0]["variablesReference"].clone();
    send("variables", serde_json::json!({ "variablesReference": scope }));
    let vars = until("response", "variables");
    let vars = vars["body"]["variables"].as_array().unwrap();
    let item = vars.iter().find(|v| v["name"] == "item").expect("the loop's variable");
    assert_eq!(item["value"], "Item(name: \"tea\", price: 2.5, tags: [\"hot\", \"drink\"])");
    send("variables", serde_json::json!({ "variablesReference": item["variablesReference"] }));
    let parts = until("response", "variables");
    assert_eq!(parts["body"]["variables"][1]["name"], "price");
    assert_eq!(parts["body"]["variables"][1]["value"], "2.5");
    send("evaluate", serde_json::json!({ "expression": "item.tags[1]", "frameId": 0 }));
    assert_eq!(until("response", "evaluate")["body"]["result"], "\"drink\"");
    send("setBreakpoints", serde_json::json!({ "source": { "path": source }, "breakpoints": [] }));
    send("stepOut", serde_json::json!({ "threadId": 1 }));
    assert_eq!(until("event", "stopped")["body"]["reason"], "step");
    send("continue", serde_json::json!({ "threadId": 1 }));
    let printed = until("event", "output");
    assert!(printed["body"]["output"].as_str().unwrap().starts_with("total 6.5"), "{printed}");
    assert_eq!(until("event", "exited")["body"]["exitCode"], 0);
    send("disconnect", serde_json::json!({}));
    until("response", "disconnect");
    assert!(child.wait().unwrap().success());
}

/// `tessel preview`: the picture of an app, and what it tells an editor
/// about the views in it (see `tests/preview`): from the files as saved,
/// then with text that isn't saved.
#[test]
fn preview() {
    let root = repo();
    let prefix = std::env::temp_dir().join(format!("tessel-test-preview-{}", std::process::id())).display().to_string();
    let mut got = String::new();
    for unsaved in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessel"));
        cmd.current_dir(&root).args(["preview", "tests/preview/app", "--out", &prefix]);
        if unsaved {
            cmd.args(["--text", "tests/preview/app/main.tsl", "tests/preview/unsaved.txt"]);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "tessel preview failed:\n{}", String::from_utf8_lossy(&out.stderr));
        let read = |ext: &str| {
            let file = format!("{prefix}.{ext}");
            let bytes = std::fs::read(&file).unwrap_or_default();
            let _ = std::fs::remove_file(&file);
            bytes
        };
        assert!(read("png").starts_with(b"\x89PNG"), "no picture");
        let layout: serde_json::Value = serde_json::from_slice(&read("layout.json")).expect("the layout as JSON");
        got += if unsaved { "--- with unsaved text\n" } else { "--- as saved\n" };
        // (Whole points: the last decimal may differ between computers.)
        for n in layout.as_array().unwrap() {
            let at = |key: &str| n[key].as_f64().unwrap().round();
            got += &format!(
                "{}{} [{},{} {}x{}] {}\n",
                "  ".repeat(n["depth"].as_u64().unwrap() as usize),
                n["kind"].as_str().unwrap(),
                at("x"),
                at("y"),
                at("width"),
                at("height"),
                n["source"]
            );
        }
        if !unsaved {
            got += &String::from_utf8_lossy(&read("views.json"));
        } else {
            read("views.json");
        }
    }
    let own = root.join(format!("tests/preview/expected.{}.out", std::env::consts::OS));
    let expected_file = if own.exists() { own } else { root.join("tests/preview/expected.out") };
    let expected = std::fs::read_to_string(expected_file).unwrap_or_default();
    if got != expected {
        std::fs::write(root.join("tests/preview/actual.out"), &got).unwrap();
        panic!("tessel preview differs; see tests/preview/actual.out\n--- got\n{got}");
    }
}

#[test]
fn ide_session() {
    let root = repo();
    let exe = std::env::temp_dir().join(format!("tessel-test-ide-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_tessel")).arg("build").arg(root.join("ide")).arg("-o").arg(&exe).output().unwrap();
    assert!(built.status.success(), "IDE build failed:\n{}{}", String::from_utf8_lossy(&built.stdout), String::from_utf8_lossy(&built.stderr));

    // Each session: a script, run on a copy of a project. `session` edits
    // files; `design` uses the Design panel (and shows the code it wrote).
    let mut failed = Vec::new();
    // `new` starts a project from a template in an empty folder.
    for (name, folder, show) in
        [
            ("session", "project", None),
            ("design", "design", Some("main.tsl")),
            ("new", "empty", Some("README.md")),
            // The debugger: a breakpoint, the calls and variables, stepping.
            ("debug", "debugging", None),
            // Quick Open, the commands, Go to line, find and replace,
            // search in files, and going back and forward.
            ("navigate", "navigation", Some("helpers.tsl")),
            // Understanding code: live errors, hover, go to definition, uses, rename.
            ("understanding", "understanding", Some("shapes.tsl")),
        ]
    {
        let base = std::env::temp_dir().join(format!("tessel-ide-test-{}-{name}", std::process::id()));
        let project = base.join("project");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&project).unwrap();
        copy_folder(&root.join("tests/ide").join(folder), &project);
        let script = std::fs::read_to_string(root.join(format!("tests/ide/{name}.script"))).unwrap();
        let out = Command::new(&exe)
            .env("TESSEL_SCRIPT", script)
            .env("TESSEL_PROJECT", &project)
            // (A small documentation of its own, for the Docs panel.)
            .env("TESSEL_DOCS", root.join("tests/ide/docs"))
            .env("TESSEL_EXE", env!("CARGO_BIN_EXE_tessel"))
            .env("TESSEL_NO_UPDATE_CHECK", "1")
            // (Keys are shown as on a Mac, on every system.)
            .env("TESSEL_IDE_KEYS", "macos")
            .output()
            .unwrap();
        if !out.status.success() {
            // (What it showed last helps more than the error alone, on a system we can't watch.)
            let shown = String::from_utf8_lossy(&out.stdout);
            let tail: Vec<&str> = shown.lines().rev().take(80).collect::<Vec<_>>().into_iter().rev().collect();
            panic!("IDE failed ({name}):\n{}\n--- what it showed last:\n{}", String::from_utf8_lossy(&out.stderr), tail.join("\n"));
        }
        // Paths in the output depend on where the project was copied.
        let stdout = String::from_utf8_lossy(&out.stdout).replace(&project.display().to_string(), "PROJECT");
        let mut files: Vec<String> =
            std::fs::read_dir(&project).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        files.sort();
        let mut got = format!("{stdout}--- files: {}\n", files.join(", "));
        if let Some(file) = show {
            got += &format!("--- {file}\n{}", std::fs::read_to_string(project.join(file)).unwrap_or_default());
        }
        let expected = std::fs::read_to_string(root.join(format!("tests/ide/{name}.out"))).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        if got != expected {
            std::fs::write(root.join(format!("tests/ide/{name}.actual")), &got).unwrap();
            failed.push(format!("IDE session `{name}` differs; see tests/ide/{name}.actual\n--- got\n{got}"));
        }
    }
    let _ = std::fs::remove_file(&exe);
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Copies a folder's files, and the folders in it, into `to`.
fn copy_folder(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            std::fs::create_dir_all(to.join(entry.file_name())).unwrap();
            copy_folder(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// `tessel --version` says which version a pinned project uses (issue #13).
#[test]
fn version_in_a_pinned_project() {
    let dir = std::env::temp_dir().join(format!("tessel-test-version-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::create_dir_all(dir.join("home/versions/v0.0.2")).unwrap();
    std::fs::write(dir.join("home/versions/v0.0.2").join(format!("tessel{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
    let version = |pinned: Option<&str>| {
        match pinned {
            Some(v) => std::fs::write(dir.join("tessel.toml"), format!("tessel = \"{v}\"\n")).unwrap(),
            None => drop(std::fs::remove_file(dir.join("tessel.toml"))),
        }
        let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
            .arg("--version")
            .current_dir(dir.join("sub"))
            .env("TESSEL_HOME", dir.join("home"))
            .env_remove("TESSEL_VERSION")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let own = format!("tessel {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(version(None), own);
    assert_eq!(version(Some(env!("CARGO_PKG_VERSION"))), own);
    assert_eq!(version(Some("0.0.1")), format!("{own} (this project uses 0.0.1, not installed yet)"));
    assert_eq!(version(Some("v0.0.2")), format!("{own} (this project uses 0.0.2)"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app bundle says what its tessel.toml does (macOS).
#[cfg(target_os = "macos")]
#[test]
fn manifest_bundle() {
    let dir = std::env::temp_dir().join(format!("tessel-test-bundle-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .current_dir(repo())
        .args(["build", "tests/run/app_manifest", "--bundle", "-o"])
        .arg(dir.join("tally"))
        .output()
        .unwrap();
    assert!(out.status.success(), "build failed:\n{}", String::from_utf8_lossy(&out.stderr));
    let plist = std::fs::read_to_string(dir.join("Tally Pro.app/Contents/Info.plist")).unwrap();
    for line in [
        "<key>CFBundleName</key><string>Tally Pro</string>",
        "<key>CFBundleIdentifier</key><string>com.example.tally</string>",
        "<key>CFBundleShortVersionString</key><string>1.2.0</string>",
        "<key>CFBundleVersion</key><string>42</string>",
        "<key>CFBundleTypeName</key><string>Tally Workbook</string>",
        "<array><string>tly</string></array>",
        "<key>NSHumanReadableCopyright</key><string>© 2026 Alexius Academia</string>",
        "<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>",
    ] {
        assert!(plist.contains(line), "Info.plist has no `{line}`:\n{plist}");
    }
    assert!(dir.join("Tally Pro.app/Contents/MacOS/Tally Pro").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The files a tessel.toml lists in `assets` come with the app: `appFolder()`
/// finds them under `tessel run`, next to a built executable, and (on
/// macOS) in the app bundle's Resources.
#[test]
fn assets_come_with_the_app() {
    let dir = std::env::temp_dir().join(format!("tessel-test-assets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |path: &str, text: &str| {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write("proj/main.tsl", "fn main() {\n    print(readFile(joinPath(appFolder(), \"assets/pics/logo.txt\")) ?? \"missing\")\n    print(readFile(joinPath(appFolder(), \"help.md\")) ?? \"missing\")\n}\n");
    write("proj/assets/pics/logo.txt", "logo");
    write("proj/assets/.DS_Store", "junk");
    write("proj/help.md", "help");
    write("proj/tessel.toml", "[app]\nname = \"Asset Test\"\nassets = [\"assets\", \"help.md\"]\n");
    let tessel = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_tessel")).args(args).current_dir(&dir).output().unwrap();
    let ran = |out: std::process::Output| {
        assert!(out.status.success(), "failed:\n{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(ran(tessel(&["run", "proj"])), "logo\nhelp\n");

    let exe = if cfg!(windows) { "out/app.exe" } else { "out/app" };
    let built = ran(tessel(&["build", "proj", "-o", exe]));
    assert!(built.contains("with assets/, help.md next to it"), "{built}");
    assert!(!dir.join("out/assets/.DS_Store").exists());
    assert_eq!(ran(Command::new(dir.join(exe)).output().unwrap()), "logo\nhelp\n");

    if cfg!(target_os = "macos") {
        ran(tessel(&["build", "proj", "--bundle", "-o", "bundle/app"]));
        let app = dir.join("bundle/Asset Test.app/Contents");
        assert!(app.join("Resources/assets/pics/logo.txt").is_file());
        assert_eq!(ran(Command::new(app.join("MacOS/Asset Test")).output().unwrap()), "logo\nhelp\n");
    }

    // An entry that isn't there stops the build, before it compiles.
    write("proj/tessel.toml", "[app]\nassets = [\"pictures\"]\n");
    let out = tessel(&["build", "proj", "-o", exe]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("`assets`: \"pictures\": there's no such file or folder"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app asks macOS for nothing that Apple keeps to itself (the Mac App
/// Store refuses an app that does): the functions it names, of the kind
/// the windowing library once brought in, are all public.
#[test]
fn apps_name_no_private_functions() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let exe = std::env::temp_dir().join(format!("tessel-test-private-{}", std::process::id()));
    let built = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .args(["build", "examples/counter", "-o"])
        .arg(&exe)
        .current_dir(repo())
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let Ok(names) = Command::new("nm").arg("-u").arg(&exe).output() else { return };
    let names = String::from_utf8_lossy(&names.stdout).into_owned();
    let _ = std::fs::remove_file(&exe);
    // (`CGS…`, `CGSMainConnectionID` and its like, is the window server's
    // own interface; `CGShieldingWindowLevel` is `CG`'s, and public.)
    let private: Vec<&str> = names.lines().map(str::trim).filter(|n| n.starts_with("_CGS") && *n != "_CGShieldingWindowLevel").collect();
    assert!(private.is_empty(), "the app names private functions: {private:?}");
}

/// Libraries: publishing two (one using the other) to an index in a
/// folder, using them from a program, and what goes wrong.
#[test]
fn libraries() {
    let dir = std::env::temp_dir().join(format!("tessel-test-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |path: &str, text: &str| {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    std::fs::create_dir_all(dir.join("index/packages")).unwrap();
    let tessel = |folder: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
            .args(args)
            .current_dir(dir.join(folder))
            .env("TESSEL_HOME", dir.join("home"))
            .env("TESSEL_INDEX", dir.join("index"))
            .env_remove("TESSEL_VERSION")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text.replace('\\', "/"))
    };
    write("geokit/tessel.toml", "[library]\nname = \"geokit\"\nversion = \"0.3.1\"\ndescription = \"Areas\"\nlicense = \"MIT\"\nrepository = \".\"\n");
    write("geokit/area.tsl", "public fn circleArea(_ r: Float) -> Float {\n    return 3.0 * r * r\n}\n");
    write(
        "textkit/tessel.toml",
        "[library]\nname = \"textkit\"\nversion = \"1.2.0\"\ndescription = \"Text helpers\"\nlicense = \"MIT\"\nrepository = \".\"\n\n[dependencies]\ngeokit = \"0.3\"\n",
    );
    write(
        "textkit/text.tsl",
        "import geokit\n\npublic fn shout(_ s: String) -> String {\n    return s.uppercase() + \"!\"\n}\n\npublic fn area(_ r: Float) -> Float {\n    return geokit.circleArea(r)\n}\n",
    );
    write("app/main.tsl", "import textkit\n\nfn main() {\n    print(textkit.shout(\"hi\"))\n    print(textkit.area(2.0))\n}\n");

    // `--help` and flags it doesn't know publish nothing (#37).
    let (ok, out) = tessel("geokit", &["publish", "--help"]);
    assert!(ok && out.starts_with("usage: tessel publish"), "{out}");
    let (ok, out) = tessel("geokit", &["publish", "--dryrun"]);
    assert!(!ok && out.contains("`tessel publish --dryrun`: not understood"), "{out}");
    assert!(std::fs::read_dir(dir.join("index/packages")).unwrap().next().is_none(), "something was published");

    // Publishing: textkit needs geokit published first.
    let (ok, out) = tessel("textkit", &["publish"]);
    assert!(!ok && out.contains("there's no library `geokit` in the index"), "{out}");
    assert!(tessel("geokit", &["publish"]).0);
    let (ok, out) = tessel("textkit", &["publish"]);
    assert!(ok && out.contains("Published textkit 1.2.0"), "{out}");
    let (ok, out) = tessel("textkit", &["publish"]);
    assert!(!ok && out.contains("textkit 1.2.0 is published already"), "{out}");
    let (_, out) = tessel("app", &["search", "text"]);
    assert_eq!(out, "textkit 1.2.0  Text helpers\n");

    // Using them.
    let (ok, out) = tessel("app", &["add", "textkit"]);
    assert!(ok && out.contains("Added textkit 1.2.0"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("app/tessel.toml")).unwrap(), "[dependencies]\ntextkit = \"1.2\"\n");
    let lock = std::fs::read_to_string(dir.join("app/tessel.lock")).unwrap();
    assert!(lock.contains("name = \"geokit\"") && lock.contains("name = \"textkit\""), "{lock}");
    let (ok, out) = tessel("app", &["run", "."]);
    assert!(ok, "{out}");
    assert_eq!(out, "HI!\n12.0\n");
    let (_, out) = tessel("app", &["deps"]);
    assert_eq!(out, "textkit 1.2.0\n  └─ geokit 0.3.1\n");

    // Only what the program lists is its to import.
    write("app/more.tsl", "import geokit\n\nfn twice() -> Float {\n    return geokit.circleArea(1.0)\n}\n");
    let (ok, out) = tessel("app", &["check", "."]);
    assert!(!ok && out.contains("`geokit` is a library that another library uses, not one this project depends on"), "{out}");
    std::fs::remove_file(dir.join("app/more.tsl")).unwrap();

    // Asking for what doesn't exist changes nothing.
    let (ok, out) = tessel("app", &["add", "geokit@0.2"]);
    assert!(!ok && out.contains("no version of `geokit` is what everyone asks for"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("app/tessel.toml")).unwrap(), "[dependencies]\ntextkit = \"1.2\"\n");

    // Code changed after publishing isn't used.
    for e in std::fs::read_dir(dir.join("home/packages")).unwrap() {
        std::fs::remove_dir_all(e.unwrap().path()).unwrap();
    }
    write("geokit/area.tsl", "public fn circleArea(_ r: Float) -> Float {\n    return 4.0 * r * r\n}\n");
    let (ok, out) = tessel("app", &["run", "."]);
    assert!(!ok && out.contains("the code of geokit 0.3.1 isn't what was published"), "{out}");

    let (ok, _) = tessel("app", &["remove", "textkit"]);
    assert!(ok && !dir.join("app/tessel.lock").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program inside a library's folder (the library's examples) that uses
/// the library by path imports its own dependencies, while the library's
/// files still import only the library's (#60).
#[test]
fn program_inside_a_library_it_uses() {
    let dir = std::env::temp_dir().join(format!("tessel-test-inside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |path: &str, text: &str| {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    let tessel = |folder: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
            .args(args)
            .current_dir(dir.join(folder))
            .env("TESSEL_HOME", dir.join("home"))
            .env_remove("TESSEL_VERSION")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text.replace('\\', "/"))
    };
    let library = |name: &str| format!("[library]\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"x\"\nlicense = \"MIT\"\n");
    write("interp/tessel.toml", &library("interp"));
    write("interp/interp.tsl", "public fn lerp(_ a: Float, _ b: Float, _ t: Float) -> Float {\n    return a + (b - a) * t\n}\n");
    write("chart/tessel.toml", &library("chart"));
    write("chart/chart.tsl", "public fn bar(_ x: Float) -> String {\n    return \"bar {x}\"\n}\n");
    write("interp/examples/tessel.toml", "[dependencies]\ninterp = { path = \"..\" }\nchart = { path = \"../../chart\" }\n");
    write(
        "interp/examples/main.tsl",
        "import interp\nimport chart\n\nfn main() {\n    print(chart.bar(interp.lerp(0.0, 10.0, 0.5)))\n}\n",
    );
    let (ok, out) = tessel("interp", &["run", "examples"]);
    assert!(ok && out == "bar 5.0\n", "{out}");
    let (ok, out) = tessel("interp/examples", &["run", "."]);
    assert!(ok && out == "bar 5.0\n", "{out}");

    // The library's own files don't get the program's dependencies.
    write("interp/more.tsl", "import chart\n\npublic fn label() -> String {\n    return chart.bar(1.0)\n}\n");
    let (ok, out) = tessel("interp", &["run", "examples"]);
    assert!(!ok && out.contains("library `interp` imports `chart` without listing it in the [dependencies] of its tessel.toml"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `tessel publish --dry-run` refuses what `tessel publish` would, from a
/// git repository: uncommitted changes and a tag on another commit (#57).
/// (Only dry runs: the repository's `origin` is on GitHub.)
#[test]
fn publish_dry_run_checks_the_repository() {
    let dir = std::env::temp_dir().join(format!("tessel-test-dry-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lib = dir.join("units");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(dir.join("index/packages")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(&lib)
            .output();
        matches!(out, Ok(o) if o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // (No git here.)
    }
    let tessel = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
            .args(args)
            .current_dir(&lib)
            .env("TESSEL_HOME", dir.join("home"))
            .env("TESSEL_INDEX", dir.join("index"))
            .env_remove("TESSEL_VERSION")
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text)
    };
    std::fs::write(lib.join("tessel.toml"), "[library]\nname = \"units\"\nversion = \"0.1.1\"\ndescription = \"Units\"\nlicense = \"MIT\"\n").unwrap();
    std::fs::write(lib.join("units.tsl"), "public fn metres(_ ft: Float) -> Float {\n    return ft * 0.3048\n}\n").unwrap();
    assert!(git(&["remote", "add", "origin", "https://github.com/someone/units.git"]));
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "units"]));

    let (ok, out) = tessel(&["publish", "--dry-run"]);
    assert!(ok && out.contains("units 0.1.1 is ready to publish from https://github.com/someone/units (tag v0.1.1)"), "{out}");

    // Something not committed, even a folder git doesn't track yet.
    std::fs::create_dir_all(lib.join("website")).unwrap();
    std::fs::write(lib.join("website/index.html"), "<p>units</p>\n").unwrap();
    let (ok, out) = tessel(&["publish", "--dry-run"]);
    assert!(!ok && out.contains("the repository has changes that aren't committed"), "{out}");
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "website"]));
    assert!(tessel(&["publish", "--dry-run"]).0);

    // The version's tag on another commit.
    assert!(git(&["tag", "v0.1.1", "HEAD~1"]));
    let (ok, out) = tessel(&["publish", "--dry-run"]);
    assert!(!ok && out.contains("tag v0.1.1 is on another commit"), "{out}");
    assert!(std::fs::read_dir(dir.join("index/packages")).unwrap().next().is_none(), "something was published");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `tessel test`: tests that pass, fail in each way, crash and hang, and
/// what it says about them (`tests/test_blocks/main.out`, without times).
#[test]
fn test_blocks() {
    let dir = repo().join("tests/test_blocks");
    let out = Command::new(env!("CARGO_BIN_EXE_tessel"))
        .args(["test", ".", "--timeout", "2"])
        .current_dir(&dir)
        .env_remove("TESSEL_VERSION")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "failing tests make the exit code 1");
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").replace(".\\main.tsl", "./main.tsl");
    // (Times differ from run to run.)
    let mut got = String::new();
    for line in text.lines() {
        let line = match (line.rfind(" ms)"), line.rfind('(')) {
            (Some(end), Some(start)) if end > start => {
                let inside = &line[start + 1..end];
                let place = inside.rsplit_once(", ").map_or(String::new(), |(p, _)| format!("{p}, "));
                format!("{}({place}… ms){}", &line[..start], &line[end + 4..])
            }
            _ => line.to_string(),
        };
        let line = match line.rsplit_once(", in ") {
            Some((head, _)) if line.ends_with(" s") => format!("{head}, in … s"),
            _ => line,
        };
        got += &line;
        got.push('\n');
    }
    let expected = std::fs::read_to_string(dir.join("main.out")).unwrap().replace("\r\n", "\n");
    assert_eq!(got, expected, "tessel test's report differs:\n{got}");
    // `tessel run` runs the program itself, not its tests.
    let run = Command::new(env!("CARGO_BIN_EXE_tessel")).args(["run", "."]).current_dir(&dir).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "the program itself");
}

/// `tessel query`: what the IDE asks about the code as it's edited, with an
/// unsaved text (`--text`) in place of a saved file.
#[test]
fn query_answers_about_unsaved_code() {
    let dir = std::env::temp_dir().join(format!("tessel-test-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let shapes = "struct Square {\n    side: Float\n}\n\n// The area of a square.\n// (Its side times itself.)\nfn area(square: Square) -> Float {\n    square.side * square.side\n}\n";
    std::fs::write(dir.join("shapes.tsl"), shapes).unwrap();
    // Saved, `main` has an error; the text in the editor doesn't (yet).
    std::fs::write(dir.join("main.tsl"), "fn main() {\n    print(aera(square: Square(side: 2.0)))\n}\n").unwrap();
    let unsaved = "fn main() {\n    let box = Square(side: 3.0)\n    print(area(square: box) + area(square: box))\n}\n";
    std::fs::write(dir.join("unsaved.txt"), unsaved).unwrap();
    let main = dir.join("main.tsl").display().to_string();
    let text = ["--text".to_string(), main.clone(), dir.join("unsaved.txt").display().to_string()];
    let query = |args: &[&str], with_text: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessel"));
        cmd.arg("query").args(args);
        if with_text {
            cmd.args(&text);
        }
        let out = cmd.output().unwrap();
        // (Each path, without the test's folder: Windows may name that folder
        // by its short or long name, with either slash.)
        let folder_name = dir.file_name().unwrap().to_string_lossy().to_string();
        let stdout: String = String::from_utf8_lossy(&out.stdout)
            .split_inclusive('\n')
            .map(|line| match line.find(&folder_name) {
                Some(i) => line[i + folder_name.len() + 1..].to_string(),
                None => line.to_string(),
            })
            .collect();
        (out.status.code(), stdout)
    };
    let offset = |word: &str| unsaved.find(word).unwrap();
    let at = |word: &str| offset(word).to_string();
    let folder = dir.display().to_string();

    // Errors: the saved text's, then none in the unsaved one.
    let (code, out) = query(&["errors", &folder], false);
    assert_eq!(code, Some(1));
    assert_eq!(out, "main.tsl\t2\t11\t2\t15\t22\t26\tcannot find `aera` (help: did you mean `area`?)\n");
    assert_eq!(query(&["errors", &folder], true), (Some(0), String::new()));

    // Hover: a function's signature and its doc comment; a variable's type.
    let call = offset("area(square: box) +");
    let (_, out) = query(&["hover", &main, &call.to_string()], true);
    assert_eq!(out, format!("{call}\t{}\nfn area(square: Square) -> Float\n\nThe area of a square.\n(Its side times itself.)\n", call + 4));
    let (_, out) = query(&["hover", &main, &at("box)")], true);
    assert!(out.ends_with("box: Square\n"), "{out}");

    // Where it's declared, and where it's used (in the unsaved text, too).
    let declared = shapes.find("fn area").unwrap() + 3;
    assert_eq!(query(&["definition", &main, &at("area")], true).1, format!("shapes.tsl\t7\t4\t{declared}\t{}\n", declared + 4));
    let (_, out) = query(&["uses", &main, &at("area")], true);
    let line = "print(area(square: box) + area(square: box))";
    let second = offset("area(square: box))");
    assert_eq!(
        out,
        format!(
            "main.tsl\t3\t11\t{call}\t{}\t{line}\nmain.tsl\t3\t31\t{second}\t{}\t{line}\nshapes.tsl\t7\t4\t{declared}\t{}\tfn area(square: Square) -> Float {{\n",
            call + 4,
            second + 4,
            declared + 4
        )
    );
    let boxes: Vec<usize> = unsaved.match_indices("box").map(|(i, _)| i).collect();
    let (_, out) = query(&["highlights", &main, &at("box")], true);
    assert_eq!(out, boxes.iter().map(|i| format!("{i}\t{}\n", i + 3)).collect::<String>());

    // Rename: what it's called, then the places that change; a new name
    // that can't be a name, and what isn't the program's, are refused.
    assert_eq!(query(&["rename", &main, &at("area")], true), (Some(0), "name\tarea\n".to_string()));
    let (code, out) = query(&["rename", &main, &at("area"), "surface"], true);
    assert_eq!(code, Some(0));
    assert_eq!(out, format!("main.tsl\t{call}\t{}\nmain.tsl\t{second}\t{}\nshapes.tsl\t{declared}\t{}\n", call + 4, second + 4, declared + 4));
    let (code, out) = query(&["rename", &main, &at("area"), "two words"], true);
    assert_eq!(code, Some(1));
    assert!(out.starts_with("error\t`two words` can't be a name"), "{out}");
    let (code, out) = query(&["rename", &main, &at("print"), "show"], true);
    assert_eq!((code, out.as_str()), (Some(1), "error\tThis can't be renamed: it isn't a name the program declares.\n"));
    let _ = std::fs::remove_dir_all(&dir);
}
