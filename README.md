<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Video Converter: Transcode video for playback and sharing"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Video Converter</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/VideoConverter/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/VideoConverter/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/VideoConverter/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/VideoConverter/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#convert-a-batch">Convert a batch</a> &middot; <a href="#compatibility-and-privacy">Privacy</a> &middot; <a href="#build-and-test">Build</a> &middot; <a href="https://github.com/rusty-win-tools/VideoConverter/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Convert local videos or extract their soundtracks using the Windows Media Transcoder. Check a source frame, codecs, dimensions, duration and size in the queue, then save new copies without replacing your originals.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/VideoConverter/releases/latest/download/VideoConverter-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/VideoConverter/releases/latest/download/VideoConverter-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/VideoConverter/releases/latest/download/VideoConverter-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/VideoConverter/releases/latest/download/VideoConverter-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Video Converter** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `VideoConverter.exe`. Keep `rusty-videoconverter-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`VideoConverter.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\VideoConverter-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/VideoConverter/releases/latest/download/SHA256SUMS.txt) from the same release.

Use Windows 10 or 11 with Windows media features and a graphics driver that supports OpenGL. Windows N editions may need the Media Feature Pack. Codecs must be available on the machine; the app does not download FFmpeg or install codecs.

## Convert a batch

1. Drop local video files onto the window or choose **Add files** (`Ctrl+O`). The queue accepts up to 128 MP4, M4V, MOV, WMV, AVI, MKV, WebM, 3GP or M2TS files. A recognized extension does not guarantee an installed decoder.
2. Select a row and open **Details** (`Ctrl+I`) to inspect the source. The still preview samples the video about a quarter of the way through. Some files have metadata but no available preview.
3. Choose an output profile. For video, choose a maximum frame size, adjust the target bitrate in kb/s and decide whether to keep sound. Changing the size selects a suggested bitrate. The audio-only profiles require a source with an audio track.
4. Leave **Save to** set to **Beside each original** or choose a writable local folder (`Ctrl+D`). Press **Convert** (`Ctrl+Enter`) to apply those settings to all unsaved rows.
5. Watch the per-file status and overall progress. Open **Show file** or **Saved files** to locate the new copies or copy a path. A failure does not stop the rest of the batch. Open **Details**, adjust the settings and retry. Already saved rows are skipped; once all succeed, **Convert again** makes a new set.

| Profile | Output |
| --- | --- |
| MP4 | H.264 video, optional stereo AAC at 48 kHz |
| WMV | Windows Media Video, optional Windows Media Audio |
| M4A | AAC soundtrack only, stereo at 48 kHz |
| MP3 | MP3 soundtrack only, stereo at 44.1 kHz |

Video fits within 640 × 360, 1280 × 720 or 1920 × 1080, with the box turned for portrait footage. The converter preserves aspect ratio, rounds to even dimensions and targets at most 30 fps without upscaling. Available AAC and MP3 target rates are 96, 128 and 192 kb/s. Rates are encoder targets, not fixed file sizes.

### Shortcuts and safe saving

- `Ctrl+Up` / `Ctrl+Down` select a row. `Delete` removes a focused row; **Clear queue** and **Clear list** do not delete files.
- `Esc` closes details or cancels the batch. Closing during a conversion also requests cancellation. Windows may take a moment to stop. Completed copies remain available.
- `Tab` / `Shift+Tab` move focus. `Ctrl+B` toggles the sidebar. Use the theme control at its bottom to switch between light and dark.

Conversion uses a staging file in the destination. The app reopens the result to check playback duration and the requested track type before publishing it. `Trip.mov` becomes `Trip - converted.mp4`, then `Trip - converted (2).mp4` if the first name exists. Allow enough free space for your new files.

## Compatibility and privacy

Windows must be able to decode the source streams and encode the chosen profile. For a profile error, try MP4 at HD with a lower bitrate. For a codec error, check Windows media features and the source codecs; for example, some HEVC files need additional decoder support. Protected content, remote URLs, network shares and audio-only inputs are not supported.

Conversion is a new encode, not a lossless remux. Expect one primary video and at most one soundtrack. Extra tracks, subtitles, HDR, chapters, orientation tags and metadata may not carry over. Very short clips or files with mismatched stream lengths may fail duration checks. Keep your original.

The app processes one file at a time offline. It does not upload videos, use web conversion services or save the queue, thumbnails or export history between sessions. Appearance and a session lock live under `%LOCALAPPDATA%\Rusty\VideoConverter.WinUI`. Windows file dialogs, clipboard history and any sync software for folders you choose operate independently.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `VideoConverter.exe --handoff "C:\Example\input"` routes local
paths through the same import flow at startup. Use supported input types only.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\VideoConverter.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyVideoConverter.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `VideoConverter.exe` in the build output. Keep `rusty-videoconverter-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build and test

Use current stable Rust with the Windows MSVC target, Visual Studio C++ Build Tools and the Windows SDK (including `rc.exe`). For ARM64, install the matching Rust target and MSVC tools. Run these commands in a developer PowerShell in this repository:

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

Use `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` to target a specific architecture. The self-contained WinUI ZIP goes in `dist`. The Windows integration tests generate a color clip with a synthetic tone, transcode it to all four formats and reopen the results. Running those tests requires the corresponding Windows media codecs.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
