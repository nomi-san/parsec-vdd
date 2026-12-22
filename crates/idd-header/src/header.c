// core/parsec-idd.h as a program has it, but for what it asks of the driver
// and of Windows' display configuration, which the tests answer.

#include <windows.h>

#ifdef __cplusplus
#define TEST extern "C"
#else
#define TEST extern
#endif

TEST BOOL WINAPI test_ask(HANDLE device, DWORD code, void *in, DWORD in_size, void *out,
                          DWORD out_size, DWORD *got, OVERLAPPED *overlapped);
TEST const wchar_t *test_folder(void);
TEST LONG WINAPI test_sizes_of(UINT32 flags, UINT32 *paths, UINT32 *modes);
TEST LONG WINAPI test_query(UINT32 flags, UINT32 *path_count, DISPLAYCONFIG_PATH_INFO *paths,
                            UINT32 *mode_count, DISPLAYCONFIG_MODE_INFO *modes,
                            DISPLAYCONFIG_TOPOLOGY_ID *topology);
TEST LONG WINAPI test_apply(UINT32 path_count, DISPLAYCONFIG_PATH_INFO *paths,
                            UINT32 mode_count, DISPLAYCONFIG_MODE_INFO *modes, UINT32 flags);
TEST LONG WINAPI test_about(DISPLAYCONFIG_DEVICE_INFO_HEADER *asked);
TEST LONG WINAPI test_set(DISPLAYCONFIG_DEVICE_INFO_HEADER *change);
TEST BOOL WINAPI test_modes(const wchar_t *device, DWORD at, DEVMODEW *mode);
TEST LONG WINAPI test_put(const wchar_t *device, DEVMODEW *mode, HWND window, DWORD flags,
                          void *more);
TEST int test_source_of(LUID adapter, UINT32 target, UINT *source);
TEST void (*test_kernel_call(const char *name))(void);

#define DeviceIoControl test_ask
#define GetDisplayConfigBufferSizes test_sizes_of
#define QueryDisplayConfig test_query
#define SetDisplayConfig test_apply
#define DisplayConfigGetDeviceInfo test_about
#define DisplayConfigSetDeviceInfo test_set
#undef EnumDisplaySettings
#define EnumDisplaySettingsW test_modes
#undef ChangeDisplaySettingsEx
#define ChangeDisplaySettingsExW test_put
// The tests' names are their session's.
#define PIDD__GLOBAL L""
#define PIDD__FOLDER test_folder()
#define PIDD__SOURCE_OF test_source_of
#define PIDD__KERNEL_CALL test_kernel_call

#define PARSEC_IDD_IMPLEMENTATION
#include "parsec-idd.h"

// ---- Its insides, for the tests. ----

// An open driver, `device` being any handle.
pidd_driver *test_driver(HANDLE device)
{
    pidd_driver *driver = (pidd_driver *)calloc(1, sizeof *driver);
    if (driver) {
        InitializeSRWLock(&driver->lock);
        driver->device = device;
    }
    return driver;
}

int test_buffers(const pidd_frames *frames)
{
    int at, open = 0;
    for (at = 0; at < PIDD__MAX_BUFFERS; at++) {
        open += frames->buffers[at].texture != NULL;
    }
    return open;
}

HANDLE test_swap_driver(pidd_frames *frames, HANDLE mutex)
{
    HANDLE before = frames->driver;
    frames->driver = mutex;
    return before;
}

const void *test_swap_page(pidd_frames *frames, const void *page)
{
    const void *before = (const void *)frames->section;
    frames->section = (pidd__words)page;
    return before;
}

ID3D11Fence *test_fence(const pidd_frames *frames)
{
    return frames->fence;
}

HANDLE test_done_event(const pidd_frames *frames)
{
    return frames->done_event;
}

// The sizes the tests' own declarations must have.
void test_sizes(size_t sizes[4])
{
    sizes[0] = sizeof(pidd_display);
    sizes[1] = sizeof(pidd_plan);
    sizes[2] = sizeof(pidd_picture);
    sizes[3] = sizeof(pidd_pointer);
}
