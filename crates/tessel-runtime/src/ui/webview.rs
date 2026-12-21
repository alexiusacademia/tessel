//! `WebView(url:)` and `WebView(html:)`: web pages shown by the system's
//! own browser engine, in a view of the system's put over the window where
//! the `WebView` is laid out (WKWebView on macOS; WebView2 on Windows, which
//! Windows 11 and nearly every Windows 10 have; WebKitGTK on Linux, on X11).
//! Being the system's, it's drawn over the app's views: a popover doesn't
//! show over it. Elsewhere, and in a headless run, the view shows what it
//! would load.

//!
//! The app and the page talk through a little script put in every page
//! before its own (`bridge`): the page's `tessel.postMessage(value)` comes
//! to `onMessage`, and `runJavaScript` runs a script in the page, its
//! result coming back the same way. Messages from the page start with a
//! letter saying what they are: `m` a message, `r<id>:` a result (as JSON),
//! `e<id>:` a script that failed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use winit::window::Window;

use super::Callback;
use super::layout::Rect;

/// What a web view is to show, and where (in points, in its window).
#[derive(Clone, PartialEq)]
pub struct Wanted {
    pub url: String,
    pub html: String,
    /// `script:`: run in each page before the page's own scripts.
    pub script: String,
    pub rect: Rect,
    pub visible: bool,
}

/// What a page did, for the app's blocks (see `deliver`).
pub enum WebEvent {
    Message(String),
    /// A page finished loading: its address.
    Loaded(String),
    /// A script's result (JSON), or None if it failed.
    Result(u64, Option<String>),
}

/// A web view's blocks.
#[derive(Clone, Default)]
pub struct Blocks {
    pub on_message: Option<Callback>,
    pub on_load: Option<Callback>,
}

/// `runJavaScript`: a script for the web view with an `.id`.
pub struct Request {
    pub id: u64,
    pub script: String,
    pub done: Option<Callback>,
}

thread_local! {
    /// The blocks of the web views in the windows, by key.
    static BLOCKS: RefCell<HashMap<u64, Blocks>> = RefCell::new(HashMap::new());
    /// Scripts asked for, until the app finds their web views.
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    /// Scripts waiting for their web view's page to load, by key.
    static QUEUED: RefCell<HashMap<u64, Vec<String>>> = RefCell::new(HashMap::new());
    /// Web views whose page has loaded (scripts run in them at once).
    static READY: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
    /// Scripts whose results are awaited: their web view and `done` block.
    static RESULTS: RefCell<HashMap<u64, (u64, Option<Callback>)>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
    /// A headless run: no page is ever shown (see `register`).
    static HEADLESS: Cell<bool> = const { Cell::new(false) };
    /// In a headless run, what each web view was last said to have loaded.
    static SAID: RefCell<HashMap<u64, (String, String)>> = RefCell::new(HashMap::new());
    /// Events posted and not yet delivered.
    static POSTED: Cell<usize> = const { Cell::new(0) };
}

/// The script put in every page first: `tessel.postMessage`, and how
/// `runJavaScript`'s scripts run. `send` posts a string to the app.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn bridge(send: &str) -> String {
    format!(
        r#"(function () {{
  if (window.tessel) return;
  const send = (text) => {{ {send}(text); }};
  window.tessel = {{
    postMessage(value) {{ send("m" + (typeof value === "string" ? value : JSON.stringify(value))); }},
    _run(id, script) {{
      Promise.resolve().then(() => (0, eval)(script)).then(
        (r) => {{ let j = null; try {{ j = JSON.stringify(r === undefined ? null : r); }} catch (e) {{}} send("r" + id + ":" + (j === undefined ? "null" : j)); }},
        (e) => send("e" + id + ":" + String(e)));
    }},
  }};
}})();"#
    )
}

/// The bridge and then the app's `script:`, as one script.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn first_scripts(send: &str, script: &str) -> String {
    if script.is_empty() { bridge(send) } else { format!("{}\n{script}", bridge(send)) }
}

/// The JavaScript that runs `script` for result `id` through the bridge.
fn wrapped(id: u64, script: &str) -> String {
    let quoted = serde_json::to_string(script).unwrap_or_else(|_| "\"\"".into());
    format!("window.tessel && window.tessel._run({id}, {quoted});")
}

/// Hands what a page did to the app's loop.
fn post(key: u64, event: WebEvent) {
    POSTED.with(|p| p.set(p.get() + 1));
    super::app::post_web(key, event);
}

/// Whether something a page did waits to be given to the app (a headless
/// `wait` waits for it).
pub fn busy() -> bool {
    POSTED.with(Cell::get) > 0
}

/// A headless run: scripts get no result, and pages "load" at once.
pub fn set_headless() {
    HEADLESS.with(|h| h.set(true));
}

/// The web views in the windows now: their keys, what they show, and their
/// blocks. Those gone are forgotten. In a headless run, a web view whose
/// page changed is said to have loaded it.
pub fn register(views: Vec<(u64, String, String, Blocks)>) {
    let keys: HashSet<u64> = views.iter().map(|v| v.0).collect();
    if HEADLESS.with(Cell::get) {
        SAID.with(|said| {
            let mut said = said.borrow_mut();
            said.retain(|k, _| keys.contains(k));
            for (key, url, html, _) in &views {
                if said.get(key) != Some(&(url.clone(), html.clone())) {
                    said.insert(*key, (url.clone(), html.clone()));
                    let address = if url.is_empty() { "about:blank".to_string() } else { url.clone() };
                    post(*key, WebEvent::Loaded(address));
                }
            }
        });
    }
    BLOCKS.with(|b| *b.borrow_mut() = views.into_iter().map(|(k, _, _, blocks)| (k, blocks)).collect());
    let mut gone: HashSet<u64> = QUEUED.with(|q| q.borrow().keys().copied().collect());
    gone.extend(READY.with(|r| r.borrow().clone()));
    gone.extend(RESULTS.with(|r| r.borrow().values().map(|(k, _)| *k).filter(|k| *k != 0).collect::<Vec<_>>()));
    gone.retain(|k| !keys.contains(k));
    for key in gone {
        forget(key);
    }
}

/// `runJavaScript(script, in: id) { result in … }`: kept until the app
/// finds the web view with that `.id` (see `take_requests`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tsl_run_javascript(script: *const crate::Str, id: u64, f: *const std::ffi::c_void, env: *mut crate::Header) {
    let script = unsafe { crate::str_text(script) }.to_string();
    let done = (!f.is_null()).then(|| Callback::new(f, env));
    REQUESTS.with(|r| r.borrow_mut().push(Request { id, script, done }));
}

/// Whether scripts have been asked for since `take_requests`.
pub fn requested() -> bool {
    REQUESTS.with(|r| !r.borrow().is_empty())
}

/// The scripts asked for since last time.
pub fn take_requests() -> Vec<Request> {
    REQUESTS.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// Runs `script` in the web view `key` (None: there's no such web view),
/// once its page has loaded; `done` gets the result.
pub fn run(key: Option<u64>, script: &str, done: Option<Callback>) {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let Some(key) = key.filter(|_| !HEADLESS.with(Cell::get)) else {
        RESULTS.with(|r| r.borrow_mut().insert(id, (0, done)));
        post(0, WebEvent::Result(id, None));
        return;
    };
    RESULTS.with(|r| r.borrow_mut().insert(id, (key, done)));
    let js = wrapped(id, script);
    if READY.with(|r| r.borrow().contains(&key)) {
        eval(key, &js);
    } else {
        QUEUED.with(|q| q.borrow_mut().entry(key).or_default().push(js));
    }
}

/// The system's web view `key` runs a script (it's there and loaded).
fn eval(key: u64, js: &str) {
    let _ = (key, js);
    #[cfg(target_os = "macos")]
    mac::eval(key, js);
    #[cfg(all(windows, feature = "native"))]
    win::eval(key, js);
    #[cfg(target_os = "linux")]
    gtk::eval(key, js);
}

/// The web view `key` started loading a page: scripts wait for it.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn loading(key: u64) {
    READY.with(|r| r.borrow_mut().remove(&key));
}

/// The web view `key` finished loading the page at `url`: the scripts that
/// waited run, and `onLoad` is told.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn loaded(key: u64, url: String) {
    settled(key);
    post(key, WebEvent::Loaded(url));
}

/// The web view `key` is done loading, or failed to: the scripts that
/// waited for it run.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn settled(key: u64) {
    READY.with(|r| r.borrow_mut().insert(key));
    let waiting = QUEUED.with(|q| q.borrow_mut().remove(&key)).unwrap_or_default();
    for js in waiting {
        eval(key, &js);
    }
}

/// The page in web view `key` sent `text` through the bridge.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn received(key: u64, text: &str) {
    let result = |rest: &str, ok: bool| {
        let (id, value) = rest.split_once(':')?;
        Some(WebEvent::Result(id.parse().ok()?, ok.then(|| value.to_string())))
    };
    let event = match text.split_at_checked(1) {
        Some(("m", rest)) => Some(WebEvent::Message(rest.to_string())),
        Some(("r", rest)) => result(rest, true),
        Some(("e", rest)) => result(rest, false),
        _ => None,
    };
    if let Some(event) = event {
        post(key, event);
    }
}

/// The web view `key` is gone: its scripts get no result.
fn forget(key: u64) {
    READY.with(|r| r.borrow_mut().remove(&key));
    QUEUED.with(|q| q.borrow_mut().remove(&key));
    let failed: Vec<u64> = RESULTS.with(|r| r.borrow().iter().filter(|(_, (k, _))| *k == key).map(|(id, _)| *id).collect());
    for id in failed {
        post(key, WebEvent::Result(id, None));
    }
}

/// Runs the app's blocks for what a page did (on the UI thread).
pub fn deliver(key: u64, event: WebEvent) {
    deliver_now(key, event);
    POSTED.with(|p| p.set(p.get().saturating_sub(1)));
}

/// Runs the blocks for what a page did (not posted: `webmessage`).
pub fn deliver_now(key: u64, event: WebEvent) {
    match event {
        WebEvent::Message(text) => {
            if let Some(cb) = BLOCKS.with(|b| b.borrow().get(&key).and_then(|b| b.on_message.clone())) {
                cb.call_with(crate::str_new(&text) as *mut u8);
            }
        }
        WebEvent::Loaded(url) => {
            if let Some(cb) = BLOCKS.with(|b| b.borrow().get(&key).and_then(|b| b.on_load.clone())) {
                cb.call_with(crate::str_new(&url) as *mut u8);
            }
        }
        WebEvent::Result(id, value) => {
            // (`done` is `adapter(box, text-or-null)`, as `fetch`'s.)
            if let Some((_, Some(done))) = RESULTS.with(|r| r.borrow_mut().remove(&id)) {
                let text = value.map_or(std::ptr::null_mut(), |v| crate::str_new(&v));
                done.call_with(text as *mut u8);
            }
        }
    }
}

/// Puts the system's web views of `window` where `views` say (by the key of
/// their `WebView`), loading what they show when that changed, and takes
/// away those that aren't there any more.
pub fn sync(window: &Window, scale: f64, views: &HashMap<u64, Wanted>) {
    let _ = (window, scale, views);
    #[cfg(target_os = "macos")]
    mac::sync(window, views);
    #[cfg(all(windows, feature = "native"))]
    win::sync(window, scale, views);
    #[cfg(target_os = "linux")]
    gtk::sync(window, scale, views);
}

/// Lets the system's web views do their work (on Linux, GTK's): whether
/// there are any, so the app comes back soon to let them again.
pub fn pump() -> bool {
    #[cfg(target_os = "linux")]
    return gtk::pump();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Shows a page in a web view of its own, and says its title once it's
/// loaded (for `tests/web.rs`).
#[doc(hidden)]
pub fn check_web_view(html: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    return mac::check(html);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = html;
        Err("only on macOS".into())
    }
}

/// Whether `url` is a file's path rather than a web address.
#[cfg_attr(not(any(target_os = "macos", windows, target_os = "linux")), allow(dead_code))]
fn is_file(url: &str) -> bool {
    !url.contains("://") && !url.starts_with("about:") && !url.starts_with("data:") && !url.starts_with("mailto:")
}

// ===== macOS: WKWebView =====

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    use super::Wanted;

    struct Shown {
        view: *mut AnyObject,
        parent: *mut AnyObject,
        /// What it was last told to load (url, html).
        loaded: (String, String),
        /// The `script:` its pages get.
        script: String,
    }

    /// How a page's bridge posts to the app.
    const SEND: &str = "window.webkit.messageHandlers.tessel.postMessage";

    /// The key of the web view `view`.
    fn key_of(view: *mut AnyObject) -> Option<u64> {
        SHOWN.with(|s| s.borrow().iter().find(|(_, s)| s.view == view).map(|(k, _)| *k))
    }

    /// A string object's text (or its description, for anything else).
    unsafe fn text(object: *mut AnyObject) -> String {
        if object.is_null() {
            return String::new();
        }
        unsafe {
            let is_string: bool = msg_send![object, isKindOfClass: class!(NSString)];
            let s: *mut AnyObject = if is_string { object } else { msg_send![object, description] };
            let c: *const std::ffi::c_char = msg_send![s, UTF8String];
            if c.is_null() { String::new() } else { std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned() }
        }
    }

    /// A message from a page's bridge.
    extern "C-unwind" fn message(_this: *mut AnyObject, _cmd: Sel, _controller: *mut AnyObject, message: *mut AnyObject) {
        unsafe {
            let view: *mut AnyObject = msg_send![message, webView];
            let body: *mut AnyObject = msg_send![message, body];
            if let Some(key) = key_of(view) {
                super::received(key, &text(body));
            }
        }
    }

    /// A page finished loading.
    extern "C-unwind" fn finished(_this: *mut AnyObject, _cmd: Sel, view: *mut AnyObject, _navigation: *mut AnyObject) {
        unsafe {
            let url: *mut AnyObject = msg_send![view, URL];
            let address = if url.is_null() { String::new() } else { text(msg_send![url, absoluteString]) };
            if let Some(key) = key_of(view) {
                super::loaded(key, address);
            }
        }
    }

    /// A page failed to load: scripts that waited for it run anyway.
    extern "C-unwind" fn failed(_this: *mut AnyObject, _cmd: Sel, view: *mut AnyObject, _navigation: *mut AnyObject, _error: *mut AnyObject) {
        if let Some(key) = key_of(view) {
            super::settled(key);
        }
    }

    /// The object that gets the web views' messages and loads, made once.
    fn delegate() -> *mut AnyObject {
        thread_local! {
            static DELEGATE: std::cell::Cell<*mut AnyObject> = const { std::cell::Cell::new(std::ptr::null_mut()) };
        }
        DELEGATE.with(|d| {
            if d.get().is_null() {
                let class = AnyClass::get(c"TesselWebDelegate").or_else(|| {
                    let mut b = ClassBuilder::new(c"TesselWebDelegate", class!(NSObject))?;
                    type Message = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);
                    type Failed = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject);
                    unsafe {
                        b.add_method(sel!(userContentController:didReceiveScriptMessage:), message as Message);
                        b.add_method(sel!(webView:didFinishNavigation:), finished as Message);
                        b.add_method(sel!(webView:didFailNavigation:withError:), failed as Failed);
                        b.add_method(sel!(webView:didFailProvisionalNavigation:withError:), failed as Failed);
                    }
                    for p in [c"WKScriptMessageHandler", c"WKNavigationDelegate"] {
                        if let Some(p) = objc2::runtime::AnyProtocol::get(p) {
                            b.add_protocol(p);
                        }
                    }
                    Some(b.register())
                });
                if let Some(class) = class {
                    d.set(unsafe { msg_send![class, new] });
                }
            }
            d.get()
        })
    }

    /// Puts the bridge and `script` in the pages of the web view with `config`.
    unsafe fn add_scripts(controller: *mut AnyObject, script: &str) {
        let Some(class) = AnyClass::get(c"WKUserScript") else { return };
        unsafe {
            let _: () = msg_send![controller, removeAllUserScripts];
            let source = NSString::from_str(&super::first_scripts(SEND, script));
            let s: *mut AnyObject = msg_send![class, alloc];
            // (WKUserScriptInjectionTimeAtDocumentStart, the main frame only.)
            let s: *mut AnyObject = msg_send![s, initWithSource: &*source, injectionTime: 0isize, forMainFrameOnly: true];
            let _: () = msg_send![controller, addUserScript: s];
            let _: () = msg_send![s, release];
        }
    }

    /// No completion block (nil), typed as a block.
    #[repr(transparent)]
    struct NoBlock(*const std::ffi::c_void);
    unsafe impl objc2::encode::Encode for NoBlock {
        const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Block;
    }

    /// Runs a script in the web view `key`.
    pub fn eval(key: u64, js: &str) {
        let Some(view) = SHOWN.with(|s| s.borrow().get(&key).map(|s| s.view)) else { return };
        unsafe {
            let source = NSString::from_str(js);
            let _: () = msg_send![view, evaluateJavaScript: &*source, completionHandler: NoBlock(std::ptr::null())];
        }
    }

    thread_local! {
        static SHOWN: RefCell<HashMap<u64, Shown>> = RefCell::new(HashMap::new());
    }

    fn webkit() -> bool {
        static LOADED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *LOADED.get_or_init(|| unsafe { !libc::dlopen(c"/System/Library/Frameworks/WebKit.framework/WebKit".as_ptr(), libc::RTLD_LAZY).is_null() })
    }

    fn load(view: *mut AnyObject, url: &str, html: &str) {
        unsafe {
            if !url.is_empty() {
                if super::is_file(url) {
                    // A file, with the folder it's in (for its pictures and styles).
                    let path = NSString::from_str(url);
                    let file: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: &*path];
                    let folder: *mut AnyObject = msg_send![file, URLByDeletingLastPathComponent];
                    let _: *mut AnyObject = msg_send![view, loadFileURL: file, allowingReadAccessToURL: folder];
                } else {
                    let text = NSString::from_str(url);
                    let address: *mut AnyObject = msg_send![class!(NSURL), URLWithString: &*text];
                    if address.is_null() {
                        return;
                    }
                    let request: *mut AnyObject = msg_send![class!(NSURLRequest), requestWithURL: address];
                    let _: *mut AnyObject = msg_send![view, loadRequest: request];
                }
            } else {
                let text = NSString::from_str(html);
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: *mut AnyObject = msg_send![view, loadHTMLString: &*text, baseURL: nil];
            }
        }
    }

    pub fn sync(window: &Window, views: &HashMap<u64, Wanted>) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
        sync_in(h.ns_view.as_ptr() as *mut AnyObject, views);
    }

    /// Loads a page into a web view in a view of its own (no window), and
    /// says the page's title once it's loaded. For `tests/web.rs`, on the
    /// main thread.
    pub fn check(html: &str) -> Result<String, String> {
        unsafe {
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 200.0));
            let parent: *mut AnyObject = msg_send![class!(NSView), alloc];
            let parent: *mut AnyObject = msg_send![parent, initWithFrame: frame];
            let mut views = HashMap::new();
            let rect = super::super::layout::Rect { x: 10.0, y: 10.0, w: 300.0, h: 180.0 };
            views.insert(1, Wanted { url: String::new(), html: html.to_string(), script: String::new(), rect, visible: true });
            sync_in(parent, &views);
            let view = SHOWN.with(|s| s.borrow().get(&1).map(|s| s.view)).ok_or("no web view")?;
            let start = std::time::Instant::now();
            unsafe extern "C" {
                fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, once: u8) -> i32;
                static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            }
            while start.elapsed().as_secs_f64() < 10.0 {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0);
                let title: *mut AnyObject = msg_send![view, title];
                if !title.is_null() {
                    let text: *const std::ffi::c_char = msg_send![title, UTF8String];
                    let title = std::ffi::CStr::from_ptr(text).to_string_lossy().to_string();
                    if !title.is_empty() {
                        let f: NSRect = msg_send![view, frame];
                        sync_in(parent, &HashMap::new());
                        return Ok(format!("title {title:?}, frame {} {} {} {}", f.origin.x, f.origin.y, f.size.width, f.size.height));
                    }
                }
            }
            Err("the page didn't load".into())
        }
    }

    fn sync_in(parent: *mut AnyObject, views: &HashMap<u64, Wanted>) {
        SHOWN.with(|shown| {
            let mut shown = shown.borrow_mut();
            // Those of this window that aren't there any more go.
            let gone: Vec<u64> = shown.iter().filter(|(k, s)| s.parent == parent && !views.contains_key(k)).map(|(k, _)| *k).collect();
            for key in gone {
                if let Some(s) = shown.remove(&key) {
                    unsafe {
                        // (The controller holds its handler: it lets it go.)
                        let config: *mut AnyObject = msg_send![s.view, configuration];
                        let controller: *mut AnyObject = msg_send![config, userContentController];
                        let name = NSString::from_str("tessel");
                        let _: () = msg_send![controller, removeScriptMessageHandlerForName: &*name];
                        let nil: *mut AnyObject = std::ptr::null_mut();
                        let _: () = msg_send![s.view, setNavigationDelegate: nil];
                        let _: () = msg_send![s.view, removeFromSuperview];
                        let _: () = msg_send![s.view, release];
                    }
                }
            }
            if views.is_empty() || !webkit() {
                return;
            }
            let Some(web_class) = AnyClass::get(c"WKWebView") else { return };
            let Some(config_class) = AnyClass::get(c"WKWebViewConfiguration") else { return };
            unsafe {
                let bounds: NSRect = msg_send![parent, bounds];
                let flipped: bool = msg_send![parent, isFlipped];
                for (key, want) in views {
                    let r = want.rect;
                    let y = if flipped { r.y } else { bounds.size.height - r.y - r.h };
                    let frame = NSRect::new(NSPoint::new(r.x, y), NSSize::new(r.w.max(0.0), r.h.max(0.0)));
                    let s = shown.entry(*key).or_insert_with(|| {
                        let config: *mut AnyObject = msg_send![config_class, new];
                        let controller: *mut AnyObject = msg_send![config, userContentController];
                        let delegate = delegate();
                        if !delegate.is_null() {
                            let name = NSString::from_str("tessel");
                            let _: () = msg_send![controller, addScriptMessageHandler: delegate, name: &*name];
                        }
                        add_scripts(controller, &want.script);
                        let view: *mut AnyObject = msg_send![web_class, alloc];
                        let view: *mut AnyObject = msg_send![view, initWithFrame: frame, configuration: config];
                        let _: () = msg_send![config, release];
                        if !delegate.is_null() {
                            let _: () = msg_send![view, setNavigationDelegate: delegate];
                        }
                        let _: () = msg_send![parent, addSubview: view];
                        Shown { view, parent, loaded: (String::new(), String::new()), script: want.script.clone() }
                    });
                    if s.script != want.script {
                        // (For the pages it loads from now on.)
                        s.script = want.script.clone();
                        let config: *mut AnyObject = msg_send![s.view, configuration];
                        let controller: *mut AnyObject = msg_send![config, userContentController];
                        add_scripts(controller, &want.script);
                    }
                    let _: () = msg_send![s.view, setFrame: frame];
                    let _: () = msg_send![s.view, setHidden: !want.visible];
                    if s.loaded != (want.url.clone(), want.html.clone()) {
                        s.loaded = (want.url.clone(), want.html.clone());
                        super::loading(*key);
                        load(s.view, &want.url, &want.html);
                    }
                }
            }
        });
    }
}

// ===== Windows: WebView2 =====

#[cfg(all(windows, feature = "native"))]
#[allow(non_snake_case)]
mod win {
    //! WebView2, without its loader library: the runtime installed with the
    //! system (or by the user) is found in its folder, and its environment
    //! made with the function its DLL has for that. Its interfaces are used
    //! by their places in their tables of functions, as WebView2.h has them.

    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;

    use windows::core::{implement, interface, IUnknown, IUnknown_Vtbl, Interface, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HMODULE, HWND, RECT};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    use super::Wanted;

    /// `ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler`.
    #[interface("4e8a3389-c9d8-4bd2-b6b5-124fee6cc14d")]
    unsafe trait EnvironmentMade: IUnknown {
        fn Invoke(&self, result: HRESULT, environment: *mut c_void) -> HRESULT;
    }

    /// `ICoreWebView2CreateCoreWebView2ControllerCompletedHandler`.
    #[interface("6c4819f3-c9b7-4260-8127-c9f5bde7f68c")]
    unsafe trait ControllerMade: IUnknown {
        fn Invoke(&self, result: HRESULT, controller: *mut c_void) -> HRESULT;
    }

    /// `ICoreWebView2WebMessageReceivedEventHandler`.
    #[interface("57213f19-00e6-49fa-8e07-898ea01ecbd2")]
    unsafe trait MessageReceived: IUnknown {
        fn Invoke(&self, sender: *mut c_void, args: *mut c_void) -> HRESULT;
    }

    /// `ICoreWebView2NavigationCompletedEventHandler`.
    #[interface("d33a35bf-1c49-4f98-93ab-006e0533fe1c")]
    unsafe trait NavigationCompleted: IUnknown {
        fn Invoke(&self, sender: *mut c_void, args: *mut c_void) -> HRESULT;
    }

    /// `ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler`.
    #[interface("b99369f3-9b11-47b5-bc6f-8e7895fcea17")]
    unsafe trait ScriptAdded: IUnknown {
        fn Invoke(&self, result: HRESULT, id: PCWSTR) -> HRESULT;
    }

    /// `ICoreWebView2ExecuteScriptCompletedHandler`.
    #[interface("49511172-cc67-4bca-9923-137112f4c4cc")]
    unsafe trait ScriptRan: IUnknown {
        fn Invoke(&self, result: HRESULT, json: PCWSTR) -> HRESULT;
    }

    /// How a page's bridge posts to the app.
    const SEND: &str = "window.chrome.webview.postMessage";

    // Places in the interfaces' tables (after IUnknown's three).
    const WEBVIEW_SOURCE: usize = 4;
    const WEBVIEW_ADD_NAVIGATION_COMPLETED: usize = 15;
    const WEBVIEW_ADD_SCRIPT: usize = 27;
    const WEBVIEW_REMOVE_SCRIPT: usize = 28;
    const WEBVIEW_EXECUTE_SCRIPT: usize = 29;
    const WEBVIEW_ADD_MESSAGE_RECEIVED: usize = 34;
    const MESSAGE_AS_STRING: usize = 5;
    const NAVIGATION_IS_SUCCESS: usize = 3;
    const ENV_CREATE_CONTROLLER: usize = 3;
    const CONTROLLER_SET_VISIBLE: usize = 4;
    const CONTROLLER_SET_BOUNDS: usize = 6;
    const CONTROLLER_CLOSE: usize = 24;
    const CONTROLLER_WEBVIEW: usize = 25;
    const WEBVIEW_NAVIGATE: usize = 5;
    const WEBVIEW_NAVIGATE_TO_STRING: usize = 6;

    /// The function at `index` in a COM object's table.
    unsafe fn method<F: Copy>(object: *mut c_void, index: usize) -> F {
        unsafe {
            let table = *(object as *const *const usize);
            std::mem::transmute_copy(&*table.add(index))
        }
    }

    unsafe fn release(object: *mut c_void) {
        if !object.is_null() {
            unsafe { drop(IUnknown::from_raw(object)) };
        }
    }

    enum Environment {
        None,
        Making,
        Made(*mut c_void),
        Failed,
    }

    /// A web view: being made, or made (its controller and browser).
    struct Shown {
        hwnd: isize,
        controller: *mut c_void,
        webview: *mut c_void,
        want: Wanted,
        loaded: (String, String),
        scale: f64,
        /// The id of the script its pages get first (the bridge and
        /// `script:`), once it's been added, and that script's `script:`.
        script_id: Option<String>,
        script: String,
    }

    fn wide(t: &str) -> Vec<u16> {
        t.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A string WebView2 gave (its to free).
    unsafe fn take(p: PWSTR) -> String {
        if p.is_null() {
            return String::new();
        }
        unsafe {
            let text = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const c_void));
            text
        }
    }

    #[implement(MessageReceived)]
    struct Received {
        key: u64,
    }

    impl MessageReceived_Impl for Received_Impl {
        unsafe fn Invoke(&self, _sender: *mut c_void, args: *mut c_void) -> HRESULT {
            unsafe {
                let mut text = PWSTR::null();
                let get: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT = method(args, MESSAGE_AS_STRING);
                if get(args, &mut text).is_ok() {
                    super::received(self.key, &take(text));
                }
            }
            HRESULT(0)
        }
    }

    #[implement(NavigationCompleted)]
    struct Navigated {
        key: u64,
    }

    impl NavigationCompleted_Impl for Navigated_Impl {
        unsafe fn Invoke(&self, sender: *mut c_void, args: *mut c_void) -> HRESULT {
            unsafe {
                let mut ok = windows::core::BOOL(0);
                let is_success: unsafe extern "system" fn(*mut c_void, *mut windows::core::BOOL) -> HRESULT = method(args, NAVIGATION_IS_SUCCESS);
                let _ = is_success(args, &mut ok);
                if ok.as_bool() {
                    let mut source = PWSTR::null();
                    let get: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT = method(sender, WEBVIEW_SOURCE);
                    let _ = get(sender, &mut source);
                    super::loaded(self.key, take(source));
                } else {
                    super::settled(self.key);
                }
            }
            HRESULT(0)
        }
    }

    #[implement(ScriptAdded)]
    struct Added {
        key: u64,
        /// The first: the page is loaded once it's in place.
        first: bool,
    }

    impl ScriptAdded_Impl for Added_Impl {
        unsafe fn Invoke(&self, result: HRESULT, id: PCWSTR) -> HRESULT {
            let id = if result.is_ok() && !id.is_null() { unsafe { id.to_string().ok() } } else { None };
            SHOWN.with(|s| {
                // (Should WebView2 answer at once, inside `apply`: no id kept.)
                let Ok(mut s) = s.try_borrow_mut() else { return };
                if let Some(shown) = s.get_mut(&self.key) {
                    shown.script_id = id;
                    if self.first {
                        apply(self.key, shown, true);
                    }
                }
            });
            HRESULT(0)
        }
    }

    #[implement(ScriptRan)]
    struct Ran;

    impl ScriptRan_Impl for Ran_Impl {
        unsafe fn Invoke(&self, _result: HRESULT, _json: PCWSTR) -> HRESULT {
            HRESULT(0)
        }
    }

    /// Gives the web view `key` the script its pages get first (the bridge
    /// and `script`), in place of the one it had. (Not while `SHOWN` is
    /// borrowed when `first`: if it can't be added, the page is loaded.)
    unsafe fn add_script(key: u64, webview: *mut c_void, old: Option<String>, script: &str, first: bool) {
        unsafe {
            if let Some(old) = old {
                let old = wide(&old);
                let remove: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT = method(webview, WEBVIEW_REMOVE_SCRIPT);
                let _ = remove(webview, PCWSTR(old.as_ptr()));
            }
            let source = wide(&super::first_scripts(SEND, script));
            let handler: ScriptAdded = Added { key, first }.into();
            let add: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT = method(webview, WEBVIEW_ADD_SCRIPT);
            if add(webview, PCWSTR(source.as_ptr()), handler.as_raw()).is_err() && first {
                // (Without the bridge, the page is shown all the same.)
                SHOWN.with(|s| {
                    if let Some(shown) = s.borrow_mut().get_mut(&key) {
                        apply(key, shown, true);
                    }
                });
            }
        }
    }

    /// Runs a script in the web view `key`.
    pub fn eval(key: u64, js: &str) {
        let Some(webview) = SHOWN.with(|s| s.borrow().get(&key).map(|s| s.webview)).filter(|w| !w.is_null()) else { return };
        unsafe {
            let source = wide(js);
            let handler: ScriptRan = Ran.into();
            let run: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT = method(webview, WEBVIEW_EXECUTE_SCRIPT);
            let _ = run(webview, PCWSTR(source.as_ptr()), handler.as_raw());
        }
    }

    thread_local! {
        static ENVIRONMENT: RefCell<Environment> = const { RefCell::new(Environment::None) };
        static SHOWN: RefCell<HashMap<u64, Shown>> = RefCell::new(HashMap::new());
    }

    /// The newest WebView2 runtime's DLL installed, where the system (or the user) has them.
    fn runtime_dll() -> Option<Vec<u16>> {
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let roots = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"];
        let mut best: Option<(Vec<u32>, std::path::PathBuf)> = None;
        for root in roots {
            let Some(base) = std::env::var_os(root) else { continue };
            let apps = std::path::Path::new(&base).join("Microsoft").join("EdgeWebView").join("Application");
            let Ok(entries) = std::fs::read_dir(&apps) else { continue };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let Some(version) = name.split('.').map(|p| p.parse::<u32>().ok()).collect::<Option<Vec<u32>>>() else { continue };
                let dll = e.path().join("EBWebView").join(arch).join("EmbeddedBrowserWebView.dll");
                if dll.exists() && best.as_ref().is_none_or(|(v, _)| version > *v) {
                    best = Some((version, dll));
                }
            }
        }
        let (_, dll) = best?;
        Some(dll.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect())
    }

    /// Where the browser keeps what it keeps: the app's own folder in the user's.
    fn data_folder() -> Vec<u16> {
        let app = std::env::current_exe().ok().and_then(|e| e.file_stem().map(|s| s.to_string_lossy().to_string())).unwrap_or_else(|| "Tessel".into());
        let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let folder = base.join(app).join("WebView2");
        let _ = std::fs::create_dir_all(&folder);
        folder.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[implement(EnvironmentMade)]
    struct EnvironmentDone;

    impl EnvironmentMade_Impl for EnvironmentDone_Impl {
        unsafe fn Invoke(&self, result: HRESULT, environment: *mut c_void) -> HRESULT {
            if result.is_err() || environment.is_null() {
                ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Failed);
                eprintln!("warning: WebView2 can't start ({result:?})");
                return HRESULT(0);
            }
            unsafe {
                // (Kept: the handler's is only lent.)
                let kept = IUnknown::from_raw_borrowed(&environment).map(|u| u.clone().into_raw());
                ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Made(kept.unwrap_or(environment)));
            }
            // The views waiting for it.
            let waiting: Vec<(u64, isize)> = SHOWN.with(|s| s.borrow().iter().map(|(k, v)| (*k, v.hwnd)).collect());
            for (key, hwnd) in waiting {
                make_controller(key, HWND(hwnd as *mut c_void));
            }
            HRESULT(0)
        }
    }

    #[implement(ControllerMade)]
    struct ControllerDone {
        key: u64,
    }

    impl ControllerMade_Impl for ControllerDone_Impl {
        unsafe fn Invoke(&self, result: HRESULT, controller: *mut c_void) -> HRESULT {
            if result.is_err() || controller.is_null() {
                return HRESULT(0);
            }
            unsafe {
                let Some(controller) = IUnknown::from_raw_borrowed(&controller).map(|u| u.clone().into_raw()) else { return HRESULT(0) };
                let mut webview: *mut c_void = std::ptr::null_mut();
                let get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT = method(controller, CONTROLLER_WEBVIEW);
                let _ = get(controller, &mut webview);
                let gone = SHOWN.with(|s| {
                    let mut s = s.borrow_mut();
                    match s.get_mut(&self.key) {
                        Some(shown) => {
                            shown.controller = controller;
                            shown.webview = webview;
                            false
                        }
                        None => true,
                    }
                });
                if gone {
                    close(controller, webview);
                    return HRESULT(0);
                }
                // Its messages and loads, then the script its pages get
                // first; once that's in place, it loads its page.
                let mut token = 0i64;
                let on_message: MessageReceived = Received { key: self.key }.into();
                let add: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT = method(webview, WEBVIEW_ADD_MESSAGE_RECEIVED);
                let _ = add(webview, on_message.as_raw(), &mut token);
                let on_load: NavigationCompleted = Navigated { key: self.key }.into();
                let add: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT = method(webview, WEBVIEW_ADD_NAVIGATION_COMPLETED);
                let _ = add(webview, on_load.as_raw(), &mut token);
                let script = SHOWN.with(|s| {
                    let mut s = s.borrow_mut();
                    let shown = s.get_mut(&self.key)?;
                    shown.script = shown.want.script.clone();
                    // (Its place, until its page is loaded.)
                    let r = shown.want.rect;
                    let px = |v: f64| (v * shown.scale).round() as i32;
                    let bounds = RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) };
                    let set_bounds: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT = method(controller, CONTROLLER_SET_BOUNDS);
                    let _ = set_bounds(controller, bounds);
                    Some(shown.script.clone())
                });
                add_script(self.key, webview, None, &script.unwrap_or_default(), true);
            }
            HRESULT(0)
        }
    }

    fn start_environment() {
        let Some(dll) = runtime_dll() else {
            ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Failed);
            eprintln!("warning: WebView2 isn't installed, so `WebView` shows nothing");
            return;
        };
        ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Making);
        unsafe {
            let Ok(module): Result<HMODULE, _> = LoadLibraryW(PCWSTR(dll.as_ptr())) else {
                ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Failed);
                return;
            };
            let Some(create) = GetProcAddress(module, windows::core::s!("CreateWebViewEnvironmentWithOptionsInternal")) else {
                ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Failed);
                return;
            };
            type Create = unsafe extern "system" fn(bool, i32, PCWSTR, *mut c_void, *mut c_void) -> HRESULT;
            let create: Create = std::mem::transmute(create);
            let folder = data_folder();
            let handler: EnvironmentMade = EnvironmentDone.into();
            // (The installed runtime; no options.)
            let made = create(true, 0, PCWSTR(folder.as_ptr()), std::ptr::null_mut(), handler.as_raw());
            if made.is_err() {
                ENVIRONMENT.with(|e| *e.borrow_mut() = Environment::Failed);
                eprintln!("warning: WebView2 can't start ({made:?})");
            }
        }
    }

    fn make_controller(key: u64, hwnd: HWND) {
        let env = ENVIRONMENT.with(|e| match *e.borrow() {
            Environment::Made(p) => Some(p),
            _ => None,
        });
        let Some(env) = env else { return };
        unsafe {
            let handler: ControllerMade = ControllerDone { key }.into();
            let create: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT = method(env, ENV_CREATE_CONTROLLER);
            let _ = create(env, hwnd, handler.as_raw());
        }
    }

    unsafe fn close(controller: *mut c_void, webview: *mut c_void) {
        unsafe {
            if !controller.is_null() {
                let close: unsafe extern "system" fn(*mut c_void) -> HRESULT = method(controller, CONTROLLER_CLOSE);
                let _ = close(controller);
            }
            release(webview);
            release(controller);
        }
    }

    /// Gives a made web view its place and visibility, and what it shows.
    fn apply(key: u64, s: &mut Shown, force: bool) {
        if s.controller.is_null() {
            return;
        }
        if s.script != s.want.script && !s.webview.is_null() {
            // (For the pages it loads from now on.)
            s.script = s.want.script.clone();
            unsafe { add_script(key, s.webview, s.script_id.take(), &s.script, false) };
        }
        unsafe {
            let r = s.want.rect;
            let px = |v: f64| (v * s.scale).round() as i32;
            let bounds = RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) };
            let set_bounds: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT = method(s.controller, CONTROLLER_SET_BOUNDS);
            let _ = set_bounds(s.controller, bounds);
            let set_visible: unsafe extern "system" fn(*mut c_void, windows::core::BOOL) -> HRESULT = method(s.controller, CONTROLLER_SET_VISIBLE);
            let _ = set_visible(s.controller, s.want.visible.into());
            let wanted = (s.want.url.clone(), s.want.html.clone());
            if (force || s.loaded != wanted) && !s.webview.is_null() {
                s.loaded = wanted;
                super::loading(key);
                if !s.want.url.is_empty() {
                    let address = if super::is_file(&s.want.url) { format!("file:///{}", s.want.url.replace('\\', "/")) } else { s.want.url.clone() };
                    let text = wide(&address);
                    let navigate: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT = method(s.webview, WEBVIEW_NAVIGATE);
                    let _ = navigate(s.webview, PCWSTR(text.as_ptr()));
                } else {
                    let text = wide(&s.want.html);
                    let show: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT = method(s.webview, WEBVIEW_NAVIGATE_TO_STRING);
                    let _ = show(s.webview, PCWSTR(text.as_ptr()));
                }
            }
        }
    }

    pub fn sync(window: &Window, scale: f64, views: &HashMap<u64, Wanted>) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get();
        let gone: Vec<(*mut c_void, *mut c_void)> = SHOWN.with(|s| {
            let mut s = s.borrow_mut();
            let keys: Vec<u64> = s.iter().filter(|(k, v)| v.hwnd == hwnd && !views.contains_key(k)).map(|(k, _)| *k).collect();
            keys.into_iter().filter_map(|k| s.remove(&k)).map(|v| (v.controller, v.webview)).collect()
        });
        for (controller, webview) in gone {
            unsafe { close(controller, webview) };
        }
        if views.is_empty() {
            return;
        }
        let state = ENVIRONMENT.with(|e| match *e.borrow() {
            Environment::None => 0,
            Environment::Making => 1,
            Environment::Made(_) => 2,
            Environment::Failed => 3,
        });
        if state == 3 {
            return;
        }
        let mut new = Vec::new();
        SHOWN.with(|s| {
            let mut s = s.borrow_mut();
            for (key, want) in views {
                match s.get_mut(key) {
                    Some(shown) => {
                        shown.scale = scale;
                        if shown.want != *want {
                            shown.want = want.clone();
                            apply(*key, shown, false);
                        }
                    }
                    None => {
                        s.insert(
                            *key,
                            Shown {
                                hwnd,
                                controller: std::ptr::null_mut(),
                                webview: std::ptr::null_mut(),
                                want: want.clone(),
                                loaded: (String::new(), String::new()),
                                scale,
                                script_id: None,
                                script: String::new(),
                            },
                        );
                        new.push(*key);
                    }
                }
            }
        });
        if state == 0 {
            start_environment();
        } else if state == 2 {
            for key in new {
                make_controller(key, HWND(hwnd as *mut c_void));
            }
        }
    }
}

// ===== Linux: WebKitGTK =====

#[cfg(target_os = "linux")]
mod gtk {
    //! WebKitGTK's view, in a GtkPlug: a GTK window that's put inside
    //! another program's X11 window (the app's), where it's moved to the
    //! `WebView`'s place. GTK, GDK and WebKitGTK are loaded as the first
    //! web view shows, not linked: without them (or on Wayland, where one
    //! program's window can't be put in another's), the view shows what it
    //! would load, as elsewhere.

    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::{CString, c_char, c_int, c_ulong, c_void};
    use std::sync::OnceLock;

    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    use super::Wanted;

    type Ptr = *mut c_void;

    struct Gtk {
        _libs: Vec<libloading::Library>,
        plug_new: unsafe extern "C" fn(c_ulong) -> Ptr,
        web_view_new: unsafe extern "C" fn() -> Ptr,
        container_add: unsafe extern "C" fn(Ptr, Ptr),
        show_all: unsafe extern "C" fn(Ptr),
        show: unsafe extern "C" fn(Ptr),
        hide: unsafe extern "C" fn(Ptr),
        destroy: unsafe extern "C" fn(Ptr),
        set_size_request: unsafe extern "C" fn(Ptr, c_int, c_int),
        get_window: unsafe extern "C" fn(Ptr) -> Ptr,
        move_resize: unsafe extern "C" fn(Ptr, c_int, c_int, c_int, c_int),
        window_show: unsafe extern "C" fn(Ptr),
        load_uri: unsafe extern "C" fn(Ptr, *const c_char),
        load_html: unsafe extern "C" fn(Ptr, *const c_char, *const c_char),
        iteration: unsafe extern "C" fn(Ptr, c_int) -> c_int,
        // Talking to the page.
        manager_new: unsafe extern "C" fn() -> Ptr,
        web_view_with_manager: unsafe extern "C" fn(Ptr) -> Ptr,
        register_handler: unsafe extern "C" fn(Ptr, *const c_char) -> c_int,
        script_new: unsafe extern "C" fn(*const c_char, c_int, c_int, *const *const c_char, *const *const c_char) -> Ptr,
        add_script: unsafe extern "C" fn(Ptr, Ptr),
        remove_scripts: unsafe extern "C" fn(Ptr),
        script_unref: unsafe extern "C" fn(Ptr),
        result_value: unsafe extern "C" fn(Ptr) -> Ptr,
        value_to_string: unsafe extern "C" fn(Ptr) -> *mut c_char,
        get_uri: unsafe extern "C" fn(Ptr) -> *const c_char,
        run_javascript: unsafe extern "C" fn(Ptr, *const c_char, Ptr, Ptr, Ptr),
        signal_connect: unsafe extern "C" fn(Ptr, *const c_char, Ptr, Ptr, Ptr, c_int) -> c_ulong,
        free: unsafe extern "C" fn(Ptr),
    }

    unsafe impl Send for Gtk {}
    unsafe impl Sync for Gtk {}

    fn gtk() -> Option<&'static Gtk> {
        static GTK: OnceLock<Option<Gtk>> = OnceLock::new();
        GTK.get_or_init(|| unsafe { load_gtk() }).as_ref()
    }

    unsafe fn load_gtk() -> Option<Gtk> {
        let open = |name: &str| unsafe { libloading::Library::new(name) }.ok();
        let gtk = open("libgtk-3.so.0")?;
        let gdk = open("libgdk-3.so.0")?;
        let webkit = open("libwebkit2gtk-4.1.so.0").or_else(|| open("libwebkit2gtk-4.0.so.37"))?;
        let glib = open("libglib-2.0.so.0")?;
        let gobject = open("libgobject-2.0.so.0")?;
        macro_rules! f {
            ($lib:expr, $name:literal) => {
                *unsafe { $lib.get(concat!($name, "\0").as_bytes()) }.ok()?
            };
        }
        // GTK on X11 (where its window can go in the app's), whatever the
        // desktop.
        let init_check: unsafe extern "C" fn(*mut c_int, *mut c_void) -> c_int = f!(gtk, "gtk_init_check");
        let set_backends: unsafe extern "C" fn(*const c_char) = f!(gdk, "gdk_set_allowed_backends");
        unsafe {
            set_backends(c"x11".as_ptr());
            if init_check(std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return None;
            }
        }
        let g = Gtk {
            plug_new: f!(gtk, "gtk_plug_new"),
            web_view_new: f!(webkit, "webkit_web_view_new"),
            container_add: f!(gtk, "gtk_container_add"),
            show_all: f!(gtk, "gtk_widget_show_all"),
            show: f!(gtk, "gtk_widget_show"),
            hide: f!(gtk, "gtk_widget_hide"),
            destroy: f!(gtk, "gtk_widget_destroy"),
            set_size_request: f!(gtk, "gtk_widget_set_size_request"),
            get_window: f!(gtk, "gtk_widget_get_window"),
            move_resize: f!(gdk, "gdk_window_move_resize"),
            window_show: f!(gdk, "gdk_window_show"),
            load_uri: f!(webkit, "webkit_web_view_load_uri"),
            load_html: f!(webkit, "webkit_web_view_load_html"),
            iteration: f!(glib, "g_main_context_iteration"),
            manager_new: f!(webkit, "webkit_user_content_manager_new"),
            web_view_with_manager: f!(webkit, "webkit_web_view_new_with_user_content_manager"),
            register_handler: f!(webkit, "webkit_user_content_manager_register_script_message_handler"),
            script_new: f!(webkit, "webkit_user_script_new"),
            add_script: f!(webkit, "webkit_user_content_manager_add_script"),
            remove_scripts: f!(webkit, "webkit_user_content_manager_remove_all_scripts"),
            script_unref: f!(webkit, "webkit_user_script_unref"),
            // (JavaScriptCore's, found through WebKit, which uses it.)
            result_value: f!(webkit, "webkit_javascript_result_get_js_value"),
            value_to_string: f!(webkit, "jsc_value_to_string"),
            get_uri: f!(webkit, "webkit_web_view_get_uri"),
            run_javascript: f!(webkit, "webkit_web_view_run_javascript"),
            signal_connect: f!(gobject, "g_signal_connect_data"),
            free: f!(glib, "g_free"),
            _libs: Vec::new(),
        };
        Some(Gtk { _libs: vec![gtk, gdk, webkit, glib, gobject], ..g })
    }

    /// A web view showing: its GtkPlug, its WebKitWebView, and what it was
    /// last told.
    struct Shown {
        plug: Ptr,
        view: Ptr,
        manager: Ptr,
        wanted: Wanted,
    }

    thread_local! {
        static SHOWN: RefCell<HashMap<(u64, u64), Shown>> = RefCell::new(HashMap::new());
        /// Web views whose page failed to load (told when loading ends).
        static FAILED: RefCell<std::collections::HashSet<u64>> = RefCell::new(std::collections::HashSet::new());
    }

    /// How a page's bridge posts to the app.
    const SEND: &str = "window.webkit.messageHandlers.tessel.postMessage";

    /// A message from a page's bridge (`data`: the web view's key).
    unsafe extern "C" fn message(_manager: Ptr, result: Ptr, data: Ptr) {
        let Some(g) = gtk() else { return };
        unsafe {
            let value = (g.result_value)(result);
            if value.is_null() {
                return;
            }
            let text = (g.value_to_string)(value);
            if text.is_null() {
                return;
            }
            let s = std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned();
            (g.free)(text as Ptr);
            super::received(data as u64, &s);
        }
    }

    /// Loading moved on: 3 is WEBKIT_LOAD_FINISHED.
    unsafe extern "C" fn load_changed(view: Ptr, event: c_int, data: Ptr) {
        if event != 3 {
            return;
        }
        let key = data as u64;
        if FAILED.with(|f| f.borrow_mut().remove(&key)) {
            super::settled(key);
            return;
        }
        let Some(g) = gtk() else { return };
        let uri = unsafe { (g.get_uri)(view) };
        let url = if uri.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(uri) }.to_string_lossy().into_owned() };
        super::loaded(key, url);
    }

    /// A page failed to load (loading then ends, as for any page).
    unsafe extern "C" fn load_failed(_view: Ptr, _event: c_int, _uri: *const c_char, _error: Ptr, data: Ptr) -> c_int {
        FAILED.with(|f| f.borrow_mut().insert(data as u64));
        0
    }

    /// Puts the bridge and `script` in the pages of the web view with `manager`.
    unsafe fn add_scripts(g: &Gtk, manager: Ptr, script: &str) {
        unsafe {
            (g.remove_scripts)(manager);
            // (The top frame only, at the start of the document.)
            let s = (g.script_new)(c(&super::first_scripts(SEND, script)).as_ptr(), 1, 0, std::ptr::null(), std::ptr::null());
            if !s.is_null() {
                (g.add_script)(manager, s);
                (g.script_unref)(s);
            }
        }
    }

    /// Runs a script in the web view `key`.
    pub fn eval(key: u64, js: &str) {
        let Some(g) = gtk() else { return };
        let view = SHOWN.with(|s| s.borrow().iter().find(|((_, k), _)| *k == key).map(|(_, s)| s.view));
        if let Some(view) = view {
            unsafe { (g.run_javascript)(view, c(js).as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        }
    }

    fn c(s: &str) -> CString {
        CString::new(s.replace('\0', "")).unwrap_or_default()
    }

    /// The address to load: a file's path as a `file://` one.
    fn address(url: &str) -> String {
        if !super::is_file(url) {
            return url.to_string();
        }
        let full = std::fs::canonicalize(url).unwrap_or_else(|_| url.into());
        format!("file://{}", full.to_string_lossy())
    }

    fn load(g: &Gtk, key: u64, view: Ptr, w: &Wanted) {
        super::loading(key);
        unsafe {
            if w.url.is_empty() {
                (g.load_html)(view, c(&w.html).as_ptr(), c("about:blank").as_ptr());
            } else {
                (g.load_uri)(view, c(&address(&w.url)).as_ptr());
            }
        }
    }

    pub fn sync(window: &Window, scale: f64, views: &HashMap<u64, Wanted>) {
        let RawWindowHandle::Xlib(handle) = (match window.window_handle() {
            Ok(h) => h.as_raw(),
            Err(_) => return,
        }) else {
            return;
        };
        let xid = handle.window;
        SHOWN.with(|shown| {
            let mut shown = shown.borrow_mut();
            if views.is_empty() && !shown.keys().any(|(w, _)| *w == xid as u64) {
                return;
            }
            let Some(g) = gtk() else { return };
            // Gone from the window: taken away.
            shown.retain(|(w, key), s| {
                let keep = *w != xid as u64 || views.contains_key(key);
                if !keep {
                    unsafe { (g.destroy)(s.plug) };
                }
                keep
            });
            for (key, wanted) in views {
                let entry = shown.entry((xid as u64, *key));
                let s = match entry {
                    std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                    std::collections::hash_map::Entry::Vacant(v) => unsafe {
                        let plug = (g.plug_new)(xid as c_ulong);
                        let manager = (g.manager_new)();
                        let view = if manager.is_null() { (g.web_view_new)() } else { (g.web_view_with_manager)(manager) };
                        if plug.is_null() || view.is_null() {
                            continue;
                        }
                        let data = *key as usize as Ptr;
                        if !manager.is_null() {
                            (g.register_handler)(manager, c"tessel".as_ptr());
                            type Message = unsafe extern "C" fn(Ptr, Ptr, Ptr);
                            let _ = (g.signal_connect)(manager, c"script-message-received::tessel".as_ptr(), message as Message as Ptr, data, std::ptr::null_mut(), 0);
                            add_scripts(g, manager, &wanted.script);
                        }
                        type Changed = unsafe extern "C" fn(Ptr, c_int, Ptr);
                        type Failed = unsafe extern "C" fn(Ptr, c_int, *const c_char, Ptr, Ptr) -> c_int;
                        let _ = (g.signal_connect)(view, c"load-changed".as_ptr(), load_changed as Changed as Ptr, data, std::ptr::null_mut(), 0);
                        let _ = (g.signal_connect)(view, c"load-failed".as_ptr(), load_failed as Failed as Ptr, data, std::ptr::null_mut(), 0);
                        (g.container_add)(plug, view);
                        (g.show_all)(plug);
                        load(g, *key, view, wanted);
                        v.insert(Shown { plug, view, manager, wanted: Wanted { url: String::new(), html: String::new(), ..wanted.clone() } })
                    },
                };
                if s.wanted.script != wanted.script && !s.manager.is_null() {
                    // (For the pages it loads from now on.)
                    unsafe { add_scripts(g, s.manager, &wanted.script) };
                }
                if (s.wanted.url != wanted.url || s.wanted.html != wanted.html) && !(s.wanted.url.is_empty() && s.wanted.html.is_empty()) {
                    load(g, *key, s.view, wanted);
                }
                // In pixels, where the view is in the window.
                let r = &wanted.rect;
                let (x, y) = ((r.x * scale).round() as c_int, (r.y * scale).round() as c_int);
                let (w, h) = (((r.w * scale).round() as c_int).max(1), ((r.h * scale).round() as c_int).max(1));
                unsafe {
                    if wanted.visible {
                        (g.show)(s.plug);
                        (g.set_size_request)(s.plug, w, h);
                        let gdk = (g.get_window)(s.plug);
                        if !gdk.is_null() {
                            (g.move_resize)(gdk, x, y, w, h);
                            // (A plug waits for the window it's in to show
                            // it, which only GTK's own sockets do.)
                            (g.window_show)(gdk);
                        }
                    } else {
                        (g.hide)(s.plug);
                    }
                }
                s.wanted = wanted.clone();
            }
        });
    }

    pub fn pump() -> bool {
        let any = SHOWN.with(|s| !s.borrow().is_empty());
        if !any {
            return false;
        }
        if let Some(g) = gtk() {
            // (Everything GTK has waiting, without waiting for more.)
            for _ in 0..100 {
                if unsafe { (g.iteration)(std::ptr::null_mut(), 0) } == 0 {
                    break;
                }
            }
        }
        true
    }
}
