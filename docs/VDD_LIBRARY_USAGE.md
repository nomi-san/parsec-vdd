# C/C++ API Usage

This document describes the legacy single-header C/C++ API at
[`core/parsec-vdd.h`](../core/parsec-vdd.h). It's intentionally minimal: just
enough to add/remove monitors and keep them alive. For project context, see
the [README](../README.md). For supported display modes, see
[PARSEC_VDD_SPECS.md](./PARSEC_VDD_SPECS.md).

---

## Overview

Parsec VDD enables creation and management of virtual displays on Windows 10+ systems. The C/C++ API allows direct control over the driver, including querying status, adding/removing displays, and updating device state.

- Up to **16 virtual displays** per adapter (the legacy header caps at 8 to avoid plugging lag; adjust if needed).
- Supports high resolutions and refresh rates (see the [specs](./PARSEC_VDD_SPECS.md)).
- Can be used independently of the Parsec app.

Check out the README to install the driver.

---

## API Reference

With C++ include, you should add using namespace `parsec_vdd`.

### Device Status

```c
enum DeviceStatus {
    DEVICE_OK = 0,             // Ready to use
    DEVICE_INACCESSIBLE,       // Inaccessible
    DEVICE_UNKNOWN,            // Unknown status
    DEVICE_UNKNOWN_PROBLEM,    // Unknown problem
    DEVICE_DISABLED,           // Device is disabled
    DEVICE_DRIVER_ERROR,       // Device encountered error
    DEVICE_RESTART_REQUIRED,   // Must restart PC to use (could ignore but would have issue)
    DEVICE_DISABLED_SERVICE,   // Service is disabled
    DEVICE_NOT_INSTALLED       // Driver is not installed
};
```

#### Query Device Status

```c
DeviceStatus QueryDeviceStatus(const GUID *classGuid, const char *deviceId);
```

- Checks the status of a device by class GUID and hardware ID.
- Returns a `DeviceStatus` value.

### Device Handle Management

#### Open Device Handle

```c
HANDLE OpenDeviceHandle(const GUID *interfaceGuid);
```

- Opens a handle to the device interface.
- Returns `INVALID_HANDLE_VALUE` or a valid handle.

#### Close Device Handle

```c
void CloseDeviceHandle(HANDLE handle);
```

- Closes a previously opened device handle.

### VDD Core Operations

#### Constants

| Constant           | Value                                    | Description              |
| ------------------ | ---------------------------------------- | ------------------------ |
| `VDD_DISPLAY_ID`   | `"PSCCDD0"`                              | Display device ID        |
| `VDD_DISPLAY_NAME` | `"ParsecVDA"`                            | Display name             |
| `VDD_ADAPTER_GUID` | `{00b41627-04c4-429e-a26e-0265cf50c8fa}` | Adapter GUID             |
| `VDD_CLASS_GUID`   | `{4d36e968-e325-11ce-bfc1-08002be10318}` | Device class GUID        |
| `VDD_HARDWARE_ID`  | `"Root\\Parsec\\VDA"`                    | Hardware ID              |
| `VDD_MAX_DISPLAYS` | `8`                                      | Maximum virtual displays |

#### IOCTL Codes

```c
enum VddCtlCode {
    VDD_IOCTL_ADD     = 0x0022e004,
    VDD_IOCTL_REMOVE  = 0x0022a008,
    VDD_IOCTL_UPDATE  = 0x0022a00c,
    VDD_IOCTL_VERSION = 0x0022e010,

    VDD_IOCTL_SET_RENDER_ADAPTER = 0x0022a014,
};
```

#### Generic DeviceIoControl

```c
DWORD VddIoControl(HANDLE vdd, VddCtlCode code, const void *data, size_t size);
```

- Sends an IOCTL to the VDD device.

#### Query Driver Version

```c
int VddVersion(HANDLE vdd);
```

- Returns the minor version of the VDD driver.

#### Update/Ping VDD

```c
void VddUpdate(HANDLE vdd);
```

- **Must** be called every ~100 ms (no longer than ~200 ms apart) to keep displays alive. This is the driver's watchdog for hosts that crash: about 1 second after the last ping it removes the first display, then one more every ~3 seconds. Either run a dedicated thread or schedule a timer.
- The driver hears no ping while Windows rearranges the displays. Where that takes over a second, as when a second display arrives on a slow GPU, it removes every display although the pings go on. Section 6 of [PARSEC_VDD_RE.md](PARSEC_VDD_RE.md) has a way to hold it off.

#### Add Virtual Display

```c
int VddAddDisplay(HANDLE vdd);
```

- Adds a new virtual display.
- Returns the index of the added display.

#### Remove Virtual Display

```c
void VddRemoveDisplay(HANDLE vdd, int index);
```

- Removes the display at the given index.

#### Keep the Display Awake

```cpp
// On a thread of its own for each display; `output` is its IDXGIOutput.
while (running) {
    if (FAILED(output->WaitForVBlank())) {
        break; // Its mode changed, or it went: find the output again.
    }
}
```

- Windows lets a virtual display's refresh signal fall asleep while no program waits for it. The next picture then waits as well, and the whole desktop with it, for up to a second (seen on Windows 11 24H2). A program that waits for each refresh prevents that.
- It has to run in the person's session: a service in session 0 can't do it.
- ParsecDisplay does it for every virtual display while it runs.

#### Set the Render GPU

```c
BYTE in[9] = {0};                    // byte 0 stays 0
memcpy(in + 1, &luid, sizeof(LUID)); // the GPU's LUID, e.g. from DXGI_ADAPTER_DESC1
VddIoControl(vdd, VDD_IOCTL_SET_RENDER_ADAPTER, in, sizeof(in));
```

- Renders all virtual displays on that GPU. Windows moves them at once, and the choice lasts until the driver restarts.
- Returns 0 on success, or `(DWORD)-1` when no GPU has that LUID or the call fails.
- Details in [PARSEC_VDD_RE.md](./PARSEC_VDD_RE.md), section 13.

---

## Example Usage

- Minimal demo using the legacy single-header API: [`core/vdd-demo.cc`](../core/vdd-demo.cc).

---

## Display Modes & Specs

See [PARSEC_VDD_SPECS.md](./PARSEC_VDD_SPECS.md) for supported resolutions and refresh rates.

## Further Reading

- [README.md](../README.md): project overview, app features, lifecycle diagram.
- [PARSEC_VDD_SPECS.md](./PARSEC_VDD_SPECS.md): supported display modes and technical specs.
- [PARSEC_VDD_RE.md](../docs/PARSEC_VDD_RE.md): full reverse-engineered IOCTL reference: struct layouts, lifecycle, status codes.

---
