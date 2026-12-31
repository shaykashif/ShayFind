using System;
#if NETFRAMEWORK
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;

namespace System.Runtime.CompilerServices
{
    internal static class IsExternalInit { }
}
#endif

namespace ShayFind
{
    internal static class NumberRange
    {
        internal static int Clamp(int value, int min, int max) => Math.Max(min, Math.Min(value, max));
        internal static double Clamp(double value, double min, double max) => Math.Max(min, Math.Min(value, max));
    }

#if NETFRAMEWORK
    internal static class FrameworkSupport
    {
        internal static Task WaitForExitAsync(this Process process) => Task.Run(process.WaitForExit);

        internal static string ReplaceLineEndings(this string text, string replacement) =>
            text.Replace("\r\n", replacement).Replace("\n", replacement).Replace("\r", replacement)
                .Replace("\f", replacement).Replace("\u0085", replacement)
                .Replace("\u2028", replacement).Replace("\u2029", replacement);

        internal static async Task<T> WaitAsync<T>(this Task<T> task, TimeSpan timeout)
        {
            if (await Task.WhenAny(task, Task.Delay(timeout)).ConfigureAwait(false) != task)
                throw new TimeoutException();
            return await task.ConfigureAwait(false);
        }
    }

    // Keep the system file picker, ownership, recent-item suppression and shortcut
    // policy on Framework, where the managed WPF dialog lacks these options.
    internal sealed class OpenFolderDialog : OpenFileDialog
    {
        public string FolderName => FileName;
    }

    internal class OpenFileDialog
    {
        public string Title { get; set; } = "";
        public string Filter { get; set; } = "";
        public bool AddToRecent { get; set; }
        public bool DereferenceLinks { get; set; }
        public string FileName { get; private set; } = "";

        public bool ShowDialog(Window owner)
        {
            const uint PickFolders = 0x20, ForceFileSystem = 0x40, NoChangeDir = 8,
                NoDereferenceLinks = 0x100000, DontAddToRecent = 0x2000000;
            var clsid = new Guid("DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7");
            var dialog = (IFileDialog)Activator.CreateInstance(Type.GetTypeFromCLSID(clsid, true));
            try
            {
                dialog.GetOptions(out uint options);
                if (this is OpenFolderDialog) options |= PickFolders;
                if (!DereferenceLinks) options |= NoDereferenceLinks;
                if (!AddToRecent) options |= DontAddToRecent;
                dialog.SetOptions(options | ForceFileSystem | NoChangeDir);
                dialog.SetTitle(Title);
                if (Filter.Length > 0)
                {
                    var pairs = Filter.Split('|');
                    var filters = new FilterSpec[pairs.Length / 2];
                    for (int i = 0; i < filters.Length; i++)
                        filters[i] = new FilterSpec { Name = pairs[2 * i], Pattern = pairs[2 * i + 1] };
                    dialog.SetFileTypes((uint)filters.Length, filters);
                }
                int hr = dialog.Show(new WindowInteropHelper(owner).Handle);
                if (hr == unchecked((int)0x800704C7)) return false;
                Marshal.ThrowExceptionForHR(hr);
                dialog.GetResult(out var item);
                try
                {
                    item.GetDisplayName(0x80058000, out var path); // SIGDN_FILESYSPATH
                    FileName = path;
                    return true;
                }
                finally { Marshal.ReleaseComObject(item); }
            }
            finally { Marshal.ReleaseComObject(dialog); }
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct FilterSpec
        {
            [MarshalAs(UnmanagedType.LPWStr)] public string Name;
            [MarshalAs(UnmanagedType.LPWStr)] public string Pattern;
        }

        // Unused entries preserve the order of the COM vtable.
        [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("42F85136-DB7E-439C-85F1-E4075D135FC8")]
        private interface IFileDialog
        {
            [PreserveSig] int Show(IntPtr parent);
            void SetFileTypes(uint count, [In, MarshalAs(UnmanagedType.LPArray, SizeParamIndex = 0)] FilterSpec[] filters);
            void SetFileTypeIndex();
            void GetFileTypeIndex();
            void Advise();
            void Unadvise();
            void SetOptions(uint options);
            void GetOptions(out uint options);
            void SetDefaultFolder();
            void SetFolder();
            void GetFolder();
            void GetCurrentSelection();
            void SetFileName();
            void GetFileName();
            void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
            void SetOkButtonLabel();
            void SetFileNameLabel();
            void GetResult(out IShellItem item);
        }

        [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("43826D1E-E718-42EE-BC55-A1E261C37BFE")]
        private interface IShellItem
        {
            void BindToHandler();
            void GetParent();
            void GetDisplayName(uint mode, [MarshalAs(UnmanagedType.LPWStr)] out string path);
        }
    }
#endif
}
