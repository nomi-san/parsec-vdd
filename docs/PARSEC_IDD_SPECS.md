# Open Parsec Display

Open Parsec Display is this project's own virtual display driver, and the one that
ParsecDisplay's setup offers first. Its displays need no Parsec, no service and no
program that keeps running. This page says what the driver can do and where its limits
are. In commands, files and code it is called `parsec-idd`.

- To use it from a program of yours, see [IDD_LIBRARY_USAGE.md](./IDD_LIBRARY_USAGE.md).
- For the `vdd` commands named here, see [VDD_CLI_USAGE.md](./VDD_CLI_USAGE.md).
- For Parsec's own driver, see [PARSEC_VDD_SPECS.md](./PARSEC_VDD_SPECS.md).

|                     |                                                                                                                         |
| :------------------ | :---------------------------------------------------------------------------------------------------------------------- |
| Windows             | 10 1809 (build 17763) or later, x64                                                                                     |
| HDR                 | From Windows 11 23H2                                                                                                    |
| Displays            | Up to 16, all on one GPU                                                                                                |
| Resolution          | 640 x 480 to 7680 x 4320                                                                                                |
| Refresh rate        | 24 to 480 Hz, whole numbers                                                                                             |
| Custom modes        | 16                                                                                                                      |
| Names               | Each display can have its own                                                                                           |
| Mouse pointer       | Hardware cursor: a program that captures the display gets the pointer beside the picture                                |
| Capturing a display | With desktop duplication, as any monitor, or with [direct frames](./IDD_LIBRARY_USAGE.md#direct-frames) from the driver |
| Signed by           | SignPath Foundation                                                                                                     |

There is no version for Windows on ARM, which installs only drivers that Microsoft has
signed. Windows Server 2019 and later haven't been tried.

## Installing

The setup installs the driver. In the portable copy, the app's **Install driver** button
does, and on the command line, as administrator:

```sh
vdd driver install
```

The first time, Windows asks whether to install software from "SignPath Foundation",
which signs the driver. **Untick "Always trust"** there, then choose **Install**. Left
ticked, Windows would install any driver SignPath Foundation signs without asking.

`vdd driver remove` removes the driver and its displays. The driver needs neither test
mode nor Secure Boot turned off.

## Display modes

A new display starts at **1920 x 1080 at 60 Hz**. Every display lists these resolutions,
each at 30, 60, 120, 144 and 165 Hz:

| Resolution      | Common Name |  Aspect Ratio  |
| --------------- | :---------: | :------------: |
| 3840 x 2160     |   4K UHD    |      16:9      |
| 3440 x 1440     |  UltraWide  | 21.5:9 (43:18) |
| 2560 x 1600     |     2K      |     16:10      |
| 2560 x 1440     |     2K      |      16:9      |
| 2560 x 1080     |  UltraWide  |      21:9      |
| 1920 x 1200     |     FHD     |     16:10      |
| **1920 x 1080** |   **FHD**   |    **16:9**    |
| 1600 x 900      |     HD+     |      16:9      |
| 1440 x 900      |     HD      |     16:10      |
| 1366 x 768      |     HD      |      16:9      |
| 1280 x 800      |     HD      |     16:10      |
| 1280 x 720      |     HD      |      16:9      |

**Any other mode** within the limits above works too:

```sh
vdd set 0 2340x1080@120
```

Windows reads what a display can do only when the display arrives. So a mode it doesn't
list takes it off the desktop for a moment, and it comes back in that mode.

**Custom modes** put a mode into every list, for you to pick in Windows' Settings as well.
Set them in the app under **Custom...**. Displays that you add afterwards have them.

**Very fast modes** stop at a limit of Windows. Up to Windows 11 23H2 it takes at most
1,000,000 lines a second, which is the height times the refresh rate: 7680 x 4320 goes up
to 231 Hz, 3840 x 2160 up to 462 Hz. Windows 11 24H2 takes at least twice as many.

## HDR

From Windows 11 23H2, every display can do HDR. It is off until you turn it on: in the
display's menu in the app, in Windows' Settings, or with `vdd hdr 0 on`.

- Direct3D games and players can use HDR10 and scRGB.
- **Vulkan games can't turn HDR on.** The NVIDIA and AMD drivers we tried offer Vulkan no
  HDR formats on a virtual display.
- A display says of itself that it shows up to about 1000 nits.
- The app's mirror and screenshots turn an HDR picture into a normal one.

## GPU

All displays render on one GPU: the fastest, as Windows ranks them. Choose another in the
app under **Custom...**, or with `vdd gpu`. The displays move to it at once, and the driver
keeps the choice. Choosing needs Windows 10 1903: on 1809, Windows picks the GPU.

OpenGL programs get that GPU's own OpenGL on a display, as on any monitor, also where the
display is the only one on.

## How long a display stays

| Added by                                                                | It stays until                                                                           |
| :---------------------------------------------------------------------- | :--------------------------------------------------------------------------------------- |
| The app, or `vdd add`                                                   | You remove it. It comes back when Windows starts, before anyone signs in, as you left it |
| The app's **Fallback display** option, when no monitor is connected     | A monitor is connected, or the app ends                                                  |
| A program, through the [C/C++ library](./IDD_LIBRARY_USAGE.md#displays) | The program removes it or ends, even by a crash                                          |
| A program that keeps it (`PIDD_KEEP`)                                   | Somebody removes it, or the PC restarts                                                  |

To have displays not come back, turn off **Restore displays** in the app's options.

No program has to run for a display to stay. Leave ParsecDisplay in the tray all the same:
without a program that keeps virtual displays awake, Windows 11 can freeze the whole
desktop for up to a second now and then.

## Names

A display shows other programs the name `OpenParsecVDA`, or one that you give it, of up to
13 plain characters. Use **Rename...** in its menu in the app, or
[`vdd name`](./VDD_CLI_USAGE.md#naming-a-display). To Windows a renamed display is a new
monitor: its place on the desktop is put back, but its scale starts at the default.

## The settings file

The driver reads `%ProgramData%\ParsecDisplay\idd\displays.conf`, one setting a line. A line
that starts with `#` is a comment.

```
gpu 10de:2d05
mode 3000x2000@120
monitor 3 2560x1440@120
name 3 Living room
edid 00ffffffffffff00...
```

| Line      | What it sets                                                                                                                                                                                                          |
| :-------- | :-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpu`     | The GPU: `auto`, `igpu` for the power-saving one, the first of a maker (`10de` NVIDIA, `1002` AMD, `8086` Intel), or one GPU as `maker:device`                                                                        |
| `mode`    | A custom mode                                                                                                                                                                                                         |
| `monitor` | A display that comes back when the driver starts: its index and its mode                                                                                                                                              |
| `name`    | The name of that display                                                                                                                                                                                              |
| `edid`    | An EDID of your own in hexadecimal, 128 or 256 bytes, which displays added afterwards show in place of the driver's (**Load...** in the app). They are new monitors to Windows, with HDR only where that EDID says so |

The app and `vdd` write this file and have the driver read it again. They write it whole, so
your comments go. After an edit by hand, restart the driver: disable and enable **Open Parsec
Display Adapter** in Device Manager.

## Driver implementation

|         |                                                                                                       |
| :------ | :---------------------------------------------------------------------------------------------------- |
| Type    | User mode (UMDF 2.25), in a host process of its own                                                   |
| IddCx   | Built with 1.10, runs from 1.3. The GPU choice needs 1.4, HDR 1.10                                    |
| Version | `2.0.YYDDD.HHMM`: the time of the driver's last change, as year, day of the year, hour and minute     |
| Source  | [crates/idd](../crates/idd). How to build it is in [crates/README.md](../crates/README.md#the-driver) |

To see what the driver does, run Sysinternals'
[DebugView](https://learn.microsoft.com/en-us/sysinternals/downloads/debugview) as
administrator with **Capture Global Win32** on. The driver's lines begin with `parsec-idd`.

### Adapter info

| Property     | Value                                                    |
| ------------ | -------------------------------------------------------- |
| Name         | `Open Parsec Display Adapter`                            |
| Hardware ID  | `Root\parsec-idd`                                        |
| Class GUID   | `{4d36e968-e325-11ce-bfc1-08002be10318}`                 |
| Adapter GUID | `{63001ed0-7f89-4eb2-9e35-ed7b471316ab}`                 |
| Open to      | The system account, administrators, and people signed in |

### Monitor info

| Property | Value                    |
| -------- | ------------------------ |
| ID       | `PDD0001`                |
| Name     | `OpenParsecVDA`          |
| EDID     | (see the hex code below) |

```
00 FF FF FF FF FF FF 00  40 84 01 00 00 00 44 50
01 24 01 04 B5 00 00 78  06 EE 91 A3 54 4C 99 26
0F 50 54 00 00 00 01 01  01 01 01 01 01 01 01 01
01 01 01 01 01 01 02 3A  80 18 71 38 2D 40 58 2C
45 00 00 00 00 00 00 1E  00 00 00 FC 00 4F 70 65
6E 50 61 72 73 65 63 56  44 41 00 00 00 10 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 10
00 00 00 00 00 00 00 00  00 00 00 00 00 00 01 53
02 03 15 81 42 90 01 E2  00 4A E3 05 80 00 E6 06
05 01 8A 8A 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 F8
```

Notes:

- This is display 0's, on Windows 11 23H2 or later. The 13th byte is the display's index,
  so Windows knows each display again and keeps its place and scale.
- The second half says that the display can do HDR. Older Windows gets the first half alone,
  with `A5` for `B5` and, at its end, `00 64` for `01 53`.
- The modes to pick from aren't in the EDID. The driver gives Windows its list beside it.
