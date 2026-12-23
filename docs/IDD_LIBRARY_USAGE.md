# Open Parsec Display: the C/C++ library

[`core/parsec-idd.h`](../core/parsec-idd.h) is a single header that gives a C or
C++ program the virtual displays of Open Parsec Display, this project's own
driver:

- **Displays**: add one at the size, refresh rate and name a client wants,
  change its mode, turn its HDR on, remove it.
- **Direct frames**: read a display's pictures straight from the driver, as
  textures on your GPU, HDR as it is, with no copy in between and no desktop
  duplication.

It is made for remote desktop and game streaming hosts, a fork of Sunshine among
them, and for any program that captures a display. You can use either half
without the other. [`core/idd-demo.cc`](../core/idd-demo.cc) is a small program
that uses both.

What the driver itself can do, its modes, HDR and limits, is in
[PARSEC_IDD_SPECS.md](./PARSEC_IDD_SPECS.md). For Parsec's own driver see
[VDD_LIBRARY_USAGE.md](./VDD_LIBRARY_USAGE.md).

- [Getting started](#getting-started)
- [Displays](#displays)
- [Direct frames](#direct-frames)
- [Coming from desktop duplication](#coming-from-desktop-duplication)
- [Without a Direct3D 11 device](#without-a-direct3d-11-device)
- [Reference](#reference)

---

## Getting started

### What you need

|                   |                                                                   |
| :---------------- | :---------------------------------------------------------------- |
| Windows           | 10 1809 or later, x64. HDR on the displays: Windows 11 23H2.      |
| Driver            | Open Parsec Display, 2.0.0-beta.1 or later.                       |
| Compiler          | MSVC, Clang or MinGW; C99 or C++11.                               |
| For direct frames | A Direct3D 11 or 12 device on the display's GPU, and the [rights](#who-may-read). |

### Add the header

Copy `core/parsec-idd.h` into your project. In **one** source file:

```c
#define PARSEC_IDD_IMPLEMENTATION
#include "parsec-idd.h"
```

and the `#include` alone wherever else you use it. Link with `cfgmgr32` and
`user32`; MSVC does that by itself.

### Get the driver onto the PC

People who have ParsecDisplay have the driver. To ship it with your program
instead, take `vdd.exe` and the `driver` folder from the portable zip in
[Releases](https://github.com/nomi-san/parsec-vdd/releases), keep them side by
side, and run as administrator:

```sh
vdd driver install --if-newer
```

It exits with 0 when the driver is ready, with 3010 when Windows must restart
first, else with the error Windows gave. The first time, Windows asks the person
at the PC whether to trust the driver's publisher, SignPath Foundation.

One driver serves every program on the PC. So `vdd driver remove` takes the
displays away from the others too: leave it to the person.

---

## Displays

```c
pidd_driver *driver;
pidd_result result = pidd_open(&driver);
if (result == PIDD_NOT_INSTALLED) {
    /* Offer to install it. */
}

pidd_plan plan = {0};
plan.width = 2340;
plan.height = 1080;
plan.hz = 120;
plan.name = "Phone";

pidd_display display;
result = pidd_add(driver, &plan, &display);
if (result == PIDD_OK) {
    /* It is on the desktop at that mode. display.device is \\.\DISPLAYn,
       display.gpu the GPU to capture it on. */
}

/* ... */

pidd_close(driver); /* The display goes with it. */
```

`pidd_add` returns once Windows shows the display at its mode, which usually
takes less than a second and is given three. Where Windows refuses, nothing is
left behind.

**How long a display lives.** It belongs to the `pidd_driver` it was added
through: it goes when you remove it, when you close the driver, and when your
program ends, even by a crash. With `PIDD_KEEP` in `plan.flags` it stays instead,
until someone removes it or the PC restarts.

**One monitor for each client.** Windows remembers a monitor's scale and place,
and knows it by its name and index. For a client to find its settings again,
give it the same `name` and `index` each time, with `PIDD_AT_INDEX` in
`plan.flags`.

**Changing the mode.** `pidd_set_mode` puts a display at any mode within
640 x 480 to 7680 x 4320 and 24 to 480 Hz. One the display lists is set in place.
Any other takes it off the desktop for a moment, as its monitor has to tell
Windows of the new mode.

**Displays of others.** `pidd_list` shows every display the driver has. The kept
ones, yours or not, any program may change and remove. One that ParsecDisplay or
`vdd` brings back when Windows starts still comes back then, as they left it.

**HDR.** `pidd_display.hdr` says whether it is on, off, or not offered, and
`pidd_set_hdr` switches it. Direct3D programs get HDR on these displays. Vulkan
programs don't, as the GPU makers' drivers don't offer it on virtual displays.

**Awake.** Windows lets a virtual display's refresh signal fall asleep while no
program waits for it. The next picture then waits as well, and the whole desktop
with it, for up to a second. So the header waits for the refresh of each display
you add, until it goes, and of each whose frames you read: a small thread for each,
which takes next to no processor time. A display you neither added nor read frames
of, as when you only duplicate it, is yours to keep awake, with
`IDXGIOutput::WaitForVBlank` on a thread; ParsecDisplay does so for every virtual
display while it runs.

**Where to call from.** The person's own session: a service in session 0 can't
change the desktop. While the lock screen or an elevation prompt is up, call from
a thread on that desktop (`OpenInputDesktop`, `SetThreadDesktop`), as you would
to duplicate it.

**Updates.** Windows can't update a driver that a program has open. So the header
closes it when Windows asks: your displays go, and every call from then on returns
`PIDD_GONE`. Close the driver, open it again in a moment, and add your displays
anew.

---

## Direct frames

The driver is handed every picture Windows draws for its displays. With direct
frames it shares those pictures: your program opens the very buffers Windows drew
in, on your own device.

|                                 | Desktop duplication                             | Direct frames                                    |
| :------------------------------ | :---------------------------------------------- | :----------------------------------------------- |
| Which displays                  | Any                                             | Open Parsec Display's                            |
| Who may                         | The person's programs; for the lock screen and elevation prompts, the system account alone | The system account and administrators' programs; others once an administrator [allows it](#who-may-read) |
| Programs at a time              | Four                                            | Any number                                       |
| Mode changes, fullscreen games, elevation prompts | Access is lost: duplicate again | It goes on                                       |
| While it waits                  | Holds the Direct3D device, so your other threads wait too | Holds nothing                          |
| A slow reader                   | Holds up Windows' next picture                  | Is left behind, and [can tell](#the-one-rule)    |
| Windows hidden from capture     | Left out                                        | Shown                                            |
| Which parts changed             | Told                                            | Not told                                         |

### Reading

```c
/* On the display's GPU: no other can open its pictures. */
ID3D11Device *device = device_on(display.gpu);

pidd_frames *frames;
pidd_result result = pidd_frames_open(driver, display.index, device, &frames);
if (result != PIDD_OK) {
    /* Use desktop duplication: this program may not read them, or the driver
       is older than direct frames. */
}

while (running) {
    result = pidd_frames_wait(frames, PIDD_PICTURE, 100);
    if (result == PIDD_NOTHING) {
        continue; /* A still desktop: the last picture holds. */
    }
    if (result == PIDD_DARK) {
        continue; /* Not drawn now. For more than a second: see below. */
    }
    if (result != PIDD_OK) {
        break; /* PIDD_GONE: the display was removed, or the driver updated. */
    }

    pidd_picture picture;
    result = pidd_frames_take(frames, &picture);
    if (result == PIDD_NOTHING || result == PIDD_PROTECTED) {
        continue; /* The same as before, or one that isn't to be copied. */
    }
    if (result != PIDD_OK) {
        break;
    }

    /* Its size and format can differ from the last one's: make `mine` to fit. */
    result = pidd_frames_copy(frames, &picture, mine);
    if (result == PIDD_OK) {
        encode(mine);
    } else if (result != PIDD_LATE) {
        break; /* PIDD_LATE: it was drawn over meanwhile. Take the next. */
    }
}

pidd_frames_close(frames);
```

`pidd_frames_wait` tells of each picture once, so take it then. To follow the
pointer as well, wait for `PIDD_PICTURE | PIDD_POINTER`.

For a display you didn't add yourself, `pidd_find(driver, L"\\\\.\\DISPLAY5",
&display)` gives its index and GPU. The driver may be closed once the frames are
open, unless it holds displays of yours.

### The one rule

**The driver waits for nobody.** Windows draws in three buffers in turn, so it
draws over a picture two pictures later: 16 ms at 120 Hz, 8 ms at 240 Hz. If your
GPU work on it runs later than that, it reads a picture half drawn over, and
nothing fails.

So ask whether the picture was still whole, and ask **once the GPU is done with
it**. Asked when the work is only queued, the answer is worth nothing: a busy GPU
may run it much later.

- `pidd_frames_copy` copies, waits for the GPU and asks. `PIDD_OK` means your copy
  is a whole picture.
- With a shader of your own, draw from `picture.texture`, then call
  `pidd_frames_done`: it waits for the GPU and asks.
- `pidd_frames_whole` only asks, for a program that knows by itself when its GPU
  work is done.

On `PIDD_LATE`, drop what you made of it and take the latest. A host that reads at
once is hardly ever late, as the copy takes a fraction of a millisecond.

### What you will meet

| You see                                          | What happened                             | What to do                                  |
| :----------------------------------------------- | :---------------------------------------- | :------------------------------------------ |
| Another `format`, `color_space` or size          | HDR was switched, or the mode changed     | Make your textures anew                     |
| `PIDD_NOTHING`, again and again                  | The desktop is still                      | Keep the last picture                       |
| `PIDD_DARK`                                      | Windows isn't drawing the display: its mode is changing, or it is turned off or asleep | Wait. After a second or two, take the display for turned off: the last picture is old |
| `PIDD_LATE`                                      | The picture was drawn over                | Take the latest                             |
| `PIDD_GONE`                                      | The display was removed, the driver updated or restarted, or who may read was changed | Close; look for the display and open again |
| `PIDD_OTHER_GPU`                                 | Windows draws the display on another GPU now | Get `gpu` from `pidd_list`, make a device there, open again |
| `PIDD_PROTECTED`                                 | Windows protects the picture from being copied | Keep the last one; if it lasts, duplicate the display |
| `PIDD_DENIED`, `PIDD_OTHER_VERSION`, `PIDD_NOT_SHARED` | Direct frames can't be had here     | Duplicate the display                       |
| `PIDD_FAILED` with `DXGI_ERROR_DEVICE_REMOVED`   | Your device was lost                      | Make another, open again                    |

A program that asks while the desktop is still gets the picture that is there at
once.

### HDR

Each picture says how it was drawn:

| `format`                       | `color_space`     | What it holds                                                    |
| :----------------------------- | :---------------- | :--------------------------------------------------------------- |
| `B8G8R8A8_UNORM`               | `G22_NONE_P709`   | sRGB: HDR is off                                                 |
| `R16G16B16A16_FLOAT`           | `G10_NONE_P709`   | scRGB, linear: 1.0 is 80 nits, colours outside sRGB are negative |
| `R10G10B10A2_UNORM`            | `G2084_NONE_P2020` | HDR10 as it is                                                  |

- With HDR on, Windows 11 24H2 gave every picture in scRGB, an HDR10 program's too,
  in a window and in fullscreen. HDR10 is for a Windows that hands it over so.
- scRGB doesn't say that HDR is on: Windows' automatic color management draws in it
  as well. Ask `pidd_display.hdr`.
- `sdr_white` is how bright Windows draws white that isn't HDR, in nits, as the
  person set it in Settings, and 80 with HDR off. To show an HDR picture on an SDR
  screen, divide by `sdr_white / 80` and tone-map what is above 1.
- With `has_hdr10` set, `hdr10` is the metadata the program on screen gave for its
  picture. Windows 11 24H2 passes none on, so give your encoder what the display says
  of itself, from `IDXGIOutput6::GetDesc1`, as when duplicating it.
- Switching HDR changes the format from one picture to the next. Compare every
  picture, not only the first.

### The pointer

Windows leaves the pointer out of the pictures and tells of it beside them, so you
can draw it, send it to the client, or leave it out. Wait for `PIDD_POINTER`, then:

```c
pidd_pointer pointer;
if (pidd_frames_pointer(frames, &pointer) == PIDD_OK && !pointer.in_picture) {
    if (pointer.shape != last_shape) {
        /* info.Pitch * info.Height bytes, PIDD_SHAPE_BYTES at most. */
        pidd_frames_shape(frames, &pointer, pixels, sizeof pixels);
        last_shape = pointer.shape;
    }
    /* Draw it on the picture at pointer.x, pointer.y while pointer.visible. */
}
```

`info` is what desktop duplication calls the shape: `COLOR`, its colour already
multiplied by its alpha, or `MASKED_COLOR`. A pointer larger than 256 pixels a side
is drawn into the pictures by Windows, and then `visible` is 0.

### Turned displays

A picture has the monitor's own sides, however the display is turned, as with
desktop duplication. **The pointer is turned with it**: its place, its shape and its
hot spot are in the picture's sides too, where desktop duplication gives them
upright. So draw the pointer on the picture, and turn the two together.

`pidd_display.turned` says how far. The driver isn't told, and the frames go on
through a turn, so ask again (`pidd_find`) when Windows says that displays changed.

### Timing

By `QueryPerformanceCounter`, `taken` is when the driver was handed the picture,
and `due` when Windows means it to be shown. Wait for the next with
`pidd_frames_wait` rather than on a timer: it returns as soon as there is one.
Several programs can wait at once, and each is woken.

Pictures come at the display's own refresh rate, so give it the rate you stream at.
Duplication follows the fastest monitor of the PC: beside one at 120 Hz it gives 120
pictures a second of a display at 60 Hz.

### Who may read

Direct frames show all that is on a display: the lock screen, elevation prompts,
another person's desktop, and windows that programs hide from capture. Windows
keeps those from ordinary programs. So at first only the system account and
programs run as administrator may read. Any other gets `PIDD_DENIED` from
`pidd_frames_open`, and should duplicate the display.

A host that runs as a service, as Sunshine does, needs nothing more. For an
ordinary program, an administrator can open direct frames to every program:

```sh
vdd frames all      # every program of the people signed in
vdd frames admin    # only programs run as administrator again
```

The same switch is in ParsecDisplay's settings, as **Direct frames for every
program**. Your installer can turn it on, as it runs as administrator. Ask the
person first: from then on, every program they run can see all of the above.
Programs in a sandbox, such as a browser's pages, stay out.

A program that may no longer read gets `PIDD_GONE` within a second of the switch
being turned off, and `PIDD_DENIED` when it opens the frames again. One that still
may can get `PIDD_GONE` as well when the switch is turned: it opens them again and
goes on.

Turning it off also takes the displays away from programs that would not let go. A
picture's buffer, once opened, can't be taken back, but Windows draws in new ones
after a change of mode. So `vdd frames admin` puts each display that ordinary programs
could read at another refresh rate and back, which takes about a second. That needs the
person's own session; from anywhere else it warns that it couldn't, and exits with 1.

---

## Coming from desktop duplication

| Desktop duplication                               | Direct frames                                              |
| :------------------------------------------------ | :--------------------------------------------------------- |
| `EnumOutputs` for `\\.\DISPLAYn`                  | `pidd_find`                                                |
| `D3D11CreateDevice` on the output's adapter       | The same, on `pidd_display.gpu`                            |
| `DuplicateOutput1`                                | `pidd_frames_open`                                         |
| `AcquireNextFrame`                                | `pidd_frames_wait`, then `pidd_frames_take`                |
| `CopyResource`, then `ReleaseFrame`               | `pidd_frames_copy`, and drop the copy on `PIDD_LATE`       |
| `LastPresentTime`                                 | `pidd_picture.taken`                                       |
| `LastMouseUpdateTime`, `PointerPosition`          | `pidd_frames_pointer`, [turned as the picture is](#turned-displays) |
| `GetFramePointerShape`                            | `pidd_frames_shape`                                        |
| `DXGI_ERROR_WAIT_TIMEOUT`                         | `PIDD_NOTHING`, or `PIDD_DARK` for a display that is off   |
| `DXGI_ERROR_ACCESS_LOST`                          | `PIDD_GONE`, and only when the display or the driver went  |
| `DXGI_OUTDUPL_DESC.Rotation`                      | `pidd_display.turned` + 1                                  |
| `IDXGIOutput6::GetDesc1` for the colour space     | `pidd_picture.color_space`, with every picture             |
| `AccumulatedFrames`                               | The step in `pidd_picture.frame`                           |
| `GetFrameDirtyRects`, `GetFrameMoveRects`         | None                                                       |

**In a fork of Sunshine**, direct frames take the place of the duplication behind
the `snapshot` of its Direct3D 11 display class: wait and take where it asks for
the next frame, `pidd_frames_copy` into the image it pulls, `capture_e::timeout`
for `PIDD_NOTHING`, and `capture_e::reinit` for `PIDD_GONE`, `PIDD_OTHER_GPU`, a
`PIDD_DARK` that lasts, and a picture of another size or format. Keep the
duplication for every other display, and for where `pidd_frames_open` refuses.

---

## Without a Direct3D 11 device

Open the frames with no device, and `pidd_frames_take` gives no texture but the
numbers of what to open: the buffer the picture is in, the fence that says when it
is drawn, and the fence's value for it. `pidd_frames_handle` gives a handle for
each, to read and no more, which Direct3D 12 takes as it is:

```c
pidd_frames_open(driver, display.index, NULL, &frames);

/* ... wait and take, then on a Direct3D 12 device on picture.gpu: */
HANDLE handle;
if (pidd_frames_handle(frames, PIDD_BUFFER, picture.buffer, &handle) == PIDD_OK) {
    device->OpenSharedHandle(handle, IID_PPV_ARGS(&texture));
    CloseHandle(handle);
}
/* The fence the same way: PIDD_FENCE, picture.swapchain. */

queue->Wait(fence, picture.sequence); /* Until Windows has drawn it. */
queue->ExecuteCommandLists(1, &copy);
/* ... wait until the queue is done, then: */
if (pidd_frames_whole(frames, &picture)) {
    /* The copy is a whole picture. */
}
```

- A shader can read the picture in place, with no copy before it: give it a shader
  resource view of `texture`, and dispatch or draw where the copy is above. It needs
  no barrier, as the buffers open with
  `D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS`. What it made of the picture is good
  when `pidd_frames_whole` says so, as a copy is.
- Open each buffer and each fence once, and keep them by their numbers.
- Let go of a buffer once `pidd_frames_shares` says it is shared no more, and of a
  fence once pictures come from another `swapchain`: a buffer holds its memory as
  long as you have it open.

---

## Reference

The header says more about each, beside its declaration.

| Displays        |                                                             |
| :-------------- | :---------------------------------------------------------- |
| `pidd_open`     | Open the driver                                             |
| `pidd_close`    | Close it, and have the displays of yours removed            |
| `pidd_list`     | Every display the driver has                                |
| `pidd_find`     | The one at `\\.\DISPLAYn`                                   |
| `pidd_add`      | Add one, and wait until it is shown                         |
| `pidd_set_mode` | Give one another mode, and wait for it                      |
| `pidd_set_hdr`  | Turn its HDR on or off                                      |
| `pidd_remove`   | Remove one, and wait until it is off the desktop            |
| `pidd_text`     | A result in words, for a log                                |

| Direct frames          |                                                          |
| :--------------------- | :------------------------------------------------------- |
| `pidd_frames_open`     | Read a display's frames, on a device or without one      |
| `pidd_frames_close`    | Stop                                                     |
| `pidd_frames_wait`     | Wait for a picture or a change of the pointer            |
| `pidd_frames_take`     | The latest picture                                       |
| `pidd_frames_copy`     | Copy it, wait for the GPU, and say whether it was whole  |
| `pidd_frames_done`     | Wait for the GPU, and say whether it was whole           |
| `pidd_frames_whole`    | Whether it is whole now                                  |
| `pidd_frames_pointer`  | The pointer, where it changed                            |
| `pidd_frames_shape`    | The pixels of its shape                                  |
| `pidd_frames_handle`   | A handle to a buffer or a fence, for Direct3D 12         |
| `pidd_frames_shares`   | Whether a buffer is still shared                         |

| Result                | Meaning                                                             |
| :-------------------- | :------------------------------------------------------------------ |
| `PIDD_OK`             | Done                                                                |
| `PIDD_NOTHING`        | Nothing new                                                         |
| `PIDD_DARK`           | Nothing new, as Windows isn't drawing the display                   |
| `PIDD_LATE`           | The picture was drawn over: take the latest                         |
| `PIDD_NOT_INSTALLED`  | The driver isn't installed, or its device is off                    |
| `PIDD_OTHER_VERSION`  | The driver is too old for this, or newer than the header            |
| `PIDD_DENIED`         | This program may not                                                |
| `PIDD_GONE`           | The display or the driver is gone: close and open again             |
| `PIDD_NO_DISPLAY`     | There is no such display                                            |
| `PIDD_NOT_YOURS`      | Another program added the display for itself                        |
| `PIDD_FULL`           | All 16 indexes are taken, or the one asked for                      |
| `PIDD_BAD_ARGUMENT`   | Not a mode, a name or a texture that will do                        |
| `PIDD_BUSY`           | The driver is starting, or the display is changing: try again       |
| `PIDD_NOT_SHOWN`      | Windows didn't show the display that way in time                    |
| `PIDD_OTHER_GPU`      | The display is on another GPU than your device                      |
| `PIDD_NOT_SHARED`     | The GPU's driver can't share the display's pictures                 |
| `PIDD_PROTECTED`      | Windows protects the picture from being copied                      |
| `PIDD_FAILED`         | Windows refused: `GetLastError()` is a Win32 error or an `HRESULT`  |

Within a version of the driver's interface nothing here changes its meaning, so a
program built with one release's header works with later drivers.
