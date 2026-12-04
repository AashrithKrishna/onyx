# Onyx

A fast, calm browser for the Mac, written in Rust. Onyx brings together the best of [Nook](https://github.com/nook-browser/nook) and [Zen](https://github.com/zen-browser/desktop): spaces with their own logins, a tab sleeper, split view, Glance-style previews, live folders, a Raycast-style search bar and themes for every space.

Status: early development. Nothing to install yet.

- Pages are drawn by Apple's WebKit; everything around them is native AppKit, driven from Rust.
- macOS 15.5 or later, Apple Silicon.

## Building

```sh
cargo xtask run
```

## Licence

GPL-3.0-or-later. Onyx is derived from Nook (GPL-3.0); behaviour inspired by Zen (MPL-2.0).
