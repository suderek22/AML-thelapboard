# AML The Lapboard

A native Windows x64 plugin for [Anthem Mod Manager](https://github.com/suderek22/Anthem-Mod-Loader)
**0.7.4 or newer**. Adds a **The Lapboard** tab styled like the Mods Shop:

- Left: searchable **Place / Car name / Time** table, ranked by each car's fastest lap.
- **Stock cars only** uses the service's stock board, not a guessed local filter.
- Select a car to see its thumbnail above all players' personal-best times, fastest first, on the right.
- Thumbnails preserve PNG transparency, without a baked-in black background or JPEG artifacts.
  They fit within 320x180 (one third smaller than the previous 480x270 limit);
  smaller source images stay at native resolution instead of being enlarged.
- Resizable panes, alternating table rows, keyboard selection and independent scrolling.
- Refresh, loading, empty-state and explicit API/thumbnail error messages. No example or fabricated times.

Results come from the public APIs on [thelapboard.com](https://thelapboard.com/):
`GET /lapboard/v2/power?board=all|stock`,
`GET /lapboard/v2/power/cars/{carId}?board=all|stock`,
the paginated `/api/collections/cars/records` catalog and `/api/files/` thumbnails.
No login or API key is required. Unknown catalog IDs remain visible with an explicit ID label.
Search preserves board places. Equal times are ordered deterministically.

Network work runs outside the UI thread; results are cached for this session.
Refresh is limited to once per 15 seconds. Switching boards never mixes stock and all-car records.
The DLL is pinned while background work runs and stays loaded until the manager exits.

## Install

Close the manager before replacing an installed DLL. Put the packaged `plugin.dll` in:

```text
%APPDATA%\AnthemModLoader\plugins\The Lapboard\plugin.dll
```

Alternatively, drop the built ZIP on the manager's Plugins page, then restart.
The descriptor embeds the plugin ID `thelapboard`, author, version and
`suderek22/AML-thelapboard` repository. Windows DLL properties also contain the version.
AML's existing GitHub updater checks this repository; automatic downloads remain opt-in.
Future release tags must match the Cargo/descriptor version (optionally prefixed with `v`),
with a ZIP asset containing `plugin.dll` at its root. Building does **not** publish a release.

## Build and verify

Install Rust and Visual Studio C++ x64 build tools. From an x64 developer command prompt:

```bat
cargo test --target x86_64-pc-windows-msvc
cargo test --target x86_64-pc-windows-msvc live_public_apis -- --ignored --nocapture
cargo build --release --target x86_64-pc-windows-msvc
```

Or run `.\build.ps1`, which runs offline tests, builds the DLL, validates its
Windows version metadata, and creates `dist\AML-TheLapboard-1.0.1-win64.zip`.
The raw DLL is `target\x86_64-pc-windows-msvc\release\aml_thelapboard.dll`.
The live API check is optional and intentionally excluded from CI.
