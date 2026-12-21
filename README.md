<p align="center"><img src="assets/lansprig.png" width="92" alt="LanSprig logo"></p>
<h1 align="center">LanSprig</h1>
<p align="center"><strong>Share files. Not accounts.</strong><br>Lightweight, temporary file and folder sharing over LAN and optional HTTPS tunnels.</p>
<p align="center"><a href="https://github.com/abdul-karim-mia/LanSprig/releases">Downloads</a> · <a href="#quick-start-windows">Quick start</a> · <a href="https://github.com/abdul-karim-mia/LanSprig/issues">Report an issue</a> · <a href="LICENSE">MIT license</a></p>
<p align="center"><img alt="CI" src="https://github.com/abdul-karim-mia/LanSprig/actions/workflows/ci.yml/badge.svg"></p>

LanSprig turns your computer into a temporary file server with one native Rust executable. A recipient can open a browser link without installing LanSprig. Local sharing requires no account; remote sharing is optional.

<p align="center"><img src="website/assets/screenshots/create-share.png" width="360" alt="Actual LanSprig create share dialog"></p>

## Quick start (Windows)

1. Visit [GitHub Releases](https://github.com/abdul-karim-mia/LanSprig/releases) for the latest published Windows x64 executable and SHA-256 checksum. If no published release is available, build from source below.
2. Verify the checksum. The executable is unsigned at present; Windows may show a warning.
3. From PowerShell in the download folder, run:
   ```powershell
   .\lansprig-windows-x64.exe --install
   ```
4. Right-click a file/folder → **Send To → LanSprig** or **Show more options → Share over LAN**. Choose permission, provider, duration and address format. Click **Copy & close**.
5. Send the link. Keep the host awake and reachable. Use the system tray to manage or stop active shares.

## What it does

- Browse/download files, folder search and sorting, supported image/video previews, Range requests and streamed ZIP64 downloads.
- View-only by default; optional upload-only or edit access inside selected folders on Windows hosts.
- LAN HTTP and optional account-free Pinggy or Cloudflare Quick Tunnel HTTPS.
- Temporary random bearer links and revocation.
- Browser, Windows Explorer, macOS Finder and Linux WebDAV address formats.
- Compact native tray and Windows configuration popup; no heavy GUI runtime or persistent idle daemon.

![Actual shared folder browser](website/assets/screenshots/browser.png)

<p align="center"><img src="website/assets/screenshots/tray.png" width="390" alt="Actual active share card; network footer cropped for privacy"></p>

## Permissions

| Mode | Browse / download | Create | Replace / rename / delete |
|---|---|---|---|
| View only | Yes | No | No |
| Upload | Yes | New files and folders | No |
| Edit files | Yes | Yes | Files and empty folders inside shared folders |

Writes currently require a Windows host. Selected root folders and individually selected files are not writable targets. Recursive deletion and recursive WebDAV collection COPY are not supported. Edits affect the original files. WebDAV exclusive locking and selected timestamp updates are implemented; native document editing requires further validation.

## Connectivity

| Provider | Account required | Duration | Notes |
|---|---|---|---|
| LAN | No | Configurable up to 7 days | Trusted network; HTTP |
| Pinggy | No for temporary tunnel | Up to 60 min | SSH client required |
| Cloudflare Quick Tunnel | No for temporary tunnel | No fixed documented session duration | cloudflared client required; best effort |

Both remote providers are experimental; no guaranteed bandwidth or uptime. They have their own terms and request limits. Provider clients are not bundled or automatically downloaded. Remote HTTPS is terminated by the provider, not end-to-end encrypted.

### File managers

Folder/multi-item shares can use the copy format in the configuration popup. Explorer needs Windows WebClient; Finder uses Command + K with HTTP/HTTPS; compatible Linux managers use dav/davs. SMB and FTP/SFTP are not implemented. Actual native client workflows, particularly remote mounts, still need validation; browser access is the fallback.

## Privacy and safety

Share links are bearer credentials. Do not post live links publicly. View-only is the default. Only share intended files and revoke links when finished. LAN HTTP is unencrypted; remote providers may inspect traffic. LanSprig does not enable Windows WebClient or modify firewall settings automatically. The website does not receive shared files. See [SECURITY.md](SECURITY.md).

## Build from source

Install stable Rust and native compiler tools. Windows needs MSVC and the Windows SDK resource compiler. macOS needs Xcode Command Line Tools. Linux needs its native build dependencies (see [CONTRIBUTING.md](CONTRIBUTING.md)).

```sh
cargo build --release --locked
cargo test --locked
node tests/app-links.cjs
```

Windows executable: `target/release/lansprig.exe`. Linux/macOS executable: `target/release/lansprig`. Native macOS/Linux code exists, but desktop validation is incomplete; Windows is the primary validated desktop platform.

```powershell
.\target\release\lansprig.exe --install
.\target\release\lansprig.exe --version
.\target\release\lansprig.exe --no-dialog --ttl 30m "C:\path\to\folder"
.\target\release\lansprig.exe --uninstall
```

CLI options: `--permission read|upload|edit`, `--remote pinggy|cloudflare`, `--ttl`, `--configure`, `--no-dialog`. For uninstall, stop active shares and invoke a separate build/download.

## Website

The standalone static site lives in `website/`. See [deployment instructions](website/README.md). Vercel root directory: `website`; Other framework; no build command or dependencies. GitHub Releases is the download source.

## Development and release status

CI tests native builds on Windows, macOS and Linux. The Package releases workflow builds x64 and ARM64 installers and portable packages. Tagging a version matching Cargo.toml triggers packaging and a draft prerelease for review. Live tunnels and browser/media tests are opt-in, and desktop compatibility, signing, large-transfer benchmarks and additional platform validation are outstanding.

Contributions welcome: [CONTRIBUTING.md](CONTRIBUTING.md). Released under the [MIT License](LICENSE); dependencies have their own licenses.


## Installer packages

The [Releases](https://github.com/abdul-karim-mia/LanSprig/releases) page is the canonical download source. The new packaging workflow produces the following files when its platform jobs succeed:

| Platform | Formats | Architectures |
|---|---|---|
| Windows | Setup EXE (Inno Setup), standalone EXE | x64, ARM64 |
| macOS | DMG containing LanSprig.app | Intel, Apple Silicon |
| Linux | DEB, RPM, AppImage | x64, ARM64 |

Windows Setup installs per user and registers the Explorer context menu, Send To shortcut and Installed Apps entry. macOS: drag the app into Applications, then open it and enable Finder integration from its menu. Linux: install the appropriate package and open LanSprig from the application menu; AppImage requires executable permission, compatible system libraries and Zenity for the graphical launcher. Enable or remove file-manager integration from the launcher; remove that integration before uninstalling a Linux system package or deleting the Mac app.

The macOS/Linux launchers currently offer **view-only** sharing, provider choice and duration, not the full Windows creation dialog or writable filesystem support. Existing shell actions still use the native CLI. macOS bundles are ad-hoc signed, not Developer ID-signed/notarized; Windows packages are unsigned. Use verified checksums and review OS security prompts. No MSI is included.