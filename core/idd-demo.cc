// A small program on parsec-idd.h: it adds virtual displays, and reads their
// pictures straight from the driver.
//
//     cl /EHsc idd-demo.cc
//     g++ idd-demo.cc -o idd-demo.exe -ld3d11 -ldxgi -lcfgmgr32 -luser32
//
//     idd-demo [width height hz]
//
// Reading takes an administrator's rights, or an administrator's leave for
// every program: `vdd frames all`.

#define PARSEC_IDD_IMPLEMENTATION
#include "parsec-idd.h"

#include <conio.h>
#include <stdio.h>
#include <stdlib.h>

#ifdef _MSC_VER
#pragma comment(lib, "d3d11.lib")
#pragma comment(lib, "dxgi.lib")
#endif

static double milliseconds(LONGLONG ticks)
{
    LARGE_INTEGER second;
    QueryPerformanceFrequency(&second);
    return (double)ticks * 1000.0 / (double)second.QuadPart;
}

// A device on the GPU the display is drawn on: no other can open its pictures.
static ID3D11Device *device_on(LUID gpu)
{
    IDXGIFactory1 *factory = NULL;
    IDXGIAdapter1 *adapter = NULL;
    ID3D11Device *device = NULL;
    if (FAILED(CreateDXGIFactory1(__uuidof(IDXGIFactory1), (void **)&factory))) {
        return NULL;
    }
    for (UINT at = 0; !device && factory->EnumAdapters1(at, &adapter) == S_OK; at++) {
        DXGI_ADAPTER_DESC1 desc;
        adapter->GetDesc1(&desc);
        if (desc.AdapterLuid.LowPart == gpu.LowPart && desc.AdapterLuid.HighPart == gpu.HighPart) {
            D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, NULL, 0, NULL, 0,
                              D3D11_SDK_VERSION, &device, NULL, NULL);
        }
        adapter->Release();
    }
    factory->Release();
    return device;
}

// Make `copy` a texture the picture can be copied into. The size and the
// format may be others from one picture to the next, as when HDR is turned on.
static bool fit(ID3D11Device *device, const pidd_picture *picture, ID3D11Texture2D **copy)
{
    D3D11_TEXTURE2D_DESC desc = {};
    if (*copy) {
        (*copy)->GetDesc(&desc);
        if (desc.Width == picture->width && desc.Height == picture->height &&
            desc.Format == picture->format) {
            return true;
        }
        (*copy)->Release();
        *copy = NULL;
    }
    desc.Width = picture->width;
    desc.Height = picture->height;
    desc.Format = picture->format;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    printf("  pictures of %u x %u, DXGI format %d, colour space %d, SDR white %u nits\n",
           picture->width, picture->height, (int)picture->format, (int)picture->color_space,
           picture->sdr_white);
    return SUCCEEDED(device->CreateTexture2D(&desc, NULL, copy));
}

// Read a display's pictures until a key is pressed.
static void read_frames(pidd_driver *driver, const pidd_display *display)
{
    ID3D11Device *device = device_on(display->gpu);
    ID3D11Texture2D *copy = NULL;
    pidd_frames *frames = NULL;
    pidd_result result = device ? pidd_frames_open(driver, display->index, device, &frames)
                                : PIDD_FAILED;
    int pictures = 0, late = 0, moves = 0;
    double age = 0;
    ULONGLONG told = GetTickCount64();
    if (result == PIDD_OK) {
        printf("Reading display %d. Press any key to stop.\n", display->index);
    }
    while (result == PIDD_OK && !_kbhit()) {
        pidd_picture picture = {};
        pidd_pointer pointer;
        LARGE_INTEGER now;
        if (GetTickCount64() - told >= 1000) {
            printf("  %d pictures, %.1f ms old once copied; %d taken too late; %d moves of the "
                   "pointer\n",
                   pictures, pictures ? age / pictures : 0.0, late, moves);
            pictures = late = moves = 0;
            age = 0;
            told = GetTickCount64();
        }
        result = pidd_frames_wait(frames, PIDD_PICTURE | PIDD_POINTER, 100);
        if (result == PIDD_NOTHING || result == PIDD_DARK) {
            // A still desktop, or one that isn't drawn now.
            result = PIDD_OK;
            continue;
        }
        if (result == PIDD_OK && pidd_frames_pointer(frames, &pointer) == PIDD_OK) {
            moves++;
        }
        if (result == PIDD_OK) {
            result = pidd_frames_take(frames, &picture);
        }
        if (result == PIDD_NOTHING || result == PIDD_PROTECTED) {
            // Only the pointer had moved, or it's not to be copied.
            result = PIDD_OK;
            continue;
        }
        if (result == PIDD_OK && !fit(device, &picture, &copy)) {
            result = PIDD_FAILED;
        }
        if (result == PIDD_OK) {
            result = pidd_frames_copy(frames, &picture, copy);
        }
        if (result == PIDD_LATE) {
            // Windows drew over it meanwhile: the copy is no picture.
            late++;
            result = PIDD_OK;
        } else if (result == PIDD_OK) {
            QueryPerformanceCounter(&now);
            age += milliseconds(now.QuadPart - picture.taken);
            pictures++;
            // `copy` is a whole picture: encode it, draw it, save it.
        }
    }
    if (result == PIDD_OK) {
        _getch();
    } else {
        printf("  stopped: %s.\n", pidd_text(result));
        if (result == PIDD_DENIED) {
            printf("  Run this as administrator, or have one run `vdd frames all`.\n");
        }
    }
    pidd_frames_close(frames);
    if (copy) {
        copy->Release();
    }
    if (device) {
        device->Release();
    }
}

static void print(const pidd_display *display)
{
    printf("  %d: %u x %u @ %u Hz at (%d, %d), %ls, HDR %s%s\n", display->index, display->width,
           display->height, display->hz, display->x, display->y,
           display->shown ? display->device : L"off",
           display->hdr < 0 ? "not offered" : display->hdr ? "on" : "off",
           display->yours ? ", ours" : "");
}

int main(int argc, char **argv)
{
    pidd_driver *driver;
    pidd_display displays[PIDD_MAX_DISPLAYS];
    int count = 0, last = -1, key;
    pidd_plan plan = {};
    pidd_result result = pidd_open(&driver);
    if (result != PIDD_OK) {
        printf("Can't open the driver: %s.\n", pidd_text(result));
        return 1;
    }
    plan.width = argc > 3 ? (unsigned)atoi(argv[1]) : 1920;
    plan.height = argc > 3 ? (unsigned)atoi(argv[2]) : 1080;
    plan.hz = argc > 3 ? (unsigned)atoi(argv[3]) : 60;
    plan.name = "Demo";
    printf("A adds a display, R removes the last, H turns its HDR on or off, F reads its\n"
           "pictures, L lists them, Q quits and has ours removed.\n");
    do {
        key = _getch();
        pidd_display display;
        const pidd_display *shown = NULL;
        result = pidd_list(driver, displays, &count);
        for (int at = 0; at < count; at++) {
            if (displays[at].index == last) {
                shown = &displays[at];
            }
        }
        if (result != PIDD_OK) {
            // As when the driver is updated: ours are gone, and this one too.
            printf("The driver: %s.\n", pidd_text(result));
            break;
        }
        switch (key) {
        case 'a':
            result = pidd_add(driver, &plan, &display);
            printf("Adding: %s.\n", pidd_text(result));
            if (result == PIDD_OK) {
                last = display.index;
                print(&display);
            }
            break;
        case 'l':
            printf("%d display(s):\n", count);
            for (int at = 0; at < count; at++) {
                print(&displays[at]);
            }
            break;
        case 'r':
            if (shown) {
                printf("Removing: %s.\n", pidd_text(pidd_remove(driver, last)));
            }
            break;
        case 'h':
            if (shown) {
                printf("HDR: %s.\n", pidd_text(pidd_set_hdr(driver, last, shown->hdr != 1)));
            }
            break;
        case 'f':
            if (shown) {
                read_frames(driver, shown);
            }
            break;
        }
    } while (key != 'q');
    pidd_close(driver);
    return 0;
}
