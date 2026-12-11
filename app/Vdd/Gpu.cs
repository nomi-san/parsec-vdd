using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace ParsecDisplay.Vdd
{
    /// <summary>
    /// The GPUs DXGI lists, and which one renders the virtual displays: the GPU
    /// that renders an indirect display lists its output as one of its own.
    /// DXGI also lists every indirect display adapter, Parsec's included, under
    /// its render GPU's name; those are left out.
    /// </summary>
    internal static class Gpu
    {
        public class Adapter
        {
            public int Index;          // number in this list, in DXGI's order
            public string Name;
            public uint VendorId;
            public uint DeviceId;
            public long Luid;
            public bool RendersVdd;    // a Parsec display is listed under it
        }

        /// <summary>
        /// Hardware GPUs in DXGI's adapter order, the order the driver searches
        /// when it picks a GPU by vendor. The order moves a GPU up once it lists
        /// an output, so a number holds only until the displays move.
        /// </summary>
        public static List<Adapter> List()
        {
            var list = new List<Adapter>();
            var iid = typeof(IDXGIFactory1).GUID;
            if (CreateDXGIFactory1(ref iid, out var factory) < 0)
                return list;

            try
            {
                for (uint i = 0; ; i++)
                {
                    if (factory.EnumAdapters1(i, out var adapter) < 0)
                        break;

                    try
                    {
                        if (adapter.GetDesc1(out var desc) < 0
                            || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0
                            || !IsRenderGpu(desc.AdapterLuidLow, desc.AdapterLuidHigh))
                            continue;

                        list.Add(new Adapter
                        {
                            Index = list.Count,
                            Name = desc.Description,
                            VendorId = desc.VendorId,
                            DeviceId = desc.DeviceId,
                            Luid = ((long)desc.AdapterLuidHigh << 32) | desc.AdapterLuidLow,
                            RendersVdd = ListsParsecDisplay(adapter),
                        });
                    }
                    finally
                    {
                        Marshal.ReleaseComObject(adapter);
                    }
                }
            }
            finally
            {
                Marshal.ReleaseComObject(factory);
            }

            return list;
        }

        /// <summary>
        /// The first GPU of a vendor in DXGI's order: the one the driver picks
        /// itself for PreferredRenderAdapterVendorId when it starts.
        /// </summary>
        public static Adapter FirstOfVendor(uint vendorId)
        {
            return List().Find(a => a.VendorId == vendorId);
        }

        static bool ListsParsecDisplay(IDXGIAdapter1 adapter)
        {
            for (uint i = 0; ; i++)
            {
                if (adapter.EnumOutputs(i, out var output) < 0)
                    return false;

                try
                {
                    if (output.GetDesc(out var desc) >= 0 && IsParsecMonitor(desc.DeviceName))
                        return true;
                }
                finally
                {
                    Marshal.ReleaseComObject(output);
                }
            }
        }

        // The monitor on a GDI display device: MONITOR\PSCCDD0\... for Parsec's.
        static bool IsParsecMonitor(string deviceName)
        {
            var dd = new DISPLAY_DEVICE { cb = Marshal.SizeOf(typeof(DISPLAY_DEVICE)) };
            return EnumDisplayDevices(deviceName, 0, ref dd, 0)
                && dd.DeviceID != null
                && dd.DeviceID.IndexOf(Core.DISPLAY_ID, StringComparison.OrdinalIgnoreCase) >= 0;
        }

        // The kernel's adapter type: a GPU that renders, not an indirect
        // display adapter or a software one. Kept when the kernel can't tell.
        static unsafe bool IsRenderGpu(uint luidLow, int luidHigh)
        {
            var open = new D3DKMT_OPENADAPTERFROMLUID { LuidLow = luidLow, LuidHigh = luidHigh };
            if (D3DKMTOpenAdapterFromLuid(ref open) != 0)
                return true;

            uint type = 0;
            var query = new D3DKMT_QUERYADAPTERINFO
            {
                hAdapter = open.hAdapter,
                Type = KMTQAITYPE_ADAPTERTYPE,
                pPrivateDriverData = (IntPtr)(&type),
                PrivateDriverDataSize = sizeof(uint),
            };
            int status = D3DKMTQueryAdapterInfo(ref query);

            var close = new D3DKMT_CLOSEADAPTER { hAdapter = open.hAdapter };
            D3DKMTCloseAdapter(ref close);

            if (status != 0)
                return true;

            return (type & ADAPTERTYPE_RENDER_SUPPORTED) != 0
                && (type & (ADAPTERTYPE_SOFTWARE_DEVICE | ADAPTERTYPE_INDIRECT_DISPLAY_DEVICE)) == 0;
        }

        const uint DXGI_ADAPTER_FLAG_SOFTWARE = 2;

        const int KMTQAITYPE_ADAPTERTYPE = 15;
        const uint ADAPTERTYPE_RENDER_SUPPORTED = 0x1;           // D3DKMT_ADAPTERTYPE bits
        const uint ADAPTERTYPE_SOFTWARE_DEVICE = 0x4;
        const uint ADAPTERTYPE_INDIRECT_DISPLAY_DEVICE = 0x40;

        [DllImport("dxgi.dll")]
        static extern int CreateDXGIFactory1(ref Guid riid, out IDXGIFactory1 factory);

        [DllImport("gdi32.dll")]
        static extern int D3DKMTOpenAdapterFromLuid(ref D3DKMT_OPENADAPTERFROMLUID open);

        [DllImport("gdi32.dll")]
        static extern int D3DKMTQueryAdapterInfo(ref D3DKMT_QUERYADAPTERINFO query);

        [DllImport("gdi32.dll")]
        static extern int D3DKMTCloseAdapter(ref D3DKMT_CLOSEADAPTER close);

        [StructLayout(LayoutKind.Sequential)]
        struct D3DKMT_OPENADAPTERFROMLUID
        {
            public uint LuidLow;
            public int LuidHigh;
            public uint hAdapter;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct D3DKMT_QUERYADAPTERINFO
        {
            public uint hAdapter;
            public int Type;
            public IntPtr pPrivateDriverData;
            public uint PrivateDriverDataSize;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct D3DKMT_CLOSEADAPTER
        {
            public uint hAdapter;
        }

        [DllImport("user32.dll", EntryPoint = "EnumDisplayDevicesW", CharSet = CharSet.Unicode)]
        [return: MarshalAs(UnmanagedType.Bool)]
        static extern bool EnumDisplayDevices(string device, uint index, ref DISPLAY_DEVICE info, uint flags);

        // COM vtables in declaration order: every method up to the last one
        // used is declared, base interfaces first.

        [ComImport, Guid("770aae78-f26f-4dba-a829-253c83d1b387"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IDXGIFactory1
        {
            [PreserveSig] int SetPrivateData(ref Guid name, uint size, IntPtr data);
            [PreserveSig] int SetPrivateDataInterface(ref Guid name, IntPtr unknown);
            [PreserveSig] int GetPrivateData(ref Guid name, ref uint size, IntPtr data);
            [PreserveSig] int GetParent(ref Guid riid, out IntPtr parent);
            [PreserveSig] int EnumAdapters(uint index, out IntPtr adapter);
            [PreserveSig] int MakeWindowAssociation(IntPtr window, uint flags);
            [PreserveSig] int GetWindowAssociation(out IntPtr window);
            [PreserveSig] int CreateSwapChain(IntPtr device, IntPtr desc, out IntPtr swapChain);
            [PreserveSig] int CreateSoftwareAdapter(IntPtr module, out IntPtr adapter);
            [PreserveSig] int EnumAdapters1(uint index, out IDXGIAdapter1 adapter);
        }

        [ComImport, Guid("29038f61-3839-4626-91fd-086879011a05"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IDXGIAdapter1
        {
            [PreserveSig] int SetPrivateData(ref Guid name, uint size, IntPtr data);
            [PreserveSig] int SetPrivateDataInterface(ref Guid name, IntPtr unknown);
            [PreserveSig] int GetPrivateData(ref Guid name, ref uint size, IntPtr data);
            [PreserveSig] int GetParent(ref Guid riid, out IntPtr parent);
            [PreserveSig] int EnumOutputs(uint index, out IDXGIOutput output);
            [PreserveSig] int GetDesc(IntPtr desc);
            [PreserveSig] int CheckInterfaceSupport(ref Guid name, out long umdVersion);
            [PreserveSig] int GetDesc1(out DXGI_ADAPTER_DESC1 desc);
        }

        [ComImport, Guid("ae02eedb-c735-4690-8d52-5a8dc20213aa"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IDXGIOutput
        {
            [PreserveSig] int SetPrivateData(ref Guid name, uint size, IntPtr data);
            [PreserveSig] int SetPrivateDataInterface(ref Guid name, IntPtr unknown);
            [PreserveSig] int GetPrivateData(ref Guid name, ref uint size, IntPtr data);
            [PreserveSig] int GetParent(ref Guid riid, out IntPtr parent);
            [PreserveSig] int GetDesc(out DXGI_OUTPUT_DESC desc);
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct DXGI_ADAPTER_DESC1
        {
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string Description;
            public uint VendorId;
            public uint DeviceId;
            public uint SubSysId;
            public uint Revision;
            public UIntPtr DedicatedVideoMemory;
            public UIntPtr DedicatedSystemMemory;
            public UIntPtr SharedSystemMemory;
            public uint AdapterLuidLow;
            public int AdapterLuidHigh;
            public uint Flags;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct DXGI_OUTPUT_DESC
        {
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
            public string DeviceName;
            public int Left, Top, Right, Bottom;
            public int AttachedToDesktop;
            public int Rotation;
            public IntPtr Monitor;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct DISPLAY_DEVICE
        {
            public int cb;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
            public string DeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceString;
            public int StateFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceID;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceKey;
        }
    }
}
