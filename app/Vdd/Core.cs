using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace ParsecDisplay.Vdd
{
    internal static unsafe class Core
    {
        public const string NAME = "Parsec Virtual Display";

        public const string DISPLAY_ID = "PSCCDD0";
        public const string DISPLAY_NAME = "ParsecVDA";

        public const string ADAPTER = "Parsec Virtual Display Adapter";
        public const string ADAPTER_GUID = "{00b41627-04c4-429e-a26e-0265cf50c8fa}";

        public const string HARDWARE_ID = @"Root\Parsec\VDA";
        public const string CLASS_GUID = "{4d36e968-e325-11ce-bfc1-08002be10318}";

        // actually 16 devices could be created per adapter
        // so just use a half to avoid plugging lag
        public static int MAX_DISPLAYS => 8;

        // The driver holds an ADD or REMOVE until about 3 s after the previous
        // one (docs/PARSEC_VDD_RE.md, section 3), and a REMOVE that times out
        // and is cancelled is lost. Wait well past the hold.
        const int ADD_REMOVE_TIMEOUT = 5000;

        public static bool OpenHandle(out IntPtr vdd)
        {
            if (Device.OpenHandle(ADAPTER_GUID, out vdd))
            {
                Update(vdd);
                return true;
            }

            return false;
        }

        public static void CloseHandle(IntPtr vdd)
        {
            Device.CloseHandle(vdd);
        }

        public static List<Display> GetDisplays(out bool noMonitors)
        {
            var displays = Display.GetAllDisplays();
            noMonitors = displays.Count == 0;

            displays = displays.FindAll(d => d.DisplayName
                .Equals(DISPLAY_ID, StringComparison.OrdinalIgnoreCase));

            noMonitors = displays.Count == 0 && noMonitors;
            return displays;
        }

        public static List<Display> GetDisplays()
        {
            return GetDisplays(out var _);
        }

        /// <summary>
        /// Count active non-Parsec displays. Used by the fallback-display
        /// feature to decide whether the host has any "real" output.
        /// </summary>
        public static int CountPhysicalDisplays()
        {
            int count = 0;
            foreach (var d in Display.GetAllDisplays())
            {
                if (d.Active && !d.DisplayName.Equals(DISPLAY_ID, StringComparison.OrdinalIgnoreCase))
                    count++;
            }
            return count;
        }

        /// <summary>
        /// Query the driver device status.
        /// </summary>
        public static Device.Status QueryStatus(out Version version)
        {
            return Device.QueryStatus(CLASS_GUID, HARDWARE_ID, out version);
        }

        /// <summary>
        /// Get driver version from the device handle.
        /// </summary>
        public static bool GetVersion(IntPtr vdd, out string version)
        {
            if (IoControl(vdd, IoCtlCode.IOCTL_VERSION, null, out int vernum, 100))
            {
                int major = (vernum >> 16) & 0xFFFF;
                int minor = vernum & 0xFFFF;
                version = $"{major}.{minor}";
                return true;
            }
            else
            {
                version = "(unknown)";
                return false;
            }
        }

        /// <summary>
        /// Add a virtual display and retrieve the index.
        /// </summary>
        public static bool AddDisplay(IntPtr vdd, out int index)
        {
            if (IoControl(vdd, IoCtlCode.IOCTL_ADD, null, out index, ADD_REMOVE_TIMEOUT))
            {
                Update(vdd);
                return true;
            }

            return false;
        }

        /// <summary>
        /// Remove an added display by index.
        /// </summary>
        public static bool RemoveDisplay(IntPtr vdd, int index)
        {
            var input = new byte[2];
            input[1] = (byte)(index & 0xFF);

            if (IoControl(vdd, IoCtlCode.IOCTL_REMOVE, input, ADD_REMOVE_TIMEOUT))
            {
                Update(vdd);
                return true;
            }

            return false;
        }

        /// <summary>
        /// Update driver session to keep added displays alive.
        /// </summary>
        public static void Update(IntPtr vdd)
        {
            IoControl(vdd, IoCtlCode.IOCTL_UPDATE, null, 1000);
        }

        /// <summary>
        /// Render the virtual displays on the GPU with this LUID. Windows moves
        /// them at once; the choice lasts until the adapter restarts.
        /// </summary>
        public static bool SetRenderAdapter(IntPtr vdd, long luid)
        {
            // Byte 0 stays zero, the LUID takes bytes 1 to 8.
            var input = new byte[9];
            BitConverter.GetBytes(luid).CopyTo(input, 1);

            return IoControl(vdd, IoCtlCode.IOCTL_SET_RENDER_ADAPTER, input, 1000);
        }

        private enum IoCtlCode
        {
            IOCTL_ADD       = 0x22E004,
            IOCTL_REMOVE    = 0x22A008,
            IOCTL_UPDATE    = 0x22A00C,
            IOCTL_VERSION   = 0x22E010,

            // new code in driver v0.45, unused in Parsec app: render the
            // virtual displays on the GPU whose LUID is at input bytes 1 to 8
            // (docs/PARSEC_VDD_RE.md, section 13)
            IOCTL_SET_RENDER_ADAPTER = 0x22A014,
        }

        /// <summary>
        /// Send IO control code to the driver device handle.
        /// </summary>
        private static bool IoControl(IntPtr handle, IoCtlCode code, byte[] input, int* result, int timeout)
        {
            if (handle == IntPtr.Zero || handle == (IntPtr)(-1))
                return false;

            var InBuffer = new byte[32];
            var Overlapped = new Native.OVERLAPPED();

            if (input != null && input.Length > 0)
                Array.Copy(input, InBuffer, Math.Min(input.Length, InBuffer.Length));

            fixed (byte* buffer = InBuffer)
            {
                int outputLength = result != null ? sizeof(int) : 0;
                Overlapped.hEvent = Native.CreateEvent(null, false, false, null);
                if (Overlapped.hEvent == IntPtr.Zero)
                    return false;

                try
                {
                    // Match vdd.c semantics: issue the IOCTL and ALWAYS poll
                    // the overlapped result, regardless of DeviceIoControl's
                    // return value. Drivers can return FALSE with non-
                    // ERROR_IO_PENDING codes while still queuing the IO; the
                    // OVERLAPPED tracks the real outcome.
                    Native.DeviceIoControl(handle, (uint)code,
                        buffer, InBuffer.Length,
                        result, outputLength,
                        null, ref Overlapped);

                    bool success = Native.GetOverlappedResultEx(handle, ref Overlapped,
                        out var _, timeout, false);

                    if (code != IoCtlCode.IOCTL_UPDATE)
                        Log.Debug("IoControl {0} -> {1}, err={2}",
                            code, success, DumpErrorCode(Marshal.GetLastWin32Error()));

                    // If the wait fails (timeout/error), the IO may still be
                    // pending in the kernel. Cancel and BLOCK until truly done
                    // — otherwise the kernel could write into our stack frame
                    // after we return, AV-ing the next call on this thread.
                    if (!success)
                    {
                        Native.CancelIoEx(handle, ref Overlapped);
                        Native.GetOverlappedResult(handle, ref Overlapped, out uint _, true);
                    }

                    return success;
                }
                finally
                {
                    Native.CloseHandle(Overlapped.hEvent);
                }
            }
        }

        private static bool IoControl(IntPtr handle, IoCtlCode code, byte[] input, int timeout)
        {
            return IoControl(handle, code, input, null, timeout);
        }

        private static bool IoControl(IntPtr handle, IoCtlCode code, byte[] input, out int result, int timeout)
        {
            int output;
            bool success = IoControl(handle, code, input, &output, timeout);
            result = output;
            return success;
        }

        private static string DumpErrorCode(int code)
        {
            string ret = code.ToString("X");

            if (code == 0)
                ret += " (SUCCESS)";
            else if (code == 0x6)
                ret += " (ERROR_INVALID_HANDLE)";
            else if (code == 0x3E5)
                ret += " (ERROR_IO_PENDING)";

            return ret;
        }
        
        private static class Native
        {
            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            public static extern bool DeviceIoControl(
                IntPtr device, uint code,
                void* lpInBuffer, int nInBufferSize,
                void* lpOutBuffer, int nOutBufferSize,
                void* lpBytesReturned,
                ref OVERLAPPED lpOverlapped
            );

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            public static extern bool GetOverlappedResultEx(
                IntPtr handle,
                ref OVERLAPPED lpOverlapped,
                out uint lpNumberOfBytesTransferred,
                int dwMilliseconds,
                [MarshalAs(UnmanagedType.Bool)] bool bAlertable
            );

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            public static extern bool CancelIoEx(IntPtr handle, ref OVERLAPPED lpOverlapped);

            [DllImport("kernel32.dll", SetLastError = true)]
            [return: MarshalAs(UnmanagedType.Bool)]
            public static extern bool GetOverlappedResult(
                IntPtr handle,
                ref OVERLAPPED lpOverlapped,
                out uint lpNumberOfBytesTransferred,
                [MarshalAs(UnmanagedType.Bool)] bool bWait
            );

            [StructLayout(LayoutKind.Sequential)]
            public struct OVERLAPPED
            {
                public IntPtr Internal;
                public IntPtr InternalHigh;
                public IntPtr Pointer;
                public IntPtr hEvent;
            }

            [DllImport("kernel32.dll", EntryPoint = "CreateEventW", CharSet = CharSet.Unicode)]
            public static extern IntPtr CreateEvent(
                void* lpEventAttributes,
                [MarshalAs(UnmanagedType.Bool)] bool bManualReset,
                [MarshalAs(UnmanagedType.Bool)] bool bInitialState,
                string lpName
            );

            [DllImport("kernel32.dll")]
            [return: MarshalAs(UnmanagedType.Bool)]
            public static extern bool CloseHandle(IntPtr handle);
        }
    }
}