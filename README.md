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

**ParsecDisplay** adds virtual displays to Windows and Linux: monitors that exist only in
software, at the resolution and refresh rate you need. It is a tray app and a command
line, `vdd`. On Windows it works with two drivers:

- **Open Parsec Display**, this project's own driver, with HDR.
- **Parsec VDD**, the driver that Parsec made for its own app, used here without that
  app.

Each driver has a C/C++ header too, for adding displays from your own program.

On Linux, KDE Plasma, GNOME and Hyprland make the displays themselves, so there is no
driver. See [ParsecDisplay on Linux](./docs/VDD_LINUX_USAGE.md).

## 💡 Use cases

- **Game streaming** with [Parsec](https://parsec.app),
  [Sunshine](https://github.com/LizardByte/Sunshine) /
  [Moonlight](https://moonlight-stream.org) or Steam Remote Play: host at the
  exact resolution and refresh rate you stream, whatever your monitor supports.
  [How to set up Sunshine](./docs/VDD_CLI_USAGE.md#streaming-with-sunshine)
- **Headless hosts and cloud VMs**: a real desktop with no monitor attached, so
  capture tools, launchers and benchmarks keep working. The displays come back when
  Windows starts, before anyone signs in.
- **AR / XR workspaces**: virtual monitors for AR glasses or headsets, as in
  [Verto_XR](https://github.com/rohitsangwan01/Verto_XR).
- **Multi-monitor work**: extend a laptop or try layouts without buying screens.
- **Hyper-V / GPU-PV guests**: the Hyper-V monitor can't be disconnected, so
  Parsec and Sunshine won't add their own virtual display. Add one inside the guest.
- **Capture and recording** at the exact mode the encoder wants (e.g. 1080p at
  240 Hz, 4K at 120 Hz), with no cropping or rescaling.
- **Privacy**: the remote session works on a virtual display while the
  physical monitor stays in local use.

## 📺 ParsecDisplay App

<p align="center">
  <img width="800" alt="ParsecDisplay with displays of both drivers" src="./docs/images/app.png" />
</p>

- Add and remove displays, and change their resolution, refresh rate and orientation.
  With Open Parsec Display, name them and turn on their HDR as well.
- Mirror a display in a window. A double click there moves the mouse pointer onto the
  display, and Ctrl+Alt+Z brings it back.
- Take screenshots, add custom modes, and choose the GPU that renders the displays.
- Have displays come back when Windows starts, or one added whenever no monitor is
  connected.
- Add, change and remove displays from scripts, with [`vdd`](./docs/VDD_CLI_USAGE.md).

That is the app on Windows. [On Linux](./docs/VDD_LINUX_USAGE.md#the-app) it has no mirror,
HDR or choice of a GPU, and needs no custom modes added first.

### Installing

Download ParsecDisplay from [Releases](https://github.com/nomi-san/parsec-vdd/releases).
Version 2.0 is in beta, so pick the newest pre-release there. The one marked Latest,
v0.45.1, is the old app for Windows, with Parsec VDD alone.

On Linux, with KDE Plasma 6.3, GNOME 50 or Hyprland 0.53, or later, take the `.deb` for
Debian and Ubuntu, the `.pkg.tar.zst` for Arch Linux and CachyOS, the `.rpm` for openSUSE
and Fedora, or the `.tar.gz` for any other.
[How to install them](./docs/VDD_LINUX_USAGE.md#installing).

On Windows, take one of these:

- **The setup** (`...-setup.exe`), for 64-bit Windows 10 1703 or later, asks which driver
  to install. It also replaces v0.45.1.
- **The portable zip**: extract all of it, start `ParsecDisplay.exe` and choose **Install
  driver**. It works with Open Parsec Display only, as Parsec VDD needs a service that
  the setup installs.

Windows will ask whether to install the driver from "SignPath Foundation", which signs it.
Untick **Always trust** there, then choose **Install**. Left ticked, Windows would install
any driver SignPath Foundation signs without asking.

To install without the wizard, run the setup with `/VERYSILENT /DRIVER=idd`. Windows still
asks about the driver the first time. In place of `idd`, `parsec` picks Parsec VDD and `none`
no driver.

## 📘 The two drivers

|                                       | Open Parsec Display                 | Parsec VDD                                              |
| :------------------------------------ | :---------------------------------- | :------------------------------------------------------ |
| Made by                               | This project                        | Parsec                                                  |
| Windows                               | 10 1809 or later                    | 10 1703 or later                                        |
| HDR                                   | From Windows 11 23H2                | No                                                      |
| Modes                                 | Any, up to 7680 x 4320 and 480 Hz   | Presets up to 4096 x 2160 and 240 Hz, and 5 of your own |
| Displays in the app                   | Up to 16                            | Up to 8                                                 |
| A name for each display               | Yes                                 | No                                                      |
| Displays stay with no program running | Yes                                 | No, the ParsecDisplay service keeps them                |
| Works in the portable copy            | Yes                                 | No                                                      |
| Signed by                             | SignPath Foundation                 | Microsoft                                               |
| More                                  | [Specs](./docs/PARSEC_IDD_SPECS.md) | [Specs](./docs/PARSEC_VDD_SPECS.md)                     |

Choose Open Parsec Display unless your Windows is older than 10 1809. You can also have both:
the app shows the displays of both, and adds new ones on the driver you prefer.

## 🚀 Using a driver from your program

|                     | Header                                   | Demo                              | Guide                                               |
| :------------------ | :--------------------------------------- | :-------------------------------- | :-------------------------------------------------- |
| Open Parsec Display | [core/parsec-idd.h](./core/parsec-idd.h) | [idd-demo.cc](./core/idd-demo.cc) | [IDD_LIBRARY_USAGE.md](./docs/IDD_LIBRARY_USAGE.md) |
| Parsec VDD          | [core/parsec-vdd.h](./core/parsec-vdd.h) | [vdd-demo.cc](./core/vdd-demo.cc) | [VDD_LIBRARY_USAGE.md](./docs/VDD_LIBRARY_USAGE.md) |

Each header is a single file to copy into any C or C++ project.

- **`parsec-idd.h`** is made for streaming hosts. Add a display for each client, at its mode
  and with HDR, and read the pictures straight from the driver, without desktop duplication.
  A display goes when your program ends.
- **`parsec-vdd.h`** adds and removes displays, and pings the driver, which removes them about
  a second after the last ping.

[PARSEC_VDD_RE.md](./docs/PARSEC_VDD_RE.md) describes how Parsec's own host drives Parsec VDD,
for re-implementations. To work on ParsecDisplay or its driver, start at
[crates/README.md](./crates/README.md).

## 😥 Known Limitations

- **Vulkan games get no HDR** on Open Parsec Display's displays, as the GPU drivers offer
  them no HDR formats there. Direct3D games do.
- **The desktop can freeze for up to a second** now and then while there is a virtual display,
  of any driver: seen on Windows 11, real monitors included. Windows lets the virtual display's
  refresh signal fall asleep, and the next picture waits for it. ParsecDisplay keeps the
  displays awake while it runs, so leave it in the tray. A program of your own can
  [do the same](./docs/IDD_LIBRARY_USAGE.md#displays).
- **Parsec's Privacy Mode** can turn your main display off when you add a virtual one. See
  [how to undo it](./docs/PARSEC_VDD_SPECS.md#parsecs-privacy-mode).
- **A Remote Desktop session shows no virtual display**, as it has a screen of its own. See
  [what works from there](./docs/VDD_CLI_USAGE.md#over-remote-desktop-or-ssh).
- **Windows on ARM** has no version of either driver.

## 🤔 Comparison with other IDDs

| Project                        | IddCx | Signed | Gaming | HDR | H-Cursor | Tweakable | Controller |
| :----------------------------- | :---: | :----: | :----: | :-: | :------: | :-------: | :--------: |
| [usbmmidd_v2]                  |       |   ✅   |       |     |          |    🆗     |            |
| [IddSampleDriver]              |  1.2  |        |   🆗  |     |          |    🆗     |            |
| [RustDeskIddDriver]            |  1.2  |        |        |     |          |    🆗    |            |
| [Virtual-Display-Driver]       |  1.10 |   ✅   |   ✅  | ✅  |    ✅   |    ✅    |            |
| [virtual-display-rs]           |  1.5  |        |   ✅  |      |    ✅   |    ✅    |     ✅     |
| Parsec VDD                     |  1.9  |   ✅   |   ✅  |      |    ✅   |    🆗   |     ✅     |
| Open Parsec Display            |  1.10 |   ✅   |   ✅  | ✅  |    ✅   |    ✅    |     ✅     |

✅ full support, 🆗 limited support

[usbmmidd_v2]: https://www.amyuni.com/forum/viewtopic.php?t=3030
[IddSampleDriver]: https://github.com/roshkins/IddSampleDriver
[RustDeskIddDriver]: https://github.com/fufesou/RustDeskIddDriver
[virtual-display-rs]: https://github.com/MolotovCherry/virtual-display-rs
[Virtual-Display-Driver]: https://github.com/itsmikethetech/Virtual-Display-Driver

**Signed**: the driver files carry a valid digital signature.<br/>
**H-Cursor**: hardware cursor; without it, some remote desktop apps show two cursors.<br/>
**Tweakable**: custom display modes.<br/>
**Controller**: an app to manage its displays.

## 🍻 Credits

- Thanks to Parsec for Parsec VDD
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
it from Parsec when it is picked, and none of its files are in ours. The Linux
packages are not signed. The release's notes have the SHA-256 of every file, to
check a download against.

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
