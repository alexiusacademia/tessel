---
title: Web pages
description: Show a web page, a local HTML file or HTML of your own in an app with WebView, using the system's browser engine.
---

```text
WebView(url: String = "", html: String = "", script: String = "",
        onMessage: fn(String) = …, onLoad: fn(String) = …)
```

A `WebView` shows a web page with the system's browser engine: WebKit on
macOS (as Safari), WebView2 on Windows (as Edge, which comes with
Windows 11 and nearly every Windows 10), and WebKitGTK on Linux (as GNOME's
Web, and many other apps; most desktops have it, and it's
`libwebkit2gtk-4.1-0` on Debian and Ubuntu).

```tessel
app Docs(width: 800, height: 600) {
    state address = "https://tessel-lang.syncster.dev"
    state typed = "https://tessel-lang.syncster.dev"

    VStack(spacing: 0) {
        TextField("Address", text: typed)
            .onSubmit { address = typed }
            .padding(8)
        WebView(url: address)
    }
}
```

- **`url:`** is a web address (`https://…`), or the path of an HTML file
  (`"help/index.html"`), which can use the pictures and styles in its
  folder.
- **`html:`** is HTML your program made: a report, a preview, help text.
  With both, `url:` is shown.
- When `url` or `html` changes, the page loads again. The user can follow
  links in it.
- It takes all the space it's offered.

## Talking to the page

The app and the page can talk to each other: the page sends messages to the
app, and the app runs JavaScript in the page and gets back what it gives.
That's how a web map, a chart library or an editor written for the web can
be part of a Tessel app.

The page sends a message with `tessel.postMessage(value)`, and the
`WebView`'s `onMessage` block gets it. A string arrives as it is; anything
else arrives as its JSON, ready for [`fromJson`](/reference/stdlib/#fromjson):

```js
// In the page
map.on("click", (e) => tessel.postMessage({ lat: e.latlng.lat, lng: e.latlng.lng }));
```

```tessel
struct Place {
    lat: Float
    lng: Float
}

app Map(width: 800, height: 600) {
    state picked = "Click the map"

    VStack(spacing: 0) {
        Text(picked).padding(8)
        WebView(url: joinPath(appFolder(), "assets/map.html"), onMessage: { text in
            if let p: Place = fromJson(text) {
                picked = "{p.lat}, {p.lng}"
            }
        }, onLoad: { url in
            runJavaScript("map.setView([14.6, 121.0], 12)", in: "map")
        })
        .id("map")
    }
}
```

- **`runJavaScript(script, in: id) { result in … }`** runs `script` in the
  page of the web view with that [`.id`](/reference/modifiers/#id). Its
  block gets the script's value as JSON (`"5"`, `"\"Hello\""`,
  `"{\"done\":true}"`), or `nil` if the script failed or there's no such
  web view. A script that gives a promise is waited for, so `async`
  functions in the page can answer. The block is optional.
- A script asked for while a page is loading runs once it has loaded.
- **`onLoad`** is told the page's address each time a page finishes
  loading: the place to set it up from the app.
- **`script:`** is JavaScript run in every page before the page's own
  scripts, such as settings the page reads as it starts. It also runs in
  pages the user follows links to.
- `tessel` is there in every page, before its own scripts, and in pages
  the user follows links to.

Pages are written in HTML and JavaScript, which use braces that Tessel's
strings would read as [interpolation](/language/basics/#escapes): keep a
page in a file of its own, listed in the app's
[assets](/start/project/#files-that-come-with-the-app), and show it with
`url:`.

## Things to know

- The page is shown by a view of the system's, put over the window where
  the `WebView` is laid out. So it's always on top: popovers, sheets and
  menus drawn by Tessel don't show over it. Hide it while one is open, or
  open them beside it.
- In a scroll view, it isn't cut off at the scroll view's edges, so give it
  a place of its own rather than putting it in one.
- On Windows, the pages it visits keep their cookies and storage in a
  folder of the app's own, in the user's `AppData\Local`.
- On Linux, WebKitGTK's view can only be put inside the app's window on
  X11, so an app with a `WebView` runs on X11: on a Wayland desktop,
  through XWayland, which they all have. Without WebKitGTK, it shows what
  it would load, as in a headless run.
- In a [headless run](/ui/testing/) it shows nothing; `tree` says what it
  would load: `WebView "https://…"`. No page runs: `onLoad` is told the
  address at once, `runJavaScript` gets `nil`, and the script command
  `webmessage "text"` stands in for the page's `tessel.postMessage`.
- `runJavaScript` runs its script with JavaScript's `eval`, so a web page
  whose Content Security Policy forbids `eval` gets `nil`. Your own pages
  don't have one unless you give them one.
