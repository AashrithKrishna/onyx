# Third-party material

## Fonts (SIL Open Font License 1.1)
Bundled in `crates/onyx-app-mac/resources/fonts/<family>/`, each with its `OFL.txt`. Taken from the google/fonts repository (`ofl/`).

- Inter: The Inter Project Authors
- Geist: The Geist Project Authors
- IBM Plex Sans, IBM Plex Mono: IBM Corp.
- Manrope: The Manrope Project Authors
- Figtree: The Figtree Project Authors
- Atkinson Hyperlegible Next: Braille Institute of America
- Literata: The Literata Project Authors
- Source Serif 4: Adobe
- JetBrains Mono: The JetBrains Mono Project Authors

## Readability (Apache License 2.0)
`crates/onyx-app-mac/src/features/privacy/reader/Readability.js` is Mozilla's Readability library (Copyright (c) 2010 Arc90 Inc), unmodified, from https://github.com/mozilla/readability. It powers reader view. The licence text is `crates/onyx-app-mac/src/features/privacy/reader/LICENSE-Readability.md`.

## Store theme colours
The themes in `store/themes/` (the 40 non-Onyx ones) use background shades from open-source colour schemes: Catppuccin, Rosé Pine, Tokyo Night (Apache-2.0), Kanagawa, Ayu, Dracula, Nord, Gruvbox, Everforest, Solarized, Atom One, Night Owl, Tomorrow, Iceberg, PaperColor, Edge, Oceanic Next and Sonokai (all MIT otherwise). The full list with URLs is in `crates/onyx-app-mac/resources/notices-extra.md`.

## mimalloc (MIT License)
Onyx uses Microsoft's mimalloc memory allocator (Copyright (c) 2018-2025 Microsoft Corporation, Daan Leijen), built from source through the `mimalloc` and `libmimalloc-sys` crates. https://github.com/microsoft/mimalloc
