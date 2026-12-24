# Crates

ParsecDisplay is two programs and a display driver, written in Rust, in one Cargo
workspace. This page says what each crate is, which one uses which, and where to
make a change. Most modules say more in the comment at their top.

| Folder                             | Package             | Makes               | What it is                                                                                                                                                                                             |
| :--------------------------------- | :------------------ | :------------------ | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [app](./app)                       | `parsec-display`    | `ParsecDisplay.exe` | The app: the tray, the window and the mirrors. On Linux, `ParsecDisplay`: the tray and the window for the desktop's own displays                                                                       |
| [vdd](./vdd)                       | `vdd`               | `vdd.exe`           | The command line, and the Windows service that keeps Parsec VDD's displays. It also installs both drivers. On Linux, `vdd`: the command line and the background service for the desktop's own displays |
| [core](./core)                     | `vdd-core`          | library             | What the two drivers have in common: the `Driver` trait, displays and modes, HDR, GPUs, the shared settings. Parsec VDD's side of the trait too                                                        |
| [parsec-vdd](./parsec-vdd)         | `parsec-vdd`        | library             | Parsec VDD's requests, pings and registry values                                                                                                                                                       |
| [parsec-idd](./parsec-idd)         | `parsec-idd`        | library             | Open Parsec Display's side of the trait: it asks the driver for displays and reads its direct frames                                                                                                   |
| [idd](./idd)                       | `parsec-idd-driver` | `parsec_idd.dll`    | Open Parsec Display itself, the driver that Windows loads                                                                                                                                              |
| [idd-proto](./idd-proto)           | `parsec-idd-proto`  | library             | What the driver and the programs share: identity, requests, modes, EDID, the settings file, the layout of direct frames. No Windows code                                                               |
| [idd-header](./idd-header)         | `parsec-idd-header` | tests only          | [core/parsec-idd.h](../core/parsec-idd.h) compiled as C and as C++, and run against the driver's own code                                                                                              |
| [desktop](./desktop)               | `vdd-desktop`       | library             | Linux's virtual displays, on whichever desktop runs: what keeps them in the background, and how `vdd` and the app ask for them                                                                         |
| [kwin](./kwin)                     | `vdd-kwin`          | library             | KWin, KDE Plasma's compositor: its outputs, virtual ones of our own, and pictures of them                                                                                                              |
| [mutter](./mutter)                 | `vdd-mutter`        | library             | Mutter, GNOME's compositor: its monitors, virtual ones of our own, and how they are arranged                                                                                                           |
| [hyprland](./hyprland)             | `vdd-hyprland`      | library             | Hyprland's outputs: headless ones of our own, how they are set, and pictures of them                                                                                                                   |
| [pipewire](./pipewire)             | `vdd-pipewire`      | library             | PipeWire, by which Linux programs hand pictures to each other: one picture of a display, for a screenshot on GNOME                                                                                     |
| [session](./session)               | `vdd-session`       | library             | What a program in a Linux session needs: its message bus (D-Bus), the framing of Wayland, a tray icon with a menu over it, its folders and a log                                                       |
| [egui-directx11](./egui-directx11) | `egui-directx11`    | library             | The window's renderer, a [vendored crate](./egui-directx11/README.md)                                                                                                                                  |

Some names are easy to mix up:

- **`idd` is the driver, `parsec-idd` is what talks to it.** Both compile to a
  library called `parsec_idd`.
- **`crates/core` is not [`core`](../core).** The folder at the root holds the C
  headers.
- **`crates/app` is not [`app`](../app).** The folder at the root is the old app in
  C#, no longer built or released. It will be removed.
- **Open Parsec Display** is the driver's name for people, `parsec-idd` its name in
  commands, files and code.

## Which uses which

On Windows:

```mermaid
flowchart TD
  app["app<br/>ParsecDisplay.exe"] --> egui[egui-directx11]
  app --> pidd[parsec-idd]
  app --> core
  vdd["vdd<br/>vdd.exe"] --> pidd
  vdd --> core
  vdd --> pvdd[parsec-vdd]
  pidd --> core
  pidd --> proto[idd-proto]
  core --> pvdd
  idd["idd<br/>parsec_idd.dll"] --> core
  idd --> proto
  header["idd-header<br/>tests"] -.-> pidd
  header -.-> proto
```

On Linux. Not drawn, to keep it readable: all of these but `idd-proto` also use
`session`, and all but `idd-proto` and `pipewire` use `core`.

```mermaid
flowchart TD
  app["app<br/>ParsecDisplay"] --> desktop
  vdd --> desktop
  desktop --> kwin["kwin<br/>KDE Plasma"]
  desktop --> mutter["mutter<br/>GNOME"]
  desktop --> hyprland
  desktop --> pipewire
  desktop --> proto[idd-proto]
```

## Where to change what

| To change                            | Look in                                                                                                                                                                                         |
| :----------------------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A `vdd` command                      | `vdd/src/main.rs`, and its help in [docs/VDD_CLI_USAGE.md](../docs/VDD_CLI_USAGE.md)                                                                                                            |
| The same on Linux                    | `vdd/src/linux.rs`, and its help in [docs/VDD_LINUX_USAGE.md](../docs/VDD_LINUX_USAGE.md)                                                                                                       |
| Virtual displays on Linux            | `desktop/src/keeper.rs` (which ones there are to be), `service.rs` (the `vdd` in the background), `unit.rs` (its start at sign-in), `client.rs` (asking it)                                     |
| The same on KDE Plasma               | `desktop/src/kde.rs`, and `kwin/src/kwin.rs` for what KWin is asked                                                                                                                             |
| The same on GNOME                    | `desktop/src/gnome.rs` and `gnome/layout.rs` (where the monitors were, as GNOME forgets it), `mutter/src/mutter.rs` for what Mutter is asked, and `pipewire/src/library.rs` for a picture       |
| The same on Hyprland                 | `desktop/src/hyprland.rs` and `hyprland/kept.rs` (how each display was set, as Hyprland forgets it), and `hyprland/src/hyprland.rs` for what Hyprland is asked                                  |
| The same on one more desktop         | `desktop/src/compositor.rs`, the trait that `kde.rs`, `gnome.rs` and `hyprland.rs` are written to                                                                                               |
| How a driver is installed            | `vdd/src/driver.rs`; for Parsec's own installer, `vdd/src/parsec_installer.rs`                                                                                                                  |
| Keeping Parsec VDD's displays        | `core/src/upkeep.rs`, which the service (`vdd/src/service.rs`) runs                                                                                                                             |
| How Windows arranges the displays    | `core/src/topology.rs` (which are on, which is the primary one) and `parsec-idd/src/display.rs` (Open Parsec Display's: their modes, and back to their places)                                  |
| The ID that Sunshine takes           | `core/src/sunshine/id.rs`. A display's EDID (`idd-proto/src/edid.rs`) is part of it, so another EDID changes the ID that people gave Sunshine                                                   |
| The window, the tray, the menus      | `app/src/home.rs`, `page.rs` (settings), `tray.rs`, `menus.rs`                                                                                                                                  |
| The same on Linux                    | `app/src/linux.rs` and the files in `app/src/linux`: `menus.rs` (what the menus hold), `popup.rs` (drawing a display's), `desk.rs` (the tray), `prefs.rs` (the options)                         |
| What the app says                    | `app/lang/*.lang`. A test holds the three languages to the same texts                                                                                                                           |
| The mirror                           | `app/src/mirror.rs`, `capture.rs` (where its pictures come from), `painter.rs`                                                                                                                  |
| The modes Open Parsec Display offers | `idd-proto/src/modes.rs`                                                                                                                                                                        |
| A request to Open Parsec Display     | `idd-proto/src/control.rs` first, then `idd/src/driver.rs`, `parsec-idd/src/controller.rs` and [core/parsec-idd.h](../core/parsec-idd.h)                                                        |
| Direct frames                        | `idd-proto/src/frames.rs` (the layout), `idd/src/frames.rs` (the driver), then both readers: `parsec-idd/src/frames.rs` and the C header. `parsec-idd/src/frames/scenes.rs` tests the two alike |
| The Linux packages                   | [setup/linux](../setup/linux), the files they install, and [scripts/package-linux.sh](../scripts/package-linux.sh), which makes them                                                            |
| Keeping displays awake               | `core/src/awake.rs` for the app, and the C header for hosts                                                                                                                                     |

## Build and test

You need Visual Studio's C++ build tools. rustup installs the toolchain that
[rust-toolchain.toml](../rust-toolchain.toml) names.

```sh
cargo build --release -p parsec-display -p vdd
cargo test
```

`cargo test` needs no driver and adds no display. It leaves out the driver's own
library, as that links only with Microsoft's driver kit, but runs what can be tested
of it. CI also runs `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings`.

On Linux you need a C compiler to link with, and nothing else. The tests there have a
script, as some want a message bus of their own. They run over a made-up KWin, GNOME and
Hyprland, so any Linux will do. With `--kwin`, `--gnome` or `--hyprland` they also run over
the one installed there, without a screen and apart from your desktop. Hyprland needs
KWin for that too, to have a window in:

```sh
cargo build --release -p parsec-display -p vdd
scripts/test-linux.sh
scripts/test-linux.sh --kwin
scripts/test-linux.sh --gnome
scripts/test-linux.sh --hyprland
```

`scripts/package-linux.sh tar` then makes a `.tar.gz` of the release build in
`target/packages`. It also makes the packages for Debian, for Arch and for openSUSE and
Fedora, given their tools.

To see the window without opening it, a debug build draws it into a file:

```sh
cargo run -p parsec-display -- --snapshot window.png --tiles
```

### The driver

Windows installs a driver only when it trusts its signature, so in development you
need a test certificate. Make it once, in PowerShell as administrator. The script
prints the certificate's thumbprint:

```powershell
scripts\idd-test-cert.ps1 -Trust
```

Then build, sign and package the driver, in Git Bash with Python and the Windows SDK
installed. The script fetches Microsoft's driver kit by itself:

```sh
scripts/package-idd.sh THUMBPRINT
```

And install the package, as administrator:

```sh
target/release/vdd driver install target/idd-package
```

This needs neither test mode nor Secure Boot turned off. When you are done, take the
trust back with `scripts\idd-test-cert.ps1 -Remove`: until then, this PC trusts
anything signed with that key.

Generated files are committed, so a build needs none of their tools:
`idd/src/ffi/umdf.rs` comes from `scripts/gen-idd-bindings.sh`, and the `.bin`
shaders from the `compile_shaders.cmd` beside them.

## Before you change the driver

- **Its identity stays.** By the IDs and the EDID in `idd-proto`, Windows remembers
  where each display was, and at which scale. Change them, and every display is a new
  monitor on every PC.
- **Its requests only grow.** Programs built with `core/parsec-idd.h` talk to drivers
  newer than they are, and refuse one that speaks another protocol version. So a
  request keeps its code, its length and its meaning, and what is new gets a request
  of its own. The same goes for the layout of direct frames.
- **A change in `core` changes the driver.** The driver uses it, and its version is
  the time of the last commit to anything it is built from. A newer version is
  installed again on every PC that updates.
