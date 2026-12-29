using System;
using System.IO;
using System.Reflection.PortableExecutable;
using System.Security;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32;

public static class KunkunTsfStatus
{
    // The COM registration used by KunKunIME's system register-ime command.
    private const string ComPath = @"SOFTWARE\Classes\CLSID\{D6101A78-E6DB-5FF2-AA53-D4018795C838}\InprocServer32";

    public static string Notice(string programPath)
    {
        string root = Path.GetDirectoryName(Path.GetFullPath(programPath));
        try
        {
            using (var machine = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry64))
            using (var key = machine.OpenSubKey(@"SOFTWARE\KunKunIME"))
            {
                string installed = key?.GetValue("InstallDir") as string;
                if (String.IsNullOrEmpty(installed) || !SamePath(root, installed)) return "";
            }
            foreach (var view in new[] { RegistryView.Registry64, RegistryView.Registry32 })
            {
                using (var machine = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, view))
                using (var key = machine.OpenSubKey(ComPath))
                {
                    string active = key?.GetValue("") as string;
                    if (String.IsNullOrEmpty(active) || !File.Exists(active))
                        return "Windows 输入法组件的注册不完整。可立即修复，或稍后在设置 → 关于 → 系统组件中检查。";
                    string name = view == RegistryView.Registry64 ? "kunkun_tsf.dll" : "kunkun_tsf_x86.dll";
                    string package = Path.Combine(root, name);
                    if (!SamePath(active, package) && !SameComponent(active, package))
                        return "主程序已升级。Windows 注册的输入法组件与新版不同。现在更新组件需要管理员授权。";
                }
            }
            return "";
        }
        catch (Exception e) when (e is IOException || e is UnauthorizedAccessException || e is SecurityException
                                   || e is ArgumentException || e is BadImageFormatException)
        {
            return "主程序已升级。未能核对 Windows 登记的输入法组件，请在设置 → 关于 → 系统组件中检查。";
        }
    }

    private static bool SamePath(string a, string b)
    {
        return String.Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(a)),
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(b)), StringComparison.OrdinalIgnoreCase);
    }

    public static bool SameComponent(string a, string b)
    {
        var first = File.ReadAllBytes(a);
        var second = File.ReadAllBytes(b);
        if (first.Length != second.Length) return false;
        if (first.AsSpan().SequenceEqual(second)) return true;
        MaskBuildInformation(first);
        MaskBuildInformation(second);
        return first.AsSpan().SequenceEqual(second);
    }

    private static void MaskBuildInformation(byte[] image)
    {
        using (var reader = new PEReader(new MemoryStream(image, false)))
        {
            var headers = reader.PEHeaders;
            if (headers.PEHeader == null) throw new BadImageFormatException();
            Array.Clear(image, headers.CoffHeaderStartOffset + 4, 4); // Linker timestamp.
            Array.Clear(image, headers.PEHeaderStartOffset + 64, 4); // PE checksum.
            var debug = headers.PEHeader.DebugTableDirectory;
            if (debug.Size > 0 && headers.TryGetDirectoryOffset(debug, out int offset))
                for (int i = 0; i < reader.ReadDebugDirectory().Length; i++)
                    Array.Clear(image, offset + 28 * i + 4, 4); // IMAGE_DEBUG_DIRECTORY.TimeDateStamp.

            foreach (var section in headers.SectionHeaders)
            {
                var data = image.AsSpan(section.PointerToRawData, section.SizeOfRawData);
                if (section.Name == ".rdata")
                {
                    // dllmain.cpp puts __TIME__ and __DATE__ beside this particular log message.
                    int log = data.IndexOf(Encoding.Unicode.GetBytes("DllMain PROCESS_ATTACH pid="));
                    if (log < 48) continue;
                    var prefix = Encoding.Latin1.GetString(data.Slice(log - 48, 48));
                    var stamp = Regex.Match(prefix, @"(?<time>[0-9]{2}:[0-9]{2}:[0-9]{2})\x00+(?<date>[A-Z][a-z]{2} [ 0-9][0-9] [0-9]{4})\x00+\z");
                    if (!stamp.Success) continue;
                    foreach (string field in new[] { "time", "date" })
                        data.Slice(log - 48 + stamp.Groups[field].Index, stamp.Groups[field].Length).Clear();
                }
                if (section.Name == ".rsrc")
                {
                    // Mask only the Win32 version resource. Icons, manifest, imports, code,
                    // other constants and any unfamiliar layout still compare byte-for-byte.
                    int key = data.IndexOf(Encoding.Unicode.GetBytes("VS_VERSION_INFO\0"));
                    if (key < 6) continue;
                    int start = key - 6;
                    int length = BitConverter.ToUInt16(data.Slice(start, 2));
                    int fixedInfo = (key + 32 + 3) & ~3;
                    if (length < 92 || length > data.Length - start || fixedInfo + 52 > start + length
                        || BitConverter.ToUInt32(data.Slice(fixedInfo, 4)) != 0xfeef04bdU) continue;
                    data.Slice(start, length).Clear();
                }
            }
        }
    }
}
