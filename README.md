<!-- tracking -->
<img src="https://i.imgur.com/dDUa6GH.png" width="0" height="0" />

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://github.com/user-attachments/assets/74e7db71-6166-49ae-b6c5-7543b15c60eb">
    <img alt="Parsec Virtual Display Driver" src="https://github.com/user-attachments/assets/57202381-021c-428a-ae38-0fc4b2e0ee0c">
  </picture>
</p>

<p align="center">
  ✨ Perfect <strong>virtual display</strong> for game streaming
</p>

<p align="center">
  <a href="#">
    <img src="https://img.shields.io/github/stars/nomi-san/parsec-vdd?style=for-the-badge&logo=github" />
  </a>
  <a href="https://github.com/nomi-san/parsec-vdd/releases">
    <img src="https://img.shields.io/github/downloads/nomi-san/parsec-vdd/total?style=for-the-badge" />
  </a>
</p>

<br>

## ℹ About

Create **virtual displays** on Windows with the **Parsec Virtual Display
Driver** (VDD), without the Parsec app.

Parsec built the VDD on the IddCx (Indirect Display Driver) API; in the Parsec
app it is a Teams and Warp feature. It runs on Windows 10 and later, at up to
4K and 240 Hz.

## 💡 Use cases

- **Game streaming** with [Parsec](https://parsec.app),
  [Sunshine](https://github.com/LizardByte/Sunshine) /
  [Moonlight](https://moonlight-stream.org) or Steam Remote Play: host at the
  exact resolution and refresh rate you stream, whatever your monitor supports.
- **Headless hosts and cloud VMs**: a real desktop with no monitor attached, so
  capture tools, launchers and benchmarks keep working.
- **AR / XR workspaces**: virtual monitors for AR glasses or headsets, as in
  [Verto_XR](https://github.com/rohitsangwan01/Verto_XR).
- **Multi-monitor work**: extend a laptop or try layouts without buying screens.
- **Hyper-V / GPU-PV guests**: the Hyper-V monitor can't be disconnected, so
  Parsec and Sunshine won't add their own virtual display. Add one with the VDD
  inside the guest.
- **Capture and recording** at the exact mode the encoder wants (e.g. 1080p at
  240 Hz, 4K at 120 Hz), with no cropping or rescaling.
- **Privacy**: the remote session works on a virtual display while the
  physical monitor stays in local use.

## 📺 ParsecDisplay App

A tray app (C#, WPF) to add and remove virtual displays, change their
resolution, refresh rate and orientation, switch the GPU they render on, take
screenshots, and more. Download it from
[Releases](https://github.com/nomi-san/parsec-vdd/releases).

<p align="center">
  <img src="https://github.com/user-attachments/assets/2c014dbb-2358-4906-90fb-f94a62087065" />
</p>

## 🚀 Using Core API

### Design notes

An app controls the driver with IO control codes. Adding a display returns an
index, used later to remove it; an adapter holds up to 16 displays. The app
must ping the driver regularly: about a second after the last ping, the driver
starts removing displays. To change a display's mode, use the Win32 display
APIs (see the ParsecDisplay source).

```mermaid
flowchart LR
  A(app)
  B(vdd)

  A <--->|ioctl| B
  A ..->|ping| B

  B --- X(display1)
  B --- Y(display2)
  B --- Z(display3)

  winapi -->|manipulate| X
```

### Using the code

- [core/parsec-vdd.h](./core/parsec-vdd.h): the core API, a single C/C++
  header you can add to any project.
- [core/vdd-demo.cc](./core/vdd-demo.cc): a small demo program.
- [docs/VDD_LIBRARY_USAGE.md](./docs/VDD_LIBRARY_USAGE.md): usage and examples.
- [docs/PARSEC_VDD_RE.md](./docs/PARSEC_VDD_RE.md): how Parsec's own host
  drives the driver, for re-implementations.

### With our own driver

Open Parsec Display, this project's own display driver, needs no pings: a display
lives as long as the program that added it. Its library also reads the displays'
pictures straight from the driver, HDR included, without desktop duplication.

- [core/parsec-idd.h](./core/parsec-idd.h): a single C/C++ header, for streaming
  hosts and any program that captures a display.
- [core/idd-demo.cc](./core/idd-demo.cc): a small demo program.
- [docs/IDD_LIBRARY_USAGE.md](./docs/IDD_LIBRARY_USAGE.md): the guide.

### Picking a driver

Install a driver before adding displays.

| Version           | Minimum OS      |   IddCx version   | Notes                         |
| :---------------- | :-------------- | :---------------: | :---------------------------- |
| [parsec-vdd-0.38] | Windows 10 1703 |        1.0        | Obsolete, may crash randomly. |
| [parsec-vdd-0.41] | Windows 10 1703 |        1.0        | Stable.                       |
| [parsec-vdd-0.45] | Windows 10 1809 | 1.9 (accepts 1.3) | Better streaming color.       |

[parsec-vdd-0.38]: https://builds.parsec.app/vdd/parsec-vdd-0.38.0.0.exe
[parsec-vdd-0.41]: https://builds.parsec.app/vdd/parsec-vdd-0.41.0.0.exe
[parsec-vdd-0.45]: https://builds.parsec.app/vdd/parsec-vdd-0.45.0.0.exe

IddCx is the version each driver was built with; 0.45 also accepts IddCx 1.3 and later.

All three also work on Windows Server 2019 and later.

Run a setup silently with `/S` (e.g. `.\parsec-vdd-0.45.0.0.exe /S`), or
extract it with 7-Zip:

```
vdd-0.45/
  |__ nefconw.exe
  |__ driver/
    |__ mm.cat
    |__ mm.dll
    |__ mm.inf
```

and install the driver with `nefconw`, as admin:

```
start /wait .\nefconw.exe --remove-device-node --hardware-id Root\Parsec\VDA --class-guid "4D36E968-E325-11CE-BFC1-08002BE10318"
start /wait .\nefconw.exe --create-device-node --class-name Display --class-guid "4D36E968-E325-11CE-BFC1-08002BE10318" --hardware-id Root\Parsec\VDA
start /wait .\nefconw.exe --install-driver --inf-path ".\driver\mm.inf"
```

## 😥 Known Limitations

### 1. HDR support

The VDD's displays have no HDR. Their EDID is built into the driver and there
is no registry switch; in theory you could patch the EDID inside `mm.dll` to
declare HDR, then reinstall it with `nefconw`.

### 2. Custom resolutions

The driver reads up to 5 extra modes from the registry when its adapter
starts:

```yaml
HKLM\SOFTWARE\Parsec\vdd:
  - key: [0 to 4]
    value: { width, height, hz }
```

More than 5 needs a patched `mm.dll`. If Parsec's own host has virtual
displays or privacy mode enabled, it rewrites slots 2 to 4 when a client
connects.

## 😑 Known Bugs

### 1. Incompatible with Parsec Privacy Mode

![Alt text](https://i.imgur.com/C74IRgC.png)

With Parsec's "Privacy Mode" on, adding virtual displays can turn your main
display off, and it is hard to turn back on. Turn the option off, then clear
the saved display layouts under:

```
HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\GraphicsDrivers\Connectivity
```

### 2. Windows 10 Connectivity registry quirk

Windows 10 saves a layout for each combination of connected displays. Removing
a display from the middle leaves a combination it hasn't seen, so the rest
fall back to default modes. The app avoids this by removing the newest display
first on sleep, exit and `remove all`
([issue #23](https://github.com/nomi-san/parsec-vdd/issues/23)).

### 3. Headless before user login

The app needs a signed-in user, so on a headless host nothing runs until
someone signs in. Turn on auto sign-in, start the app from a Task Scheduler
task at logon, or use the service-based fork
[ParsecVDA-Always-Connected](https://github.com/timminator/ParsecVDA-Always-Connected)
for a single display.

### 4. The desktop freezes for a moment

While there is a virtual display, of any driver, Windows 11 can stop drawing the
whole desktop now and then, real monitors included, for up to a second. It lets
the virtual display's refresh signal fall asleep, and the next picture waits for
it. The app keeps virtual displays awake while it runs, so leave it in the tray.
A host can do the same with a thread for each display that calls
`IDXGIOutput::WaitForVBlank` over and over.

## 🤔 Comparison with other IDDs

| Project                        | Iddcx version | Signed | Gaming | HDR | H-Cursor | Tweakable | Controller |
| :----------------------------- | :-----------: | :----: | :----: | :-: | :------: | :-------: | :--------: |
| [usbmmidd_v2]                  |      N/A      |   ✅   |   ❌   | ❌  |    ❌    |    🆗     |     ❌     |
| [IddSampleDriver]              |      1.2      |   ❌   |   🆗   | ❌  |    ❌    |    🆗     |     ❌     |
| [RustDeskIddDriver]            |      1.2      |   ❌   |   ❌   | ❌  |    ❌    |    🆗     |     ❌     |
| [Virtual-Display-Driver (HDR)] |     1.10      |   ✅   |   ✅   | ✅  |    ✅    |    ✅     |     ❌     |
| [virtual-display-rs]           |      1.5      |   ❌   |   ✅   | ❌  |    ✅    |    ✅     |     ✅     |
| [lowlat-idd]                   |      1.4      |   ❌   |   ✅   | ❌  |    ✅    |    ✅     |     ✅     |
| parsec-vdd                     |      1.9      |   ✅   |   ✅   | ❌  |    ✅    |    🆗     |     ✅     |

✅ full support, 🆗 limited support, ❌ none

[usbmmidd_v2]: https://www.amyuni.com/forum/viewtopic.php?t=3030
[IddSampleDriver]: https://github.com/roshkins/IddSampleDriver
[RustDeskIddDriver]: https://github.com/fufesou/RustDeskIddDriver
[virtual-display-rs]: https://github.com/MolotovCherry/virtual-display-rs
[Virtual-Display-Driver (HDR)]: https://github.com/itsmikethetech/Virtual-Display-Driver
[lowlat-idd]: https://github.com/nomi-san/lowlat/blob/main/docs/11-drivers.md

**Signed**: the driver files carry a valid digital signature. **H-Cursor**:
hardware cursor; without it, some remote desktop apps show two cursors.
**Tweakable**: custom display modes.
[IddCx versions](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/iddcx-versions)
lists the minimum Windows for each version. lowlat-idd is the display driver
of the [lowlat](https://github.com/nomi-san/lowlat) streaming host and isn't
released yet.

## 🔗 Projects using Parsec VDD

- [parsec-vdd-rust](https://github.com/rohitsangwan01/parsec-vdd-rust): a Rust
  port of the core API.
- [Verto_XR](https://github.com/rohitsangwan01/Verto_XR): an XR / AR-glasses
  workspace whose virtual monitors come from the VDD.
- [ParsecVDA-Always-Connected](https://github.com/timminator/ParsecVDA-Always-Connected):
  a service-based fork that keeps one virtual display alive across reboots, for
  headless hosts.

Open a PR to add yours.

## 📘 Parsec VDD Specs

Common preset modes:

| Resolution  | Common Name | Aspect Ratio | Refresh Rates (Hz) |
| ----------- | ----------- | ------------ | ------------------ |
| 3840 x 2160 | 4K UHD      | 16:9         | 24/30/60/144/240   |
| 3440 x 1440 | UltraWide   | 21.5:9       | 24/30/60/144/240   |
| 2560 x 1440 | 2K          | 16:9         | 24/30/60/144/240   |
| 2560 x 1080 | UltraWide   | 21:9         | 24/30/60/144/240   |
| 1920 x 1080 | FHD         | 16:9         | 24/30/60/144/240   |
| 1600 x 900  | HD+         | 16:9         | 60/144/240         |
| 1280 x 720  | HD          | 16:9         | 60/144/240         |

The full list and driver specs are in
[docs/PARSEC_VDD_SPECS](./docs/PARSEC_VDD_SPECS.md).

## 🍻 Credits

- Thanks to Parsec for the driver
- The app's background was from old parsecgaming.com

<table>
  <tr>
    <td><img src="https://github.com/user-attachments/assets/58e9a6f4-6630-437d-a758-b284c0ed41e7" /></td>
    <td>Trusted code signing on Windows provided by <a href="https://signpath.io">SignPath.io</a>, certificate by <a href="https://signpath.org">SignPath Foundation</a></td>
  </tr>
</table>

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate
by [SignPath Foundation](https://signpath.org).

- Committers and reviewers: [nomi-san](https://github.com/nomi-san)
- Approvers: [nomi-san](https://github.com/nomi-san)

Releases are built from this repository by its
[publish workflow](./.github/workflows/publish.yml) on GitHub's own runners, and
each is signed only once approved. Signed are `ParsecDisplay.exe`, `vdd.exe`,
the display driver's library and catalogue (`parsec_idd.dll`, `parsec-idd.cat`)
and the setup. Parsec VDD is Parsec's, signed by Microsoft: the setup downloads
it from Parsec when it is picked, and none of its files are in ours.

### Privacy policy

This program will not transfer any information to other networked systems
unless specifically requested by the user or the person installing or operating
it:

- The setup downloads Parsec VDD from Parsec (`builds.parsec.app`) only when
  Parsec VDD is picked as the display driver. Parsec's
  [privacy policy](https://parsec.app/privacy) covers that download.
- ParsecDisplay asks GitHub for its latest release only when you pick Check for
  update in its tray menu. GitHub's
  [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)
  covers that request.
