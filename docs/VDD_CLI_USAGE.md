# Command Line Interface

`vdd` is ParsecDisplay's command line. It adds, changes and removes virtual
displays, and installs and updates the drivers. The setup installs it with the
app and can put it on `PATH`; the portable zip has it beside the app. Both are
on the [Releases page](https://github.com/nomi-san/parsec-vdd/releases).

This page is about Windows. On Linux, `vdd` works with the virtual displays that KDE
Plasma, GNOME and Hyprland have: see [VDD_LINUX_USAGE.md](./VDD_LINUX_USAGE.md).

## Usage

Run the command below to check if `vdd` is installed.

```sh
vdd -h
```

If success, you will get the help:

```sh
vdd [--driver parsec|idd] command [args...]
    -a|add [NAME]    - Add a virtual display; on Parsec VDD, only while the service runs;
                        on parsec-idd, showing NAME if given (see name)
    -r|remove        - Remove the virtual display with the highest index
            X        - Remove the virtual display at index X (number)
            all      - Remove all the added virtual displays
    -l|list          - Show all the added virtual displays and specs, with the ID that
                        Sunshine takes for each
            X        - Show only the virtual display at index X
    -n|name X NAME   - Give the virtual display at index X a name, which its monitor
                        shows every program: up to 13 characters of plain text.
                        parsec-idd only; Windows takes it for a new monitor, so its
                        scale starts afresh
            X        - Give it back its own name
    -s|set  X WxH    - Set resolution for a virtual display
                        where X is index number, WxH is size, e.g 1920x1080
            X @R     - Set only the refresh rate R, e.g @60, @120 (hz)
                        on Powershell, you should replace '@' with 'r'
            X WxH@R  - Set full display mode as above, e.g 1920x1080@144
    hdr X on|off     - Turn HDR on or off on the virtual display at index X, as
                        Windows' Settings does, where Windows offers it: on
                        parsec-idd's displays from Windows 11 23H2
    -c|custom        - List Parsec VDD's custom modes, which displays added after have,
                        and its parent GPU
            WxH@R... - Save up to 5 custom modes, e.g 2560x1440@144 (as administrator);
                        remove a display and add it again for it to have them
            clear    - Remove the custom modes (as administrator)
            --parent GPU - Save the parent GPU, auto, nvidia, amd or intel, and move
                        the virtual displays to it now (as administrator)
    -g|gpu           - List the GPUs, marking the one rendering the virtual displays
            X        - Render the virtual displays on GPU X (number from the list)
            nvidia   - Render them on the first NVIDIA GPU, likewise amd and intel
            auto     - parsec-idd only: let the driver pick; igpu for the power-saving one
    frames           - Show who may read the pictures of parsec-idd's displays straight
                        from the driver, as streaming hosts do
            all      - Let any program of a person signed in (as administrator): it then
                        sees the lock screen and Windows' permission prompts too
            admin    - Only programs run as administrator, as at first (as administrator)
    -v|version       - Query driver version and status
    -h|help          - Show this help
    service install  - Install and start the service that keeps Parsec VDD's displays
                        (as administrator)
            remove   - Stop and remove the service (as administrator)
            status   - Show the service's state and its latest log lines
    driver install   - Install parsec-idd, our own driver, or update it (as administrator);
                        with --if-newer, only when the one installed is older or not working;
                        exits with 0, 3010 when Windows must restart, else Windows' error;
                        with --driver parsec, Parsec VDD from INSTALLER, Parsec's own
                        parsec-vdd-0.41.0.0.exe or -0.45.0.0.exe, its files checked
            remove   - Remove it and its displays (as administrator)
    --driver NAME    - The driver to use: parsec (Parsec VDD) or idd (Open Parsec
                        Display, parsec-idd, our own); without it, the preferred one
    --sunshine       - For list and add: show nothing but the ID that Sunshine takes.
                        For add and set, when Sunshine runs them: use the resolution
                        and refresh rate that its client asks for, in place of WxH@R
```

A command that `vdd` doesn't know shows the help too, and exits with a negative code.

### Adding virtual display

Use command `-a` or `add` to add a virtual display.

```sh
vdd -a
```

Output looks like:

```
Added a virtual display with index 0.
```

The index names the display in the other commands, such as `vdd remove 0`.

The exit code is 0 when the display was added, and negative when it wasn't. In the
development builds before 2.0, it was the display's index.

To stream the display with Sunshine, see [Streaming with Sunshine](#streaming-with-sunshine).

The display goes on the driver named with `--driver`, else on the one preferred
in the app's settings, else on parsec-idd, our own driver; on Parsec VDD instead
where parsec-idd is not installed and the service runs.

A Parsec VDD display lives only while something pings the driver, which is the
service's work: without the service running, `vdd add` refuses on Parsec VDD
and says so. A parsec-idd display needs nothing running.

Leave ParsecDisplay in the tray all the same: it keeps virtual displays awake.
Without it, or a host that does so, Windows 11 can freeze the whole desktop for
up to a second now and then.

A parsec-idd display comes back when Windows starts, at the mode it had, while
`restore = on` in `%ProgramData%\ParsecDisplay\settings.conf`: the default,
and what the app's **Restore displays** option sets. Turning the option off or
on applies to the displays already there. `vdd list` says which come back.

On parsec-idd, a name after `add` is the name the display shows other programs
(see [Naming a display](#naming-a-display)):

```sh
vdd add Living room
```

Windows remembers how displays were arranged, for each set of them, and arranges
them so again when that set is back. Where you once turned the display off, it comes
up off, and `vdd add` turns it on. Where you once used the virtual display alone, your
real monitor goes off instead. `vdd add` leaves it so and warns: to have it back,
press Win+P and choose **Extend**. The app turns it on again by itself.

### Over Remote Desktop or SSH

A Remote Desktop session has a screen of its own, and shows none of the PC's displays,
virtual ones among them. To see those, use a program that shows the PC's own desktop, as
Parsec does.

Windows lets no program outside of that desktop arrange its displays, nor any program
while a locked PC asks to sign in. So there:

- `vdd add` and `vdd remove` work, but Windows chooses the added display's mode and place.
- `vdd list` says `(not on this desktop)` over Remote Desktop and SSH.
- `vdd set`, `vdd name` and `vdd hdr` change nothing, and say why.

### The service

The service keeps Parsec VDD's displays alive, brings them back when Windows
starts, takes them out before sleep and puts them back after, and runs the
fallback display. The setup installs it; by hand, as administrator:

```sh
vdd service install
vdd service remove
```

Its state and its latest log lines, as any user:

```sh
vdd service status
```

### Our own driver

parsec-idd is installed and updated from the `driver` folder beside `vdd.exe`,
or from a folder you name, as administrator:

```sh
vdd driver install
vdd driver install --if-newer
vdd driver remove
```

With `--if-newer`, a driver already installed and working stays when it is as new
as the package or newer, so the adapter isn't restarted for nothing; the setup
installs it this way. The version is the time of the driver's last change.

Both exit with 0 when done, 3010 when done and Windows must restart to finish,
else the error Windows gave, such as 5 when not run as administrator.

### Parsec VDD

With `--driver parsec`, the same commands install and remove Parsec VDD, from
Parsec's own installer as Parsec serves it
([0.41](https://builds.parsec.app/vdd/parsec-vdd-0.41.0.0.exe) or
[0.45](https://builds.parsec.app/vdd/parsec-vdd-0.45.0.0.exe)):

```sh
vdd --driver parsec driver install parsec-vdd-0.45.0.0.exe
vdd --driver parsec driver install parsec-vdd-0.45.0.0.exe --if-newer
vdd --driver parsec driver remove
```

`vdd` takes the driver's three files out of the installer and installs them
itself, without Parsec's installer, its devcon or nefcon. The installer and the
files are checked against the digests `vdd` knows; any other file is refused
with 13 (the data is invalid). Parsec VDD needs Windows 10 1703 or later, and
the service to keep its displays.

### Removing virtual display

Use command `-r` or `remove` to remove the display with the highest index. That need not be
the one added last, as a new display takes the lowest index that is free.

```sh
vdd -r
```

Remove the added virtual display at index `0`.

```sh
vdd -r 0
```

The other virtual displays keep their modes.

To remove all added displays, replace the index with `all` or `*`.

```
vdd -r all
```

`remove all` iterates in **reverse driver-index order** so the Windows 10
Connectivity registry doesn't invent a new (default-mode) configuration for
the surviving subset. Per-display failures are reported as warnings and the
loop continues; the exit code is `0` on full success and `1` if any
individual removal failed.

### Listing added displays

List all added virtual displays, or the one at index `0`.

```sh
vdd -l
vdd -l 0
```

The exit code is the number of virtual displays it shows.

Example of output:

```
Index: 0
  - Driver: Open Parsec Display
  - Device: \\.\DISPLAY37
  - Number: 2
  - Name: PDD0001
  - Monitor name: Living room
  - Sunshine ID: {c20a72b6-a234-5343-b011-ef55c29eacad}
  - Mode: 1600 x 900 @ 60 Hz
  - Orientation: Landscape (0 degrees)
  - Restore: on
  - HDR: off
```

`Device` is Windows' name for the display now. Its number can be another one when the
display comes back. `Sunshine ID` stays the same, and is the name that
[Sunshine](#streaming-with-sunshine) takes. `vdd list --sunshine` shows the IDs alone.

`Monitor name` and `Restore` show for parsec-idd's displays. `Monitor name` is
the name the display shows other programs: the one given it, else
`OpenParsecVDA`, or a dumped EDID's own. `Restore` is `on` when the display
comes back when Windows starts; Parsec VDD's come back through the service.
`HDR` shows where Windows offers HDR on the display, `on` or `off` (see
[Turning HDR on or off](#turning-hdr-on-or-off)).

`Mode` says `(off)` for a display that is off, which `vdd set` turns on. So does
**Turn on** in the display's menu in the app.

### Naming a display

A parsec-idd display can be given a name of its own, which Windows' display
settings, Parsec, OBS and other programs show in place of `OpenParsecVDA`: up to
13 characters of plain text (ASCII letters, digits, spaces and symbols), not
starting or ending with a space.

```sh
vdd name 0 Living room
```

Without a name, the display shows its own again:

```sh
vdd name 0
```

The name is part of what the display tells Windows about itself, so Windows
takes a renamed display for a new monitor: it is plugged in again at its mode,
and its position, orientation and whether it is the primary display are put
back. Its scale starts afresh at Windows' default, as for any new monitor. Its
`Sunshine ID` is another one from then on.

A display that comes back when Windows starts comes back with its name.
Removing a display removes its name, so the next display added starts as
`OpenParsecVDA`. Parsec VDD's displays can't be renamed.

### Setting display mode

A resolution is the display dimension (width x height) in pixels. A display mode
extends it plus a refresh rate such as 1920 x 1080 @ 60 Hz. A display that is off is
turned on as well.

Set resolution for a virtual display at index 1.

```sh
vdd set 1 1920x1080
```

With full display mode, plus 120 Hz.

```sh
vdd set 1 1920x1080 @120
```

With only refresh rate.

```sh
vdd set 1 @144
```

On Powershell terminal, you should replace the symbol `@` with letter `r`.

```powershell
vdd set 1 1920x1080 r120
```

The command fails and exits with a negative code if the display mode is invalid, or if there
is no such display.

### Turning HDR on or off

Where Windows offers HDR on a display, turn it on or off, as Windows' Settings
does. Windows offers it on parsec-idd's displays from Windows 11 23H2.

```sh
vdd hdr 0 on
vdd hdr 0 off
```

The command fails and exits with non-zero where Windows offers no HDR on the
display, as on Parsec VDD's displays or on older Windows. `vdd list` says which
displays have HDR, and whether it is on.

### Switching the GPU

All virtual displays render on one GPU. List the GPUs, with the one rendering
the virtual displays marked:

```sh
vdd gpu
```

```
0: NVIDIA GeForce RTX 5060 (10DE:2D05) - renders the virtual displays
1: AMD Radeon(TM) Graphics (1002:13C0)
2: AMD Radeon RX 9060 XT (1002:7590)
Parent GPU, used when the driver starts: Auto
```

Move them to GPU 2, or to the first GPU of a vendor (`nvidia`, `amd` or
`intel`). Windows moves them at once, with no admin rights or driver restart.

```sh
vdd gpu 2
vdd gpu nvidia
```

parsec-idd keeps the choice. On Parsec VDD it lasts until the driver restarts,
when the parent GPU set in the app applies again. The numbers follow the system's
order, which can change once the displays move, so list again before picking by
number. With two GPUs of one vendor, pick by number. If Windows keeps the
displays on another GPU, the command fails and names it.

### Streaming with Sunshine

[Sunshine](https://github.com/LizardByte/Sunshine) streams the main display until you name
another one. Add a display, leave it there, and get the ID that Sunshine takes for it:

```sh
vdd add
vdd list --sunshine
```

Then open Sunshine's settings, **Configuration**, **Audio/Video**:

1. Put the ID in **Display Id**, with its braces. Where your version has a menu there, pick
   the display by its name: `OpenParsecVDA`, `ParsecVDA`, or the one you gave it.
2. Under **Advanced display device options**, set **Device configuration** to **Activate the
   display automatically**, or to one of the options that also make it the primary display
   or turn the others off.

For each stream, Sunshine then turns the display on if it is off, gives it the resolution,
refresh rate and HDR that Moonlight asks for, and puts all of it back at the end. For the
resolution, turn on **Optimize game settings** in Moonlight.

If you chose a GPU in Sunshine's **Adapter Name**, the display must be on that one (see
[Switching the GPU](#switching-the-gpu)).

**When the main display is streamed instead,** Sunshine doesn't know the ID, and says so in its
log at most. The ID stays the same when Windows restarts, when the display's mode changes, and
when you remove the display and add it again at the same index. It changes with the display's
name and index. It can also change when you remove the driver and install it again.

**For a mode that the display doesn't list,** such as a phone's 2340 x 1080 or a handheld's
90 Hz, Sunshine changes nothing at all. `vdd set` gives a parsec-idd display any mode, and
with `--sunshine` it takes the one that Moonlight asks for. Choose **Do not change resolution**
and **Do not change refresh rate** in Sunshine's display device options, and make this the
**Do Command** of the application you stream, with the display's index in place of `0`:

```
"C:\Program Files\ParsecDisplay\vdd.exe" set 0 --sunshine
```

Where the display can't have the refresh rate, it gets the resolution alone. The stream
starts all the same when it can't have either, as while the PC is locked. Without such a
display, it doesn't start. Parsec VDD's displays take the modes they
list and [your custom ones](./PARSEC_VDD_SPECS.md#custom-modes) alone.

**To have the display only during a stream,** add it with the Do Command, which gives it that
mode as well, and remove it with the **Undo Command**:

```
"C:\Program Files\ParsecDisplay\vdd.exe" add --sunshine
"C:\Program Files\ParsecDisplay\vdd.exe" remove 0
```

It has the same ID each time that it gets the same index, which is the lowest one free: `0`,
unless you have another display there. Leave **Device configuration** disabled, as Sunshine
does that part before it runs the command. After a restart during a stream the display is
there again, so remove it then, or turn **Restore displays** off in the app.

This doesn't work on a PC without a monitor: Sunshine looks for a display even earlier, and
gives up when there is none.

### Opening direct frames to other programs

Streaming hosts can read parsec-idd's displays straight from the driver instead of
capturing the screen (see [the library's guide](./IDD_LIBRARY_USAGE.md)). At first
only programs run as administrator may. To see who may, and to change it as
administrator:

```sh
vdd frames
vdd frames all
vdd frames admin
```

With `all`, every program of the people signed in may read them. Such a program
then sees all that is on those displays, the lock screen, Windows' permission
prompts and windows that hide from screen capture among it. Removing the driver
sets it back to `admin`.

`admin` takes effect within a second. A display that ordinary programs could read
changes its refresh rate for a moment as well, so that a program that read it before
loses sight of it for certain. Where that can't be done, as from outside the desktop's
session, the command warns and exits with 1: set another mode for that display, or
remove it.

### Logs

When something goes wrong, look here, and send these along when you report it:

- `%LOCALAPPDATA%\ParsecDisplay\app.log`: what the app did.
- `%ProgramData%\ParsecDisplay\service\service.log`: what the service did.
  `vdd service status` shows its latest lines.
- parsec-idd writes no file. [Its page](./PARSEC_IDD_SPECS.md#driver-implementation) says
  how to watch it.

### Querying version

Query the driver status and version.

```sh
vdd -v
```

Example output:

```
Parsec Virtual Display Adapter
- Status: OK
- Version: 0.45
```

Here is the list of possible status and its code:

```js
0   OK                 - Ready to use
1   INACCESSIBLE       - Inaccessible
2   UNKNOWN            - Unknown status
3   UNKNOWN_PROBLEM    - Unknown problem
4   DISABLED           - Device is disabled
5   DRIVER_ERROR       - Device encountered error
6   RESTART_REQUIRED   - Must restart PC to use (could ignore but would have issue)
7   DISABLED_SERVICE   - Service is disabled
8   NOT_INSTALLED      - Driver is not installed
```

The status code is also the exit code of this command.
