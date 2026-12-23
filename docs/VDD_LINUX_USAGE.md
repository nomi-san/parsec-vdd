# ParsecDisplay on Linux

On KDE Plasma, ParsecDisplay adds virtual displays to your desktop: monitors that
exist only in software, at the resolution and refresh rate you need. KWin, Plasma's
compositor, makes them itself, so there is no driver to install.

There are two programs, as on Windows: the app, with a window and a tray icon, and
`vdd`, the command line. No release has them yet: [build them](#building) from the
source. For `vdd` on Windows see [VDD_CLI_USAGE.md](./VDD_CLI_USAGE.md).

- [What you need](#what-you-need)
- [Building](#building)
- [The app](#the-app)
- [The command line](#the-command-line)
- [Keeping displays](#keeping-displays)
- [Streaming with Sunshine](#streaming-with-sunshine)

## What you need

- KDE Plasma 6.3 or later, in a Wayland session. ParsecDisplay works with no other
  desktop yet, and not on X11.
- To be signed in. The displays are the desktop's, so there are none at the login
  screen.

What a display can be depends on Plasma:

| Plasma         | Resolution | Refresh rate | A new mode                                    |
| :------------- | :--------- | :----------- | :-------------------------------------------- |
| 6.6.1 or later | Any        | Any          | Is set in place                               |
| 6.3 to 6.6.0   | Any        | 60 Hz only   | Removes the display and adds it back, at once |

"Any" is from 640x480 to 7680x4320, and from 24 to 480 Hz. KWin's virtual displays
have no HDR.

Up to 6.6.0, a display also stays for at least a second before it is removed, or
KDE's panel could go down with it. So a script that adds a display and sets its size
right away takes that second longer.

Up to Plasma 6.7, KWin lets a program add displays or take pictures of them only if a
`.desktop` file says it may. ParsecDisplay writes that file itself when it is needed,
in `~/.local/share/applications`, so the first display and the first screenshot can
take 2 seconds.

## Building

You need [rustup](https://rustup.rs), which fetches the right Rust, and a C compiler
to link with. On Debian or Ubuntu:

```sh
sudo apt install rustup build-essential
```

Then, in this repository:

```sh
cargo build --release -p parsec-display -p vdd
```

The programs are `ParsecDisplay` and `vdd` in `target/release`. Copy both to the same
folder, such as `~/.local/bin`: the app needs `vdd` beside it.

## The app

Start `ParsecDisplay`. Its window shows a tile for each virtual display, with the mode
it is at. **Add display** adds one, and a click on a tile opens its menu:

- **Resolution**, **Refresh rate** and **Orientation**. The list of resolutions ends
  with **Custom...**, which takes any mode, such as `1284x2778@120` for a phone.
- **Take screenshot** saves a picture of the display in the temporary folder, and opens
  it.
- **Set as primary**, **Rename...** and **Remove**.

Closing the window leaves the app in the tray. A click on its icon opens the window
again, and a right click its menu, where **Exit** ends the app. Your displays stay
either way: `vdd` has them, in the background.

The tray's menu has the options too:

| Option               | What it does                                                          |
| :------------------- | :-------------------------------------------------------------------- |
| **Run on startup**   | Starts the app in the tray at each sign-in                            |
| **Restore displays** | Brings your displays back at each sign-in. On, unless you turn it off |
| **Fallback display** | Adds a display while no monitor is connected                          |
| **Keep screen on**   | Keeps the screens from turning off, for as long as the app runs       |

For the second and the third, the app has `vdd` start at each sign-in by itself, as
[`vdd service install`](#keeping-displays) does.

Unlike on Windows, there is no mirror yet, no choice of a GPU, and no page of custom
modes, as KWin needs none added first.

## The command line

```sh
vdd command [args...]
    -a|add [NAME]    - Add a virtual display, showing NAME if given (see name)
    -r|remove        - Remove the last virtual display
            X        - Remove the virtual display at index X (number)
            all      - Remove all the virtual displays
    -l|list          - Show all the virtual displays and specs
    -n|name X NAME   - Give the virtual display at index X a name, which System
                        Settings shows
            X        - Give it back its own name
    -s|set  X WxH    - Set resolution for a virtual display
                        where X is index number, WxH is size, e.g 1920x1080
            X @R     - Set only the refresh rate R, e.g @60, @120 (hz)
            X WxH@R  - Set full display mode as above, e.g 1920x1080@144
    -v|version       - Show KWin's version, and whether vdd works with it
    -h|help          - Show this help
    service install  - Start vdd at each sign-in, to bring back the displays there
                        were at the last sign-out and to run the fallback display
            remove   - Stop it, its displays with it, and start it no more
            status   - Show whether it runs, and its latest log lines
```

`vdd` exits with 0 when it did what you asked, 1 when it could not, and 2 for a
command it doesn't know. Errors go to the error output. The other Windows commands,
such as `hdr` and `gpu`, have nothing to act on here, and say why.

### Adding a display

```sh
vdd add
```

```
Added a virtual display with index 1.
```

Displays are numbered from 1 to 16, and a new one takes the lowest free number. It
starts at 1920x1080 and 60 Hz. KWin remembers each number's scale, position and
orientation, and from Plasma 6.6.1 on its mode: a display you add again comes back as
it was.

On a laptop, KDE asks the first time what to do with the new display, as it does for any
second monitor. Esc closes that and leaves the display beside the laptop's screen.

### Setting a mode

```sh
vdd set 1 2560x1440
vdd set 1 @120
vdd set 1 1284x2778@120
```

A mode needs no preparing, even an odd one such as a phone's. System Settings lists
the common modes for a virtual display too, from Plasma 6.6.1 on. Its scale, position
and orientation are set there, as for any monitor.

### Naming a display

System Settings shows a display as "ParsecDisplay 1", or by the name you give it, of
up to 64 characters:

```sh
vdd add Living room
vdd name 1 Desk
```

Without a name, a display gets its own back:

```sh
vdd name 1
```

A rename removes the display and adds it back at once, as KWin takes a name only for
a new one.

### Listing displays

```sh
vdd list
```

```
Index: 1
  - Name: Desk
  - Device: Virtual-ParsecDisplay-1
  - Mode: 2560 x 1440 @ 120 Hz
  - Orientation: Landscape (0 degrees)
  - Primary: no
```

`Mode` says `(turned off)` for a display that is off in System Settings.

`Device` is KWin's own name for the display, and stays the same whatever the display
shows. It is the one other programs take, such as `kscreen-doctor` and
[Sunshine](#streaming-with-sunshine).

## Keeping displays

KWin removes a program's virtual displays when the program ends. So the first
`vdd add` leaves a second `vdd` running in the background, which has the displays
until you remove them. It adds them again if KWin crashes and restarts. If you end it,
its displays go with it.

They go when you sign out, too. To have them back at the next sign-in:

```sh
vdd service install
```

This has systemd start `vdd` for you at each sign-in. It takes no `sudo`: the service
is yours alone. `vdd service status` shows whether it runs and what it did last, and
`vdd service remove` undoes it.

Two settings are in `~/.config/parsec-display/settings.conf`. The app's options are in
it too, and without the app you make the file yourself. `vdd` notices a change within
seconds:

```
# Bring the displays back at sign-in. On if not set.
restore = off
# Add a display while no monitor is connected. Off if not set.
fallback = on
```

The fallback display also needs `vdd service install`, so that a `vdd` runs to add it.
It comes 5 seconds after the last monitor went, and goes as soon as one is back.

`~/.local/state/parsec-display` holds the logs, `vdd.log` and the app's `app.log`, and
the displays to bring back, `displays.conf`.

## Streaming with Sunshine

[Sunshine](https://github.com/LizardByte/Sunshine) streams a virtual display with its
KWin capture, in version 2026.516 or later. In its configuration, name the display by
its `Device`:

```
capture = kwin
output_name = Virtual-ParsecDisplay-1
```

Its KMS capture sees only real monitors.
