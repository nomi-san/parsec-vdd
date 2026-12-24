# Parsec VDD Specs

Parsec VDD, the Parsec Virtual Display Driver, is the driver that Parsec made for
its own app, where it is a Teams and Warp feature. ParsecDisplay and `vdd` use it
without that app. This page has its versions, how to install it, its display modes,
its limits and known issues, and its details for tools.

- To use it from a program of yours, see
  [VDD_LIBRARY_USAGE.md](./VDD_LIBRARY_USAGE.md).
- For how Parsec's own host drives it, see [PARSEC_VDD_RE.md](./PARSEC_VDD_RE.md).
- For this project's own driver, see [PARSEC_IDD_SPECS.md](./PARSEC_IDD_SPECS.md).

## Versions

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

ParsecDisplay's setup picks 0.45 on Windows 10 22H2 and Windows 11, and 0.41 on older
Windows, where people have reported 0.45 failing.

## Installing

**With ParsecDisplay's setup.** Pick Parsec VDD as the display driver. The setup
downloads it from Parsec, and installs the service that keeps its displays.

**With `vdd`**, as administrator, from Parsec's own setup file:

```sh
vdd --driver parsec driver install parsec-vdd-0.45.0.0.exe
vdd service install
```

Use the `vdd` that the setup installed: a service shouldn't run from a folder that anyone
can change.

**By hand.** Run Parsec's setup, silently with `/S` (e.g.
`.\parsec-vdd-0.45.0.0.exe /S`), or extract it with 7-Zip:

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

## Keeping its displays

About a second after the last ping, the driver starts to remove its displays. In
ParsecDisplay a Windows service sends the pings, so this driver works only where the
service runs, and not in the portable copy. The service also:

- brings the displays back when Windows starts, before anyone signs in;
- takes them out before sleep and puts them back after it, as a ping missed on waking up
  would cost them;
- runs the fallback display, one added while no monitor is connected.

See [The service](./VDD_CLI_USAGE.md#the-service) for its commands.

## Preset display modes

All of the following display modes are set by driver default.

| Resolution      | Common Name |    Aspect Ratio    |  Refresh Rates (Hz)  |
| --------------- | :---------: | :----------------: | :------------------: |
| 4096 x 2160     |   DCI 4K    |  1.90:1 (256:135)  |   24/30/60/144/240   |
| 3840 x 2160     |   4K UHD    |        16:9        |   24/30/60/144/240   |
| 3840 x 1600     |  UltraWide  |       24:10        |   24/30/60/144/240   |
| 3840 x 1080     |  UltraWide  | 32:9 (2x 16:9 FHD) |   24/30/60/144/240   |
| 3440 x 1440     |             |   21.5:9 (43:18)   |   24/30/60/144/240   |
| 3240 x 2160     |             |        3:2         |          60          |
| 3200 x 1800     |     3K      |        16:9        |   24/30/60/144/240   |
| 3000 x 2000     |             |        3:2         |          60          |
| 2880 x 1800     |    2.8K     |       16:10        |          60          |
| 2880 x 1620     |    2.8K     |        16:9        |   24/30/60/144/240   |
| 2736 x 1824     |             |                    |          60          |
| 2560 x 1600     |     2K      |       16:10        |   24/30/60/144/240   |
| 2560 x 1440     |     2K      |        16:9        |   24/30/60/144/240   |
| 2560 x 1080     |  UltraWide  |        21:9        |   24/30/60/144/240   |
| 2496 x 1664     |             |                    |          60          |
| 2256 x 1504     |             |                    |          60          |
| 2048 x 1152     |             |                    |      60/144/240      |
| 1920 x 1200     |     FHD     |       16:10        |      60/144/240      |
| **1920 x 1080** |   **FHD**   |      **16:9**      | 24/30/**60**/144/240 |
| 1800 x 1200     |     FHD     |        3:2         |          60          |
| 1680 x 1050     |     HD+     |       16:10        |      60/144/240      |
| 1600 x 1200     |     HD+     |        4:3         |   24/30/60/144/240   |
| 1600 x 900      |     HD+     |        16:9        |      60/144/240      |
| 1440 x 900      |     HD      |       16:10        |      60/144/240      |
| 1366 x 768      |             |                    |      60/144/240      |
| 1280 x 800      |     HD      |       16:10        |      60/144/240      |
| 1280 x 720      |     HD      |        16:9        |      60/144/240      |

Notes:

- Default display mode is 1920 x 1080 @ 60 Hz.
- All resolutions are compatible with 60 Hz.
- Low GPU such as GTX 1650 may get bugged when streaming in DCI 4K.

### Custom modes

You can add up to 5 modes, in the app under **Custom...** or, as administrator, with
`vdd`, which puts them in place of the ones saved before:

```sh
vdd custom 2340x1080@120 2560x1600@75
```

The displays that you add afterwards have them. For one that is already there, remove
it and add it again: the driver reads them from the registry as a display is added.

```yaml
HKLM\SOFTWARE\Parsec\vdd:
  - key: [0 to 4]
    value: { width, height, hz }
```

Five is fixed in the driver. If Parsec's own host has virtual displays or privacy mode
enabled, it rewrites slots 2 to 4 when a client connects. Parsec has an
[official guide](https://support.parsec.app/hc/en-us/articles/32361359271444-VDD-Advanced-Configuration)
to these modes.

## Limits

- **No HDR.** The displays' EDID is built into the driver and says nothing of HDR, and
  there is no registry switch for it.
- **One GPU for all displays.** `vdd gpu` moves them to another at once, until the driver
  restarts. The app's **Parent GPU** setting is the one it starts with.
- **No names of your own.** Every display is called `ParsecVDA`.
- **16 displays.** ParsecDisplay adds up to 8, as each one makes the next slower to add.

[Open Parsec Display](./PARSEC_IDD_SPECS.md) has HDR, names and 16 custom modes.

## Known issues

### Parsec's Privacy Mode

![Parsec's Privacy Mode setting](https://i.imgur.com/C74IRgC.png)

With Parsec's "Privacy Mode" on, adding virtual displays can turn your main display
off. Windows remembers that, and does it again each time the same displays are there.
Turn the option off, then have the main display back in one of these ways, which
Windows remembers in its place:

- Add a display in ParsecDisplay's window. It turns on again what goes off with that.
- Press Win+P and choose **Extend**. With the main display off, the choice shows on the
  virtual one.

If neither helps, clear the saved display layouts under:

```
HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\GraphicsDrivers\Connectivity
```

### Removing a display can change the others

Windows 10 saves a layout for each combination of connected displays, and goes back to
it when the same ones are left. So where it has seen those before, at other modes, the
rest change to these as a display goes
([issue #23](https://github.com/nomi-san/parsec-vdd/issues/23)). ParsecDisplay and
`vdd remove` put the other virtual displays back to the modes they had. A program of your
own has to do that itself, or remove the newest display first.

## Driver implementation

- Type: user mode
- IddCx version: 1.0 for 0.38 and 0.41; 1.9 for 0.45, which also accepts 1.3 and later
- IO control codes:

```c
// add monitor
CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + 1, METHOD_BUFFERED, FILE_READ_ACCESS | FILE_WRITE_ACCESS)
// remove monitor
CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + 2, METHOD_BUFFERED, FILE_WRITE_ACCESS)
// update timing
CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + 3, METHOD_BUFFERED, FILE_WRITE_ACCESS)
// query version
CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + 4, METHOD_BUFFERED, FILE_READ_ACCESS | FILE_WRITE_ACCESS)
// set preferred adapter LUID
CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800 + 5, METHOD_BUFFERED, FILE_WRITE_ACCESS)
```

## Adapter info

| Property     | Value                                    |
| ------------ | ---------------------------------------- |
| Name         | `Parsec Virtual Display Adapter`         |
| Hardware ID  | `Root\Parsec\VDA`                        |
| Class GUID   | `{4d36e968-e325-11ce-bfc1-08002be10318}` |
| Adapter GUID | `{00b41627-04c4-429e-a26e-0265cf50c8fa}` |

## Monitor info

| Property | Value                    |
| -------- | ------------------------ |
| ID       | `PSCCDD0`                |
| Name     | `ParsecVDA`              |
| EDID     | (see the hex code below) |

```
00 FF FF FF FF FF FF 00  42 63 D0 CD ED 5F 84 00
11 1E 01 04 A5 35 1E 78  3B 57 E0 A5 54 4F 9D 26
12 50 54 27 CF 00 71 4F  81 80 81 40 81 C0 81 00
95 00 B3 00 01 01 86 6F  80 A0 70 38 40 40 30 20
35 00 E0 0E 11 00 00 1A  00 00 00 FD 00 30 A5 C1
C1 29 01 0A 20 20 20 20  20 20 00 00 00 FC 00 50
61 72 73 65 63 56 44 41  0A 20 20 20 00 00 00 10
00 00 00 00 00 00 00 00  00 00 00 00 00 00 01 C6
02 03 10 00 4B 90 05 04  03 02 01 11 12 13 14 1F
8A 4D 80 A0 70 38 2C 40  30 20 35 00 E0 0E 11 00
00 1A FE 5B 80 A0 70 38  35 40 30 20 35 00 E0 0E
11 00 00 1A FC 7E 80 88  70 38 12 40 18 20 35 00
E0 0E 11 00 00 1E A4 9C  80 A0 70 38 59 40 30 20
35 00 E0 0E 11 00 00 1A  02 3A 80 18 71 38 2D 40
58 2C 45 00 E0 0E 11 00  00 1E 00 00 00 00 00 00
00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 A6
```

Notes:

- Visit [edidreader.com](http://www.edidreader.com/) to view it online or use an
  advanced tool
  [AW EDID Editor](https://www.analogway.com/apac/products/software-tools/aw-edid-editor/).
- The EDID could be used to replace HDMI dongle's EDID to get better display
  timing. Use
  [EDID Writer](https://www.monitortests.com/forum/Thread-EDID-DisplayID-Writer)
  to replace.
