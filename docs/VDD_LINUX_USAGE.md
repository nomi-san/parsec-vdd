# ParsecDisplay on Linux

On KDE Plasma, GNOME and Hyprland, ParsecDisplay adds virtual displays to your desktop:
monitors that exist only in software, at the resolution and refresh rate you need. The
desktop makes them itself, so there is no driver to install.

There are two programs, as on Windows: the app, with a window and a tray icon, and
`vdd`, the command line. For `vdd` on Windows see
[VDD_CLI_USAGE.md](./VDD_CLI_USAGE.md).

- [What you need](#what-you-need)
- [Installing](#installing)
- [On KDE Plasma](#on-kde-plasma)
- [On GNOME](#on-gnome)
- [On Hyprland](#on-hyprland)
- [Building](#building)
- [The app](#the-app)
- [The command line](#the-command-line)
- [Keeping displays](#keeping-displays)
- [Streaming with Sunshine](#streaming-with-sunshine)

## What you need

- KDE Plasma 6.3, GNOME 50 or Hyprland 0.53, or later, in a Wayland session.
  ParsecDisplay works with no other desktop yet, and not on X11.
- To be signed in. The displays are the desktop's, so there are none at the login
  screen.

A display can have any resolution from 640x480 to 7680x4320. The rest depends on the
desktop:

| Desktop                | Refresh rate                                         | A new mode                                                                                 |
| :--------------------- | :--------------------------------------------------- | :----------------------------------------------------------------------------------------- |
| Plasma 6.6.1 or later  | 24 to 480 Hz                                         | Is set in place                                                                            |
| Plasma 6.3 to 6.6.0    | 60 Hz only                                           | Removes the display and adds it back, at once                                              |
| GNOME 50 or later      | 24 to 480 Hz                                         | Is set in place if the app's menu lists it. Any other removes the display and adds it back |
| Hyprland 0.53 or later | 24 to 480 Hz, [except on Ubuntu 26.04](#on-hyprland) | Is set in place                                                                            |

Virtual displays have no HDR on any of them.

## Installing

Download the file for your system from
[Releases](https://github.com/nomi-san/parsec-vdd/releases), for a 64-bit Intel or AMD
processor. Version 2.0 is in beta, so pick the newest pre-release there.

| Your system           | The file's name ends in | How to install it                                                       |
| :-------------------- | :---------------------- | :---------------------------------------------------------------------- |
| Debian or Ubuntu      | `amd64.deb`             | `sudo apt install ./ParsecDisplay-*-amd64.deb`                          |
| Arch Linux or CachyOS | `x86_64.pkg.tar.zst`    | `sudo pacman -U ParsecDisplay-*-x86_64.pkg.tar.zst`                     |
| openSUSE              | `x86_64.rpm`            | `sudo zypper install --allow-unsigned-rpm ./ParsecDisplay-*-x86_64.rpm` |
| Fedora                | `x86_64.rpm`            | `sudo dnf install ./ParsecDisplay-*-x86_64.rpm`                         |
| Any other             | `linux-x86_64.tar.gz`   | Extract it, and start `ParsecDisplay` in the folder made                |

The packages are not signed. To check a download, compare what `sha256sum` says of it with
the list in the release's notes.

The packages put ParsecDisplay in your app menu. The `.tar.gz` installs nothing, so leave
its folder where it is: `vdd` starts from there at sign-in. On GNOME and Hyprland the app
then adds itself to the menu, as GNOME and most bars show a program's name and icon only
from there.

Nothing updates ParsecDisplay by itself. **Check for update** in the tray's menu tells you
of a newer release and offers to open its page. While yours is a beta, that includes newer
betas. To update, install the newer file in the same way, then sign out and in again. Until
then, the old `vdd` runs on in the background.

To move from the `.tar.gz` to a package, exit the app, install the package and start
ParsecDisplay from the app menu. It takes over from the copy in the folder, which you can
then delete.

To remove ParsecDisplay, turn off **Run on startup** in the tray's menu and pick **Exit**.
Then have `vdd` stop, your displays with it, and remove the package:

```sh
vdd service remove
sudo apt remove parsec-display      # on Debian or Ubuntu
sudo pacman -R parsec-display       # on Arch Linux or CachyOS
sudo zypper remove parsec-display   # on openSUSE
sudo dnf remove parsec-display      # on Fedora
```

With the `.tar.gz`, that is `./vdd service remove` in its folder, and then delete the
folder. GNOME drops the app from its menu by the next sign-in.

## On KDE Plasma

Up to Plasma 6.6.0, a display also stays for at least a second before it is removed, or
KDE's panel could go down with it. So a script that adds a display and sets its size
right away takes that second longer.

Up to Plasma 6.7, KWin lets a program add displays or take pictures of them only if a
`.desktop` file says it may. ParsecDisplay writes that file itself when it is needed,
in `~/.local/share/applications`, so the first display and the first screenshot can
take 2 seconds.

## On GNOME

GNOME treats a virtual display as sharing your screen:

- **The orange sharing sign** is in the top bar for as long as there is a display. A
  click on it removes your displays.
- **Locking the screen takes the displays away.** They come back as they were when you
  unlock it, and none can be added before that. GNOME also locks by itself when you are
  away for a while: **Keep screen on** in the app's tray menu prevents that.
- **All displays have the same name**, so you can't rename them. GNOME's settings show
  "Virtual display" for each, from the first sign-in after you installed a package. Until
  then, and with the `.tar.gz`, it can be "MetaVendor".

- **Don't turn a virtual display off** in GNOME's settings, or with Super+P. GNOME crashes
  then, and your session ends, whichever program the display is from. Remove it in
  ParsecDisplay instead.
- **In a virtual machine, GNOME can crash as soon as a display is added:** with VMware's
  graphics, which VirtualBox has too, and with QXL. ParsecDisplay adds none there, and says
  why.

Whenever a display comes or goes, GNOME also arranges all your monitors anew. `vdd` then
puts them back at once: resolution, refresh rate, scale, orientation, position and HDR.

On Ubuntu, GNOME can crash and end your session when monitors come and go in quick
succession. That is [a bug GNOME knows of](https://gitlab.gnome.org/GNOME/mutter/-/issues/5144),
in how it handles the windows of Ubuntu's desktop icons. To stay clear of it, `vdd` adds or
removes several displays in one step, and waits a second before it changes their number
again. If you don't need the icons, you can also turn them off:

```sh
gnome-extensions disable ding@rastersoft.com
```

## On Hyprland

Hyprland keeps a few things simpler. Its displays are called `ParsecDisplay-1`,
`ParsecDisplay-2` and so on, and you can't rename them. There is no primary monitor, and
no page of display settings for the app to open.

- **The scale is ParsecDisplay's to set**, as Hyprland has no settings for it. A new
  display starts at 100%. The app's menu and [`vdd scale`](#setting-the-scale) change it.
- **A new display is right of your monitors.** To have it elsewhere, give it a rule in
  your configuration. A scale in it counts too, until you set another in ParsecDisplay:

  ```
  # hyprland.conf
  monitor = ParsecDisplay-1, preferred, auto-left, 1.25
  ```

  ```lua
  -- hyprland.lua
  hl.monitor({ output = "ParsecDisplay-1", mode = "preferred", position = "auto-left", scale = 1.25 })
  ```

- **At sign-in, Hyprland starts only what its configuration names.** So the app has no
  **Run on startup** there, and before 0.57 `vdd` can't bring your displays back by itself
  either. Add a line for each that you want. With the `.tar.gz`, write the full paths:

  ```
  # hyprland.conf
  exec-once = vdd service run --restore
  exec-once = ParsecDisplay -silent
  ```

  ```lua
  -- hyprland.lua
  hl.on("hyprland.start", function()
    hl.exec_cmd("vdd service run --restore")
    hl.exec_cmd("ParsecDisplay -silent")
  end)
  ```

  Where `uwsm` starts Hyprland, `vdd` needs no line.

- **On Ubuntu 26.04, displays don't keep to their refresh rate.** They draw as fast as the
  graphics card manages, whatever you set. That is a fault in aquamarine, a library of
  Hyprland's, before its version 0.11.
- **The tray icon needs a bar that has a tray**, such as Waybar.
- **The app's window floats above tiled windows**, as Hyprland does with every window of a
  fixed size.

If you have Hyprland ask before programs see your screen
(`ecosystem:enforce_permissions`), it also asks when you take a screenshot of a display.

## Building

To build ParsecDisplay yourself, you need [rustup](https://rustup.rs), which fetches the
right Rust, and a C compiler to link with. On Debian or Ubuntu:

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
- **Scale**, on Hyprland. The other desktops have it in their own settings.
- **Take screenshot** saves a picture of the display in the temporary folder, and opens
  it.
- **Set as primary** (not on Hyprland), **Rename...** (on KDE Plasma) and **Remove**.

Closing the window leaves the app in the tray. A click on its icon opens the window
again, and a right click its menu, where **Exit** ends the app. Your displays stay
either way: `vdd` has them, in the background.

GNOME has a tray only with an extension, which Ubuntu comes with. There a click on the
icon opens the menu, and a double click the window. Hyprland has one only with a bar that
brings it. Without a tray, as with GNOME on Fedora, closing the window ends the app, and
your displays stay all the same.

The tray's menu has the options too:

| Option               | What it does                                                          |
| :------------------- | :-------------------------------------------------------------------- |
| **Run on startup**   | Starts the app in the tray at each sign-in                            |
| **Restore displays** | Brings your displays back at each sign-in. On, unless you turn it off |
| **Fallback display** | Adds a display while no monitor is connected                          |
| **Keep screen on**   | Keeps the screens from turning off, for as long as the app runs       |

For the second and the third, the app has `vdd` start at each sign-in by itself, as
[`vdd service install`](#keeping-displays) does. Without a tray, set those two
[in their file](#keeping-displays). On Hyprland there is no **Run on startup**, and before
0.57 the two need [a line in its configuration](#on-hyprland).

Unlike on Windows, there is no mirror yet, no choice of a GPU, and no page of custom
modes, as the desktop needs none added first.

## The command line

```sh
vdd command [args...]
    -a|add [NAME]    - Add a virtual display, showing NAME if given (see name)
    -r|remove        - Remove the last virtual display
            X        - Remove the virtual display at index X (number)
            all      - Remove all the virtual displays
    -l|list          - Show all the virtual displays and specs
            X        - Show only the virtual display at index X
    -n|name X NAME   - Give the virtual display at index X a name, which System
                        Settings shows; on KDE Plasma alone
            X        - Give it back its own name
    -s|set  X WxH    - Set resolution for a virtual display
                        where X is index number, WxH is size, e.g 1920x1080
            X @R     - Set only the refresh rate R, e.g @60, @120 (hz)
            X WxH@R  - Set full display mode as above, e.g 1920x1080@144
    scale   X S      - Set the scale of the virtual display at index X, e.g 1.5 or
                        150%; on Hyprland alone, others have it in their settings
    -v|version       - Show the desktop's version, and whether vdd works with it
    -h|help          - Show this help
    service install  - Start vdd at each sign-in, to bring back the displays there
                        were at the last sign-out and to run the fallback display
            remove   - Stop it, its displays with it, and start it no more
            status   - Show whether it runs, and its latest log lines
    --sunshine       - For list and add: show nothing but the name that Sunshine takes.
                        For add and set, when Sunshine runs them: use the resolution
                        and refresh rate that its client asks for, in place of WxH@R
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
starts at 1920x1080 and 60 Hz. A display you add again comes back as it was, with its
scale, position, orientation and mode. Only its mode is forgotten up to Plasma 6.6.0.

On a laptop, KDE asks the first time what to do with the new display, as it does for any
second monitor. Esc closes that and leaves the display beside the laptop's screen.

### Setting a mode

```sh
vdd set 1 2560x1440
vdd set 1 @120
vdd set 1 1284x2778@120
```

A mode needs no preparing, even an odd one such as a phone's. The desktop's own settings
list the common modes for a virtual display too, except up to Plasma 6.6.0. Its scale,
position and orientation are set there, as for any monitor.
[On Hyprland](#on-hyprland), which has no such settings, ParsecDisplay sets them.

### Setting the scale

This is for Hyprland. The scale is a number such as `1.5` or in percent, from 50% to 400%:

```sh
vdd scale 1 150%
```

```
Display index 1 is at a scale of 150%.
```

Hyprland takes only a scale that divides the resolution into whole pixels, so `vdd` sets
the nearest one that does, and says so. At 2560x1440, 150% becomes 160%. If you change the
resolution later, the display again gets the nearest to what you asked for.

### Naming a display

This is for KDE Plasma. GNOME has one name for all virtual displays, and on Hyprland they
are always `ParsecDisplay-1` and so on. System Settings shows a display as
"ParsecDisplay 1", or by the name you give it, of up to 64 characters:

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
vdd list 1
```

```
Index: 1
  - Name: Desk
  - Device: Virtual-ParsecDisplay-1
  - Mode: 2560 x 1440 @ 120 Hz
  - Orientation: Landscape (0 degrees)
  - Primary: no
```

`Mode` says `(turned off)` for a display that is off in the desktop's settings.

`Device` is the desktop's own name for the display. It is the one other programs take,
such as `kscreen-doctor` and [Sunshine](#streaming-with-sunshine). `vdd list --sunshine`
shows it alone. On KDE Plasma it
stays the same whatever the display shows, and on Hyprland it is `ParsecDisplay-1`. On
GNOME it is `Meta-0`, `Meta-1` and so on, and can be another one once the display is added
again.

On Hyprland the list has the `Scale` of each display too.

## Keeping displays

The desktop removes a program's virtual displays when the program ends. So the first
`vdd add` leaves a second `vdd` running in the background, which has the displays
until you remove them. It adds them again if KWin crashes and restarts. If you end it,
its displays go with it.

Hyprland is different: there the displays stay until something removes them, but they lose
their mode and their scale at the next change of your configuration if no `vdd` runs. The
next command starts one, which takes them over and sets them right again.

Displays go when you sign out, too. To have them back at the next sign-in:

```sh
vdd service install
```

This has systemd start `vdd` for you at each sign-in. It takes no `sudo`: the service
is yours alone. `vdd service status` shows whether it runs and what it did last, and
`vdd service remove` undoes it. Before Hyprland 0.57, systemd isn't told of a sign-in, so
`install` prints a line to add to [Hyprland's configuration](#on-hyprland).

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
the displays to bring back, `displays.conf`. On GNOME, `layouts.conf` there says how your
monitors were arranged, and on Hyprland `outputs.conf` how each display was set.

## Streaming with Sunshine

[Sunshine](https://github.com/LizardByte/Sunshine), in version 2026.516 or later, finds a
virtual display by its name. Add a display, leave it there, and get that name:

```sh
vdd add
vdd list --sunshine
```

Then name it in Sunshine's configuration, with the capture for your desktop. On KDE Plasma:

```
capture = kwin
output_name = Virtual-ParsecDisplay-1
```

On Hyprland:

```
capture = wlr
output_name = ParsecDisplay-1
```

On GNOME, use its portal capture. We have not tested this yet:

```
capture = portal
```

GNOME should then ask which screen to share: pick the virtual display. While the screen
is locked there is no display to stream.

Sunshine's KMS capture sees only real monitors.

**For the resolution that Moonlight asks for,** make this the **Do Command** of the
application you stream, with the display's index in place of `1`:

```
vdd set 1 --sunshine
```

Before Plasma 6.6.1, whose virtual displays have 60 Hz alone, it sets the resolution and
leaves the refresh rate. The stream starts all the same when the display can't have either,
but not when there is no such display.

**To have the display only during a stream,** add it with the Do Command, which gives it
that mode as well, and remove it with the **Undo Command**:

```
vdd add --sunshine
vdd remove 1
```

It gets the lowest index that is free, `1` unless you have another display there, and with it
the same name each time. On GNOME the name can change, so leave a display added there.

If Sunshine doesn't find `vdd`, as in a copy from the `.tar.gz`, write its whole path.
