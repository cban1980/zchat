# zchat on Windows

The zchat client runs on 64-bit Windows 10 (1809 or newer) and Windows 11. The bouncer, `zchat-core`, does not: it runs on a Linux or other Unix server, and the Windows client connects to it over SSH like the Linux one.

## Installing

Run `zchat-<version>-windows-x64-setup.exe` from the [releases](https://github.com/cban1980/zchat/releases). It installs for your user only and needs no administrator rights. The installer is not code-signed, so Windows SmartScreen may warn about it. You can check the file against the release's `SHA256SUMS`:

```powershell
Get-FileHash .\zchat-*-windows-x64-setup.exe
```

GTK, libadwaita and the other libraries are included. If one of these is missing, the installer asks whether to install it too:

| Program | Needed for | How it is installed |
|---|---|---|
| Ruby | [Scripts](scripting.md) | RubyInstaller is downloaded from its GitHub releases, checked against a fixed checksum, and installed for your user |
| OpenSSH Client | The [bouncer](bouncer-setup.md) | The optional Windows feature is turned on; Windows asks for administrator rights, and can take 15 minutes to add it |

To update, close zchat and run the newer installer; your settings are kept, also when you uninstall.

zchat works without Ruby and OpenSSH, and you can install them later. Silent installs skip them unless told otherwise: `/VERYSILENT /PREREQS=ruby,ssh`.

## What is different from Linux

- **Files**: settings are in `%APPDATA%\zchat`, which is also where scripts, logs and themes go by default.
- **Scripts** always run in a separate Ruby process (`scripting.backend = "external"`). zchat uses the `ruby` on your `PATH`, or else the newest `C:\Ruby*` folder.
- **Notifications** are shown by the tray icon, so they need `behavior.tray_icon` (on by default).
- **Sounds**: `interface.sound_file` must be a `.wav` file.
- **Saved SSH passwords** are kept in the Windows Credential Manager.
- **Bouncer setup** logs in once per step, because Windows' OpenSSH can't share a connection. A typed password is remembered while zchat runs, but one-time codes are asked for each time.
- **Link handlers**: a backslash is an ordinary character, so `"C:\Program Files\mpv\mpv.exe" {url}` works as written.
- **Ident server**: off by default, because Windows' firewall asks about programs that listen. Turn it on in Preferences (`identd.enabled`) if a server wants it.
- There is no status file for desktop bars.

## Building

The client is built with [MSYS2](https://www.msys2.org) in a UCRT64 shell:

```sh
pacman -S --needed git mingw-w64-ucrt-x86_64-{rust,gcc,gtk4,libadwaita,pkgconf,ntldd,librsvg}
cargo test --lib --bin zchat
packaging/windows/bundle.sh
```

That leaves a folder that runs on its own in `target/windows/zchat`. [Inno Setup](https://jrsoftware.org/isinfo.php) 6 makes the installer from it:

```powershell
iscc /DAppVersion=1.2.3 packaging\windows\zchat.iss
```

The Windows code is in `src/windows/` and is not compiled on other systems. `.github/workflows/windows.yml` runs the tests, builds the installer, and then installs, drives and uninstalls zchat on a clean machine with `tools/smoke/windows.py`.
