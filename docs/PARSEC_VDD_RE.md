# Parsec VDD: Reverse-Engineered Reference

Protocol-level documentation of the Parsec Virtual Display Driver as exercised
by Parsec's host application. This focuses on what the driver expects from its
callers: device discovery, IOCTL formats, lifecycle, and timing. It's intended
as a reference for re-implementations (CLI tools, managers, third-party
hosts).

> Checked against the Parsec host `parsecd-150-101` and the VDD driver
> 0.45.0.0 (`mm.dll`), with timings measured on a live driver (Windows 10
> 19045), October 2026.

---

## 1. Architecture

Parsec VDD is a user-mode Indirect Display Driver (IDD), built on IddCx, that
creates virtual monitors on Windows 10+. Each running instance is identified
by:

- **Hardware ID:** `Root\Parsec\VDA`
- **Setup class GUID:** `{4d36e968-e325-11ce-bfc1-08002be10318}` (Display)
- **Device interface GUID:** `{00b41627-04c4-429e-a26e-0265cf50c8fa}`
- **Monitor ID:** `MONITOR\PSCCDD0`

The driver's INF installs the adapter as a root-enumerated device (it shows up
as `ROOT\DISPLAY\000N`). A host opens its device interface and talks to it
with `DeviceIoControl`. Parsec's host calls `SwDeviceCreate` only to recover a
broken adapter (§11).

**Key constraints**

- Maximum **16 virtual monitors** per adapter (the host's `MM_*` layer tracks
  them in a `DWORD[16]`, with `-1` marking empty slots).
- Adding a monitor passes **no mode**. The 8192x4320 limit seen in Parsec is
  the host's default for a client that sends no maximum size, and its capture
  limit; it is not a driver or registry limit (§12).
- Custom modes live in the registry, up to 5 slots (§8). Parsec's host writes
  its own encoder frame rate as their refresh rate, **60 Hz** when that is
  unset.
- The driver serializes monitor arrival and removal: after an ADD or REMOVE,
  the next one waits until **about 3 seconds** after it (§3).
- All virtual monitors render on one GPU. The driver picks it when the adapter
  starts, and an IOCTL moves them to another GPU at any time (§13).

---

## 2. Device Lifecycle

1. `MM_open_device`: `SetupDiGetClassDevs` + `CreateFileW`.
2. `MM_connect`: one ping, then starts the keep-alive thread.
3. `MM_device_add` (IOCTL `0x22E004`), once per monitor.
4. `MM_keepalive_thread`: IOCTL `0x22A00C` every ~200 ms, which keeps the
   monitors alive.
5. `host_vdd_privacy_thread`: always started once monitors are added. It
   extends the desktop onto them and, with privacy mode, keeps the physical
   displays off.
6. When the last client leaves: `SetDisplayConfig(0x4A0)` restores the display
   configuration saved at session start, the workstation is locked if privacy
   mode or `host_lock_desktop` is on, and `MM_disconnect` sends IOCTL
   `0x22A008` for its 16 slots and closes the handle.

The device handle is opened **asynchronously** (`FILE_FLAG_OVERLAPPED`); every
IOCTL is issued with an `OVERLAPPED` structure and awaited via
`GetOverlappedResultEx`.

---

## 3. IOCTL Reference

All five IOCTLs use device type `0x22` (`FILE_DEVICE_UNKNOWN`),
`METHOD_BUFFERED` and a **32-byte (`0x20`) zero-initialized input buffer**.
Parsec's host sends the first four.

| IOCTL | Hex | Function | In | Out | Parsec timeout | Purpose |
|-------|-----|----------|----|-----|----------------|---------|
| `CTL_CODE(0x22, 0x801, METHOD_BUFFERED, FILE_READ_ACCESS \| FILE_WRITE_ACCESS)` | `0x22E004` | `MM_device_add` | 32 B | 4 B | 5000 ms | Create a virtual monitor. Output is the assigned monitor index (0 to 15). |
| `CTL_CODE(0x22, 0x802, METHOD_BUFFERED, FILE_WRITE_ACCESS)` | `0x22A008` | `MM_disconnect` | 32 B | 0 | 1000 ms | Remove a single monitor. `InBuffer[1..4]` = monitor index. |
| `CTL_CODE(0x22, 0x803, METHOD_BUFFERED, FILE_WRITE_ACCESS)` | `0x22A00C` | `MM_update_keepalive` | 32 B | 0 | 1000 ms | Watchdog ping. Without one for ~1 s the driver removes the monitors (§6). |
| `CTL_CODE(0x22, 0x804, METHOD_BUFFERED, FILE_READ_ACCESS \| FILE_WRITE_ACCESS)` | `0x22E010` | `MM_query_adapter_status` | 32 B | 4 B | 1000 ms | Output is the driver's minor version (`45` on 0.45). Parsec's host opens a fresh handle for it and only checks that the open succeeds. |
| `CTL_CODE(0x22, 0x805, METHOD_BUFFERED, FILE_WRITE_ACCESS)` | `0x22A014` | (not used) | 32 B | 0 | (not sent) | Render the virtual monitors on the GPU whose LUID is at bytes 1 to 8 (§13). |

### Buffer layout

```c
#pragma pack(push, 1)
struct VDD_IOCTL_Input {
    uint8_t  reserved;            // [0]
    union {
        uint32_t monitor_index;   // [1..4], REMOVE
        LUID     render_adapter;  // [1..8], SET_RENDER_ADAPTER (0x22A014)
    };
    uint8_t  padding[23];         // [9..31]
};
#pragma pack(pop)
```

For VERSION and `0x22A014` the driver checks the buffer: shorter than 32 bytes
fails with `STATUS_BUFFER_TOO_SMALL`, and longer than 32 bytes or a non-zero
byte 0 with `STATUS_INVALID_PARAMETER`. An unknown code fails with
`STATUS_INVALID_DEVICE_REQUEST`. An ADD fails with `STATUS_NO_MORE_ENTRIES`
(`ERROR_NO_MORE_ITEMS`, 259) when all 16 indexes are taken, and just so until
the adapter has started: the driver doesn't tell the two apart. The device's
security descriptor gives everyone read and write access, so no IOCTL needs
admin rights.

### Measured timing

Measured on driver 0.45.0.0, one process, pings sent from a separate thread:

| Situation | Result |
|-----------|--------|
| ADD while the driver is idle | Completes in under 1 ms; the monitor appears in the display configuration ~30 to 40 ms later. |
| REMOVE of a settled monitor | Completes in 6 to 14 ms; the monitor is gone within a few ms. |
| ADD or REMOVE within ~3 s of a previous ADD or REMOVE | Waits until ~3.0 s after the previous one (3010 to 3017 ms measured). |
| REMOVE of an index that isn't present | Succeeds at once, once the driver is settled. An index past 15 fails with `ERROR_INVALID_PARAMETER`. |
| A sixth ADD or REMOVE while five wait, the one being worked on included | Fails at once with `ERROR_GEN_FAILURE` (31). |
| REMOVE that times out and is cancelled with `CancelIoEx` | **Lost**: the monitor stays. |

Give ADD and REMOVE a timeout longer than the 3-second hold (4 s or more).
Parsec's host uses 1000 ms for REMOVE but never cancels, so a REMOVE that
outlives its timeout stays queued in the driver and still runs.

### IoControl pattern (important)

On every call measured, `DeviceIoControl` returned `FALSE` with
`ERROR_IO_PENDING`; the result arrives through the `OVERLAPPED`. A robust
pattern:

1. Call `DeviceIoControl`. Don't treat a `FALSE` return as failure on its own.
2. Call `GetOverlappedResultEx(handle, &ov, ..., timeout, FALSE)`, with a
   timeout longer than the 3-second hold for ADD and REMOVE.
3. If the wait fails (timeout / error), call `CancelIoEx` followed by a
   **blocking** `GetOverlappedResult(..., bWait = TRUE)` before returning.

Skipping step 3 lets the kernel write into the (now-defunct) stack frame
that held the `OVERLAPPED` / output buffer, which AVs the next caller on the
same thread.

This pattern is **not Parsec's**: on a timeout, Parsec's host closes the event
and returns without `CancelIoEx`. ParsecDisplay's
[crates/parsec-vdd/src/device.rs](../crates/parsec-vdd/src/device.rs) and
`VddIoControl` in [core/parsec-vdd.h](../core/parsec-vdd.h) follow it.

---

## 4. Opening the Adapter: `MM_open_device`

`SetupDiGetClassDevsW(&interface_guid, NULL, NULL, DIGCF_PRESENT |
DIGCF_DEVICEINTERFACE)`, then the first interface that opens with
`CreateFileW(GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
OPEN_EXISTING, FILE_FLAG_OVERLAPPED | FILE_FLAG_WRITE_THROUGH |
FILE_FLAG_NO_BUFFERING)`. The interface path looks like
`\\?\root#display#0001#{00b41627-04c4-429e-a26e-0265cf50c8fa}`.

### Recovery only: `MM_adapter_create`

`SwDeviceCreate` with enumerator `ParsecVDA`, parent `HTREE\ROOT\0`, IDs
`Root\Parsec\VDA`, then a wait of up to 5 s for the creation callback. Parsec's
host calls it only from the adapter monitor, after the installed adapter could
not be brought back (§11).

---

## 5. Monitor Create: `MM_device_add`

```c
// Find the first empty slot (value == -1) in the 16-entry array
for (i = 0; i < 16; i++) {
    if (context->monitors[i] == -1) break;
}
// Send IOCTL 0x22E004; the input buffer stays all zeros (no mode)
DeviceIoControl(hDevice, 0x22E004, in_buf, 0x20, &out_index, 4, ...);
// Wait via GetOverlappedResultEx (timeout 5000 ms)
// out_index must be < 16; stored in context->monitors[i]
```

The returned monitor index becomes the **driver index** for that virtual
display. The monitor shows up as display-configuration target id
`0x100 + driver_index` (measured: index 0 is `0x100`, index 1 is `0x101`),
which maps it back to a specific virtual monitor. Parsec's privacy mode
addresses the virtual targets the same way (§9).

---

## 6. Keep-Alive Watchdog: `MM_keepalive_thread`

Spawned by `MM_connect`. Loops continuously sending `IOCTL_UPDATE` at
~200 ms cadence:

```c
while (*alive_flag) {
    Sleep(100);  // 100 ms granularity
    QueryPerformanceCounter(&now);
    QueryPerformanceFrequency(&freq);
    elapsed_ms = (now - last) / (freq / 1000.0);
    if (elapsed_ms > 200.0) {
        MM_update_keepalive(context);  // IOCTL 0x22A00C
        last = now;
    }
}
```

**Critical behavior.** If pings stop, the driver removes the first monitor
**1.03 to 1.09 s after the last ping** (measured) and each further monitor
about 3 s after the previous one (the hold from §3). A monitor added after
pings had already stopped lasted 3.0 s. Closing the device handle does not
remove monitors by itself; this watchdog is what cleans up after a host that
exits or crashes without removing them. Any re-implementation must keep up the
cadence (a dedicated thread or 100 ms timer is the standard pattern).

### In the driver

Read from `mm.dll` 0.45 (the watchdog at `0x1800025D0`, the worker at
`0x180004550`) and measured on a Windows 10 laptop with an integrated GPU:

- The watchdog looks every 100 ms. When the last ping is over 1000 ms old and
  nothing waits in the request queue, it sets a flag and queues a job.
- One worker takes the ADD and REMOVE requests from that queue and sleeps 3 s
  after each, which is the hold. The queue has five places.
- With the flag set, the worker removes **every** monitor, index 0 first, 3 s
  apart. Pings that come back meanwhile change nothing.

**A healthy host can lose its monitors too.** Windows calls the driver one
callback at a time, IOCTLs included, and whenever Windows gives a monitor a
swap chain the driver makes a new DXGI factory and D3D11 device inside the
callback (`0x1800032C0`, `0x1800056D0`). Until Windows has rearranged its
displays, no ping gets in. On that laptop most changes took 0.2 to 0.5 s, and
the arrival of a second monitor 1.0 to 1.4 s: both were then removed in 6 of 7
tries, with a ping sent every 100 ms.

**Holding it off.** Send a REMOVE of an index past 15 right behind each ADD or
REMOVE: it waits in the queue through the hold, so the watchdog doesn't fire,
and it's refused after. Cancelled as soon as the driver has it (a ping sent
after it is answered after it), it keeps its place in the queue and adds no
hold of its own. With it, no monitor was lost in any of 11 tries. Outside of a
hold nothing keeps the watchdog off, so a host should also notice a long gap
between its answered pings, wait until every monitor is out, and add them
again.

---

## 7. Display Enumeration: `MM_enumerate_displays`

Walks all displays using the Windows configuration-manager APIs:

1. `EnumDisplayDevicesW(NULL, i, ...)`: outer loop over adapters.
2. `EnumDisplayDevicesW(adapter, j, EDD_GET_DEVICE_INTERFACE_NAME)`: inner
   loop over monitors on that adapter.
3. `CM_Get_Device_Interface_PropertyW` gives the device node.
4. `CM_Locate_DevNodeW` + `CM_Get_DevNode_PropertyW` give the hardware IDs.

Each entry is **836 bytes (`0x344`)**:

```
+0x004  flags, one byte each:
          [4] = active, [5] = primary, [6] = removable, [7] = is-parsec
+0x008  adapter device ID      (128 wchars)
+0x108  display name           (32 wchars)
+0x148  monitor device ID      (128 wchars)
+0x248  interface path         (copied with a 128-wchar limit; 126 fit)
```

`active`, `primary` and `removable` are `StateFlags` bits `0x1`, `0x4` and
`0x20`. `is-parsec` is an exact, case-sensitive compare with
`MONITOR\PSCCDD0`. `Root\Parsec\VDA` is used only to find the adapter's own
device node (§10, §11).

> **Note for RDP / cloud-server hosts:** `EnumDisplayDevicesW` is bound to the
> calling thread's window station, so it cannot see console-session displays
> from inside an RDP session. A supplemental `SetupDi` enumeration of the
> MONITOR class (GUID `{4d36e96e-e325-11ce-bfc1-08002be10318}`) walks the
> kernel device tree directly and is session-independent.

---

## 8. Custom Resolutions

Up to **5 custom resolutions** can be added at slot indices 0 to 4. The driver
reads them each time Windows asks it for a monitor's modes, which is as the
monitor arrives (in `mm.dll` 0.45: `0x180006980`, called by the callbacks at
`0x180003A70` and `0x1800035D0`). So a monitor has the ones that were there when
it was added, and saving more takes no restart of the driver. They are at:

```
HKLM\SOFTWARE\Parsec\vdd\<slot>
    width   (REG_DWORD)   width
    height  (REG_DWORD)   height
    hz      (REG_DWORD)   refresh rate
```

The driver's own strings are `Software\Parsec\vdd\%u`, `width`, `height` and
`hz`. It takes a slot where all three are there, whatever they say, so to empty
a slot delete its key instead of writing zeros. Written via:

```c
RegCreateKeyExW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\Parsec\\vdd\\<slot>", ...,
                KEY_WOW64_64KEY | KEY_SET_VALUE, ...);
RegSetValueExW(hkey, L"width",  0, REG_DWORD, &width,   4);
RegSetValueExW(hkey, L"height", 0, REG_DWORD, &height,  4);
RegSetValueExW(hkey, L"hz",     0, REG_DWORD, &refresh, 4);
```

At session start, when virtual monitors, privacy mode or the fallback monitor
is enabled, Parsec's host deletes slots 2, 3 and 4 and writes the first
owner's requested sizes into them; a size of 0 leaves its slot empty. `hz` is
the host's own encoder frame rate (60 when unset), not the client's refresh
rate. For example, a host with `encoder_fps` 120 wrote slot 2 as 1366x768,
`hz` 120.

To raise the 5-slot limit you'd have to patch the driver DLL itself
(`mm.dll`): 5 is fixed in the driver's parsing.

---

## 9. Topology and Privacy Mode: `host_vdd_privacy_thread`

Started whenever monitors were added, with or without privacy mode. One pass
takes ~130 ms (a 100 ms stop-event wait plus a 30 ms sleep):

- Waits until `WTSQuerySessionInformationW(WTSUserName)` returns a user and an
  `explorer.exe` window exists (`EnumWindows`).
- `SetDisplayConfig(0x44)` (`SDC_VALIDATE | SDC_TOPOLOGY_EXTEND`), a validation
  only.
- Once all N `MONITOR\PSCCDD0` monitors exist: `SetDisplayConfig(0x84)`
  (`SDC_APPLY | SDC_TOPOLOGY_EXTEND`), then the session's resolution (§12).
  Without privacy mode the thread exits here.

The thread also calls `MM_query_adapter_status`, which only checks that the
device can still be opened.

**What the extend is for.** Windows 10 can make an added monitor, or one that's
already there, a copy of another. On a laptop, each time a second virtual
monitor arrived, the first one and the panel showed the same picture at
1920x1080. The call above gives each its own again, and Windows remembers it
for that set of monitors. It's for all of them, though, so copies made on
purpose end too. While a virtual monitor is a copy, Windows 10 lists it as a
target of the other monitor's adapter, with `0x3000000` added to its ID, so it
can't be taken out of the copy on its own.

**Privacy mode** (every pass, for the whole session): if any active path is
off the virtual adapter, it supplies N paths to the virtual targets
(`0x100 + i`) and calls `SetDisplayConfig(0x90)` (`SDC_TOPOLOGY_SUPPLIED |
SDC_APPLY`), retried as `0x2A0` (`SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY |
SDC_SAVE_TO_DATABASE`), its only write to the display database. The physical
screens stay dark while the virtual displays carry the session.

**Session end.** When the last client leaves, the host restores the display
configuration it saved at session start with `SetDisplayConfig(0x4A0)`
(`SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES`). It does
this whenever it saved one, with or without virtual monitors (§12).

**Note:** privacy mode conflicts with standalone managers like ParsecDisplay;
running both will fight over the topology.
[PARSEC_VDD_SPECS.md](./PARSEC_VDD_SPECS.md#parsecs-privacy-mode) has the workaround
(clear `HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers\Connectivity`).

---

## 10. Device Status Codes: `host_vdd_init`

Looks for a device with hardware ID `Root\Parsec\VDA`, trying instance index
0 to 3 and stopping at the first one found: these are four devices, not four
retries. Maps `CM_Get_DevNode_Status` flags to a numeric status:

| Status | Meaning |
|:------:|---------|
| 0 | UNKNOWN |
| 2 | OK |
| 3 | UNKNOWN PROBLEM |
| 4 | DISABLED |
| 5 | DRIVER ERROR |
| 6 | RESTART REQUIRED |
| 7 | DISABLED SERVICE |
| other | NOT INSTALLED |

These are surfaced to the user as informative dialogs in Parsec's host UI
("driver disabled, re-enable in Device Manager", "restart required after
install", etc.).

---

## 11. Adapter Recovery: `host_vdd_adapter_monitor`

A separate monitoring thread that handles driver disable/re-enable cycles
(e.g. the user updates the driver in Device Manager):

- Runs only when the host is set up for virtual monitors or privacy mode,
  about once a second.
- Needs the driver's WUDF service entry
  (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\ParsecVDA`,
  `ImagePath`); without it, it reports "Parsec Virtual Display Adapter driver
  missing".
- If the device interface can't be opened, it disables and re-enables the
  installed `Root\Parsec\VDA` device node and polls for it.
- Only if that fails does it call `MM_adapter_create` (`SwDeviceCreate`),
  retrying **3 times** 250 ms apart, on `ERROR_NOT_FOUND` only.
- Bails out after **5 re-creations within 5 seconds** of each other, to avoid
  CPU spin on a permanently broken driver.

This is what makes the Parsec host survive a driver upgrade without a
restart, and ParsecDisplay's `Vdd.Controller.StatusThread` mirrors the same
pattern.

---

## 12. Session Startup Ordering

Runs when the first client connects; later clients never run it again. In
desktop mode, steps 2 to 4 also need that client to be an owner, and only then
does the host save the display configuration it restores at session end (§9).
A first client that isn't an owner gets no virtual displays and no mode
change. The order in which the Parsec host initializes display-related
machinery (excluding VUSB / gamepad / microphone code paths, which live
outside this driver):

1. **Wake displays**: `PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND,
   SC_MONITORPOWER, -1)`. `-1` means power on; this does not blank anything.
2. **Custom resolutions**: delete slots 2 to 4 and write the client's sizes
   (§8).
3. **Virtual displays**: `host_vdd_init` removes the
   `{f196c02f-f86f-4f9a-aa15-e9cebdfe3b96}` value from the `PSCCDD0` keys
   under `MonitorDataStore`, calls `MM_connect`, adds N monitors and starts the
   topology thread. N is `host_virtual_monitors`; privacy mode with 0 makes it
   1, and `host_virtual_monitor_fallback` adds 1 (and turns privacy mode off)
   when N is 0 and no real monitor exists.
4. **Resolution**: the host's `server_resolution_x/y` (0 = the client's size,
   65535 = keep), limited to the client's maximum (**8192x4320** when the
   client sends none), applied with `SetDisplayConfig(0x4A0)` to the first
   active path. With virtual displays, the topology thread applies it once the
   monitors exist; without them it is applied at once, to a physical display.
5. **Host video thread**: creates the capture queue and the encoding thread.

---

## 13. Render GPU: `0x22A014`

All virtual monitors render on one GPU. The driver picks it when the adapter
starts, and IOCTL `0x22A014` changes it at any time. Parsec's host never sends
that IOCTL; the driver names its handler
`mm_dxgi_set_preferred_render_adapter_luid`. Both paths call
`IddCxAdapterSetRenderAdapter`, which needs Windows 10 1903.

### At adapter start

When the device is added, the driver reads three values from
`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\ParsecVDA\Parameters`.
Once the adapter has started, the first that applies wins:

1. `DisablePreferredRenderAdapterChange` (DWORD) not 0: no choice, Windows
   picks. The driver's INF sets it to 1.
2. `PreferredRenderAdapterLuid` (8 bytes) not 0: that GPU. A LUID lasts only
   until the next boot; when none matches, the driver names no GPU.
3. `PreferredRenderAdapterVendorId` (DWORD) not 0: the first GPU of that vendor
   in DXGI's adapter order.
4. Otherwise NVIDIA, else AMD, else Intel: the last GPU of that vendor in DXGI's
   order. Microsoft (WARP), VMware and Matrox adapters are skipped.

### At run time

- Input: exactly 32 bytes, byte 0 zero, the GPU's LUID at bytes 1 to 8 (low
  part first). No output.
- The driver looks the LUID up with DXGI (`EnumAdapterByLuid`) and calls
  `IddCxAdapterSetRenderAdapter`, ignoring that call's result. It skips the
  `DisablePreferredRenderAdapterChange` check and doesn't store the LUID, so the
  next adapter start applies the registry values again.
- Windows re-creates the monitors' swapchains on the new GPU at once. It takes
  the GPU as a preference and may pick another, for example when that GPU is
  stopped. The GPU in use lists the monitors' outputs as its own.
- Nothing returns to "no preference": an all-zero LUID matches no GPU.

| Result | When |
|--------|------|
| `STATUS_SUCCESS` | A GPU has that LUID, whichever GPU Windows then uses. |
| `STATUS_NOT_FOUND` | No GPU has that LUID, all zeros included. |
| `STATUS_BUFFER_TOO_SMALL` | The input is shorter than 32 bytes. |
| `STATUS_INVALID_PARAMETER` | The input is longer than 32 bytes, or byte 0 isn't 0. |
| `STATUS_NOT_IMPLEMENTED` | The system's IddCx has no `IddCxAdapterSetRenderAdapter`. |

Measured on Windows 11 24H2 (build 26100) with driver 0.45, an RTX 5060, an
RX 9060 XT and a Radeon iGPU: a monitor Windows had put on the RTX 5060 was
listed under the RX 9060 XT 16 ms after the IOCTL returned, with the same GDI
name, and moved back as quickly. The iGPU rendered it too.

DXGI also lists every indirect display adapter, Parsec's included, as an
adapter with its render GPU's name and vendor and device IDs, but its own LUID.
Its kernel adapter type (`D3DKMTQueryAdapterInfo`, `KMTQAITYPE_ADAPTERTYPE`)
has `IndirectDisplayDevice` set and `RenderSupported` clear. DXGI's order also
moves a GPU ahead once it lists an output, so picking "the first GPU of a
vendor" can change after a switch.

---

## Function map

Behavioral labels used throughout this document. Names are conventional;
choose any that suit your re-implementation.

| Function | Purpose |
|----------|---------|
| `MM_adapter_create` | `SwDeviceCreate` of the IDD adapter, recovery only (§11). |
| `MM_open_device` | `SetupDiGetClassDevs` + `CreateFileW` to obtain the device handle. |
| `MM_connect` | High-level init: one ping, spawn keep-alive thread. |
| `MM_disconnect` | Tear down: remove all monitors, close handle. |
| `MM_device_add` | `IOCTL 0x22E004`: create a virtual monitor. |
| `MM_query_adapter_status` | `IOCTL 0x22E010`: adapter health / version. |
| `MM_update_keepalive` | `IOCTL 0x22A00C`: watchdog ping. |
| `MM_keepalive_thread` | Loop sending keep-alive at ~200 ms cadence. |
| `MM_enumerate_displays` | Walk all displays via `EnumDisplayDevices` + CM APIs. |
| `vdd_register_custom_resolution` | Write a `(width, height, hz)` triple into the registry slot. |
| `host_vdd_init` | Driver-status check + open handle + add initial monitors. |
| `host_vdd_privacy_thread` | Extend the desktop onto the virtual monitors; with privacy mode, keep physical displays off. |
| `host_vdd_adapter_monitor` | Survive driver disable/re-enable cycles. |
| `mm_dxgi_set_preferred_render_adapter_*` | Driver side: choose the render GPU by LUID, by vendor or automatically (§13). |
