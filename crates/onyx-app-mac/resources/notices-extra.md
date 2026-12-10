Other components and where they come from
=========================================

Onyx is free software, GPL-3.0-or-later. Source: https://github.com/AashrithKrishna/onyx

Sparkle
-------
Licence: MIT. Project: Sparkle, the software update framework. Source: https://github.com/sparkle-project/Sparkle

Bundled fonts
-------------
Licence: SIL Open Font License 1.1, one entry per family (Inter, Geist, IBM Plex Sans, IBM Plex Mono, Manrope, Figtree, Atkinson Hyperlegible Next, Literata, Source Serif 4, JetBrains Mono). Each family keeps its own OFL.txt in Contents/Resources/Fonts. Source: https://github.com/google/fonts (ofl/)

Filter lists
------------
Each list keeps its own licence (see crates/onyx-adblock/resources/ATTRIBUTION.md in the source):
- EasyList and EasyPrivacy: GPL-3.0-or-later or CC BY-SA 3.0. Source: https://easylist.to
- AdGuard URL Tracking filter: GPL-3.0. Source: https://github.com/AdguardTeam/AdguardFilters
- Nook Filters: GPL-3.0. Source: https://github.com/nook-browser/nook-filters

uBlock Origin scriptlets
------------------------
Licence: GPL-3.0. Project: uBlock Origin, as shipped by Nook. Source: https://github.com/gorhill/uBlock

Zen assets
----------
Licence: MPL-2.0. Project: Zen Browser. Source: https://github.com/zen-browser/desktop
No Zen asset file is copied into this build yet; each one that is will be listed here with its path.

Nook-derived code
-----------------
Licence: GPL-3.0. Project: Nook. Source: https://github.com/nook-browser/Nook

Firefox and Zen gradient maths
------------------------------
Licence: MPL-2.0. The theme gradient calculations follow Firefox and Zen Browser. Source: https://github.com/zen-browser/desktop and https://searchfox.org/mozilla-central

Store theme colours
-------------------
The colour palettes behind the themes in the theme store come from these open-source colour schemes. Only background shades are used; each project keeps its own licence.
- Catppuccin: MIT. https://github.com/catppuccin/catppuccin
- Rosé Pine: MIT. https://github.com/rose-pine/palette
- Tokyo Night (folke/tokyonight.nvim): Apache-2.0. https://github.com/folke/tokyonight.nvim
- Kanagawa: MIT. https://github.com/rebelot/kanagawa.nvim
- Ayu: MIT. https://github.com/ayu-theme/ayu-colors
- Dracula and Alucard: MIT. https://github.com/dracula/dracula-theme
- Nord: MIT. https://github.com/nordtheme/nord
- Gruvbox: MIT/X11 (as stated in its README). https://github.com/morhetz/gruvbox
- Everforest, Edge, Sonokai (sainnhe): MIT. https://github.com/sainnhe/everforest, https://github.com/sainnhe/edge, https://github.com/sainnhe/sonokai
- Solarized: MIT. https://github.com/altercation/solarized
- One Dark and One Light (Atom): MIT. https://github.com/atom/one-dark-ui, https://github.com/atom/one-light-ui
- Night Owl and Light Owl: MIT. https://github.com/sdras/night-owl-vscode-theme
- Tomorrow and Tomorrow Night: MIT. https://github.com/chriskempson/tomorrow-theme
- Iceberg: MIT. https://github.com/cocopon/iceberg.vim
- PaperColor: MIT. https://github.com/NLKNguyen/papercolor-theme
- Oceanic Next: MIT (as stated in its README). https://github.com/voronianski/oceanic-next-color-scheme

mimalloc (MIT License)
Copyright (c) 2018-2025 Microsoft Corporation, Daan Leijen
https://github.com/microsoft/mimalloc

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
