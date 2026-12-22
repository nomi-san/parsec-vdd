// parsec-idd.h - Open Parsec Display's virtual displays, from C or C++.
//
// Add a virtual display at the size a client wants, and read its pictures
// straight from the driver, the way Windows drew them: no copy, HDR as it is.
//
// In one source file of your program:
//
//     #define PARSEC_IDD_IMPLEMENTATION
//     #include "parsec-idd.h"
//
// and the #include alone wherever else you use it. Link with cfgmgr32 and
// user32, which MSVC does by itself. Windows 10 1809 or later, x64; C99 or
// C++11, MSVC, Clang or MinGW. docs/IDD_LIBRARY_USAGE.md is the guide.
//
// To have the functions `static`, or exported from a DLL, define PIDD_API as
// that before the #include.
//
// Repository: https://github.com/nomi-san/parsec-vdd
// MIT License, its text at the end of this file.

#ifndef PARSEC_IDD_H
#define PARSEC_IDD_H

#if !defined(_M_X64) && !defined(__x86_64__)
#error "parsec-idd.h is for x64, as the driver is"
#endif

#include <windows.h>
#include <d3d11.h>
#include <dxgi1_5.h>

#ifndef PIDD_API
#define PIDD_API
#endif

// No function here throws, which C++ is told. MSVC's own macro is asked first,
// as its __cplusplus says C++98 unless told otherwise.
#if defined(_MSVC_LANG) || (defined(__cplusplus) && __cplusplus >= 201103L)
#define PIDD_NOEXCEPT noexcept
#else
#define PIDD_NOEXCEPT
#endif

#ifdef __cplusplus
extern "C" {
#endif

// The most displays there can be: an index is 0 to 15.
#define PIDD_MAX_DISPLAYS 16
// The largest pointer handed over beside the pictures, in pixels a side.
#define PIDD_POINTER_SIDE 256
// The most bytes a pointer's shape takes.
#define PIDD_SHAPE_BYTES (PIDD_POINTER_SIDE * PIDD_POINTER_SIDE * 4)

typedef enum pidd_result {
    PIDD_OK = 0,
    PIDD_NOTHING,       // Nothing new, in the time given.
    PIDD_DARK,          // Nor anything, as Windows isn't drawing the display:
                        // its mode is changing, or it's off the desktop or
                        // asleep.
    PIDD_LATE,          // The picture was drawn over before you were done with
                        // it: take the latest.
    PIDD_NOT_INSTALLED, // The driver isn't installed, or its device is off.
    PIDD_OTHER_VERSION, // The driver is too old for this, or newer than this
                        // header knows.
    PIDD_DENIED,        // This program may not. For frames: duplicate instead.
    PIDD_GONE,          // The display is gone, the driver was updated,
                        // restarted or ended, or for frames, who may read them
                        // was changed. Close it and open it again.
    PIDD_NO_DISPLAY,    // There is no display at that index.
    PIDD_NOT_YOURS,     // The display was added by another program, for itself.
    PIDD_FULL,          // Every index is taken, or the one asked for.
    PIDD_BAD_ARGUMENT,  // An argument won't do: a mode or a name no display may
                        // have, a texture unlike the picture, too small a
                        // buffer.
    PIDD_BUSY,          // The driver is starting, or the display is changing:
                        // try again in a moment.
    PIDD_NOT_SHOWN,     // Windows didn't show the display that way in time.
    PIDD_OTHER_GPU,     // The display is drawn on another GPU than your device.
    PIDD_NOT_SHARED,    // The driver can't share the display's pictures, as
                        // the GPU's own driver has it. Duplicate instead.
    PIDD_PROTECTED,     // Windows protects the picture from being copied. The
                        // next may be another.
    PIDD_FAILED         // Windows refused something: GetLastError() says what,
                        // a Win32 error or an HRESULT.
} pidd_result;

// The result in a few words, for a log.
PIDD_API const char *pidd_text(pidd_result result) PIDD_NOEXCEPT;

// ---- Displays ----

// The driver, open. Any thread may use it; those that add and change displays
// one at a time.
typedef struct pidd_driver pidd_driver;

typedef struct pidd_display {
    // 0 to 15, as `vdd` and ParsecDisplay count them.
    int index;
    // Added through this pidd_driver, for this program: it goes when the
    // driver is closed, or the program ends, however it does.
    int yours;
    // On the desktop now. Without it, only the mode below holds, and it's the
    // one the display would have.
    int shown;
    // The display's name to GDI and DXGI, \\.\DISPLAYn.
    wchar_t device[32];
    // Its top left on the desktop.
    int x, y;
    // The monitor's own mode, whether it's turned or not.
    unsigned width, height, hz;
    // How far it's turned, in quarters clockwise, 0 to 3.
    int turned;
    // 1 with HDR on, 0 with HDR off, -1 where Windows offers none.
    int hdr;
    // The monitor as QueryDisplayConfig names it.
    LUID adapter;
    unsigned target;
    // The GPU Windows draws it on, zero until it has: make your D3D11 device on
    // this one. The display is listed under it by DXGI too.
    LUID gpu;
} pidd_display;

// The display stays until someone removes it or the driver stops, whatever
// becomes of the program that added it.
#define PIDD_KEEP 1
// The display is to have the plan's index, and no other.
#define PIDD_AT_INDEX 2

typedef struct pidd_plan {
    // 640 x 480 to 7680 x 4320, at 24 to 480 Hz, whole hertz.
    unsigned width, height, hz;
    // The name its monitor shows: 1 to 13 characters of plain ASCII, no space
    // at either end. NULL for the driver's own.
    const char *name;
    // Any of PIDD_KEEP and PIDD_AT_INDEX. Without them the display is this
    // program's, and has the first index that's free.
    unsigned flags;
    // Which index, by PIDD_AT_INDEX. The same index and name are the same
    // monitor to Windows, which remembers its scale and place by them.
    int index;
} pidd_plan;

// Windows lets a virtual display's refresh signal fall asleep while no program
// waits for it, and then the whole desktop can stand still for up to a second.
// So a thread waits for the refresh of each display you add, until it goes, and
// of each whose frames you read, for as long as you do.

// Open the driver. **An open driver holds up its own update**, so this one
// closes itself when Windows asks for the device back: your displays go, and
// every call after says PIDD_GONE.
PIDD_API pidd_result pidd_open(pidd_driver **driver) PIDD_NOEXCEPT;
// Close it. The displays added through it for this program go.
PIDD_API void pidd_close(pidd_driver *driver) PIDD_NOEXCEPT;

// Every display the driver has, whoever added it. `displays` is room for
// PIDD_MAX_DISPLAYS of them.
PIDD_API pidd_result pidd_list(pidd_driver *driver, pidd_display *displays,
                               int *count) PIDD_NOEXCEPT;
// The driver's display at \\.\DISPLAYn. PIDD_NO_DISPLAY for any other.
PIDD_API pidd_result pidd_find(pidd_driver *driver, const wchar_t *device,
                               pidd_display *display) PIDD_NOEXCEPT;

// What follows changes the desktop: call it in the session of who's signed in,
// and while the lock screen or an elevation prompt is up from a thread on that
// desktop (OpenInputDesktop, SetThreadDesktop), as for duplicating it.

// Add a display, and wait until Windows shows it at its mode, three seconds
// at most. Where it fails, no display is left behind.
PIDD_API pidd_result pidd_add(pidd_driver *driver, const pidd_plan *plan,
                              pidd_display *display) PIDD_NOEXCEPT;
// Give a display another mode, and wait for it. A mode it doesn't list yet
// takes it off the desktop for a moment. `display` may be NULL.
//
// A display that ParsecDisplay or `vdd` brings back when Windows starts comes
// back as they left it, whatever is done to it by this and pidd_remove.
PIDD_API pidd_result pidd_set_mode(pidd_driver *driver, int index, unsigned width,
                                   unsigned height, unsigned hz,
                                   pidd_display *display) PIDD_NOEXCEPT;
// Turn a display's HDR on or off, as Windows' Settings does. The driver's
// displays have HDR from Windows 11 23H2; PIDD_BAD_ARGUMENT where they don't.
PIDD_API pidd_result pidd_set_hdr(pidd_driver *driver, int index, int on) PIDD_NOEXCEPT;
// Remove a display, and wait until it's off the desktop.
PIDD_API pidd_result pidd_remove(pidd_driver *driver, int index) PIDD_NOEXCEPT;

// ---- Direct frames ----
//
// The pictures are Windows' own buffers, shared by the driver, which waits for
// nobody: **Windows draws in a picture's buffer again two pictures later**, in
// 16 ms at 120 Hz. So use a picture at once, and once the GPU has done with
// it, ask whether it was still whole. pidd_frames_copy does both.
//
// They show all that's on the display, the lock screen and elevation prompts
// too, so at first administrators' programs alone may read them, and any other
// once an administrator allows it: `vdd frames all`, or ParsecDisplay's
// settings. PIDD_DENIED from pidd_frames_open says to use desktop duplication.

// A display's frames, for one thread at a time: the one your device's
// immediate context is used on.
typedef struct pidd_frames pidd_frames;

typedef struct pidd_picture {
    // On your device, and not yours: read it, don't draw on it, don't release
    // it. Good until the next take. NULL where the frames were opened without
    // a device. What you ask of the GPU with it waits until it's drawn.
    ID3D11Texture2D *texture;
    // **Any of these may change from one picture to the next**, as when HDR is
    // turned on. BGRA8 in sRGB with HDR off; with it on, or Windows managing
    // the colours, RGBA16F in scRGB, linear and 1.0 being 80 nits, or RGB10A2
    // in HDR10.
    DXGI_FORMAT format;
    DXGI_COLOR_SPACE_TYPE color_space;
    // In the monitor's own sides, however it's turned.
    unsigned width, height;
    // The white of what isn't HDR, in nits: 80 with HDR off.
    unsigned sdr_white;
    // Where has_hdr10 is set, a program gave HDR10 metadata for the picture and
    // Windows passed it on, which 11 24H2 doesn't.
    int has_hdr10;
    DXGI_HDR_METADATA_HDR10 hdr10;
    // When the driver was handed it, and when it's due on the display, by
    // QueryPerformanceCounter.
    LONGLONG taken, due;
    // The display's refresh rate, as a fraction.
    unsigned refresh_numerator, refresh_denominator;
    // The GPU it's on, the only one that can open its buffer.
    LUID gpu;
    // Windows' own number for the picture: one skipped is a picture the
    // display never got.
    unsigned frame;
    // For a reader of its own, as by Direct3D 12: the buffer that holds it and
    // the swapchain it's from (pidd_frames_handle), and the value the
    // swapchain's fence has once it's drawn.
    unsigned long long buffer, swapchain, sequence;
    // It's whole while the latest picture's sequence is below this.
    unsigned long long whole_until;
} pidd_picture;

typedef struct pidd_pointer {
    // Windows draws the pointer into the pictures: nothing below holds.
    int in_picture;
    int visible;
    // Its shape's top left on the picture, in whose sides it is: on a turned
    // display its place, its shape and its hot spot are turned as the picture
    // is, where desktop duplication has them upright.
    int x, y;
    // Another number each time a shape is set, even the same one.
    unsigned shape;
    // As desktop duplication describes it. Type is COLOR or MASKED_COLOR:
    // Windows makes a two-colour pointer into the second.
    DXGI_OUTDUPL_POINTER_SHAPE_INFO info;
    // The white to draw it at over an HDR picture, in nits.
    unsigned sdr_white;
} pidd_pointer;

// Read the frames of the display at `index`, on `device`, which must be on the
// display's GPU and support ID3D11Device5 (Windows 10 1703). With NULL there
// are no textures, for a reader that opens the buffers itself. The driver may
// be closed after, where no display of this program's needs it open.
PIDD_API pidd_result pidd_frames_open(pidd_driver *driver, int index, ID3D11Device *device,
                                      pidd_frames **frames) PIDD_NOEXCEPT;
PIDD_API void pidd_frames_close(pidd_frames *frames) PIDD_NOEXCEPT;

// What to wait for: a picture, a change of the pointer, or either.
#define PIDD_PICTURE 1
#define PIDD_POINTER 2
// Wait for `what` till there's one you weren't told of: PIDD_OK, which says so
// once, so take it then. After `milliseconds` PIDD_NOTHING, as a still desktop
// has none, or PIDD_DARK. For long, that says the last picture is no longer
// what's shown.
PIDD_API pidd_result pidd_frames_wait(pidd_frames *frames, unsigned what,
                                      DWORD milliseconds) PIDD_NOEXCEPT;

// The display's latest picture. PIDD_NOTHING where you took it already, or
// there's none yet.
PIDD_API pidd_result pidd_frames_take(pidd_frames *frames,
                                      pidd_picture *picture) PIDD_NOEXCEPT;

// Whether the picture is still whole. **True only of what the GPU has done by
// now**: asked right after your work is queued, it says nothing of when that
// work runs. Where it's 0, the next take gives you the latest again.
PIDD_API int pidd_frames_whole(pidd_frames *frames, const pidd_picture *picture) PIDD_NOEXCEPT;
// Wait until the GPU has done all you asked of the device, then the same:
// PIDD_OK, or PIDD_LATE. For your own shader: draw, then this.
PIDD_API pidd_result pidd_frames_done(pidd_frames *frames,
                                      const pidd_picture *picture) PIDD_NOEXCEPT;
// Copy the picture into a texture of yours, of its size and format, and wait:
// PIDD_OK, or PIDD_LATE. PIDD_BAD_ARGUMENT for another size or format, for an
// array, and for more than one mip or sample: into those Direct3D copies
// nothing, in silence. Into an array's slice, copy it yourself, then call
// pidd_frames_done.
PIDD_API pidd_result pidd_frames_copy(pidd_frames *frames, const pidd_picture *picture,
                                      ID3D11Texture2D *into) PIDD_NOEXCEPT;

// The pointer, where more was said of it since you last asked; else
// PIDD_NOTHING.
PIDD_API pidd_result pidd_frames_pointer(pidd_frames *frames,
                                         pidd_pointer *pointer) PIDD_NOEXCEPT;
// The pixels of the shape a pointer names, info.Pitch * info.Height bytes of
// BGRA. PIDD_LATE where another was set since: ask for the pointer again.
PIDD_API pidd_result pidd_frames_shape(pidd_frames *frames, const pidd_pointer *pointer,
                                       void *pixels, size_t size) PIDD_NOEXCEPT;

// ---- Direct frames without a Direct3D 11 device ----

typedef enum pidd_object {
    PIDD_BUFFER, // By pidd_picture.buffer: the texture that holds pictures.
    PIDD_FENCE   // By pidd_picture.swapchain: the fence of their drawing.
} pidd_object;
// A handle to read one by, for a reader of its own: ID3D12Device's
// OpenSharedHandle takes it. Open each once, and close the handle after with
// CloseHandle. PIDD_GONE where the driver shares it no more: take the latest.
PIDD_API pidd_result pidd_frames_handle(pidd_frames *frames, pidd_object object,
                                        unsigned long long number,
                                        HANDLE *handle) PIDD_NOEXCEPT;
// Whether the buffer of that number is still shared. **Let go of one that
// isn't**: it holds its memory while it's open.
PIDD_API int pidd_frames_shares(pidd_frames *frames, unsigned long long buffer) PIDD_NOEXCEPT;

#ifdef __cplusplus
}
#endif

#endif // PARSEC_IDD_H

// ---------------------------------------------------------------------------

#if defined(PARSEC_IDD_IMPLEMENTATION) && !defined(PARSEC_IDD_IMPLEMENTED)
#define PARSEC_IDD_IMPLEMENTED

#if _WIN32_WINNT < 0x0A00
#error "parsec-idd.h needs _WIN32_WINNT at 0x0A00 or more where it's implemented"
#endif

#include <cfgmgr32.h>
#include <d3d11_4.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#ifdef _MSC_VER
#include <intrin.h>
#pragma comment(lib, "cfgmgr32.lib")
#pragma comment(lib, "user32.lib")
#endif

// Direct3D's methods, called the way each language does.
#ifdef __cplusplus
#define PIDD__CALL(object, method, ...) (object)->method(__VA_ARGS__)
#define PIDD__CALL0(object, method) (object)->method()
#define PIDD__ID(id) (id)
#else
#define PIDD__CALL(object, method, ...) (object)->lpVtbl->method((object), __VA_ARGS__)
#define PIDD__CALL0(object, method) (object)->lpVtbl->method(object)
#define PIDD__ID(id) (&(id))
#endif
#define PIDD__RELEASE(object) PIDD__CALL0(object, Release)

// The driver's requests. Their numbers, lengths and meanings stay.
#define PIDD__PROTOCOL 2
#define PIDD__IOCTL_VERSION 0x22E004
#define PIDD__IOCTL_PLUG 0x22E008
#define PIDD__IOCTL_UNPLUG 0x22E00C
#define PIDD__IOCTL_LIST 0x22E010
#define PIDD__IOCTL_REPLUG 0x22E014
#define PIDD__IOCTL_FRAMES 0x22E01C
#define PIDD__IN_USE 1
#define PIDD__OWNED 2
#define PIDD__SWAPCHAIN 4
#define PIDD__ANY_SLOT 0xFFFFFFFFu
#define PIDD__STEM 64
#define PIDD__NAME 128

// Where what the driver shares is named, to Windows' calls and to the kernel.
#ifndef PIDD__GLOBAL
#define PIDD__GLOBAL L"Global\\"
#define PIDD__FOLDER L"\\BaseNamedObjects\\"
#endif

// The section a display's frames are published in, in words of eight bytes.
#define PIDD__FRAMES_VERSION 1
#define PIDD__SECTION_BYTES 270336
#define PIDD__MAGIC 0x736d726664646970ULL
#define PIDD__W_MONITOR 8
#define PIDD__W_PICTURE 32
#define PIDD__W_POINTER 160
#define PIDD__W_SHAPE 512
// The picture's part.
#define PIDD__P_PUBLISHED 0
#define PIDD__P_MONITOR 1
#define PIDD__P_GENERATION 2
#define PIDD__P_RENDER 3
#define PIDD__P_REFRESH 4
#define PIDD__P_SEQUENCE 5
#define PIDD__P_BUFFER 6
#define PIDD__P_WHOLE_UNTIL 7
#define PIDD__P_FRAME 8
#define PIDD__P_TAKEN 9
#define PIDD__P_DUE 10
#define PIDD__P_SIZE 11
#define PIDD__P_FORMAT 12
#define PIDD__P_WHITE 13
#define PIDD__P_HDR10 14
#define PIDD__P_BUFFERS 32
#define PIDD__MAX_BUFFERS 16
#define PIDD__P_WORDS (PIDD__P_BUFFERS + PIDD__MAX_BUFFERS)
#define PIDD__PROTECTED 1
#define PIDD__HAS_HDR10 2
#define PIDD__REFUSED 4
// The pointer's.
#define PIDD__C_PUBLISHED 0
#define PIDD__C_FLAGS 1
#define PIDD__C_PLACE 2
#define PIDD__C_SHAPE 3
#define PIDD__C_SIZE 4
#define PIDD__C_PITCH 5
#define PIDD__C_HOT 6
#define PIDD__C_WORDS 7
#define PIDD__HARDWARE 1
#define PIDD__VISIBLE 2
#define PIDD__PLACED 4

#define PIDD__HIGH(word) ((unsigned)((word) >> 32))
#define PIDD__LOW(word) ((unsigned)(word))

// How long a call waits for Windows, in milliseconds; how long Windows has to
// light a new display by itself; and how long a mode has to stay.
#define PIDD__BOUND 3000
#define PIDD__BY_ITSELF 400
#define PIDD__SETTLED 300
// How long a wait goes on without a look at the section.
#define PIDD__SLICE 100
// How long the GPU has to do with a picture before it's taken to hang.
#define PIDD__GPU 1000

static const GUID pidd__interface = {
    0x63001ed0, 0x7f89, 0x4eb2, {0x9e, 0x35, 0xed, 0x7b, 0x47, 0x13, 0x16, 0xab}};
static const GUID pidd__device5 = {
    0x8ffde202, 0xa0e7, 0x45df, {0x9e, 0x01, 0xe8, 0x37, 0x80, 0x1b, 0x5e, 0xa0}};
static const GUID pidd__context4 = {
    0x917600da, 0xf58c, 0x4c33, {0x98, 0xd8, 0x3e, 0x15, 0xb3, 0x90, 0xfa, 0x24}};
static const GUID pidd__fence = {
    0xaffde9d1, 0x1df7, 0x4bb7, {0x8a, 0x34, 0x0f, 0x46, 0x25, 0x1d, 0xab, 0x80}};
static const GUID pidd__texture2d = {
    0x6f15aaf2, 0xd208, 0x4e89, {0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c}};
static const GUID pidd__dxgi_device = {
    0x54ec77fa, 0x1377, 0x44e6, {0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c}};

typedef struct pidd__version {
    DWORD length, version, displays;
} pidd__version;

typedef struct pidd__plug {
    DWORD length, width, height, hz, keep, flags, slot;
    char name[16];
} pidd__plug;

typedef struct pidd__plugged {
    DWORD length, slot, target;
    LUID adapter;
} pidd__plugged;

typedef struct pidd__unplug {
    DWORD length, slot;
} pidd__unplug;

typedef struct pidd__replug {
    DWORD length, slot, width, height, hz;
    char name[16];
} pidd__replug;

typedef struct pidd__entry {
    DWORD slot, flags, width, height, hz, target;
    LUID adapter, gpu;
    unsigned long long pictures;
    char name[16];
} pidd__entry;

typedef struct pidd__entries {
    DWORD length, count;
    pidd__entry entry[PIDD_MAX_DISPLAYS];
} pidd__entries;

typedef struct pidd__ask_frames {
    DWORD length, target;
    LUID adapter;
} pidd__ask_frames;

typedef struct pidd__channel {
    DWORD length, version, size, section;
    unsigned long long monitor;
    wchar_t stem[PIDD__STEM];
} pidd__channel;

typedef char pidd__sizes[(sizeof(pidd__version) == 12 && sizeof(pidd__plug) == 44 &&
                          sizeof(pidd__plugged) == 20 && sizeof(pidd__unplug) == 8 &&
                          sizeof(pidd__replug) == 36 && sizeof(pidd__entries) == 1032 &&
                          sizeof(pidd__ask_frames) == 16 && sizeof(pidd__channel) == 152)
                             ? 1
                             : -1];

PIDD_API const char *pidd_text(pidd_result result) PIDD_NOEXCEPT
{
    static const char *const texts[] = {
        "done",
        "nothing new",
        "Windows isn't drawing the display",
        "drawn over meanwhile",
        "the driver isn't installed",
        "the driver is of another version",
        "not allowed",
        "the display or the driver is gone",
        "no such display",
        "another program's display",
        "no room for another display",
        "an argument that won't do",
        "busy, try again",
        "Windows didn't show the display that way",
        "the display is on another GPU",
        "the display's pictures can't be shared",
        "the picture is protected",
        "Windows refused",
    };
    return (unsigned)result < sizeof texts / sizeof *texts ? texts[result] : "?";
}

// ---- The driver ----

struct pidd_driver {
    SRWLOCK lock;
    HANDLE device;
    HCMNOTIFICATION notification;
    // What keeps each display added through this handle awake, by its index.
    struct pidd__awake *awake[PIDD_MAX_DISPLAYS];
};

static void pidd__let_sleep(struct pidd__awake *awake);

static pidd_result pidd__failed(DWORD error)
{
    SetLastError(error);
    return PIDD_FAILED;
}

static double pidd__now(void)
{
    LARGE_INTEGER now, second;
    QueryPerformanceCounter(&now);
    QueryPerformanceFrequency(&second);
    return (double)now.QuadPart * 1000.0 / (double)second.QuadPart;
}

static int pidd__same(LUID a, LUID b)
{
    return a.LowPart == b.LowPart && a.HighPart == b.HighPart;
}

static void pidd__let_go(pidd_driver *driver)
{
    if (driver->device != INVALID_HANDLE_VALUE) {
        CloseHandle(driver->device);
        driver->device = INVALID_HANDLE_VALUE;
    }
}

// Windows asks for the device back, or says it went: the handle is closed
// before this returns, or the driver's update would wait for a restart.
static DWORD CALLBACK pidd__notified(HCMNOTIFICATION notification, PVOID context,
                                     CM_NOTIFY_ACTION action, PCM_NOTIFY_EVENT_DATA data,
                                     DWORD size)
{
    pidd_driver *driver = (pidd_driver *)context;
    (void)notification;
    (void)data;
    (void)size;
    if (action == CM_NOTIFY_ACTION_DEVICEQUERYREMOVE ||
        action == CM_NOTIFY_ACTION_DEVICEREMOVEPENDING ||
        action == CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE) {
        AcquireSRWLockExclusive(&driver->lock);
        pidd__let_go(driver);
        ReleaseSRWLockExclusive(&driver->lock);
    }
    return ERROR_SUCCESS;
}

// One request, its answer `out_size` bytes long.
static pidd_result pidd__ask(pidd_driver *driver, DWORD code, const void *in, DWORD in_size,
                             void *out, DWORD out_size)
{
    pidd_result result = PIDD_GONE;
    DWORD got = 0, error = ERROR_SUCCESS;
    AcquireSRWLockExclusive(&driver->lock);
    if (driver->device != INVALID_HANDLE_VALUE) {
        if (DeviceIoControl(driver->device, code, (void *)in, in_size, out, out_size, &got,
                            NULL)) {
            result = got == out_size ? PIDD_OK : PIDD_OTHER_VERSION;
        } else {
            error = GetLastError();
            switch (error) {
            case ERROR_ACCESS_DENIED: result = PIDD_NOT_YOURS; break;
            case ERROR_NO_SYSTEM_RESOURCES: result = PIDD_FULL; break;
            case ERROR_BUSY:
            case ERROR_BAD_COMMAND: result = PIDD_BUSY; break;
            case ERROR_INVALID_PARAMETER: result = PIDD_NO_DISPLAY; break;
            case ERROR_NOT_SUPPORTED: result = PIDD_BAD_ARGUMENT; break;
            case ERROR_INVALID_FUNCTION: result = PIDD_OTHER_VERSION; break;
            case ERROR_DRIVER_PROCESS_TERMINATED:
                // The handle reaches nothing any more, not even a new driver.
                pidd__let_go(driver);
                result = PIDD_GONE;
                break;
            default: result = PIDD_FAILED; break;
            }
        }
    }
    ReleaseSRWLockExclusive(&driver->lock);
    SetLastError(error);
    return result;
}

PIDD_API pidd_result pidd_open(pidd_driver **opened) PIDD_NOEXCEPT
{
    pidd_driver *driver;
    wchar_t *path = NULL;
    ULONG length = 0;
    CONFIGRET said;
    CM_NOTIFY_FILTER filter;
    pidd__version version;
    pidd_result result;
    HANDLE device;

    *opened = NULL;
    said = CM_Get_Device_Interface_List_SizeW(&length, (LPGUID)&pidd__interface, NULL,
                                              CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
    if (said == CR_SUCCESS && length > 1) {
        path = (wchar_t *)calloc(length, sizeof *path);
    }
    if (!path) {
        return PIDD_NOT_INSTALLED;
    }
    said = CM_Get_Device_Interface_ListW((LPGUID)&pidd__interface, NULL, path, length,
                                         CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
    if (said != CR_SUCCESS || !path[0]) {
        free(path);
        return PIDD_NOT_INSTALLED;
    }
    device = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                         NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    free(path);
    if (device == INVALID_HANDLE_VALUE) {
        return GetLastError() == ERROR_ACCESS_DENIED ? PIDD_DENIED : PIDD_NOT_INSTALLED;
    }
    driver = (pidd_driver *)calloc(1, sizeof *driver);
    if (!driver) {
        CloseHandle(device);
        return pidd__failed(ERROR_OUTOFMEMORY);
    }
    InitializeSRWLock(&driver->lock);
    driver->device = device;
    memset(&filter, 0, sizeof filter);
    filter.cbSize = sizeof filter;
    filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE;
    filter.u.DeviceHandle.hTarget = device;
    said = CM_Register_Notification(&filter, driver, pidd__notified, &driver->notification);
    if (said != CR_SUCCESS) {
        // One that can't follow its driver is not kept.
        driver->notification = NULL;
        pidd_close(driver);
        return pidd__failed(CM_MapCrToWin32Err(said, ERROR_GEN_FAILURE));
    }
    result = pidd__ask(driver, PIDD__IOCTL_VERSION, NULL, 0, &version, sizeof version);
    if (result == PIDD_OK && version.version != PIDD__PROTOCOL) {
        result = PIDD_OTHER_VERSION;
    }
    if (result != PIDD_OK) {
        pidd_close(driver);
        return result;
    }
    *opened = driver;
    return PIDD_OK;
}

PIDD_API void pidd_close(pidd_driver *driver) PIDD_NOEXCEPT
{
    int at;
    if (driver) {
        // Waits for a notification on its way, which uses the driver.
        if (driver->notification) {
            CM_Unregister_Notification(driver->notification);
        }
        pidd__let_go(driver);
        for (at = 0; at < PIDD_MAX_DISPLAYS; at++) {
            pidd__let_sleep(driver->awake[at]);
        }
        free(driver);
    }
}

// ---- What Windows shows ----

typedef struct pidd__config {
    DISPLAYCONFIG_PATH_INFO *paths;
    DISPLAYCONFIG_MODE_INFO *modes;
    UINT32 path_count, mode_count;
} pidd__config;

static void pidd__forget(pidd__config *config)
{
    free(config->paths);
    free(config->modes);
    memset(config, 0, sizeof *config);
}

// The display configuration, to be forgotten; 0 where this session can't see
// the desktop.
static int pidd__query(UINT32 flags, pidd__config *config)
{
    int attempt;
    memset(config, 0, sizeof *config);
    // It can grow between the two calls.
    for (attempt = 0; attempt < 4; attempt++) {
        LONG error;
        if (GetDisplayConfigBufferSizes(flags, &config->path_count, &config->mode_count)) {
            break;
        }
        config->paths = (DISPLAYCONFIG_PATH_INFO *)calloc(config->path_count + 1,
                                                          sizeof *config->paths);
        config->modes = (DISPLAYCONFIG_MODE_INFO *)calloc(config->mode_count + 1,
                                                          sizeof *config->modes);
        if (!config->paths || !config->modes) {
            break;
        }
        error = QueryDisplayConfig(flags, &config->path_count, config->paths,
                                   &config->mode_count, config->modes, NULL);
        if (error == ERROR_SUCCESS) {
            return 1;
        }
        pidd__forget(config);
        if (error != ERROR_INSUFFICIENT_BUFFER) {
            break;
        }
    }
    pidd__forget(config);
    return 0;
}

static int pidd__to(const DISPLAYCONFIG_PATH_INFO *path, LUID adapter, UINT32 target)
{
    return pidd__same(path->targetInfo.adapterId, adapter) && path->targetInfo.id == target;
}

// A path's request or change, for its monitor.
static void pidd__head(DISPLAYCONFIG_DEVICE_INFO_HEADER *head, int type, size_t size,
                       const DISPLAYCONFIG_PATH_INFO *path)
{
    head->type = (DISPLAYCONFIG_DEVICE_INFO_TYPE)type;
    head->size = (UINT32)size;
    head->adapterId = path->targetInfo.adapterId;
    head->id = path->targetInfo.id;
}

// Windows 11 24H2's two calls about HDR, which older headers lack.
typedef struct pidd__color_info2 {
    DISPLAYCONFIG_DEVICE_INFO_HEADER head;
    UINT32 flags, encoding, bits, mode;
} pidd__color_info2;

typedef struct pidd__color_value {
    DISPLAYCONFIG_DEVICE_INFO_HEADER head;
    UINT32 value;
} pidd__color_value;

// 1 with HDR on, 0 off, -1 not offered; `newer` where Windows has 24H2's calls.
static int pidd__hdr_of(const DISPLAYCONFIG_PATH_INFO *path, int *newer)
{
    pidd__color_info2 info;
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO before;
    memset(&info, 0, sizeof info);
    pidd__head(&info.head, 15, sizeof info, path);
    *newer = DisplayConfigGetDeviceInfo(&info.head) == ERROR_SUCCESS;
    if (*newer) {
        return (info.flags & 0x10) ? (info.flags & 0x20) != 0 : -1;
    }
    memset(&before, 0, sizeof before);
    pidd__head(&before.header, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, sizeof before,
               path);
    if (DisplayConfigGetDeviceInfo(&before.header) != ERROR_SUCCESS ||
        (before.value & 0x9) != 0x1) {
        return -1;
    }
    // On, and not as wide colour alone.
    return (before.value & 0x6) == 0x2;
}

// Fill in where and how Windows shows the monitor: 0 where it doesn't.
static int pidd__shown(LUID adapter, UINT32 target, pidd_display *display)
{
    pidd__config config;
    UINT32 at;
    int shown = 0, newer;
    if (!pidd__query(QDC_ONLY_ACTIVE_PATHS, &config)) {
        return 0;
    }
    for (at = 0; at < config.path_count && !shown; at++) {
        const DISPLAYCONFIG_PATH_INFO *path = &config.paths[at];
        UINT32 mode = path->sourceInfo.modeInfoIdx;
        DISPLAYCONFIG_RATIONAL rate = path->targetInfo.refreshRate;
        DISPLAYCONFIG_SOURCE_DEVICE_NAME name;
        if (!(path->flags & DISPLAYCONFIG_PATH_ACTIVE) || !pidd__to(path, adapter, target) ||
            mode >= config.mode_count ||
            config.modes[mode].infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) {
            continue;
        }
        memset(&name, 0, sizeof name);
        name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        name.header.size = sizeof name;
        name.header.adapterId = path->sourceInfo.adapterId;
        name.header.id = path->sourceInfo.id;
        if (DisplayConfigGetDeviceInfo(&name.header) != ERROR_SUCCESS) {
            // It went since the query.
            continue;
        }
        memcpy(display->device, name.viewGdiDeviceName, sizeof display->device);
        display->device[31] = 0;
        display->x = config.modes[mode].sourceMode.position.x;
        display->y = config.modes[mode].sourceMode.position.y;
        display->width = config.modes[mode].sourceMode.width;
        display->height = config.modes[mode].sourceMode.height;
        display->hz = rate.Denominator
                          ? (rate.Numerator + rate.Denominator / 2) / rate.Denominator
                          : 0;
        display->turned = path->targetInfo.rotation > DISPLAYCONFIG_ROTATION_IDENTITY
                              ? (int)path->targetInfo.rotation - 1
                              : 0;
        display->hdr = pidd__hdr_of(path, &newer);
        display->shown = shown = 1;
    }
    pidd__forget(&config);
    return shown;
}

// The monitor's device, the same whichever adapter's path it's on.
static int pidd__monitor(const DISPLAYCONFIG_PATH_INFO *path, wchar_t device[128])
{
    DISPLAYCONFIG_TARGET_DEVICE_NAME name;
    memset(&name, 0, sizeof name);
    pidd__head(&name.header, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, sizeof name, path);
    if (DisplayConfigGetDeviceInfo(&name.header) != ERROR_SUCCESS || !name.monitorDevicePath[0]) {
        return 0;
    }
    memcpy(device, name.monitorDevicePath, 128 * sizeof *device);
    device[127] = 0;
    return 1;
}

// The monitor's device, by its target, whether it's shown or not.
static int pidd__connected(const pidd__config *all, LUID adapter, UINT32 target,
                           wchar_t device[128])
{
    UINT32 at;
    for (at = 0; at < all->path_count; at++) {
        if (pidd__to(&all->paths[at], adapter, target) &&
            all->paths[at].targetInfo.targetAvailable) {
            return pidd__monitor(&all->paths[at], device);
        }
    }
    return 0;
}

// Whether Windows lit the monitor as a copy of another, as Windows 10 does
// with one it hasn't seen beside the others.
static int pidd__is_copy(LUID adapter, UINT32 target)
{
    pidd__config all, active;
    wchar_t ours[128], theirs[128];
    int copy = 0;
    UINT32 at;
    if (!pidd__query(QDC_ALL_PATHS, &all)) {
        return 0;
    }
    if (pidd__connected(&all, adapter, target, ours) &&
        pidd__query(QDC_ONLY_ACTIVE_PATHS, &active)) {
        for (at = 0; at < active.path_count && !copy; at++) {
            copy = !pidd__to(&active.paths[at], adapter, target) &&
                   pidd__monitor(&active.paths[at], theirs) && !wcscmp(ours, theirs);
        }
        pidd__forget(&active);
    }
    pidd__forget(&all);
    return copy;
}

// Light the monitor beside `before`, or beside what's lit now where that's
// empty, on a source of its adapter's nothing uses: Windows picks its place.
static LONG pidd__light(LUID adapter, UINT32 target, const pidd__config *before)
{
    pidd__config all, now;
    DISPLAYCONFIG_PATH_INFO *paths, *found = NULL;
    const pidd__config *base = before;
    wchar_t ours[128], theirs[128];
    int known;
    UINT32 at, other, count = 0;
    LONG error = ERROR_GEN_FAILURE;
    memset(&now, 0, sizeof now);
    if (!pidd__query(QDC_ALL_PATHS, &all)) {
        return error;
    }
    if (!before->paths) {
        base = pidd__query(QDC_ONLY_ACTIVE_PATHS, &now) ? &now : NULL;
    }
    paths = base ? (DISPLAYCONFIG_PATH_INFO *)calloc(base->path_count + 1, sizeof *paths) : NULL;
    if (paths) {
        known = pidd__connected(&all, adapter, target, ours);
        for (at = 0; at < base->path_count; at++) {
            const DISPLAYCONFIG_PATH_INFO *path = &base->paths[at];
            if (!pidd__to(path, adapter, target) &&
                !(known && pidd__monitor(path, theirs) && !wcscmp(ours, theirs))) {
                paths[count++] = *path;
            }
        }
        for (at = 0; at < all.path_count; at++) {
            DISPLAYCONFIG_PATH_INFO *path = &all.paths[at];
            int used = !pidd__to(path, adapter, target) ||
                       !pidd__same(path->sourceInfo.adapterId, adapter);
            for (other = 0; other < count && !used; other++) {
                used = pidd__same(paths[other].sourceInfo.adapterId, adapter) &&
                       paths[other].sourceInfo.id == path->sourceInfo.id;
            }
            if (!used && (!found || path->sourceInfo.id < found->sourceInfo.id)) {
                found = path;
            }
        }
        if (found) {
            paths[count] = *found;
            paths[count].flags = DISPLAYCONFIG_PATH_ACTIVE;
            paths[count].sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            paths[count].targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            count++;
            // Not saved: a layout only virtual displays make up would hold
            // the next start waiting for them.
            error = SetDisplayConfig(count, paths, base->mode_count, base->modes,
                                     SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG |
                                         SDC_ALLOW_CHANGES);
        }
        free(paths);
    }
    pidd__forget(&now);
    pidd__forget(&all);
    return error;
}

static void pidd__devmode(DEVMODEW *mode)
{
    memset(mode, 0, sizeof *mode);
    mode->dmSize = sizeof *mode;
}

// A mode's sides as GDI has them: traded while the display is on its side.
static void pidd__sides(const wchar_t *device, unsigned *width, unsigned *height)
{
    DEVMODEW now;
    pidd__devmode(&now);
    if (EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &now) &&
        (now.dmDisplayOrientation == DMDO_90 || now.dmDisplayOrientation == DMDO_270)) {
        unsigned side = *width;
        *width = *height;
        *height = side;
    }
}

static int pidd__offers(const wchar_t *device, unsigned width, unsigned height, unsigned hz)
{
    DEVMODEW mode;
    DWORD at;
    pidd__sides(device, &width, &height);
    pidd__devmode(&mode);
    for (at = 0; EnumDisplaySettingsW(device, at, &mode); at++) {
        if (mode.dmPelsWidth == width && mode.dmPelsHeight == height &&
            mode.dmDisplayFrequency == hz) {
            return 1;
        }
    }
    return 0;
}

// Put a display at a mode, asked again until `until`: just after a monitor
// came, Windows can take a while to list its modes.
static int pidd__put(const wchar_t *device, unsigned width, unsigned height, unsigned hz,
                     double until)
{
    DEVMODEW mode;
    pidd__sides(device, &width, &height);
    pidd__devmode(&mode);
    mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
    mode.dmPelsWidth = width;
    mode.dmPelsHeight = height;
    mode.dmDisplayFrequency = hz;
    while (ChangeDisplaySettingsExW(device, &mode, NULL, 0, NULL) != DISP_CHANGE_SUCCESSFUL) {
        if (pidd__now() + 100 >= until) {
            return 0;
        }
        Sleep(100);
    }
    return 1;
}

static int pidd__is_at(const pidd_display *display, unsigned width, unsigned height, unsigned hz)
{
    return display->width == width && display->height == height && display->hz == hz;
}

// Wait until Windows shows the monitor, lighting it where Windows doesn't,
// and then has it at the mode, where one is given: what a layout remembered
// for it puts back a moment later is put right again.
static pidd_result pidd__show(LUID adapter, UINT32 target, const pidd__config *before,
                              unsigned width, unsigned height, unsigned hz, double until,
                              pidd_display *display)
{
    double by_itself = pidd__now() + PIDD__BY_ITSELF;
    while (!pidd__shown(adapter, target, display)) {
        if (pidd__now() >= by_itself || pidd__is_copy(adapter, target)) {
            LONG error = pidd__light(adapter, target, before);
            if (error != ERROR_SUCCESS) {
                SetLastError((DWORD)error);
                return PIDD_NOT_SHOWN;
            }
            while (!pidd__shown(adapter, target, display)) {
                if (pidd__now() >= until) {
                    return PIDD_NOT_SHOWN;
                }
                Sleep(20);
            }
            break;
        }
        Sleep(20);
    }
    while (width && !pidd__is_at(display, width, height, hz)) {
        double settled = pidd__now() + PIDD__SETTLED;
        // By the name it has now: Windows may have given its last one away.
        if (pidd__now() >= until ||
            (pidd__shown(adapter, target, display) &&
             !pidd__put(display->device, width, height, hz, until))) {
            return PIDD_NOT_SHOWN;
        }
        do {
            Sleep(20);
        } while (!(pidd__shown(adapter, target, display) &&
                   pidd__is_at(display, width, height, hz)) &&
                 pidd__now() < settled);
    }
    return PIDD_OK;
}

// ---- Keeping a display awake ----

// How long until a display that can't be waited for is tried again, as while
// it's off or its mode changes, in ms.
#define PIDD__AGAIN 250
// So many waits in a row, each over sooner than any display refreshes, in ms,
// wait for nothing: the display is tried again later.
#define PIDD__EARLY 16
#define PIDD__SOON 0.5

struct pidd__awake {
    HANDLE thread, stop;
    LUID adapter;
    UINT32 target;
};

// The kernel's calls, by types of our own: a program may have its header too.
typedef struct pidd__opened {
    LUID luid;
    UINT adapter;
} pidd__opened;

typedef struct pidd__refresh {
    UINT adapter, device, source;
} pidd__refresh;

typedef void (*pidd__call)(void);
typedef LONG(WINAPI *pidd__open_call)(pidd__opened *opened);
typedef LONG(WINAPI *pidd__wait_call)(const pidd__refresh *refresh);
typedef LONG(WINAPI *pidd__close_call)(const UINT *adapter);

#ifndef PIDD__KERNEL_CALL
// user32 has gdi32 loaded.
#define PIDD__KERNEL_CALL(name) \
    ((pidd__call)GetProcAddress(GetModuleHandleW(L"gdi32.dll"), name))
#endif

#ifndef PIDD__SOURCE_OF
#define PIDD__SOURCE_OF pidd__source_of
// Which of its adapter's pictures a monitor shows; 0 while it's off the
// desktop.
static int pidd__source_of(LUID adapter, UINT32 target, UINT *source)
{
    pidd__config config;
    UINT32 at;
    int found = 0;
    if (pidd__query(QDC_ONLY_ACTIVE_PATHS, &config)) {
        for (at = 0; at < config.path_count && !found; at++) {
            if (pidd__to(&config.paths[at], adapter, target)) {
                *source = config.paths[at].sourceInfo.id;
                found = 1;
            }
        }
    }
    pidd__forget(&config);
    return found;
}
#endif

// Wait for the display's every refresh, for nothing but to have waited.
static DWORD WINAPI pidd__stay_awake(LPVOID argument)
{
    const struct pidd__awake *awake = (const struct pidd__awake *)argument;
    pidd__open_call open = (pidd__open_call)PIDD__KERNEL_CALL("D3DKMTOpenAdapterFromLuid");
    pidd__wait_call wait =
        (pidd__wait_call)PIDD__KERNEL_CALL("D3DKMTWaitForVerticalBlankEvent");
    pidd__close_call close = (pidd__close_call)PIDD__KERNEL_CALL("D3DKMTCloseAdapter");
    if (!open || !wait || !close) {
        return 0;
    }
    do {
        pidd__opened opened;
        pidd__refresh refresh;
        memset(&opened, 0, sizeof opened);
        memset(&refresh, 0, sizeof refresh);
        opened.luid = awake->adapter;
        if (PIDD__SOURCE_OF(awake->adapter, awake->target, &refresh.source) &&
            open(&opened) >= 0) {
            int early = 0;
            refresh.adapter = opened.adapter;
            while (early < PIDD__EARLY &&
                   WaitForSingleObject(awake->stop, 0) == WAIT_TIMEOUT) {
                double asked = pidd__now();
                if (wait(&refresh) < 0) {
                    break;
                }
                early = pidd__now() - asked < PIDD__SOON ? early + 1 : 0;
            }
            close(&opened.adapter);
        }
    } while (WaitForSingleObject(awake->stop, PIDD__AGAIN) == WAIT_TIMEOUT);
    return 0;
}

// Keep a display awake till it's let sleep. NULL where there's no thread to be
// had, which is no reason to refuse the display.
static struct pidd__awake *pidd__keep_awake(LUID adapter, UINT32 target)
{
    struct pidd__awake *awake = (struct pidd__awake *)calloc(1, sizeof *awake);
    if (awake) {
        awake->adapter = adapter;
        awake->target = target;
        awake->stop = CreateEventW(NULL, TRUE, FALSE, NULL);
        if (awake->stop) {
            awake->thread = CreateThread(NULL, 0, pidd__stay_awake, awake, 0, NULL);
        }
        if (!awake->thread) {
            if (awake->stop) {
                CloseHandle(awake->stop);
            }
            free(awake);
            awake = NULL;
        }
    }
    return awake;
}

static void pidd__let_sleep(struct pidd__awake *awake)
{
    if (awake) {
        SetEvent(awake->stop);
        // Its last wait is over with the next refresh, or with the display.
        WaitForSingleObject(awake->thread, INFINITE);
        CloseHandle(awake->thread);
        CloseHandle(awake->stop);
        free(awake);
    }
}

// Have `awake` keep the driver's display at `index` awake, in place of what did.
static void pidd__awake_at(pidd_driver *driver, int index, struct pidd__awake *awake)
{
    struct pidd__awake *before;
    AcquireSRWLockExclusive(&driver->lock);
    before = driver->awake[index];
    driver->awake[index] = awake;
    ReleaseSRWLockExclusive(&driver->lock);
    pidd__let_sleep(before);
}

// ---- Displays ----

static int pidd__allowed(unsigned width, unsigned height, unsigned hz)
{
    return width >= 640 && width <= 7680 && height >= 480 && height <= 4320 && hz >= 24 &&
           hz <= 480;
}

// A name's field: 0 where it's none a display may have.
static int pidd__name(const char *name, char field[16])
{
    size_t length = name ? strlen(name) : 0, at;
    memset(field, 0, 16);
    if (!name) {
        return 1;
    }
    if (length < 1 || length > 13 || name[0] == ' ' || name[length - 1] == ' ') {
        return 0;
    }
    for (at = 0; at < length; at++) {
        if (name[at] < 0x20 || name[at] > 0x7e) {
            return 0;
        }
    }
    memcpy(field, name, length);
    return 1;
}

static pidd_result pidd__entry_at(pidd_driver *driver, int index, pidd__entry *entry)
{
    pidd__entries entries;
    pidd_result result =
        pidd__ask(driver, PIDD__IOCTL_LIST, NULL, 0, &entries, sizeof entries);
    if (result != PIDD_OK) {
        return result;
    }
    if (index < 0 || index >= PIDD_MAX_DISPLAYS ||
        !(entries.entry[index].flags & PIDD__IN_USE)) {
        return PIDD_NO_DISPLAY;
    }
    *entry = entries.entry[index];
    return PIDD_OK;
}

static void pidd__describe(const pidd__entry *entry, pidd_display *display)
{
    memset(display, 0, sizeof *display);
    display->index = (int)entry->slot;
    display->yours = (entry->flags & PIDD__OWNED) != 0;
    display->width = entry->width;
    display->height = entry->height;
    display->hz = entry->hz;
    display->hdr = -1;
    display->adapter = entry->adapter;
    display->target = entry->target;
    display->gpu = entry->gpu;
    pidd__shown(entry->adapter, entry->target, display);
}

// The display once Windows draws it, so its GPU is known.
static pidd_result pidd__drawn(pidd_driver *driver, int index, double until,
                               pidd_display *display)
{
    pidd__entry entry;
    pidd_result result;
    for (;;) {
        result = pidd__entry_at(driver, index, &entry);
        if (result != PIDD_OK) {
            return result;
        }
        if ((entry.flags & PIDD__SWAPCHAIN) || pidd__now() >= until) {
            break;
        }
        Sleep(10);
    }
    if (display) {
        pidd__describe(&entry, display);
    }
    return PIDD_OK;
}

PIDD_API pidd_result pidd_list(pidd_driver *driver, pidd_display *displays,
                               int *count) PIDD_NOEXCEPT
{
    pidd__entries entries;
    pidd_result result;
    int at;
    *count = 0;
    result = pidd__ask(driver, PIDD__IOCTL_LIST, NULL, 0, &entries, sizeof entries);
    for (at = 0; result == PIDD_OK && at < PIDD_MAX_DISPLAYS; at++) {
        if (entries.entry[at].flags & PIDD__IN_USE) {
            pidd__describe(&entries.entry[at], &displays[(*count)++]);
        }
    }
    return result;
}

PIDD_API pidd_result pidd_find(pidd_driver *driver, const wchar_t *device,
                               pidd_display *display) PIDD_NOEXCEPT
{
    pidd_display displays[PIDD_MAX_DISPLAYS];
    int count, at;
    pidd_result result = pidd_list(driver, displays, &count);
    if (result != PIDD_OK) {
        return result;
    }
    for (at = 0; at < count; at++) {
        if (displays[at].shown && !_wcsicmp(displays[at].device, device)) {
            *display = displays[at];
            return PIDD_OK;
        }
    }
    return PIDD_NO_DISPLAY;
}

static void pidd__unplug_at(pidd_driver *driver, DWORD slot)
{
    DWORD error = GetLastError();
    pidd__unplug unplug;
    unplug.length = sizeof unplug;
    unplug.slot = slot;
    pidd__ask(driver, PIDD__IOCTL_UNPLUG, &unplug, sizeof unplug, NULL, 0);
    SetLastError(error);
}

PIDD_API pidd_result pidd_add(pidd_driver *driver, const pidd_plan *plan,
                              pidd_display *display) PIDD_NOEXCEPT
{
    pidd__plug plug;
    pidd__plugged plugged;
    pidd__config before;
    pidd_result result;
    double until = pidd__now() + PIDD__BOUND;
    int at_index = (plan->flags & PIDD_AT_INDEX) != 0;
    memset(&plug, 0, sizeof plug);
    if (!pidd__allowed(plan->width, plan->height, plan->hz) ||
        !pidd__name(plan->name, plug.name) || plan->flags > (PIDD_KEEP | PIDD_AT_INDEX) ||
        (at_index && (plan->index < 0 || plan->index >= PIDD_MAX_DISPLAYS))) {
        return PIDD_BAD_ARGUMENT;
    }
    plug.length = sizeof plug;
    plug.width = plan->width;
    plug.height = plan->height;
    plug.hz = plan->hz;
    plug.keep = (plan->flags & PIDD_KEEP) != 0;
    plug.slot = at_index ? (DWORD)plan->index : PIDD__ANY_SLOT;
    // What's lit now, for Windows to keep as it is.
    pidd__query(QDC_ONLY_ACTIVE_PATHS, &before);
    result = pidd__ask(driver, PIDD__IOCTL_PLUG, &plug, sizeof plug, &plugged, sizeof plugged);
    if (result == PIDD_BUSY && at_index && GetLastError() == ERROR_BUSY) {
        result = PIDD_FULL;
    }
    if (result == PIDD_OK) {
        memset(display, 0, sizeof *display);
        result = pidd__show(plugged.adapter, plugged.target, &before, plan->width, plan->height,
                            plan->hz, until, display);
        if (result == PIDD_OK) {
            result = pidd__drawn(driver, (int)plugged.slot, until, display);
        }
        if (result != PIDD_OK) {
            pidd__unplug_at(driver, plugged.slot);
        } else {
            pidd__awake_at(driver, (int)plugged.slot,
                           pidd__keep_awake(plugged.adapter, plugged.target));
        }
    }
    pidd__forget(&before);
    return result;
}

PIDD_API pidd_result pidd_set_mode(pidd_driver *driver, int index, unsigned width,
                                   unsigned height, unsigned hz,
                                   pidd_display *display) PIDD_NOEXCEPT
{
    pidd__entry entry;
    pidd__config before;
    pidd_display now;
    pidd_result result;
    double until = pidd__now() + PIDD__BOUND;
    if (!pidd__allowed(width, height, hz)) {
        return PIDD_BAD_ARGUMENT;
    }
    result = pidd__entry_at(driver, index, &entry);
    if (result != PIDD_OK) {
        return result;
    }
    memset(&before, 0, sizeof before);
    memset(&now, 0, sizeof now);
    // Shown first, so Windows can be asked what it offers.
    result = pidd__show(entry.adapter, entry.target, &before, 0, 0, 0, until, &now);
    if (result == PIDD_OK && !pidd__offers(now.device, width, height, hz)) {
        pidd__replug replug;
        pidd__plugged plugged;
        replug.length = sizeof replug;
        replug.slot = (DWORD)index;
        replug.width = width;
        replug.height = height;
        replug.hz = hz;
        memcpy(replug.name, entry.name, sizeof replug.name);
        pidd__query(QDC_ONLY_ACTIVE_PATHS, &before);
        result = pidd__ask(driver, PIDD__IOCTL_REPLUG, &replug, sizeof replug, &plugged,
                           sizeof plugged);
        if (result == PIDD_OK) {
            entry.adapter = plugged.adapter;
            entry.target = plugged.target;
            if (driver->awake[index]) {
                // It arrives as another monitor of the adapter's.
                pidd__awake_at(driver, index, pidd__keep_awake(entry.adapter, entry.target));
            }
        }
    }
    if (result == PIDD_OK) {
        result = pidd__show(entry.adapter, entry.target, &before, width, height, hz, until, &now);
    }
    pidd__forget(&before);
    return result == PIDD_OK ? pidd__drawn(driver, index, until, display) : result;
}

PIDD_API pidd_result pidd_set_hdr(pidd_driver *driver, int index, int on) PIDD_NOEXCEPT
{
    pidd__entry entry;
    pidd__config config;
    pidd_result result = pidd__entry_at(driver, index, &entry);
    UINT32 at;
    if (result != PIDD_OK) {
        return result;
    }
    if (!pidd__query(QDC_ONLY_ACTIVE_PATHS, &config)) {
        return PIDD_NOT_SHOWN;
    }
    result = PIDD_NOT_SHOWN;
    for (at = 0; at < config.path_count; at++) {
        if (pidd__to(&config.paths[at], entry.adapter, entry.target)) {
            pidd__color_value change;
            int newer, now = pidd__hdr_of(&config.paths[at], &newer);
            if (now < 0) {
                result = PIDD_BAD_ARGUMENT;
                break;
            }
            // 24H2's own switch, as the older one could turn on wide colour.
            pidd__head(&change.head,
                       newer ? 16 : (int)DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
                       sizeof change, &config.paths[at]);
            change.value = on != 0;
            result = PIDD_OK;
            if (now != (on != 0)) {
                LONG error = DisplayConfigSetDeviceInfo(&change.head);
                result = error == ERROR_SUCCESS ? PIDD_OK : pidd__failed((DWORD)error);
            }
            break;
        }
    }
    pidd__forget(&config);
    return result;
}

PIDD_API pidd_result pidd_remove(pidd_driver *driver, int index) PIDD_NOEXCEPT
{
    pidd__entry entry;
    pidd__unplug unplug;
    pidd_display display;
    double until = pidd__now() + PIDD__BOUND;
    pidd_result result = pidd__entry_at(driver, index, &entry);
    if (result != PIDD_OK) {
        return result;
    }
    unplug.length = sizeof unplug;
    unplug.slot = (DWORD)index;
    result = pidd__ask(driver, PIDD__IOCTL_UNPLUG, &unplug, sizeof unplug, NULL, 0);
    if (result == PIDD_OK) {
        pidd__awake_at(driver, index, NULL);
    }
    while (result == PIDD_OK && pidd__shown(entry.adapter, entry.target, &display)) {
        if (pidd__now() >= until) {
            return PIDD_NOT_SHOWN;
        }
        Sleep(20);
    }
    return result;
}

// ---- Direct frames ----

typedef const volatile unsigned long long *pidd__words;

struct pidd_frames {
    // What the names begin with, and the number after.
    wchar_t stem[PIDD__STEM];
    DWORD number;
    // The display's number: another's in its place is not the one asked for.
    unsigned long long monitor;
    // Owned by the driver as long as it runs.
    HANDLE driver;
    // Of each part, the event to wait on for an even count of publishes and
    // for an odd one. Open, they tell the driver that somebody reads.
    HANDLE pictures[2], pointer[2];
    pidd__words section;
    // How often each part was published when its reader was last told of it,
    // and the pointer's when it was last read.
    unsigned long long picture_told, pointer_told, pointer_count;
    // The picture taken last; no swapchain has the number 0.
    unsigned long long last_swapchain;
    unsigned last_frame;
    int x, y;
    ID3D11Device5 *device;
    ID3D11DeviceContext4 *context;
    LUID gpu;
    ID3D11Fence *fence;
    unsigned long long fence_of;
    struct {
        unsigned long long number;
        ID3D11Texture2D *texture;
    } buffers[PIDD__MAX_BUFFERS];
    // Tells when the GPU has done what it was asked so far.
    ID3D11Fence *done;
    unsigned long long asked;
    HANDLE done_event;
    // What keeps the display awake.
    struct pidd__awake *awake;
};

// A load that what's after it in the program stays after.
static unsigned long long pidd__load(pidd__words word)
{
#if defined(_MSC_VER) && !defined(__clang__)
    unsigned long long value = *word;
    _ReadWriteBarrier();
    return value;
#else
    return __atomic_load_n(word, __ATOMIC_ACQUIRE);
#endif
}

// One consistent reading of the first words of a part. The word before them is
// odd while the driver writes, and moves with each write.
static int pidd__read(pidd__words part, unsigned long long *words, int count)
{
    int attempt, at;
    for (attempt = 0; attempt < 64; attempt++) {
        unsigned long long before = pidd__load(part);
        if (!(before & 1)) {
            for (at = 0; at < count; at++) {
                words[at] = pidd__load(part + 1 + at);
            }
            if (pidd__load(part) == before) {
                return 1;
            }
        }
        YieldProcessor();
    }
    return 0;
}

static int pidd__still_there(const pidd_frames *frames)
{
    unsigned long long number;
    return pidd__read(frames->section + PIDD__W_MONITOR, &number, 1) &&
           number == frames->monitor;
}

// A name being made, cut where it's longer than any is.
typedef struct pidd__text {
    wchar_t text[PIDD__NAME];
    int length;
} pidd__text;

static void pidd__put_text(pidd__text *name, const wchar_t *text)
{
    while (*text && name->length < PIDD__NAME - 1) {
        name->text[name->length++] = *text++;
    }
    name->text[name->length] = 0;
}

static void pidd__put_number(pidd__text *name, unsigned long long number)
{
    wchar_t digits[24];
    int at = 23;
    digits[at] = 0;
    do {
        digits[--at] = (wchar_t)(L'0' + number % 10);
        number /= 10;
    } while (number);
    pidd__put_text(name, digits + at);
}

// STEM-NUMBER-what, in `folder`, as all is named that goes with the section.
static void pidd__name_of(const pidd_frames *frames, const wchar_t *folder, const wchar_t *what,
                          pidd__text *name)
{
    name->length = 0;
    pidd__put_text(name, folder);
    pidd__put_text(name, frames->stem);
    pidd__put_text(name, L"-");
    pidd__put_number(name, frames->number);
    pidd__put_text(name, what);
}

static pidd_result pidd__refused(DWORD error)
{
    SetLastError(error);
    switch (error) {
    case ERROR_ACCESS_DENIED:
    case (DWORD)E_ACCESSDENIED:
    case 0xC0000022: // STATUS_ACCESS_DENIED
        return PIDD_DENIED;
    case ERROR_FILE_NOT_FOUND:
    case 0xC0000034: // STATUS_OBJECT_NAME_NOT_FOUND
        return PIDD_GONE;
    default: return PIDD_FAILED;
    }
}

static HANDLE pidd__event(const pidd_frames *frames, const wchar_t *what)
{
    pidd__text name;
    pidd__name_of(frames, PIDD__GLOBAL, what, &name);
    return OpenEventW(SYNCHRONIZE, FALSE, name.text);
}

static pidd_result pidd__on_device(pidd_frames *frames, ID3D11Device *device)
{
    ID3D11DeviceContext *context = NULL;
    IDXGIDevice *dxgi = NULL;
    IDXGIAdapter *adapter = NULL;
    DXGI_ADAPTER_DESC desc;
    HRESULT hr = PIDD__CALL(device, QueryInterface, PIDD__ID(pidd__device5),
                            (void **)&frames->device);
    if (SUCCEEDED(hr)) {
        PIDD__CALL(device, GetImmediateContext, &context);
        hr = PIDD__CALL(context, QueryInterface, PIDD__ID(pidd__context4),
                        (void **)&frames->context);
        PIDD__RELEASE(context);
    }
    if (SUCCEEDED(hr)) {
        hr = PIDD__CALL(device, QueryInterface, PIDD__ID(pidd__dxgi_device), (void **)&dxgi);
    }
    if (SUCCEEDED(hr)) {
        hr = PIDD__CALL(dxgi, GetAdapter, &adapter);
        PIDD__RELEASE(dxgi);
    }
    if (SUCCEEDED(hr)) {
        hr = PIDD__CALL(adapter, GetDesc, &desc);
        frames->gpu = desc.AdapterLuid;
        PIDD__RELEASE(adapter);
    }
    if (SUCCEEDED(hr)) {
        hr = PIDD__CALL(frames->device, CreateFence, 0, D3D11_FENCE_FLAG_NONE,
                        PIDD__ID(pidd__fence), (void **)&frames->done);
    }
    if (SUCCEEDED(hr)) {
        frames->done_event = CreateEventW(NULL, FALSE, FALSE, NULL);
        return frames->done_event ? PIDD_OK : PIDD_FAILED;
    }
    return pidd__failed((DWORD)hr);
}

PIDD_API pidd_result pidd_frames_open(pidd_driver *driver, int index, ID3D11Device *device,
                                      pidd_frames **opened) PIDD_NOEXCEPT
{
    pidd__entry entry;
    pidd__ask_frames ask;
    pidd__channel channel;
    pidd_frames *frames;
    pidd__text name;
    HANDLE section = NULL;
    pidd_result result;
    *opened = NULL;
    result = pidd__entry_at(driver, index, &entry);
    if (result != PIDD_OK) {
        return result;
    }
    ask.length = sizeof ask;
    ask.target = entry.target;
    ask.adapter = entry.adapter;
    result = pidd__ask(driver, PIDD__IOCTL_FRAMES, &ask, sizeof ask, &channel, sizeof channel);
    if (result != PIDD_OK) {
        // Windows wouldn't have the driver make what it shares.
        return result == PIDD_FULL ? PIDD_NOT_SHARED : result;
    }
    if (channel.version != PIDD__FRAMES_VERSION || channel.size != PIDD__SECTION_BYTES) {
        return PIDD_OTHER_VERSION;
    }
    frames = (pidd_frames *)calloc(1, sizeof *frames);
    if (!frames) {
        return pidd__failed(ERROR_OUTOFMEMORY);
    }
    memcpy(frames->stem, channel.stem, sizeof frames->stem);
    frames->stem[PIDD__STEM - 1] = 0;
    frames->number = channel.section;
    frames->monitor = channel.monitor;
    if ((frames->pictures[0] = pidd__event(frames, L"-picture-0")) != NULL &&
        (frames->pictures[1] = pidd__event(frames, L"-picture-1")) != NULL &&
        (frames->pointer[0] = pidd__event(frames, L"-pointer-0")) != NULL &&
        (frames->pointer[1] = pidd__event(frames, L"-pointer-1")) != NULL) {
        name.length = 0;
        pidd__put_text(&name, PIDD__GLOBAL);
        pidd__put_text(&name, frames->stem);
        pidd__put_text(&name, L"-driver");
        frames->driver = OpenMutexW(SYNCHRONIZE, FALSE, name.text);
        pidd__name_of(frames, PIDD__GLOBAL, L"-section", &name);
        section = frames->driver ? OpenFileMappingW(FILE_MAP_READ, FALSE, name.text) : NULL;
    }
    if (section) {
        frames->section = (pidd__words)MapViewOfFile(section, FILE_MAP_READ, 0, 0,
                                                     PIDD__SECTION_BYTES);
    }
    if (!frames->section) {
        result = pidd__refused(GetLastError());
    } else if (pidd__load(frames->section) != PIDD__MAGIC ||
               PIDD__LOW(pidd__load(frames->section + 1)) != PIDD__FRAMES_VERSION) {
        result = PIDD_OTHER_VERSION;
    } else if (device) {
        result = pidd__on_device(frames, device);
    }
    if (section) {
        CloseHandle(section);
    }
    if (result != PIDD_OK) {
        DWORD error = GetLastError();
        pidd_frames_close(frames);
        SetLastError(error);
        return result;
    }
    frames->awake = pidd__keep_awake(entry.adapter, entry.target);
    *opened = frames;
    return PIDD_OK;
}

PIDD_API void pidd_frames_close(pidd_frames *frames) PIDD_NOEXCEPT
{
    int at;
    if (!frames) {
        return;
    }
    pidd__let_sleep(frames->awake);
    for (at = 0; at < PIDD__MAX_BUFFERS; at++) {
        if (frames->buffers[at].texture) {
            PIDD__RELEASE(frames->buffers[at].texture);
        }
    }
    if (frames->fence) {
        PIDD__RELEASE(frames->fence);
    }
    if (frames->done) {
        PIDD__RELEASE(frames->done);
    }
    if (frames->context) {
        PIDD__RELEASE(frames->context);
    }
    if (frames->device) {
        PIDD__RELEASE(frames->device);
    }
    if (frames->done_event) {
        CloseHandle(frames->done_event);
    }
    if (frames->section) {
        UnmapViewOfFile((const void *)frames->section);
    }
    for (at = 0; at < 2; at++) {
        if (frames->pictures[at]) {
            CloseHandle(frames->pictures[at]);
        }
        if (frames->pointer[at]) {
            CloseHandle(frames->pointer[at]);
        }
    }
    if (frames->driver) {
        CloseHandle(frames->driver);
    }
    free(frames);
}

// Whether Windows draws the display, as far as can be told.
static int pidd__is_drawn(const pidd_frames *frames)
{
    unsigned long long words[PIDD__P_WORDS];
    return !pidd__read(frames->section + PIDD__W_PICTURE, words, PIDD__P_WORDS) ||
           words[PIDD__P_GENERATION] ||
           (PIDD__HIGH(words[PIDD__P_FRAME]) & PIDD__REFUSED);
}

PIDD_API pidd_result pidd_frames_wait(pidd_frames *frames, unsigned what,
                                      DWORD milliseconds) PIDD_NOEXCEPT
{
    double until = pidd__now() + (double)milliseconds;
    if (!what || what > (PIDD_PICTURE | PIDD_POINTER)) {
        return PIDD_BAD_ARGUMENT;
    }
    for (;;) {
        unsigned long long picture, pointer;
        double left;
        HANDLE handles[3];
        DWORD woke, count = 0;
        if (!pidd__still_there(frames)) {
            return PIDD_GONE;
        }
        // What can't be read is no news: the driver may have ended as it
        // wrote, which the wait below is told of.
        if (!(what & PIDD_PICTURE) ||
            !pidd__read(frames->section + PIDD__W_PICTURE, &picture, 1)) {
            picture = frames->picture_told;
        }
        if (!(what & PIDD_POINTER) ||
            !pidd__read(frames->section + PIDD__W_POINTER, &pointer, 1)) {
            pointer = frames->pointer_told;
        }
        if (picture != frames->picture_told || pointer != frames->pointer_told) {
            frames->picture_told = picture;
            frames->pointer_told = pointer;
            return PIDD_OK;
        }
        left = milliseconds == INFINITE ? PIDD__SLICE : until - pidd__now();
        if (left <= 0) {
            return pidd__is_drawn(frames) ? PIDD_NOTHING : PIDD_DARK;
        }
        // The event of the next publish, set by it and reset by the one after.
        // A look every so often finds what two publishes hid from a wait about
        // to begin.
        handles[count++] = frames->driver;
        if (what & PIDD_PICTURE) {
            handles[count++] = frames->pictures[(picture + 1) & 1];
        }
        if (what & PIDD_POINTER) {
            handles[count++] = frames->pointer[(pointer + 1) & 1];
        }
        woke = WaitForMultipleObjects(count, handles, FALSE,
                                      left > PIDD__SLICE ? PIDD__SLICE : (DWORD)left + 1);
        if (woke == WAIT_OBJECT_0 || woke == WAIT_ABANDONED_0) {
            // Ours now, the driver having ended: passed on to other readers.
            ReleaseMutex(frames->driver);
            return PIDD_GONE;
        }
        if (woke == WAIT_FAILED) {
            return PIDD_FAILED;
        }
    }
}

// Direct3D opens by name only what may be written too, and a fence by a handle
// alone. The kernel's calls under it take a name, in its own form, and the
// rights that are wanted.
PIDD_API pidd_result pidd_frames_handle(pidd_frames *frames, pidd_object object,
                                        unsigned long long number,
                                        HANDLE *handle) PIDD_NOEXCEPT
{
    struct {
        USHORT length, room;
        wchar_t *text;
    } text;
    struct {
        ULONG length;
        HANDLE root;
        void *name;
        ULONG attributes;
        void *security, *quality;
    } attributes;
    struct {
        DWORD access;
        void *attributes;
        HANDLE handle;
    } ask;
    typedef LONG(WINAPI * by_name)(void *);
    int fence = object == PIDD_FENCE;
    pidd__text name;
    HMODULE gdi = GetModuleHandleW(L"gdi32.dll");
    FARPROC found = gdi ? GetProcAddress(gdi, fence ? "D3DKMTOpenSyncObjectNtHandleFromName"
                                                    : "D3DKMTOpenNtHandleFromName")
                        : NULL;
    by_name open;
    LONG status;
    *handle = NULL;
    if (!found) {
        return PIDD_FAILED;
    }
    memcpy(&open, &found, sizeof open);
    pidd__name_of(frames, PIDD__FOLDER, fence ? L"-fence-" : L"-buffer-", &name);
    pidd__put_number(&name, number);
    memset(&attributes, 0, sizeof attributes);
    memset(&ask, 0, sizeof ask);
    text.text = name.text;
    text.length = text.room = (USHORT)(name.length * sizeof *name.text);
    attributes.length = sizeof attributes;
    attributes.name = &text;
    ask.access = GENERIC_READ;
    ask.attributes = &attributes;
    status = open(&ask);
    if (status < 0) {
        return pidd__refused((DWORD)status);
    }
    *handle = ask.handle;
    return PIDD_OK;
}

static pidd_result pidd__open_fence(pidd_frames *frames, unsigned long long swapchain)
{
    HANDLE handle;
    HRESULT hr;
    pidd_result result = pidd_frames_handle(frames, PIDD_FENCE, swapchain, &handle);
    if (result != PIDD_OK) {
        return result;
    }
    if (frames->fence) {
        PIDD__RELEASE(frames->fence);
        frames->fence = NULL;
    }
    hr = PIDD__CALL(frames->device, OpenSharedFence, handle, PIDD__ID(pidd__fence),
                    (void **)&frames->fence);
    CloseHandle(handle);
    if (FAILED(hr)) {
        return pidd__failed((DWORD)hr);
    }
    frames->fence_of = swapchain;
    return PIDD_OK;
}

static int pidd__names(const unsigned long long *words, unsigned long long buffer)
{
    int at;
    for (at = 0; at < PIDD__MAX_BUFFERS; at++) {
        if (buffer && words[PIDD__P_BUFFERS + at] == buffer) {
            return 1;
        }
    }
    return 0;
}

// The texture of a buffer, opened the first time. What the driver no longer
// shares is let go first: it holds its memory while it's open.
static pidd_result pidd__open_buffer(pidd_frames *frames, const unsigned long long *words,
                                     ID3D11Texture2D **texture)
{
    unsigned long long number = words[PIDD__P_BUFFER];
    int at, room = -1;
    pidd__text name;
    HRESULT hr;
    *texture = NULL;
    for (at = 0; at < PIDD__MAX_BUFFERS; at++) {
        if (frames->buffers[at].texture && !pidd__names(words, frames->buffers[at].number)) {
            PIDD__RELEASE(frames->buffers[at].texture);
            frames->buffers[at].texture = NULL;
        }
        if (!frames->buffers[at].texture) {
            room = at;
        } else if (frames->buffers[at].number == number) {
            *texture = frames->buffers[at].texture;
        }
    }
    if (*texture) {
        return PIDD_OK;
    }
    if (room < 0) {
        return pidd__failed(ERROR_INVALID_DATA);
    }
    pidd__name_of(frames, PIDD__GLOBAL, L"-buffer-", &name);
    pidd__put_number(&name, number);
    hr = PIDD__CALL(frames->device, OpenSharedResourceByName, name.text,
                    DXGI_SHARED_RESOURCE_READ, PIDD__ID(pidd__texture2d), (void **)texture);
    if (FAILED(hr)) {
        return pidd__refused((DWORD)hr);
    }
    frames->buffers[room].number = number;
    frames->buffers[room].texture = *texture;
    return PIDD_OK;
}

static void pidd__tell(const unsigned long long *words, pidd_picture *picture)
{
    USHORT hdr10[12];
    int at;
    memset(picture, 0, sizeof *picture);
    for (at = 0; at < 12; at++) {
        hdr10[at] = (USHORT)(words[PIDD__P_HDR10 + at / 4] >> (16 * (at % 4)));
    }
    picture->format = (DXGI_FORMAT)PIDD__LOW(words[PIDD__P_FORMAT]);
    picture->color_space = (DXGI_COLOR_SPACE_TYPE)PIDD__HIGH(words[PIDD__P_FORMAT]);
    picture->width = PIDD__HIGH(words[PIDD__P_SIZE]);
    picture->height = PIDD__LOW(words[PIDD__P_SIZE]);
    picture->sdr_white = PIDD__LOW(words[PIDD__P_WHITE]);
    picture->has_hdr10 = (PIDD__HIGH(words[PIDD__P_FRAME]) & PIDD__HAS_HDR10) != 0;
    if (picture->has_hdr10) {
        memcpy(picture->hdr10.RedPrimary, hdr10, 4);
        memcpy(picture->hdr10.GreenPrimary, hdr10 + 2, 4);
        memcpy(picture->hdr10.BluePrimary, hdr10 + 4, 4);
        memcpy(picture->hdr10.WhitePoint, hdr10 + 6, 4);
        picture->hdr10.MaxMasteringLuminance = hdr10[8];
        picture->hdr10.MinMasteringLuminance = hdr10[9];
        picture->hdr10.MaxContentLightLevel = hdr10[10];
        picture->hdr10.MaxFrameAverageLightLevel = hdr10[11];
    }
    picture->taken = (LONGLONG)words[PIDD__P_TAKEN];
    picture->due = (LONGLONG)words[PIDD__P_DUE];
    picture->refresh_numerator = PIDD__HIGH(words[PIDD__P_REFRESH]);
    picture->refresh_denominator = PIDD__LOW(words[PIDD__P_REFRESH]);
    picture->gpu.LowPart = PIDD__LOW(words[PIDD__P_RENDER]);
    picture->gpu.HighPart = (LONG)PIDD__HIGH(words[PIDD__P_RENDER]);
    picture->frame = PIDD__LOW(words[PIDD__P_FRAME]);
    picture->buffer = words[PIDD__P_BUFFER];
    picture->swapchain = words[PIDD__P_GENERATION];
    picture->sequence = words[PIDD__P_SEQUENCE];
    picture->whole_until = words[PIDD__P_WHOLE_UNTIL];
}

PIDD_API pidd_result pidd_frames_take(pidd_frames *frames, pidd_picture *picture) PIDD_NOEXCEPT
{
    unsigned long long words[PIDD__P_WORDS], again[PIDD__P_WORDS];
    HRESULT hr;
    int attempt;
    for (attempt = 0; attempt < 4; attempt++) {
        ID3D11Texture2D *texture = NULL;
        pidd_result result = PIDD_OK;
        if (!pidd__still_there(frames)) {
            return PIDD_GONE;
        }
        if (!pidd__read(frames->section + PIDD__W_PICTURE, words, PIDD__P_WORDS)) {
            return PIDD_NOTHING;
        }
        frames->picture_told = words[PIDD__P_PUBLISHED];
        if (PIDD__HIGH(words[PIDD__P_FRAME]) & PIDD__REFUSED) {
            return PIDD_NOT_SHARED;
        }
        pidd__tell(words, picture);
        if (!picture->swapchain || words[PIDD__P_MONITOR] != frames->monitor ||
            (picture->swapchain == frames->last_swapchain &&
             picture->frame == frames->last_frame)) {
            return PIDD_NOTHING;
        }
        if (PIDD__HIGH(words[PIDD__P_FRAME]) & PIDD__PROTECTED) {
            frames->last_swapchain = picture->swapchain;
            frames->last_frame = picture->frame;
            return PIDD_PROTECTED;
        }
        if (!pidd__names(words, picture->buffer)) {
            return PIDD_NOTHING;
        }
        if (frames->device) {
            if (!pidd__same(picture->gpu, frames->gpu)) {
                return PIDD_OTHER_GPU;
            }
            if (!frames->fence || frames->fence_of != words[PIDD__P_GENERATION]) {
                result = pidd__open_fence(frames, words[PIDD__P_GENERATION]);
            }
            if (result == PIDD_OK) {
                result = pidd__open_buffer(frames, words, &texture);
            }
        }
        if (result != PIDD_OK) {
            // Refused what the driver no longer shares is no refusal: again.
            DWORD error = GetLastError();
            if (pidd__read(frames->section + PIDD__W_PICTURE, again, PIDD__P_WORDS) &&
                again[PIDD__P_GENERATION] == words[PIDD__P_GENERATION] &&
                pidd__names(again, words[PIDD__P_BUFFER])) {
                SetLastError(error);
                return result;
            }
            continue;
        }
        if (frames->device) {
            hr = PIDD__CALL(frames->context, Wait, frames->fence, words[PIDD__P_SEQUENCE]);
            if (FAILED(hr)) {
                return pidd__failed((DWORD)hr);
            }
        }
        picture->texture = texture;
        frames->last_swapchain = picture->swapchain;
        frames->last_frame = picture->frame;
        return PIDD_OK;
    }
    return PIDD_NOTHING;
}

PIDD_API int pidd_frames_whole(pidd_frames *frames, const pidd_picture *picture) PIDD_NOEXCEPT
{
    unsigned long long words[PIDD__P_WORDS];
    int whole = pidd__read(frames->section + PIDD__W_PICTURE, words, PIDD__P_WORDS) &&
                words[PIDD__P_GENERATION] == picture->swapchain &&
                words[PIDD__P_SEQUENCE] < picture->whole_until;
    if (!whole) {
        // On a desktop gone still the latest is the same picture again.
        frames->last_swapchain = 0;
    }
    return whole;
}

PIDD_API int pidd_frames_shares(pidd_frames *frames, unsigned long long buffer) PIDD_NOEXCEPT
{
    unsigned long long words[PIDD__P_WORDS];
    return pidd__read(frames->section + PIDD__W_PICTURE, words, PIDD__P_WORDS) &&
           pidd__names(words, buffer);
}

PIDD_API pidd_result pidd_frames_done(pidd_frames *frames,
                                      const pidd_picture *picture) PIDD_NOEXCEPT
{
    double until = pidd__now() + PIDD__GPU, left;
    unsigned long long done;
    HRESULT hr;
    if (!frames->device) {
        return PIDD_BAD_ARGUMENT;
    }
    frames->asked++;
    hr = PIDD__CALL(frames->done, SetEventOnCompletion, frames->asked, frames->done_event);
    if (SUCCEEDED(hr)) {
        hr = PIDD__CALL(frames->context, Signal, frames->done, frames->asked);
    }
    if (FAILED(hr)) {
        return pidd__failed((DWORD)hr);
    }
    PIDD__CALL0(frames->context, Flush);
    // The fence says, not the event, which may be set for a wait before that
    // ran out.
    while ((done = PIDD__CALL0(frames->done, GetCompletedValue)) < frames->asked) {
        left = until - pidd__now();
        if (left <= 0) {
            return pidd__failed((DWORD)DXGI_ERROR_DEVICE_HUNG);
        }
        WaitForSingleObject(frames->done_event, (DWORD)left + 1);
    }
    if (done == ~0ULL) {
        return pidd__failed((DWORD)DXGI_ERROR_DEVICE_REMOVED);
    }
    return pidd_frames_whole(frames, picture) ? PIDD_OK : PIDD_LATE;
}

PIDD_API pidd_result pidd_frames_copy(pidd_frames *frames, const pidd_picture *picture,
                                      ID3D11Texture2D *into) PIDD_NOEXCEPT
{
    D3D11_TEXTURE2D_DESC desc;
    if (!frames->device || !picture->texture) {
        return PIDD_BAD_ARGUMENT;
    }
    PIDD__CALL(into, GetDesc, &desc);
    if (desc.Width != picture->width || desc.Height != picture->height ||
        desc.Format != picture->format || desc.ArraySize != 1 || desc.MipLevels != 1 ||
        desc.SampleDesc.Count != 1) {
        return PIDD_BAD_ARGUMENT;
    }
    PIDD__CALL(frames->context, CopyResource, (ID3D11Resource *)into,
               (ID3D11Resource *)picture->texture);
    return pidd_frames_done(frames, picture);
}

PIDD_API pidd_result pidd_frames_pointer(pidd_frames *frames,
                                         pidd_pointer *pointer) PIDD_NOEXCEPT
{
    unsigned long long words[PIDD__C_WORDS], flags;
    if (!pidd__read(frames->section + PIDD__W_POINTER, words, PIDD__C_WORDS) ||
        words[PIDD__C_PUBLISHED] == frames->pointer_count) {
        return PIDD_NOTHING;
    }
    frames->pointer_count = frames->pointer_told = words[PIDD__C_PUBLISHED];
    if (PIDD__HIGH(words[PIDD__C_SIZE]) > PIDD_POINTER_SIDE ||
        PIDD__LOW(words[PIDD__C_SIZE]) > PIDD_POINTER_SIDE) {
        return PIDD_NOTHING;
    }
    flags = words[PIDD__C_FLAGS];
    // Where Windows doesn't say, it's where it was.
    if (flags & PIDD__PLACED) {
        frames->x = (int)PIDD__HIGH(words[PIDD__C_PLACE]);
        frames->y = (int)PIDD__LOW(words[PIDD__C_PLACE]);
    }
    memset(pointer, 0, sizeof *pointer);
    pointer->in_picture = !(flags & PIDD__HARDWARE);
    pointer->visible = (flags & PIDD__VISIBLE) != 0;
    pointer->x = frames->x;
    pointer->y = frames->y;
    pointer->shape = PIDD__LOW(words[PIDD__C_SHAPE]);
    pointer->info.Type = PIDD__HIGH(words[PIDD__C_SHAPE]);
    pointer->info.Width = PIDD__HIGH(words[PIDD__C_SIZE]);
    pointer->info.Height = PIDD__LOW(words[PIDD__C_SIZE]);
    pointer->info.Pitch = PIDD__LOW(words[PIDD__C_PITCH]);
    pointer->info.HotSpot.x = (LONG)PIDD__HIGH(words[PIDD__C_HOT]);
    pointer->info.HotSpot.y = (LONG)PIDD__LOW(words[PIDD__C_HOT]);
    pointer->sdr_white = PIDD__HIGH(words[PIDD__C_PITCH]);
    return PIDD_OK;
}

PIDD_API pidd_result pidd_frames_shape(pidd_frames *frames, const pidd_pointer *pointer,
                                       void *pixels, size_t size) PIDD_NOEXCEPT
{
    // The part: its lock, the shape's number, its length, then its pixels.
    pidd__words part = frames->section + PIDD__W_SHAPE;
    unsigned long long length = (unsigned long long)pointer->info.Pitch * pointer->info.Height;
    int attempt;
    if (length > size || length > PIDD_SHAPE_BYTES) {
        return PIDD_BAD_ARGUMENT;
    }
    for (attempt = 0; attempt < 64; attempt++) {
        unsigned long long before = pidd__load(part), at;
        if (!(before & 1)) {
            if (pidd__load(part + 1) != pointer->shape || pidd__load(part + 2) != length) {
                break;
            }
            for (at = 0; at < length; at += 8) {
                unsigned long long word = pidd__load(part + 3 + at / 8);
                memcpy((char *)pixels + at, &word, length - at < 8 ? (size_t)(length - at) : 8);
            }
            if (pidd__load(part) == before) {
                return PIDD_OK;
            }
        }
        YieldProcessor();
    }
    return PIDD_LATE;
}

#endif // PARSEC_IDD_IMPLEMENTATION

/*
MIT License

Copyright (c) 2023 Nguyen Duy

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/
