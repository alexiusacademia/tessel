# Security policy

## Supported versions

Fixes are made in the latest release only. `tessel update` brings an
installation up to date.

| Version | Supported |
|---|---|
| Latest release | Yes |
| Older releases | No |

## Reporting a vulnerability

Please report security problems privately, not in a public issue:

1. Go to the [Security tab](https://github.com/alexiusacademia/tessel/security)
   of this repository.
2. Choose **Report a vulnerability**, and describe the problem: what an
   attacker can do, the steps or program that show it, and the version
   and system you found it on.

Only the maintainer sees the report. You'll get an answer within a week,
and be kept told as it's fixed. Once a fixed release is out, the problem is
published as a security advisory, crediting you unless you'd rather not
be named.

## What counts

Problems in this repository: the `tessel` command and its installers and
updater, the compiler, the runtime and standard library that every program
links against (for example the HTTP server, networking, file and JSON
handling), the Tessel IDE, the language server and the VS Code extension.

Problems in a published library belong to that library's repository.
