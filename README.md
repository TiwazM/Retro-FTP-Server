# Retro FTP Server

Share a folder with your old (and new) computers over FTP. Pick a folder, press **Start sharing**, and type the address it shows into the other machine's FTP program. For macOS, Windows and Linux.

![Retro FTP Server sending a file](packaging/screenshot.png)

## Download

Get the package for your system from the **Releases** page.

- **macOS**, Apple silicon and Intel: the app is not notarized, so the first launch is blocked. Allow it under System Settings › Privacy & Security.
- **Windows** x64: SmartScreen may ask once (More info › Run anyway). Allow private networks when the firewall asks.
- **Linux** x64: unpack and run `retro-ftp-server`.

## Using it

- Choose a folder, or drop one on the window.
- It starts read-only, with the user name `retro` and a random password. **Allow changes** permits uploads, renames and deletes. **No password** lets anyone on your network in.
- The port is 2121. For a machine that only knows port 21, enter 21; Linux normally needs extra rights for that.
- **Active mode** is for FTP programs without passive mode. The server then connects to whatever address the client names, so leave it off unless you need it.
- The list shows who is connected and how each transfer went.
- Starting the program with `--start` begins sharing at once.

A 110 MB file has been sent to a MEGA65 running the MegaMac core. Programs that ask for a file before their data connection is ready are fine too: Fetch 4.0.3 on Mac OS 8 does that, and a test replays its session.

## Safety

FTP does not encrypt anything, passwords included. Use it on a home network, never on the open internet, and with a password you use nowhere else. Clients cannot get out of the shared folder, not even through symlinks. Five wrong passwords block an address for a minute.

The settings file, which holds the FTP password, is in `~/Library/Application Support/Retro FTP Server` (macOS), `%APPDATA%\Retro FTP Server` (Windows) or `~/.config/retro-ftp-server` (Linux).

## Building

With [Rust](https://rustup.rs): `cargo build --release`. On a Mac, `./build-macos.sh` makes the app bundle. `cargo test --release` runs the server against `curl`.

Made with [egui](https://github.com/emilk/egui) and [libunftp](https://github.com/Cloudinvoke/libunftp). `vendor/libunftp` is libunftp 0.25.1 (Apache-2.0) with one fix, to `CWD ..`. MIT licence.
