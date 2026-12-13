# Contributing to Tessel

Thanks for wanting to help. Tessel is young and made by one person, so
bug reports, ideas and fixes all make a real difference.

## Reporting a bug

[Open an issue](https://github.com/alexiusacademia/tessel/issues/new/choose)
with the bug form. The most useful report has:

- the smallest program that shows the problem (a few lines of `.tsl` is
  ideal),
- what you expected, and what happened instead (the whole error message,
  or a screenshot for a drawing problem),
- `tessel --version` and your system (macOS, Windows or Linux, and which
  version).

Search the [open issues](https://github.com/alexiusacademia/tessel/issues)
first; if yours is there, a comment with your case helps too.

A security problem is different: please don't open an issue for it. See
[SECURITY.md](SECURITY.md).

## Suggesting a feature

Open an issue with the feature form, and start from what you were trying
to do rather than the feature itself: "I want a table whose rows can be
dragged" says more than "add `onMove:` to `Table`". The
[roadmap](https://tessel-lang.syncster.dev/about/roadmap/) lists what's
already planned.

## Changing the code

Talk about it in an issue before starting a pull request, so we can agree
on the change and you don't spend time on something that won't fit. Small
fixes (a typo, a wrong sentence in the docs, an obvious one-line bug) can go
straight to a pull request.

### Building and testing

[Building from source](README.md#building-from-source) in the README has
the steps. In short, with Rust and LLVM 22 installed:

```sh
cargo build
cargo test
```

`cargo build -p tessel-cli` doesn't rebuild the runtime library that
programs link against; run `cargo build -p tessel-runtime` too when you
change `crates/tessel-runtime` and try a program by hand.

### What a pull request should have

- **A test.** A program with its expected output in `tests/run/`, a
  program with a mistake and its error message in
  `crates/tessel-compiler/tests/ui/`, or a Rust unit test. Apps are tested
  without a window with `TESSEL_SCRIPT`
  ([Testing apps](https://tessel-lang.syncster.dev/ui/testing/)).
- **Docs**, for anything a user can see: the page in
  `website/src/content/docs/` that describes it, and the reference.
- **All three systems in mind.** The UI and the standard library run on
  macOS, Windows and Linux; if you can only try one, say so in the pull
  request and the CI run will cover the others.
- **Error messages that say what to do next.** Every error Tessel gives
  names the problem in plain words and, where it can, the fix.

### Style

- Rust: match the code around it, and add no new compiler warnings.
- Docs, comments and messages: short, plain sentences, written for someone
  learning the language. Say what a thing does, not how clever it is.
- Commit messages: one line saying what changed (`Fix #94: windows can
  remember where they were`), with more below it if it needs explaining.

## Libraries

Libraries live in their own repositories and are listed in the
[library index](https://github.com/alexiusacademia/tessel-packages). To
publish one, see [Libraries](https://tessel-lang.syncster.dev/guides/libraries/).

## Conduct

Everyone taking part is expected to follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE), like the rest of Tessel.
