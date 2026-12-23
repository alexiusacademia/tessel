---
title: What's new
description: What each release of Tessel added and fixed, newest first.
---

What each release of Tessel brought, newest first. To get the latest, run
`tessel update` (or take the update the IDE offers). See
[Installation](/start/installation/) if you don't have Tessel yet.

Tessel's first releases came quickly, several on some days, so each day's
are listed together under its last version. See
[How Tessel is made](/about/roadmap/#how-tessel-is-made).

## 0.28.1

*December 23, 2026*

**Fixed:**

- **WebSocket clients send at once:** a message given to
  `sendWebSocket` or `sendWebSocketData` on an `openWebSocket` client
  (`ws://` and `wss://`) waited for a message to arrive on that socket or
  for a ~30 ms tick before it went out, so every small request and answer
  took about 30 ms longer. It is now written at once: a round trip on the
  same machine went from 31 ms to 0.1 ms. ([#102](https://github.com/alexiusacademia/tessel/issues/102))

## 0.28.0

*December 21, 2026*

**New:**

- **Web pages that talk to the app:** a `WebView`'s page sends the app
  messages with `tessel.postMessage(value)`, which its new `onMessage:`
  block gets, and `runJavaScript("…", in: "map") { result in … }` runs
  JavaScript in the page and gives back its value as JSON (waiting for a
  promise). `onLoad:` is told when each page has loaded, and `script:` runs
  in every page before its own scripts. Web maps, chart libraries and
  editors written for the web can now be part of an app. See
  [Talking to the page](/ui/web/#talking-to-the-page), and the
  [webview](https://tessel-packages.syncster.dev/webview/) library, which
  adds calls both ways on top.
- **`webmessage "text"`** in a [headless run](/ui/testing/) stands in for a
  page's message, to test what an app does with it.

## 0.27.0

*December 14, 2026*

**New:**

- **`.onHover { inside in … }`** tells a view when the pointer comes over
  it and when it leaves, so a row can show its buttons only while the
  pointer is on it. The row stays hovered while the pointer is on its own
  button. See [Hover backgrounds](/ui/styling/#hover-backgrounds).
  ([#97](https://github.com/alexiusacademia/tessel/issues/97))
- **`Table(reveal:)`** scrolls a row into view when it changes, for a row
  the program selects itself, such as a feature clicked on a map. See
  [Showing a row the program picks](/ui/tables/#showing-a-row-the-program-picks).
  ([#96](https://github.com/alexiusacademia/tessel/issues/96))
- **Sending files and bytes:** `upload(url:from:progress:done:)` sends a
  file from the disk as it's read, with its progress, so a big file never
  has to fit in memory; `request(…, bodyData:)` sends bytes you already
  have. See [Uploading files](/ui/async/#uploading-files).
  ([#95](https://github.com/alexiusacademia/tessel/issues/95))

## 0.26.0

*December 12, 2026*

**New:**

- **Windows that remember where they were:** `app(…, autosave: true)` and
  `Window(…, autosave: "table")` open each window where the user last left
  it, as big as it was, and maximized if it was. A window whose screen is
  gone (a monitor was unplugged) opens on one that's there. See
  [Windows that remember where they were](/ui/menus-windows/#windows-that-remember-where-they-were).
  ([#94](https://github.com/alexiusacademia/tessel/issues/94))

## 0.25.0

*November 30, 2026*

**New:**

- **Files that come with an app:** list pictures, sounds, help pages and
  other files in `tessel.toml`'s `assets = ["assets"]`, and find them with
  `joinPath(appFolder(), "assets/logo.png")`. That works under `tessel run`,
  next to a built executable, and in every package: builds put them in the
  macOS app's `Contents/Resources`, the Windows installer, the Linux
  packages' `usr/share/<name>` and Android packages. See
  [Files that come with the app](/start/project/#files-that-come-with-the-app).
- **`.onDisappear { … }`** runs when a view leaves the window (an `if` stops
  showing it, or its `for` item goes): where a view stops the timer it
  started in `.onAppear`. See
  [Running code when a view disappears](/ui/apps-views/#running-code-when-a-view-disappears).
  ([#88](https://github.com/alexiusacademia/tessel/issues/88))
- **The views after an `if` stay the same views** when it stops showing its
  own: their `state` is kept, and their `.onAppear` doesn't run again.

**Changed:**

- **A timer redraws the window only when its block changed some `state`.**
  An app polling with `every(…)` costs almost nothing while nothing
  changes: a map viewer's idle CPU went from a whole core to under 1%.
  What the window shows after a timer must come from `state`.
  ([#93](https://github.com/alexiusacademia/tessel/issues/93))
- In a macOS app, `appFolder()` is `Contents/Resources`, where its files
  are.

**Fixed:**

- **A menu Picker's open list** stays in the window: with no room under or
  over its box it moves up to fit, and a list taller than the window
  scrolls. ([#92](https://github.com/alexiusacademia/tessel/issues/92))
- **A Picker bound to an optional** with a `.tag(nil)` option sets the
  right value. ([#90](https://github.com/alexiusacademia/tessel/issues/90))
- **`import "../my-lib" as mylib`** works for a folder whose name isn't a
  name in code. ([#89](https://github.com/alexiusacademia/tessel/issues/89))
- **An `if` without `else` at the end of a `fn -> View`** shows its views or
  nothing, as in a view's body. ([#91](https://github.com/alexiusacademia/tessel/issues/91))
- **`await f(x: await g())`** waits for `f` too (it read an unset result,
  and could crash).

## 0.24.1

*November 22, 2026*

**Fixed:**

- **`expect(x == .case)`** in a test works: a side written `.case`,
  `.case(…)`, `nil`, `[]` or `[:]` takes the other side's type, as it does
  outside `expect` (it said "can't tell which type `.case` belongs to"). A
  failing comparison still shows both sides. ([#86](https://github.com/alexiusacademia/tessel/issues/86))

## 0.24.0

*November 22, 2026*

**New:**

- **Servers on several threads:** `serveHTTP(port:workers:start:)` handles
  requests on that many worker threads at once, each with its own block
  made by `start:`. A slow request no longer holds up the rest, and a
  server uses more than one core: four workers answered 3.3 times as many
  slow requests a second as one thread. See
  [Many requests at once](/guides/networking/#many-requests-at-once-workers).
- **A runtime error in a worker doesn't stop the server:** it's printed,
  that worker's requests get a `500`, and a new worker takes its place.
- **`Shared<T>`:** one value that every thread may read and change, under a
  lock: `let hits = Shared(0)`, then `hits.update { n in n + 1 }` from any
  worker or background work. See [Shared](/reference/stdlib/#shared).
- **Answers in pieces:** `startHTTP`, `sendHTTP` and `endHTTP` send an
  answer bit by bit (in chunks, or with a length), for big files and
  server-sent events; `httpQueued` says how much waits, for slow clients.
- **WebSocket servers:** `acceptWebSocket` keeps a request open as a
  WebSocket; `sendWebSocket`, `sendWebSocketData` and `closeWebSocket` work
  on it as on a client's.
- **`randomBytes(count)`** gives bytes from the system's secure random
  number generator, for keys, tokens and salts. ([#84](https://github.com/alexiusacademia/tessel/issues/84))
- **`background` work can use top-level functions** and `Shared` values.
- **A header's value with line breaks** is sent as several headers of the
  same name, so an answer can set two cookies. ([#83](https://github.com/alexiusacademia/tessel/issues/83))

**Fixed:**

- **`readData(path, from:count:)` reads devices** like `/dev/urandom`,
  which have no size (it read nothing). ([#85](https://github.com/alexiusacademia/tessel/issues/85))
- **An HTTP/1.0 client that asks to keep its connection** is now told it's
  kept, instead of waiting for it to close. ([#82](https://github.com/alexiusacademia/tessel/issues/82))
- **A local function named like one of the struct's changing methods**
  (`if let add = hook { add(1) }`) no longer makes a method "change" its
  value. ([#81](https://github.com/alexiusacademia/tessel/issues/81))

## 0.23.1

*November 16, 2026*

**New:**

- **`Data(float32s:)` and `data.float32s()`** (and `float64s`) turn a whole
  list of decimal numbers into bytes and back in one step, as raw number
  files hold them: 2 million samples take a few milliseconds instead of a
  fifth of a second. See [Data](/reference/stdlib/#numbers-in-bytes). ([#80](https://github.com/alexiusacademia/tessel/issues/80))
- **An app's own Edit menu items take the standard ones' places** when they
  have the same keys: `MenuItem("Undo Mute Drums", shortcut: "cmd+z")`
  comes first, where Undo was, instead of after a keyless Undo. While a text
  field is edited it does what Undo would. ([#76](https://github.com/alexiusacademia/tessel/issues/76))
- **`email`** in `tessel.toml`'s `[app]` is the Linux package's maintainer
  address, and the lines of `description` after the first are its long
  description (it said "*Name* is a Tessel app."). ([#74](https://github.com/alexiusacademia/tessel/issues/74))

**Fixed:**

- **Menu shortcuts without Cmd** (`"m"`, `"space"`) no longer take keys
  from the text field being edited. ([#75](https://github.com/alexiusacademia/tessel/issues/75))
- **`GPUBuffer` in tuples and lists** (`(GPUBuffer<Float32>, Int)`,
  `buffers.enumerated()`) is no longer an "unknown type". ([#77](https://github.com/alexiusacademia/tessel/issues/77), [#79](https://github.com/alexiusacademia/tessel/issues/79))
- **`1 << 31` in a kernel** gives -2147483648 on the GPU too, instead of
  stopping the program on Metal. ([#78](https://github.com/alexiusacademia/tessel/issues/78))
- **A kernel with too many buffers** is now a compile error at its line: a
  kernel takes at most 29 buffers, which is what Apple's GPUs allow. Before,
  it compiled and then stopped the program on Metal at its first run (the
  CPU fallback ran it, so testing there didn't show it). A GPU that allows
  fewer says so at `gpu.run`. ([#73](https://github.com/alexiusacademia/tessel/issues/73))
- **An awaited `background` job comes back as soon as it's done**: about
  0.05 ms for one that does nothing, instead of about 6 ms. Programs without
  a window looked for finished work only every 5 ms. Splitting a computation
  into many short rounds of jobs now pays off. ([#72](https://github.com/alexiusacademia/tessel/issues/72))
- **Enum case values can have defaults**, like `get(url: String, range:
  String = "")`, and a call that leaves the value out gets it. Before,
  `tessel check` accepted it and building crashed. ([#71](https://github.com/alexiusacademia/tessel/issues/71))
- **An `if`'s view and its `else`'s are different views**, even of the
  same kind: when the condition turns true, the `if` branch's view appears,
  so its `.onAppear` runs and its `state` starts fresh. The same goes for a
  `match`'s arms. ([#70](https://github.com/alexiusacademia/tessel/issues/70))
- **Keys go to a sheet while it's up**: its `.onKey` and `.onKeyEvent` get
  them, and the window behind it doesn't. ([#69](https://github.com/alexiusacademia/tessel/issues/69))

## 0.23.0

*November 9, 2026*

**GPU compute.** Programs run their own number-crunching on the GPU:

- **`kernel fn`**: a function written in Tessel that runs once for each
  index of a list, a grid or a block of cells, all at once on the GPU. It
  uses a part of the language a GPU can run (numbers, `if`, loops, buffer
  elements, the math functions); anything else is a compile error at its
  line. See [Computing on the GPU](/guides/gpu/).
- **`GPUBuffer`** keeps numbers on the GPU between runs, with `read`,
  `write`, `fill` and `copy(from:)` to move them.
- **`gpu.run(kernel, over: size, values…)`** queues a run over 1, 2 or 3
  axes and returns at once; **`gpu.sum`**, **`gpu.min`**, **`gpu.max`** and
  **`gpu.dot`** add up a buffer, with the blocks' sums added in 64-bit.
- It runs on Metal (macOS), DirectX 12 (Windows) and Vulkan (Linux), and in
  sandboxed App Store apps. **Without a usable GPU**, kernels run on the
  CPU's cores with the same 32-bit numbers; `TESSEL_GPU=cpu` asks for
  that.
- On an M5 Pro, a water simulation's time step on 885 000 cells (with a
  pressure solve to 1e-6) takes 9.4 ms on the GPU and 40.5 ms on all the
  CPU's cores.
- **`Float32`**, a 32-bit decimal number, is a type in the whole language:
  arithmetic, the math functions, conversions, lists, printing with the
  fewest digits, JSON. See [Float32](/language/types/#float32).
- A new lesson: [24. Number-crunching on the GPU](/learn/24-gpu/).

## 0.22.0

*November 8, 2026*

**Linux.** Tessel runs on Linux, and builds Linux apps from anywhere:

- **Tessel itself on Linux**, on PCs (x86-64) and ARM64 computers with
  glibc 2.34 or newer (Ubuntu 22.04, Debian 12, Fedora 35, RHEL 9 and
  later). The install script and `tessel update` know it, and it needs no
  compiler. See [Installation](/start/installation/#linux).
- **`tessel build --linux` and `--linux-arm`** build a Linux program on a
  Mac, on Windows or on Linux. It runs on any Linux with glibc 2.28 or
  newer, and finds what it uses of the system (X11 or Wayland, the GPU,
  fonts) as it runs, so a command-line program also runs on a server. See
  [For Linux](/start/cli/#for-linux).
- **`--bundle`** makes an **AppImage** and a **`.deb`**, with the app's icon,
  menu entry and file types. See [Linux packages](/start/cli/#linux-packages).
- **Everything apps do**, on Linux too: windows on X11 and Wayland, drawn
  through the GPU (Vulkan or OpenGL, including Mesa's software drivers);
  the clipboard; Open and Save dialogs (the desktop's portal); screen
  readers (Orca); [sound and video](/ui/media/) (GStreamer);
  [web pages](/ui/web/) (WebKitGTK); the [tray icon and
  notifications](/ui/desktop/); [dragging files out](/ui/desktop/#dragging-files-out);
  and [printing](/ui/dialogs/#printing) (the desktop's print dialog).
- `platform()` is `"linux"` there.

Fixed:

- Strokes with miter joins made the GPU renderer fail on GPUs without
  16-bit floats (Mesa's software Vulkan driver, some older GPUs).

0.21.1 was not published either (Apple's notarization timed out three
times), so the IDE's VS Code-like features below arrive with this release.

## 0.21.1

*November 7, 2026* (not published; in 0.22.0)

(0.21.0 was tagged but never published: Apple took too long to notarize
it, and a test of the IDE needed fixing for Windows.)

The IDE works much like VS Code now (Cmd is Ctrl on Windows):

- **Understanding code.** Errors are underlined as you type, without
  saving. Rest the mouse on a name to see its type or declaration and the
  comment above it ([documenting a
  declaration](/language/basics/#documenting-a-declaration)). Cmd-click or
  F12 goes to the definition, Shift+F12 lists every use, F2 renames a name
  everywhere, and the uses of the name at the cursor are highlighted. See
  [Understanding code](/start/ide/#understanding-code).
- **Finding your way.** Quick Open (Cmd+P), the command palette
  (Shift+Cmd+P), Go to line (Ctrl+G), find and replace in a file (Cmd+F,
  Option+Cmd+F), search and replace in the whole project (Shift+Cmd+F), and
  back and forward (Ctrl+- and Shift+Ctrl+-). See
  [Finding your way](/start/ide/#finding-your-way).
- **Editing.** Cmd+/ comments lines out and in; Alt+Up/Down moves lines and
  Shift+Alt+Up/Down copies them; brackets and quotes close themselves;
  matching brackets are marked; Alt+click and Cmd+D give several cursors;
  and blocks fold. See [The editor](/start/ide/#the-editor).

These come from the [`CodeEditor`](/ui/code-editor/) view, so your own apps
get the editing keys too, and new parameters for the rest: `errorRanges`,
`highlights`, `matches`, `selection`, `caret`, `onHover` with `hoverText`,
`onDefinition`, `onUses` and `onRename`. Also new:

- [`tessel query`](/start/cli/#tessel-query) answers questions about a
  program (errors, hover, definition, uses, rename) for editors and tools.
- `startEditing(id)` gives the keyboard to a field or an editor;
  `.onFieldKey` hears Up, Down and Escape in a text field; `.shortcut("only+control+g")`
  is a shortcut of exactly those keys; `Range` has `start` and `end`.

## 0.20.2

*November 6, 2026*

(0.20.0 and 0.20.1 were tagged but never published: their Windows builds didn't link.)

Added:

- **Sockets.** TCP connections and servers
  ([`connectTCP`](/reference/stdlib/#connecttcp),
  [`listenTCP`](/reference/stdlib/#listentcp), `sendTCP`, `tcpQueued`,
  `pauseTCP`, `closeTCP`, `tcpPort`, `tcpPeer`), UDP
  ([`openUDP`](/reference/stdlib/#openudp), `sendUDP`, `joinMulticast`,
  `udpPort`, `closeUDP`), an HTTP server of your own
  ([`serveHTTP`](/reference/stdlib/#servehttp), `respondHTTP`, `stopHTTP`
  and the `ServerRequest` struct), and
  [`resolveHost`](/reference/stdlib/#resolvehost) and
  [`localAddresses`](/reference/stdlib/#localaddresses). IPv4 and IPv6;
  one thread serves every socket, so thousands of connections at once are
  fine. See [Sockets and servers](/guides/networking/) and the new lesson
  [23. Talking over the network](/learn/23-networking/).
- [`writeData(path:data:at:)`](/reference/stdlib/#writedata) writes into a
  file at an offset without replacing the rest, and
  [`resizeFile`](/reference/stdlib/#resizefile) makes a file a given size
  (sparse where the system allows): for writing big files in pieces, in
  any order. Files written this way stay open for the next piece.

## 0.19.8

*October 31, 2026*

Fixed:

- After a `Scroll` was scrolled, a click on a view above it could go to a
  row scrolled out of sight under that point. Content outside a
  `Scroll`'s frame now takes no clicks, tooltips or hover, as with
  `.clipped()`.

## 0.19.7

*October 31, 2026*

Fixed:

- `sorted(by:)` with a comparison that isn't a strict order (one with a
  tolerance, or `Float`s with NaN among them) stopped the program with no
  Tessel error. Now every item still comes out, in a partly sorted order.
  See [sorted](/reference/stdlib/#sorted).

## 0.19.6

*October 31, 2026*

Fixed:

- Background jobs running at once no longer slow each other down when
  they read a list they share (its `count`, or passing it to a function):
  eight jobs took up to 19 seconds, and now take about as long as one.
  Ordinary code got a little faster too.
- A method that changes `self` through a loop variable
  (`for n in nodes { n.name = "x" }`) counts as changing it, so calling
  it on a `let` is an error, as for any method that changes its value. So
  does passing a field to a `bind` parameter. See
  [Methods that change the value](/language/structs-enums/#methods-that-change-the-value).
- Changing a list inside loops nested in a loop over it no longer
  crashes. Every loop goes over its list as it is at each round; see
  [Adding and removing while looping](/language/control-flow/#adding-and-removing-while-looping).
- A click on a button in a sheet or a popover no longer gives the
  keyboard to the view behind it.
- Reading a `bind` parameter passed down through recursive functions is
  as fast at any depth (it got slower with each level).

## 0.19.5

*October 31, 2026*

Fixed:

- A line that starts with `-` after an expression was silently a new
  statement, throwing its value away. Now any line that only works out a
  value with operators and throws it away is an error, which says to end
  the line above with the operator to continue it. See
  [Lines and semicolons](/language/basics/#lines-and-semicolons).
- A method looping over `list[i].field`, or over a field of another loop's
  item, no longer copies the whole list when it's called on a parameter or
  a constant (it could be 1000 times slower).
- A long list literal compiles quickly: 16,000 numbers took 13 seconds,
  and now take a fraction of one.
- A program inside a library's folder (like its examples, using it with
  `path = ".."`) imports its own dependencies.
- `tessel publish --dry-run` runs every check `tessel publish` does, so it
  no longer says "ready" when there are changes that aren't committed.

## 0.19.0

*October 30, 2026*

- **A status bar.** `.statusBar { … }` on any view of a window shows a row
  of views along its bottom edge: text, buttons, progress, anything, kept
  up to date like the rest. Each window has its own. See
  [The status bar](/ui/menus-windows/#the-status-bar).
- **`onChange` on more controls.** Toggle, Picker, TextField, SearchField,
  RibbonToggle and CodeEditor take `onChange:`, as Slider does: it runs
  after each change the user makes, not when the program sets the value.
  See [Toggle](/ui/controls/#toggle).
- **Reading part of a file.** `readData(path, from: 1000, count: 4096)`
  reads only those bytes, so files bigger than memory can be read a piece
  at a time. A `file://` request takes a `Range` header too. See
  [Reading part of a big file](/ui/async/#reading-part-of-a-big-file).
- **Streaming HTTP.** `request(…, onHeaders:, onData:)` gives the body in
  pieces as it arrives, for streams that never end like internet radio.
  `download` takes `headers:` and `onHeaders:`, and a response's
  `finalUrl` is the URL after redirects. See
  [Reading a body as it arrives](/ui/async/#reading-a-body-as-it-arrives).
- **Headless tests keep things moving.** `wait` lets work a timer starts
  (a fetch, and the fetches it starts) finish at that timer's time, and
  `waitfor` moves the clock on to the next timer when nothing else is
  going on. See [Time and background work](/ui/testing/#time-and-background-work).

Fixed:

- Cancelling a download removes its `.part` file at once.

## 0.18.0

*October 28, 2026*

- **License terms in Windows installers.** `license = "terms.txt"` under
  `[app]` in tessel.toml makes the installer of `tessel build --windows
  --bundle` start with a page asking to accept the app's terms: a link
  opens them, and Next stays off until "I accept the license terms" is
  ticked. A silent install (`/S`) accepts them. See
  [The project file](/start/project/).

## 0.17.0

*October 28, 2026*

- **`scrollTo(_:in:)`.** With several lazy lists in a window, `in:`
  names the one to scroll: the `.id` of the list or of a view around it.
  See [Scrolling from code](/ui/layout/#scrolling-from-code).
- **Functions that return several views.** A function returning `View`
  can list several views, like a `view`'s body; all of them show (they
  used to be cut to the last one). Such a function follows a view body's
  rules: `let`, `if`, `match` and `for`, but no `var` or `return`.
- **Setting a `Data` byte.** `d[i] = 7` changes one byte in place (it
  passed `tessel check`, then crashed).

Fixed:

- A `Text` keeps its trailing spaces: `Text("int ")` beside
  `Text("total")` reads "int total".
- `.frame(alignment:)` on a custom view lines up its body; it was
  centered.
- Modifiers on a custom view (`.disabled`, `.hidden`…) reach the grid
  rows and ribbon parts it makes, and empty custom views take no room in a
  ribbon or grid.
- A click gives the keyboard to a view with `.onKeyEvent`, as it does for
  `.onKey`.
- A method of your own named like a built-in one (`trim`) no longer
  makes the built-in count as changing its value.
- `unique()` is fast on long lists of strings, numbers and other
  key-like items (40,000 strings: milliseconds instead of seconds).
- `tessel publish`, `tessel update` and `tessel pin` show their help for
  `--help` and refuse options they don't know (`tessel publish --help`
  published, and `tessel update --help` updated).

## 0.16.3

*October 27, 2026*

Fixed:

- An optional chain that ends in a list's `map` with a closure
  (`b?.xs.map { x in x > 1 } ?? []`) no longer crashes the compiler.
- Timers (`every`, `after`) and drawing no longer stop while
  `background` results arrive back to back, as when each result's block
  starts the next job.

## 0.16.2

*October 26, 2026*

Fixed:

- In a [headless run](/ui/testing/), `now()` follows the script's clock:
  it starts at the real time and moves with `wait`, so a timer sees the
  time it came due at. A loop that waits for `now()` to change never ends
  there; use `after` instead.
- On macOS, bold and italic monospaced text is drawn bold and italic
  (it was drawn regular).
- On macOS, Chinese, Japanese and other characters a font lacks no
  longer push a line of monospaced text down: a line's height and
  baseline come from the fonts the text asks for.

## 0.16.1

*October 25, 2026*

Fixed:

- On macOS, a window no longer blinks while it's resized: AppKit redrew
  it, empty, between Tessel's frames. A larger window shows its
  background where the next frame isn't drawn yet, rather than the last
  frame stretched.

## 0.16.0

*October 25, 2026*

- **An app's own documents.** A `[[app.documents]]` in `tessel.toml` with
  `owned = true` is the app's own kind of file: double-clicking one opens
  it with the app, and `icon = "note.png"` gives the files an icon of
  their own (the app's icon without it), on macOS and, through the
  installer, on Windows. See [The app's own documents](/start/project/#the-apps-own-documents).
- **Changed:** kinds of files that aren't marked `owned`, those in
  `documentTypes:` among them, only offer the app (in Open With), and keep
  the app and icon they have. On Windows the installer used to make the app
  open them. Add `owned = true` to your app's own formats.
- **Ribbons in a narrow window.** After their items become small, ribbon
  groups fold into one button each, which opens the group under it, so
  every command stays in reach. `RibbonGroup(icon:)` chooses the button's
  icon. See [When the window is narrow](/ui/ribbons/#when-the-window-is-narrow).
- A ribbon section in the course: [21. Forms, tables and rich
  text](/learn/21-forms-tables/#a-ribbon-of-commands).

## 0.15.3

*October 25, 2026*

- **Homebrew.** `brew install alexiusacademia/tessel/tessel` installs
  Tessel on a Mac, and `brew upgrade tessel` updates it. In a Homebrew
  installation, `tessel update` (and the IDE's update) runs Homebrew. See
  [With Homebrew](/start/installation/#with-homebrew).

## 0.15.2

*October 25, 2026*

- **Releases are on GitHub.** Tessel's packages are now
  [GitHub releases](https://github.com/alexiusacademia/tessel/releases),
  and the install commands have new addresses (see
  [Installation](/start/installation/)). `tessel update` and the
  installers download from there, and still find the versions up to
  0.15.1 in the old place. Earlier versions of Tessel update to this one
  as before.

## 0.15.1

*October 25, 2026*

Fixed:

- On macOS, the caret stands after spaces at the end of a line. After Enter
  in a block, the IDE's editor showed it at the line's start instead of
  after the new indent, and a space typed at the end of a text field
  didn't move it.

## 0.15.0

*October 25, 2026*

- **Grids for forms.** `Grid` with `GridRow`s lines up labels and fields in
  columns; `.gridColumnAlignment` and `.gridCellColumns` fine-tune it. See
  [Grids](/ui/layout/#grids).
- **Rich text.** `RichTextEditor(text:)` writes in bold, italic, underline,
  strikethrough, sizes, colors and fonts, with a bar of buttons and
  Cmd+B/I/U. It edits a `RichText` (text and styled runs) that saves with
  `toJson`, and turns into Markdown with `.markdown`. Copying keeps the
  styles, into other apps too, and pasting from them keeps theirs. See
  [Rich text](/ui/rich-text/).
- **Tables edited in place.** `TableColumn(onEdit:)`: double-click a cell,
  type, Enter. See [Editing cells](/ui/tables/#editing-cells).
- **More controls.** `Picker(style: .radio)` and `Picker(style: .menu)`,
  `SearchField`, `Link`, `LazyHStack`. Text can be cut short with
  `.lineLimit(n)` and copied with `.selectable()`.
- **Turning and scaling.** `.rotation(degrees)` and `.scale(…)`; the views
  around make room. See [Turning and scaling](/ui/layout/#turning-and-scaling).
- **Sound and video.** `playSound` gives a `Sound` to pause, stop and seek;
  `VideoPlayer` shows a video with controls Tessel draws. See
  [Sound and video](/ui/media/).
- **Web pages.** `WebView(url:)` and `WebView(html:)`, with the system's
  browser engine. See [Web pages](/ui/web/).
- **The desktop.** A tray or menu-bar icon with a menu, which can keep the
  app running when its window is closed (`.trayIcon`, `showWindow()`);
  `showNotification`; `setFullScreen`; and files dragged out of the app
  with `.dragFile`. See [The desktop](/ui/desktop/).
- **Two new lessons** in the course: [Forms, tables and rich
  text](/learn/21-forms-tables/) and [Sound, video, the web and the
  desktop](/learn/22-media-desktop/). `examples/desktop-demo` tries all of
  it.

## 0.14.0

*October 25, 2026*

- **Functions that take any number of values.** A parameter written
  `_ values: Float...` takes as many values as the call gives, and is a
  `[Float]` inside the function. `average(scores...)` passes a list you
  already have. `print` takes any number of values too
  (`print("total:", total)`), and so do `min` and `max`. See
  [Any number of values](/language/functions/#any-number-of-values).
- **The app's own location.** `appPath()` is the app's executable and
  `appFolder()` the folder it's in, so an app finds the files shipped next
  to it wherever it's installed. Under `tessel run` they point at the
  program's source. See [appPath and appFolder](/reference/stdlib/#apppath-and-appfolder).
- **Scrolling sideways, or both ways.** `Scroll(.horizontal)` and
  `Scroll(.both)`. The wheel goes to the innermost scroll view that can move
  that way. See [Across, and both ways](/ui/layout/#across-and-both-ways).
- **Scrolling from code.** `scrollTo(id, align:)` brings the view with that
  `.id` into sight, even one added in the same click, or a row of a
  `LazyVStack` that isn't built yet. See
  [Scrolling from code](/ui/layout/#scrolling-from-code).
- **Split views.** `HSplit` and `VSplit` hold two panes with a divider to
  drag. `size:` can bind the first pane's width or height, and the divider
  stops at each pane's minimum size. See [Split views](/ui/layout/#split-views).

## 0.13.0

*October 24, 2026*

- **An installer for your Windows app.** `tessel build --bundle` for
  Windows (on Windows, or with `--windows` on a Mac) makes
  `<Name> Setup.exe` with the app inside. It installs for the person who
  runs it, with no administrator prompt. It adds a Start menu shortcut
  (and a desktop one if they tick the box), lists the app in Settings so
  it can be removed there, and opens the app's document types. Running a
  newer installer updates the app, even while it's open. `/S` installs
  without asking. See
  [The installer of a Windows app](/start/cli/#the-installer-of-a-windows-app).

## 0.12.0

*October 22, 2026*

- **PDF pages of different sizes.** `g.newPage(width:height:)` starts a
  page of its own size, so one document can hold A1, A3 and A4 sheets;
  `g.width` and `g.height` follow the page being drawn. See
  [Making a PDF](/ui/drawing/#making-a-pdf).
- **Android on Mali phones.** Apps draw on the graphics card on phones with
  a Mali (most phones that aren't Snapdragon ones), where they used to
  work out most of each frame on the processor: scrolling a long list went
  from 60 ms a frame to 7 ms on a Pixel 10a.
- **Background work is quick to start.** `background` hands the values it
  uses, and its result, to the other thread without copying them: a list
  of 40,000 structs goes over in about 1 ms instead of 25.
- **Faster drawing on macOS** of a path made of many small overlapping
  pieces (a dense hatch seen from far): 2.2 s became 34 ms.
- A mistake in an imported module is now listed before the mistakes it
  causes in the program that uses it.

## 0.11.0

*October 21, 2026*

- **Tests.** Write `test "what it checks" { … }` next to your code, with
  `expect(…)` for what must be true, and run them with `tessel test`. A
  failed comparison shows both sides; each test runs in a process of its
  own, so a crash or a hang fails only that test. See
  [Testing your code](/guides/testing/).

## 0.10.0

*October 20, 2026*

- **Windows apps, built on a Mac.** `tessel build todos --windows` makes
  `todos.exe`, the same app the Windows version of Tessel makes, icon and
  details included. What it's built with is downloaded the first time. See
  [For Windows, on a Mac](/start/cli/#for-windows-on-a-mac).

## 0.9.1

*October 19, 2026 · 0.9.0 to 0.9.1*

- **Another name for a module.** `import numeric as num` lets a file use a
  module or library by a shorter name: `num.brent(…)`. It works for
  folders too: `import "../shared/textkit" as text`. See
  [Another name for a module](/language/programs/#another-name-for-a-module).

Fixed:

- The library index's check of a proposed version could fail to find its
  tag, because GitHub limits lookups made without logging in. It now logs
  in when it can, and asks `git` when GitHub refuses.
- A module or library that declares a name Tessel has too, like `Color` or
  `writeText`, no longer hides Tessel's in the programs that import it;
  its own is `m.Color`.
- `dict[key]?.append(x)` changes the list where it is: it took longer the
  longer the list was, copying it whole each time.
- `g.text` turns with `g.rotate`, as lines do. Its size stays in points
  whatever `g.scale` says, and a flip doesn't mirror it.

## 0.8.0

*October 18, 2026 · 0.7.0 to 0.8.0*

- **Libraries.** Publish a module for anyone to use, and use other
  people's: `tessel add textkit` adds a library to the project, and
  `import textkit` uses it. Tessel picks versions that suit every library
  involved, keeps them in `tessel.lock`, and checks each download against
  what was published. `tessel publish` publishes a library from its git
  repository to the [library index](https://github.com/alexiusacademia/tessel-packages),
  and `tessel new --template library` starts one. See
  [Libraries](/guides/libraries/).
- **Tables and trees.** [`Table`](/ui/tables/) shows rows of data in
  columns that can be sorted, resized and selected, and [`Tree`](/ui/tables/#a-tree) shows nested
  data opened level by level.
- **Text as a shape.** [`g.textPath`](/reference/views/#graphics) adds the
  outline of text to the path, to fill with a gradient, stroke or clip by,
  and [`textOutline`](/reference/stdlib/#textoutline) gives it as path
  commands to keep: the font's own curves, exactly where `g.text` draws
  them. See [Text as a shape](/ui/drawing/#text-as-a-shape).
- **Where each glyph goes.** [`textGlyphs`](/reference/stdlib/#textglyphs)
  places each glyph as `g.text` does, after kerning and ligatures, with the
  characters it shows: for text along a path, or a caret between letters.
- **Font metrics.** [`fontMetrics`](/reference/stdlib/#fontmetrics) gives a
  font's ascent, descent, line gap, cap height and x-height at a size.
- **A family's faces.** [`fontStyles`](/reference/stdlib/#fontstyles)
  lists them (Light, Medium, Condensed Black…) with their weights, for a
  style picker; and [`Weight`](/reference/colors/#weight) has `thin`,
  `ultraLight`, `light`, `heavy` and `black`.
- **Kerning and tracking.** `g.text` and `g.textWidth` take `kerning:` and
  `tracking:`.

Fixed:

- Lists of numbers that Tessel's own functions give compared as equal
  whatever was in them.

## 0.6.1

*October 17, 2026 · 0.6.0 and 0.6.1*

- **Text fields of several lines.** `TextField("Notes", text: notes,
  lines: 5)` is five lines high: the text wraps, Enter starts a new line,
  and it scrolls when there's more. Cmd+Enter (Ctrl+Enter on Windows) runs
  its `.onSubmit`. See [Several lines](/ui/controls/#several-lines).
- **Keys let go.** `.onKeyEvent(releases: true)` also hears a key being
  let go (`e.up`) and the modifier keys on their own, for what's done while
  a key is held, like panning while Space is down. See
  [onKeyEvent](/reference/modifiers/#onkeyevent).
- **Settings… in the app menu.** On macOS, a `Menu` with the app's name
  adds its items to the app menu, after About. See
  [Menus, windows and documents](/ui/menus-windows/).
- **Android: PDFs.** `writePDF` writes PDFs on Android too. See
  [PDFs](/guides/android/#pdfs).
- **Faster.** A function with `bind` parameters is about as fast to call
  as a method when what it's given is a variable or a field of one, or (for
  a function with one `bind`) an item of a list; it was some 15 to 25 times
  slower. And views scrolled out of sight aren't drawn.
- **Testing apps:** `click` and `hover` find a view by its
  `.accessibilityLabel` or `.tooltip`, for pictures with no text; and
  `keyup` lets a key go.

Fixed:

- Android apps stopped at their first frame on phones with a Mali graphics
  card (a Pixel 10a). They run now, though slower than they should: see
  [What doesn't work yet](/guides/android/#what-doesnt-work-yet).
- On Android, `writePDF` always returned `false`, and `platform()` said
  `"linux"`; it says `"android"`.

## 0.5.1

*October 13, 2026 · 0.5.0 and 0.5.1*

- **Android: where the phone is.** After
  [`requestPermission(.location)`](/reference/stdlib/#requestpermission)
  shows Android's question and `startLocation()` starts listening,
  [`location()`](/reference/stdlib/#location) gives the latitude,
  longitude, altitude, accuracy, speed and course.
- **Android: the satellites.** [`satellites()`](/reference/stdlib/#satellites)
  lists every navigation satellite the phone hears: its system (GPS,
  GLONASS, Galileo, BeiDou and the others), where it is in the sky, how
  strong its signal is, and whether the phone's place is worked out from
  it.
- **Android: the compass.** [`heading()`](/reference/stdlib/#heading) says
  which way the phone points, from magnetic north and from true north.
- **Trying these on a computer.** `TESSEL_SENSORS=simulated` makes up a
  place, a sky of satellites and a heading, to build an app's screens
  without a phone. See [Where the phone is](/guides/android/#where-the-phone-is).

Fixed:

- The Mac App Store refused apps built by Tessel: each named two
  functions of macOS that Apple keeps to itself, which no Tessel app
  used. They're gone from apps.
- On Windows, `tessel android doctor` never finished when another program
  (the IDE, a script) read its output.

## 0.4.0

*October 12, 2026*

- **3D scenes.** A new view, [`Scene3D`](/reference/views/#scene3d), shows
  solid shapes in three dimensions: boxes, spheres, cylinders, cones,
  surfaces over a grid, and meshes of your own triangles (with a color
  for each point, if you like), with lines and labels. Shapes can be
  see-through. You place a camera (or let it orbit a point as the mouse drags),
  add lights, and move, turn and size things as on a canvas. The graphics
  card draws it, nearer things in front, shaded, with smooth edges. See
  [3D scenes](/ui/3d/).
- **Every control works from the keyboard.** Tab reaches buttons, toggles,
  pickers and tabs as well as fields; Space or Enter presses, and the arrow
  keys choose. The control that has the keyboard shows a ring.
- **Screen readers.** VoiceOver on macOS and Narrator on Windows are told
  what's in a window: each control, what it's called, its value, and what
  can be done with it. `.accessibilityLabel` names what has no text of its
  own. See [Accessibility](/ui/accessibility/).
- **Animation with springs.** `.animation` takes a
  [`curve:`](/reference/colors/#curve): `.easeInOut`, `.easeIn`,
  `.easeOut`, `.linear`, `.spring` or `.bouncy`. A view that goes away now
  fades out, as one that appears fades in. See
  [Animation](/ui/styling/#animation).
- **Editors: go to definition, find references, rename.** The language
  server (so VS Code and other editors) takes you from a name to where it's
  declared, lists everywhere it's used, and renames it everywhere at once.

Fixed:

- An `Icon` or `Svg` given `.clear` (or a see-through color) was drawn
  black.
- A program that declared a function or a type with the name of one of
  Tessel's own, like `dateParts`, got errors pointing into a file it
  couldn't see.

## 0.3.0

*October 11, 2026 · 0.2.0 and 0.3.0*

From these releases on, the second number goes up when a release adds
features, and the third when it only fixes things.

- **Tessel says that it's in use.** So that installations can be counted,
  Tessel reports when it's installed or updated, and at most once a day
  that it's in use: its version, the system, and a random id for the
  installation. Nothing about you, your files or your code. You're told
  once, and `tessel telemetry off` turns it off. See
  [What Tessel reports](/start/installation/#what-tessel-reports).

- **A debugger.** Stop a program at a line, step through its code, and look
  at its variables: lists, dictionaries, structs and enum values open up to
  show their parts. A runtime error stops the program where it happened,
  with its variables still there. It works in three places:
  - the **Tessel IDE**: click beside a line for a breakpoint and press
    **Debug**; a new Debug tab shows the calls that led there and the
    variables;
  - **VS Code**, with version 0.4.0 of the extension: set a breakpoint and
    press F5;
  - **a terminal**: `tessel debug app.tsl`.

  It's part of Tessel, with nothing else to install, and works in apps and
  across `await`. See [Debugging](/guides/debugging/).
- **Android: choosing files.** `openFile`, `openFiles` and `saveFile` open
  Android's file chooser. What the app writes to a chosen file goes to the
  document it stands for. See
  [Files the user chooses](/guides/android/#files-the-user-chooses).
- **Android: the keyboard, dialogs and the clipboard.** The on-screen
  keyboard has its suggestions, corrections (of any word in a field), swipe
  typing and emoji. `alert` and `confirm` are the system's dialogs, and
  `copyToClipboard` and `clipboardText` use the phone's clipboard. Two
  fingers pinch, menus are sized for fingers, and a field the keyboard
  would cover is scrolled into view.
- **`runCommand` can be written to.** With `input: true`, the new
  [`sendToCommand`](/reference/stdlib/#sendtocommand) writes a line to the
  program while it runs.
- **`CodeEditor` for debuggers.** `breakpoints:`, `stoppedLine:` and
  `onBreakpoint:` mark lines in its margin. See
  [For a debugger](/ui/code-editor/#for-a-debugger).
- **Testing apps:** `waitfor "label"` in a script waits until a view with
  that label is there.

Fixed:

- On Android, Enter did nothing in a code editor, and a text field's
  `.onSubmit` never ran.

## 0.1.43

*October 10, 2026 · 0.1.42 and 0.1.43*

- **Apps for Android.** `tessel build --android` makes an app an Android
  package from the same code: an `.apk` to install on a phone, or with
  `--bundle` an `.aab` for Google Play, signed with your own key. On a
  phone, a finger taps and scrolls, a long press opens context menus, the
  app stays clear of the system's bars and the on-screen keyboard, follows
  the dark theme, and Back closes what's on top. `tessel android doctor`
  checks that Android's tools are installed. This is a first version: text
  input is basic, and system dialogs aren't there yet. See
  [Building for Android](/guides/android/).

- **`async` and `await`.** Steps that wait for something (a download, a
  timer, work in the background) can be written one after another, where
  they used to nest in blocks:
  `let text = await fetch(url: address)`. `await` works on every function
  that ends with a completion block, so `fetch`, `after`, `request`,
  `download`, `runCommand`, `background` and your own such functions can be
  awaited as they are. Functions that wait are declared with `async fn`, and
  a button's action (or any block that gives no value) can `await` directly.
  See [Waiting with async and await](/language/async/).
- **Constants.** A `let` at the top of a file is a constant the whole
  program can use: `let maxPlayers = 4`. See
  [Constants](/language/basics/#constants).
- **Computed properties.** `area: Float { width * height }` in a struct or
  enum is read like a field, `rect.area`, and worked out each time. See
  [Computed properties](/language/structs-enums/#computed-properties).
- **Static members.** `static let` and `static fn` belong to a type and are
  used through its name: `Rect.zero`, `Rect.square(side: 2)`. See
  [Static members](/language/structs-enums/#static-members).
- `async`, `await` and `static` are only keywords where they're used this
  way, so programs that use them as names still build.

## 0.1.41

*October 8, 2026 · 0.1.40 and 0.1.41*

- **Smaller apps and faster builds for programs with large structs.** A
  struct of more than about 16 fields is now moved as one block of memory,
  where each use of it used to cost code for every field. An app of
  98,000 lines built around one large struct went from 73 MB of code and
  12 minutes to build, to 13.6 MB and under a minute. Smaller structs are
  as before.
- **A function kept in a struct's field is called like a method:**
  `rule.applies(4)`. See
  [Function types](/language/closures/#function-types).
- **Fixed:**
  - A struct with a field holding a function crashed the compiler when it
    was passed to a `bind` parameter.
  - Escape didn't close a popover (or a sheet) in an app with
    `.onKeyEvent`: the app got the key.
- `tessel --version` says which version a project uses, when the project
  is [pinned](/start/cli/#tessel-pin) to another one than is installed:
  `tessel 0.1.36 (this project uses 0.1.38)`.
- **Fixed:** an index that's a call changing the list it indexes, through
  a `bind` parameter (`list[grow(list)]`), read the list as it was before
  the call, and could stop the program.

## 0.1.39

*October 7, 2026 · 0.1.38 and 0.1.39*

- **Dialogs.** `alert` and `confirm` show the system's message dialogs,
  `chooseFolder` asks for a folder, and `openFiles` for several files. See
  [Dialogs and sheets](/ui/dialogs/).
- **Sheets.** `.sheet(isPresented:)` shows your own views in a card over the
  dimmed window, and `dismiss()` closes it. `TextPrompt` asks for a text and
  `ProgressPanel` shows work going on, ready-made for a sheet. See
  [Sheets](/ui/dialogs/#sheets).
- **Pickers:** `DatePicker` and `Calendar` for dates, `TimePicker` for the
  hour and minute, and `FontPicker` for a font family. See
  [DatePicker](/reference/views/#datepicker).
- **Notices:** `showNotice("Saved")` shows a short message that goes by
  itself. `ProgressBar` shows how far something is.
- **Printing:** `printDocument` draws pages as `writePDF` does and prints
  them: through the system's print dialog on macOS, and the PDF app on
  Windows. See [Printing](/ui/dialogs/#printing).
- **Ribbons in several files.** A view of your own can make a ribbon's tab,
  a group, or some of a group's buttons, and the ribbon uses them as if
  they were written in it. See
  [A ribbon in several files](/ui/ribbons/#a-ribbon-in-several-files).
- **Fixed:**
  - `g.textWidth` left out the spaces at the end of a text, so a space
    alone was 0 wide.
  - Padding on a `Divider` made the line thicker instead of leaving room
    around it.

## 0.1.37

*October 6, 2026 · 0.1.36 and 0.1.37*

- **`tessel new`** starts a project from a template: a small to-do list app
  in a few files (the default), an app with one window, or a command-line
  program, with a `tessel.toml`, a README and a `.gitignore`. The IDE offers
  the same templates in an empty folder. See
  [`tessel new`](/start/cli/#tessel-new).
- **Databases.** `openDatabase` opens (or creates) an SQLite database file,
  and `execute` and `query` run SQL on it, with values filled in for `?`s.
  SQLite is built into Tessel, so it works the same on macOS and Windows
  with nothing to install. See
  [Saving data in a database](/guides/database/).
- **Font families and italic.** `.font(italic:family:)`, and the same on
  `g.text` and `g.textWidth`: any installed font by name, or
  `"monospaced"`. A font that isn't installed falls back to the system's.
  `fontFamilies()` lists the fonts installed. See
  [font](/reference/modifiers/#font).
- **Password fields:** `TextField(secure: true)` shows a dot for each
  character, and its text can't be copied. See
  [TextField](/reference/views/#textfield).
- **Hashes:** `data.hash()` gives SHA-256, SHA-1, SHA-512, MD5 and other
  digests, and `data.hex` shows bytes as hexadecimal. See
  [hash and hex](/reference/stdlib/#hash-and-hex).
- `wrappingAdd`, `wrappingSubtract` and `wrappingMultiply` on `Int`, for
  hashes and checksums written in Tessel.
- **Fixed:** `==` between two cases of an enum whose cases hold different
  values crashed.

## 0.1.35

*October 5, 2026*

- **Ribbons.** `Ribbon`, `RibbonTab` and `RibbonGroup` lay out tabs of
  grouped commands, as office apps have, with large and small buttons,
  toggles and menus (`RibbonButton`, `RibbonToggle`, `RibbonMenu`). Groups
  shrink to fit a narrow window. See [Ribbons](/ui/ribbons/).
- **48 more built-in icons**, for ribbons and toolbars: cut, paste, bold,
  the alignments, charts, sort, filter, sum and more. See
  [Icons](/reference/icons/).
- **The app's manifest.** The `[app]` table of `tessel.toml` gives the app's
  name, identifier, version, author, copyright, icon, category and the
  files it opens. App bundles on macOS and `.exe` files on Windows carry
  them, the About panel shows them, and `appInfo()` gives them to the
  program. See [The project file](/start/project/).
- **`text += more` is fast:** it adds to the string where it is, as `+=` on
  a list does (200 000 appends: 7 ms instead of 6 s).
- **Fixed:**
  - `toJson` on a type that contains itself (an enum of lists of itself,
    a tree) crashed the compiler.
  - Menu bar shortcuts didn't run in a view with `.onKeyEvent`.
  - `saveFile` with several types added a second extension.
  - In test scripts, `key shift+5` types `%`, and `type` with no field
    edited presses each key.

## 0.1.34

*October 4, 2026 · 0.1.30 to 0.1.34*

- **PDF documents.** `writePDF` draws pages with the same `Graphics` as a
  `Canvas`, and `g.newPage()` starts the next one. Text stays text that can
  be selected and searched, with its fonts in the file; shapes stay sharp
  at any zoom. See [Making a PDF](/ui/drawing/#making-a-pdf) and
  [`writePDF`](/reference/stdlib/#writepdf).
- **Much smaller apps on Windows.** Apps draw, lay out text and read
  pictures with what comes with Windows (Direct2D, DirectWrite and WIC), as
  they do on macOS: a one-`Text` app is about 1.3 MB instead of 7.5 MB. See
  [How big an app is](/start/cli/#how-big-an-app-is).
- **A project chooses its version of Tessel.** `tessel pin` writes the
  version into the project's `tessel.toml`, and from then on Tessel's
  commands, editors and the IDE use that version for the project,
  installing it the first time. See [`tessel pin`](/start/cli/#tessel-pin).
- **Functions can change the caller's value.** A parameter declared `bind`
  is the caller's variable, field or list item itself, not a copy, as it
  already was for views: `fn addBonus(scores: bind [Int])`. Methods can have
  them too. See
  [Changing the caller's value](/language/values/#changing-the-callers-value).
- **New controls:** `Slider`, `Stepper`, `ColorPicker`, `DisclosureGroup`
  (for trees) and `LazyVStack` (for long lists). See
  [Controls](/ui/controls/#slider-stepper-and-colorpicker).
- **Drag and drop** between views with `.draggable` and `.dropTarget`, and
  every key with `.onKeyEvent`. Keyboard shortcuts can ask for Shift and
  Alt: `.shortcut("shift+z")`.
- **Background jobs** report their progress and can be cancelled.
- **Drawing:** pictures made from pixels, gradients, layers that blend with
  what's under them (on Windows too), and SVGs on a `Canvas`. See
  [Drawing](/ui/drawing/).
- **Menus and windows:** context menus, popovers, the menu bar (the
  system's on macOS), more than one window, asking before a window closes,
  and files opened with the app. See
  [Menus, windows and documents](/ui/menus-windows/).
- **Language:** bit operations, hex and binary number literals, `match` arms
  with several patterns, tuples in `if let`, and functions declared inside
  functions. `Data` can have bytes appended to it. See
  [Basics](/language/basics/) and [Functions](/language/functions/).
- **Fixed:**
  - Changing a loop's variable through a closure (or a `bind` argument)
    changed a copy of the list, not the list.
  - Appending many bytes to a `Data` could damage it.

## 0.1.29

*October 3, 2026 · 0.1.23 to 0.1.29*

- **Much smaller apps.** On macOS, apps draw, lay out text and read
  pictures with what comes with macOS, so a one-`Text` app is about 1 MB
  instead of 8.3 MB. Apps carry SVG, pictures and Markdown only when they
  use them, and Windows apps no longer carry all of Tessel (a one-`Text`
  app was 24 MB). See [How big an app is](/start/cli/#how-big-an-app-is).
- **IDE:** the Design panel has an inspector, undo and redo, copy, cut,
  paste and duplicate, an outline of the views, and more views to add
  (`TextField`, `Toggle`, `Picker`). A Preview panel shows Markdown files as
  they'll look, next to their text. See
  [The Design panel](/start/ide/#the-design-panel).
- A code editor's undo history includes the changes the program makes to
  its text. New: `undoTextEdit()` and `redoTextEdit()`.
- A click inside a view with `.onKey` gives it the keyboard.
- `tessel preview --dark`.
- **Fixed:**
  - On Windows, the REPL, hot reload and previews could crash, and endless
    recursion ended the program instead of being reported as a Tessel
    error, as on macOS.
  - `pow(10, x)` failed to build on macOS.

## 0.1.22

*October 2, 2026 · 0.1.14 to 0.1.22*

- **IDE: the Design panel.** A picture of your app next to its code, where
  views can be selected, changed, added, moved and deleted. Every change is
  written into the code. See [The Design panel](/start/ide/#the-design-panel).
- **Canvas:** draw views of your own with paths, shapes, text and pictures,
  and save drawings as pictures. See [Drawing and the mouse](/ui/drawing/).
- **The mouse and keys:** `.onPointer`, `.onKey`, `.onDrag`, `.cursor`,
  `.onDrop`, `.onResize`, `.tooltip`, `.offset` and `.clipped`.
- **A `Markdown` view:** text with headings, lists, code, tables, pictures
  and links.
- **Scroll bars** in scroll views and code editors, which show when there's
  more than fits and can be dragged.
- **IDE:** the documentation comes with it: the Docs button opens it next to
  the editor, without a network, with search. The explorer, the bottom
  panel and the Docs panel can be resized by dragging their edges.
- `tessel preview` makes a picture of an app's window for editors. See
  [`tessel preview`](/start/cli/#tessel-preview).
- `Data` reads numbers, slices and Latin-1 text, and compresses.
  `list += other` appends in place. `readImage` gives a picture file's size
  and pixels, and `appendData` adds bytes to the end of a file.
- `CodeEditor`: taller lines, and more room around the line numbers and the
  code.
- Releases are for macOS and Windows together from now on.
- **Fixed:**
  - Stopping `tessel run` left the program it started running.
  - A double click in a code editor or text field could select only part of
    a word.

## 0.1.13

*October 1, 2026 · 0.1.8 to 0.1.13*

- **`tessel repl`:** type code and see what it does, a line at a time. An
  `import` stays for the rest of the session, so a project's modules can be
  tried out at the prompt. See [The REPL](/start/repl/).
- **Hot reload:** `tessel run --hot` gives a running app its new code when
  you save, and keeps its state. In the IDE, "Reload on save".
- **Light and dark:** apps follow the system, or choose one with
  `app Name(appearance: .dark)`. Colors of your own with `.rgb` and
  `.rgba`.
- `.animation()`: views move, resize and fade to their new state.
- `Image` shows PNG and JPEG files.
- Tab and Shift+Tab move between text fields, and input methods (Chinese,
  Japanese, Korean, accents) work in them.
- **Time zones** for `date`, `formatDate` and `parseDate`, and calendar
  dates: `dateParts`, `addToDate`, `daysBetween` and more.
- `cancelRequest` gives up a `request` or `download`. WebSockets can send
  and receive bytes.
- `print` shows lists, dictionaries, sets and tuples. `enumerated()`, `zip`,
  and `for (key, value) in dictionary`.
- Code completion in any editor through `tessel lsp`. See
  [Editor support](/start/editors/).
- **App icons:** an `icon.png` next to a program is its app's icon.
- **Fixed:** REPL errors point at the right column, and every entry has its
  own number.

## 0.1.7

*September 30, 2026*

- **Tuples** and **sets**. See [Collections](/language/collections/).
- **Modules:** `import geometry`, with `public` and `private`. See
  [Programs and files](/language/programs/).

## 0.1.6

*September 29, 2026*

- **Errors with reasons:** `Result<T>`, `Error` and `try`. See
  [Errors](/language/errors/).
- Clearer error messages for beginners, and a
  [21-lesson course](/learn/) for learning to program with Tessel.

## 0.1.5

*September 28, 2026 · 0.1.4 and 0.1.5*

- **Interfaces.** See [Interfaces](/language/interfaces/).
- **Generics:** generic functions, structs and enums, with interface
  constraints. See [Generics](/language/generics/).
- `while`, `while let`, `break` and `continue`, and reading input from the
  command line.
- Faster lists, dictionaries, math and text.

## 0.1.3

*September 27, 2026 · 0.1.0 to 0.1.3*

- The first release: the language, the UI toolkit, the compiler, and the
  IDE.
- A much larger [standard library](/reference/stdlib/): text, lists,
  numbers, math, dates, files, the clipboard, and the network (requests,
  downloads, WebSockets). JSON and binary saving. Work on another thread
  with `background`.
- Open and Save dialogs, and number formatting with `formatted(decimals:)`.
- `tessel update`, and updates offered in the IDE. Code completion in the
  IDE, which offers to create `main.tsl` in an empty folder.
- Apps about a third smaller.
- **Fixed:** four compiler crashes and several wrong results. Callbacks
  (timers, requests) work in `fn main` programs, and `.hoverBackground` works
  on any view.
