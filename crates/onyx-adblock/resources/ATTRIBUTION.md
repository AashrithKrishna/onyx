# Bundled filter lists

These files are shipped unmodified as fallbacks until the first update downloads fresh
copies. Each keeps its own licence; none is covered by Onyx's GPL-3.0-or-later beyond what
its own licence allows.

| File | List | Source | Licence |
|---|---|---|---|
| `easylist.txt` | EasyList | https://easylist.to/easylist/easylist.txt | Dual-licensed GPL-3.0-or-later or CC BY-SA 3.0 (https://easylist.to/pages/licence.html) |
| `easyprivacy.txt` | EasyPrivacy | https://easylist.to/easylist/easyprivacy.txt | Dual-licensed GPL-3.0-or-later or CC BY-SA 3.0 (https://easylist.to/pages/licence.html) |
| `adguard-url-tracking.txt` | AdGuard URL Tracking filter | https://filters.adtidy.org/extension/ublock/filters/17.txt | GPL-3.0 (https://github.com/AdguardTeam/AdguardFilters/blob/master/LICENSE) |
| `nook-filters-default.txt` | Nook Filters | https://github.com/nook-browser/nook-filters | GPL-3.0 (stated in the file header) |
| `scriptlets.json` | uBlock Origin scriptlet resources, as Nook ships them | Nook, `Packages/NookBlocker/Sources/NookBlocker/Resources/scriptlets.json` | GPL-3.0 (uBlock Origin and Nook) |
| `cosmetic.js` | Cosmetic runtime, ported from Nook's `nook-cosmetic.js` | Nook, `Packages/NookBlocker/Sources/NookBlocker/Resources` | GPL-3.0 (part of Nook) |
| `nook-filter-removals.list` | Nook filter removals | Nook, `Packages/NookBlocker/Sources/NookBlocker/Resources` | GPL-3.0 (part of Nook) |

The conversion and lookup code in `src/` is ported from Nook (GPL-3.0) and from Nook's
`AdblockRustFFI` crate (MPL-2.0, which permits use in a GPL-3.0 work). It uses Brave's
`adblock` crate (MPL-2.0).
