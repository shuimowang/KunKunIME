using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.IO.Pipes;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32.SafeHandles;

public static class KunkunPackageUpgrade
{
    const string Exe = "KunKunIME.exe";
    const string Inventory = "uninstall-manifest.json";
    const string Workspace = ".kunkun-quicker-update-v1";
    const string Owner = "KunKunIME Quicker update 1";
    static readonly StringComparer Names = StringComparer.OrdinalIgnoreCase;

    // The previous and incoming factory hashes are also the write-ahead journal.
    // User-modified data never enters the journal or its temporary directories.
    public sealed class Change
    {
        public string Path { get; set; }
        public string Before { get; set; }
        public string After { get; set; }
    }

    static bool Same(string left, string right) { return Names.Equals(left, right); }
    static InvalidDataException Invalid(string message) { return new InvalidDataException(message); }
    static bool HashFormat(string value) { return value != null && Regex.IsMatch(value, @"\A[0-9a-fA-F]{64}\z"); }
    static string Hash(Stream source) { return Convert.ToHexString(SHA256.HashData(source)); }

    static FileAttributes? Attributes(string path)
    {
        try { return File.GetAttributes(path); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
    }

    static void NoLinks(string path)
    {
        for (string p = path; p != null; p = Path.GetDirectoryName(p))
        {
            var attributes = Attributes(p);
            if (attributes.HasValue && (attributes.Value & FileAttributes.ReparsePoint) != 0)
                throw Invalid("升级路径含链接或重解析点：" + p);
        }
    }

    static string InstalledRoot(string program)
    {
        if (String.IsNullOrWhiteSpace(program) || !Path.IsPathFullyQualified(program) || !Same(Path.GetFileName(program), Exe))
            throw Invalid("无法识别困困输入法主程序路径。");
        string root = Path.GetDirectoryName(Path.GetFullPath(program));
        if (Same(Path.TrimEndingDirectorySeparator(root), Path.TrimEndingDirectorySeparator(Path.GetPathRoot(root))))
            throw Invalid("请将困困输入法放在独立的程序目录。");
        return root;
    }

    static void CheckName(string name)
    {
        if (String.IsNullOrEmpty(name) || name.Contains('\\') || name.Contains('~'))
            throw Invalid("发行清单中的文件路径无效。");
        string[] parts = name.Split('/');
        foreach (string component in parts)
            if (component.Length == 0 || component.EndsWith(".", StringComparison.Ordinal) ||
                component.EndsWith(" ", StringComparison.Ordinal) || component.IndexOfAny(Path.GetInvalidFileNameChars()) != -1 ||
                Regex.IsMatch(component, @"\A(CON|PRN|AUX|NUL|COM[0-9¹²³]|LPT[0-9¹²³])(?:\.|\z)", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant))
                throw Invalid("发行清单中的文件路径无效：" + name);
        if (parts.Length == 1 ? !(IsBinary(name) || Same(name, Inventory) || Same(name, "使用说明.md") ||
            Same(name, "卸载Windows输入法注册.md") || Same(name, "MCP.md")) :
            !(Same(parts[0], "data") || Same(parts[0], "data_custom") || Same(parts[0], "licenses")))
            throw Invalid("发行清单含有程序文件范围以外的路径：" + name);
    }

    static bool IsBinary(string name)
    {
        return Same(name, Exe) || Same(name, "kunkun_tsf.dll") || Same(name, "kunkun_tsf_x86.dll");
    }

    static string SumIfPresent(string file)
    {
        NoLinks(file);
        if (!Attributes(file).HasValue) return null;
        using (var stream = File.OpenRead(file)) return Hash(stream);
    }

    static Dictionary<string,string> ReadManifest(string file)
    {
        NoLinks(file);
        using (var input = File.OpenRead(file))
        using (var doc = JsonDocument.Parse(input))
        {
            var result = new Dictionary<string,string>(Names);
            if (doc.RootElement.GetProperty("product").GetString() != "KunKunIME")
                throw Invalid("安装清单不属于困困输入法。");
            foreach (var entry in doc.RootElement.GetProperty("files").EnumerateArray())
            {
                string name = entry.GetProperty("path").GetString();
                string hash = entry.GetProperty("sha256").GetString();
                CheckName(name);
                if (Same(name, Inventory) || !HashFormat(hash) || !result.TryAdd(name, hash))
                    throw Invalid("安装清单中有重复或不完整的文件记录：" + name);
            }
            if (!result.ContainsKey(Exe) || !result.ContainsKey("kunkun_tsf.dll") || !result.ContainsKey("kunkun_tsf_x86.dll") ||
                !result.ContainsKey("data/config.toml") || !result.ContainsKey("data_custom/custom.toml"))
                throw Invalid("安装清单缺少困困输入法必需的文件。");
            return result;
        }
    }

    static Version ProductVersion(string path)
    {
        var info = FileVersionInfo.GetVersionInfo(path);
        Version version;
        if (info.ProductName != "困困输入法" || !Version.TryParse(info.ProductVersion, out version) || version.Build < 0)
            throw Invalid("程序标识或版本无法识别：" + Path.GetFileName(path));
        return new Version(version.Major, version.Minor, version.Build);
    }

    static Dictionary<string,string> Extract(string archive, string stage, Version wanted, string digest, long length)
    {
        var files = new Dictionary<string,string>(Names);
        using (var stream = File.OpenRead(archive))
        {
            if (!HashFormat(digest) || length <= 0 || stream.Length != length || !Same(Hash(stream), digest))
                throw Invalid("下载包大小或 SHA-256 校验失败，请重新下载。");
            stream.Position = 0;
            using (var zip = new ZipArchive(stream, ZipArchiveMode.Read))
            {
                const string prefix = "困困输入法/";
                foreach (var entry in zip.Entries)
                {
                    if (!entry.FullName.StartsWith(prefix, StringComparison.Ordinal) || entry.Name.Length == 0 ||
                        (entry.ExternalAttributes & (int)FileAttributes.ReparsePoint) != 0 ||
                        ((entry.ExternalAttributes >> 16) & 0xF000) == 0xA000)
                        throw Invalid("程序包的目录结构不符合正式版。");
                    string name = entry.FullName.Substring(prefix.Length);
                    CheckName(name);
                    string file = Path.Combine(stage, name);
                    Directory.CreateDirectory(Path.GetDirectoryName(file));
                    using (var src = entry.Open())
                    using (var dst = new FileStream(file, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None))
                    {
                        src.CopyTo(dst);
                        dst.Position = 0;
                        files.Add(name, Hash(dst));
                    }
                }
            }
        }
        var manifest = ReadManifest(Path.Combine(stage, Inventory));
        if (files.Count != manifest.Count + 1 || manifest.Any(x => !files.TryGetValue(x.Key, out var h) || !Same(h, x.Value)) ||
            ProductVersion(Path.Combine(stage, Exe)) != wanted)
            throw Invalid("程序包文件、清单或版本号不一致。");
        return files;
    }

    // Track skipped files separately from the journal. It must never own
    // locally edited files, even when a later step rolls back.
    sealed class UpgradePlan : List<Change>
    {
        public readonly List<string> Preserved = new List<string>();

        public string Notice()
        {
            if (Preserved.Count == 0) return "";
            var lines = new List<string> {
                "已保留以下与原安装清单不同的文件。新版不会覆盖其中的现有设置："
            };
            if (Preserved.Any(n => Same(n, "data_custom/config.toml") || Same(n, "data/config.toml")))
                lines.Add("拼音补全、快捷键等默认值可能受影响。请在设置中核对「词组最多超出」等选项。");
            lines.AddRange(Preserved.Select(name => "• " + name));
            return String.Join(Environment.NewLine, lines);
        }
    }

    static UpgradePlan Plan(string root, Dictionary<string,string> incoming)
    {
        string manifestPath = Path.Combine(root, Inventory);
        bool hasManifest = File.Exists(manifestPath);
        var old = hasManifest ? ReadManifest(manifestPath) : new Dictionary<string,string>(Names);
        if (hasManifest) old[Inventory] = SumIfPresent(manifestPath);
        var changes = new UpgradePlan();
        foreach (var name in old.Keys.Union(incoming.Keys, Names)
            .OrderBy(n => Same(n, Exe) ? 2 : Same(n, Inventory) ? 1 : 0).ThenBy(n => n, Names))
        {
            old.TryGetValue(name, out var factory);
            incoming.TryGetValue(name, out var after);
            string before = SumIfPresent(Path.Combine(root, name));
            if (Same(before, after)) continue;
            if (before != null && !Same(before, factory))
            {
                // Older bundles had no inventory. Their three fixed program images
                // can be upgraded; existing data with uncertain ownership is kept.
                if (!IsBinary(name))
                {
                    changes.Preserved.Add(name);
                    continue;
                }
                if (hasManifest) throw Invalid("安装目录的程序组件曾被修改，已保留原文件：" + name);
                if (FileVersionInfo.GetVersionInfo(Path.Combine(root, name)).ProductName != "困困输入法")
                    throw Invalid("安装目录含有无法确认归属的组件：" + name);
            }
            changes.Add(new Change { Path = name, Before = before, After = after });
        }
        return changes;
    }

    static void WriteCommitFile(string path, byte[] bytes)
    {
        string pending = path + ".writing";
        using (var stream = new FileStream(pending, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            stream.Write(bytes, 0, bytes.Length);
            stream.Flush(true);
        }
        File.Move(pending, path);
    }

    static void Move(string source, string dest)
    {
        NoLinks(source);
        NoLinks(dest);
        Directory.CreateDirectory(Path.GetDirectoryName(dest));
        File.Move(source, dest);
    }

    static void Restore(string root, string txn)
    {
        var changes = JsonSerializer.Deserialize<List<Change>>(File.ReadAllBytes(Path.Combine(txn, "plan.json")));
        var seen = new HashSet<string>(Names);
        foreach (Change change in changes)
        {
            CheckName(change.Path);
            if (!seen.Add(change.Path) || (change.Before != null && !HashFormat(change.Before)) ||
                (change.After != null && !HashFormat(change.After)) || Same(change.Before, change.After))
                throw Invalid("暂存的升级清单无效。");
        }
        foreach (Change change in Enumerable.Reverse(changes))
        {
            string path = Path.Combine(root, change.Path);
            string saved = Path.Combine(txn, "old", change.Path);
            string pending = Path.Combine(txn, "new", change.Path);
            NoLinks(saved);
            NoLinks(pending);
            // A previous file is moved aside before the incoming one is moved
            // into place. An untouched later entry may be locked or edited by
            // the user. Never read or restore that entry during rollback.
            if (change.Before != null && !File.Exists(saved)) continue;
            if (change.Before == null && File.Exists(pending)) continue;
            string before = SumIfPresent(saved);
            string now = SumIfPresent(path);
            if (Same(now, change.Before)) continue;
            if (!Same(before, change.Before) || (now != null && !Same(now, change.After)))
                throw new IOException("恢复升级时发现文件已被其他程序修改，请保留暂存目录并检查：" + path);
            if (now != null) File.Delete(path);
            if (before != null) Move(saved, path);
        }
    }

    static bool SharingViolation(Exception error)
    {
        int code = error.HResult & 0xffff;
        return code == 32 || code == 33 || code == 1224;
    }

    static bool BusyImage(string path, Exception error)
    {
        if (!IsBinary(Path.GetFileName(path))) return false;
        if (SharingViolation(error)) return true;
        // Deleting a mapped image can report access denied. Distinguish it
        // from a read-only file or a directory ACL before starting another update.
        if (!(error is UnauthorizedAccessException)) return false;
        try { using (File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { } }
        catch (IOException e) when (SharingViolation(e)) { return true; }
        catch (UnauthorizedAccessException) { }
        return false;
    }

    static bool RemoveStage(string path, bool deferBusyImages = false)
    {
        // Do not recurse through links, including links created since extraction.
        bool empty = true;
        foreach (string child in Directory.EnumerateFileSystemEntries(path))
        {
            var flags = File.GetAttributes(child);
            if ((flags & FileAttributes.ReparsePoint) != 0) throw Invalid("暂存目录包含链接，已停止清理。");
            if ((flags & FileAttributes.Directory) != 0) RemoveStage(child);
            else
            {
                try { File.Delete(child); }
                catch (Exception e) when (deferBusyImages && BusyImage(child, e)) { empty = false; }
            }
        }
        if (empty) Directory.Delete(path);
        return empty;
    }

    // A locked image may keep the canonical journal alive across several
    // releases. Only completed journals may coexist with the next transaction.
    static IEnumerable<string> Journals(string root)
    {
        if (!Directory.Exists(root)) yield break;
        string primary = Path.Combine(root, Workspace);
        if (Attributes(primary).HasValue) yield return primary;
        string prefix = Workspace + ".txn-";
        foreach (string entry in Directory.EnumerateFileSystemEntries(root, prefix + "*"))
        {
            string name = Path.GetFileName(entry);
            if (name.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) &&
                Guid.TryParseExact(name.Substring(prefix.Length), "N", out _)) yield return entry;
        }
    }

    static bool RecoverJournal(string root, string txn, bool opening, ref bool restart)
    {
        NoLinks(txn);
        string marker = Path.Combine(txn, "owner.txt");
        NoLinks(marker);
        if (!File.Exists(marker) || new FileInfo(marker).Length != Encoding.UTF8.GetByteCount(Owner) ||
            File.ReadAllText(marker) != Owner)
        {
            if (opening) return false;
            throw Invalid("升级暂存目录已被其他文件占用：" + txn);
        }
        string restartFile = Path.Combine(txn, "restart");
        NoLinks(restartFile);
        restart |= File.Exists(restartFile);
        string plan = Path.Combine(txn, "plan.json");
        string done = Path.Combine(txn, "done");
        NoLinks(plan);
        NoLinks(done);
        bool committed = File.Exists(done);
        if (committed && (new FileInfo(done).Length != 1 || File.ReadAllBytes(done)[0] != 1))
            throw Invalid("升级暂存目录的提交标记无效：" + txn);
        if (!committed && File.Exists(plan)) Restore(root, txn);
        // Mapped old images (e.g. an open MCP client) may prevent immediate cleanup.
        // Keep the ownership and commit markers until temporary payloads are gone.
        bool waitingForImage = false;
        foreach (string dir in new[] { "old", "new" })
        {
            string path = Path.Combine(txn, dir);
            NoLinks(path);
            if (Directory.Exists(path))
            {
                try { if (!RemoveStage(path, committed && dir == "old")) waitingForImage = true; }
                catch (IOException) when (committed) { return false; }
                catch (UnauthorizedAccessException) when (committed) { return false; }
            }
        }
        if (waitingForImage) return true;
        foreach (var name in new[] { "plan.json.writing", "restart.writing", "done.writing", "restart", "plan.json", "done" })
            File.Delete(Path.Combine(txn, name));
        // Detach the transaction while it still has an owner marker. Even if
        // Quicker exits during the last two deletions, it cannot block startup.
        string empty = txn + "-" + Guid.NewGuid().ToString("N");
        Directory.Move(txn, empty);
        File.Delete(Path.Combine(empty, "owner.txt"));
        Directory.Delete(empty);
        return true;
    }

    static bool RecoverLocked(string root, bool opening, out bool restart)
    {
        restart = false;
        bool ready = true;
        foreach (string txn in Journals(root).ToArray())
            ready &= RecoverJournal(root, txn, opening, ref restart);
        return ready;
    }

    static void WithLock(string root, Action action)
    {
        // Also serialize with the product's existing uninstall wizard.
        string name = @"Local\KunKunIME-Uninstall-" +
            Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(root.ToUpperInvariant())));
        using (var mutex = new Mutex(false, name))
        {
            try { if (!mutex.WaitOne(8000)) throw new IOException("此安装正在升级或卸载，请完成后再试。"); }
            catch (AbandonedMutexException) { /* ownership transferred */ }
            try { action(); }
            finally { mutex.ReleaseMutex(); }
        }
    }

    public static void Recover(string programPath)
    {
        if (String.IsNullOrWhiteSpace(programPath) || !Path.IsPathFullyQualified(programPath) ||
            !Same(Path.GetFileName(programPath), Exe)) return;
        string root = Path.GetDirectoryName(Path.GetFullPath(programPath));
        if (!Journals(root).Any()) return;
        WithLock(InstalledRoot(programPath), () => {
            // If the host died after stopping the service, restore the service as
            // well as the files. A complete transaction can have a mapped old
            // image awaiting cleanup, so leave a live backend alone.
            RecoverLocked(root, true, out bool restart);
            if (restart)
            {
                using (var running = MatchingService(programPath))
                    if (running == null) using (Launch(programPath, "--service")) { }
            }
        });
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint pid);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern SafeProcessHandle OpenProcess(uint access, bool inheritHandle, int processId);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    static extern bool QueryFullProcessImageNameW(SafeProcessHandle process, uint flags, StringBuilder image, ref uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint WaitForSingleObject(SafeProcessHandle handle, uint milliseconds);

    // A service started by Windows may allow image queries and synchronization
    // without granting the module/VM access requested by Process.MainModule.
    sealed class MatchedProcess : IDisposable
    {
        const uint QueryLimitedInformation = 0x1000;
        const uint Synchronize = 0x100000;
        readonly SafeProcessHandle handle;
        public readonly int Id;

        MatchedProcess(SafeProcessHandle handle, int pid) { this.handle = handle; Id = pid; }

        public static MatchedProcess Open(int pid, string program)
        {
            var handle = OpenProcess(QueryLimitedInformation | Synchronize, false, pid);
            if (handle.IsInvalid)
            {
                int error = Marshal.GetLastWin32Error();
                handle.Dispose();
                if (error == 87) return null; // the process already exited
                throw new Win32Exception(error);
            }
            try
            {
                var image = new StringBuilder(32768);
                uint size = (uint)image.Capacity;
                if (!QueryFullProcessImageNameW(handle, 0, image, ref size))
                {
                    int error = Marshal.GetLastWin32Error();
                    if (WaitForSingleObject(handle, 0) != 0) throw new Win32Exception(error);
                }
                else if (Same(image.ToString(), Path.GetFullPath(program)))
                {
                    var match = new MatchedProcess(handle, pid);
                    handle = null; // retain this exact process across the stop request and wait
                    return match;
                }
                return null;
            }
            finally { if (handle != null) handle.Dispose(); }
        }

        public bool WaitForExit(uint milliseconds)
        {
            uint result = WaitForSingleObject(handle, milliseconds);
            if (result == 258) return false; // WAIT_TIMEOUT
            if (result != 0) throw new Win32Exception(Marshal.GetLastWin32Error());
            return true;
        }

        public bool HasExited { get { return WaitForExit(0); } }
        public void Dispose() { handle.Dispose(); }
    }

    static MatchedProcess MatchingService(string program)
    {
        using (var pipe = new NamedPipeClientStream(".", "kunkun_ime_ctrl", PipeDirection.InOut))
        {
            try { pipe.Connect(500); }
            catch (TimeoutException) { return null; }
            if (!GetNamedPipeServerProcessId(pipe.SafePipeHandle, out var pid))
                throw new IOException("无法确认正在运行的输入服务。");
            return MatchedProcess.Open(checked((int)pid), program);
        }
    }

    static Process Launch(string exe, string args)
    {
        var info = new ProcessStartInfo(exe, args) {
            WorkingDirectory = Path.GetDirectoryName(exe), CreateNoWindow = true, UseShellExecute = false
        };
        return Process.Start(info);
    }

    static void StopService(string exe, MatchedProcess service, Version installed)
    {
        bool legacy = installed < new Version(0, 1, 12);
        using (var pipe = new NamedPipeClientStream(".", "kunkun_ime_ctrl", PipeDirection.InOut, PipeOptions.Asynchronous))
        using (var timeout = new CancellationTokenSource(8000))
        {
            pipe.Connect(1000);
            if (!GetNamedPipeServerProcessId(pipe.SafePipeHandle, out var pid) || pid != service.Id || service.HasExited)
                throw new IOException("正在运行的输入服务已变化，请重试。");
            // The legacy method has no target parameter, so verify the PID on
            // the exact connection carrying the request, not on an earlier one.
            byte[] body = JsonSerializer.SerializeToUtf8Bytes(new {
                version = 1, id = 1, method = legacy ? "system.restart" : "system.stopForUninstall",
                @params = legacy ? (object)new {} : new { executable = exe }
            });
            byte[] size = new byte[4];
            System.Buffers.Binary.BinaryPrimitives.WriteInt32BigEndian(size, body.Length);
            pipe.WriteAsync(size.AsMemory(), timeout.Token).AsTask().GetAwaiter().GetResult();
            pipe.WriteAsync(body.AsMemory(), timeout.Token).AsTask().GetAwaiter().GetResult();
            pipe.ReadExactlyAsync(size.AsMemory(), timeout.Token).AsTask().GetAwaiter().GetResult();
            int length = System.Buffers.Binary.BinaryPrimitives.ReadInt32BigEndian(size);
            if (length <= 0 || length > 65536) throw Invalid("输入服务的退出响应无效。");
            byte[] response = new byte[length];
            pipe.ReadExactlyAsync(response.AsMemory(), timeout.Token).AsTask().GetAwaiter().GetResult();
            using (var doc = JsonDocument.Parse(response))
            {
                var root = doc.RootElement;
                if (root.GetProperty("id").GetInt32() != 1 || !root.TryGetProperty("result", out var result) ||
                    !result.TryGetProperty(legacy ? "ok" : "stopping", out var stopped) ||
                    stopped.ValueKind != JsonValueKind.True)
                    throw new IOException("输入服务未接受正常退出请求，请稍后重试。");
            }
        }
        if (!service.WaitForExit(12000)) throw new IOException("输入服务未能正常保存并退出，请稍后重试。");
        // Earlier builds always spawn a --restarted child that gives up after
        // eight seconds if the named service singleton still exists.
        if (legacy) Thread.Sleep(9000);
    }

    static void CloseSettings(string program, int servicePid)
    {
        int sessionId;
        using (var self = Process.GetCurrentProcess()) sessionId = self.SessionId;
        foreach (var process in Process.GetProcessesByName("KunKunIME"))
        using (process)
        {
            if (process.Id == servicePid || process.SessionId != sessionId ||
                process.MainWindowHandle == IntPtr.Zero) continue;
            using (var target = MatchedProcess.Open(process.Id, program))
            {
                if (target == null || target.HasExited) continue;
                try
                {
                    if ((!process.CloseMainWindow() && !target.HasExited) || !target.WaitForExit(7000))
                        throw new IOException("请关闭此安装的困困输入法设置窗口后再升级。");
                }
                catch (InvalidOperationException) when (target.HasExited) { }
            }
        }
    }

    static string ApplyLocked(string program, string root, string archive, Version wanted, string digest, long length)
    {
        NoLinks(root);
        bool ready = RecoverLocked(root, false, out _);
        string txn = Path.Combine(root, Workspace);
        Version installed = ProductVersion(program);
        if (installed > wanted) throw Invalid("已安装的困困输入法版本更高，已取消降级。");
        if (installed == wanted) return "";
        if (!ready) throw new IOException("上次升级的暂存文件仍无法清理，请检查安装目录的文件占用和权限。");
        if (Directory.Exists(txn)) txn += ".txn-" + Guid.NewGuid().ToString("N");
        // An interrupted or denied marker write must never leave an unowned
        // directory at the recovery path that blocks ordinary launches.
        string preparing = txn + "-" + Guid.NewGuid().ToString("N");
        Directory.CreateDirectory(preparing);
        try
        {
            WriteCommitFile(Path.Combine(preparing, "owner.txt"), Encoding.UTF8.GetBytes(Owner));
            Directory.Move(preparing, txn);
        }
        finally
        {
            if (Directory.Exists(preparing))
            {
                File.Delete(Path.Combine(preparing, "owner.txt.writing"));
                File.Delete(Path.Combine(preparing, "owner.txt"));
                Directory.Delete(preparing);
            }
        }
        string stage = Path.Combine(txn, "new");
        MatchedProcess service = null;
        Mutex guard = null;
        bool restart = false;
        bool consistent = false;
        try
        {
            Directory.CreateDirectory(stage);
            var incoming = Extract(archive, stage, wanted, digest, length);
            var changes = Plan(root, incoming);
            WriteCommitFile(Path.Combine(txn, "plan.json"), JsonSerializer.SerializeToUtf8Bytes<List<Change>>(changes));
            service = MatchingService(program);
            CloseSettings(program, service == null ? -1 : service.Id);
            if (service != null)
            {
                guard = Mutex.OpenExisting(@"Local\KunKunIMEService");
                WriteCommitFile(Path.Combine(txn, "restart"), new byte[] { 1 });
                restart = true;
                StopService(program, service, installed);
            }
            foreach (Change change in changes)
            {
                string file = Path.Combine(root, change.Path);
                if (!Same(SumIfPresent(file), change.Before))
                    throw new IOException("文件在升级期间发生变化：" + change.Path);
                if (change.Before != null) Move(file, Path.Combine(txn, "old", change.Path));
                if (change.After != null) Move(Path.Combine(stage, change.Path), file);
            }
            WriteCommitFile(Path.Combine(txn, "done"), new byte[] { 1 });
            return changes.Notice();
        }
        finally
        {
            try { bool ignored = false; RecoverJournal(root, txn, false, ref ignored); consistent = true; }
            finally
            {
                if (guard != null) guard.Dispose();
                if (service != null)
                {
                    bool exited = service.HasExited;
                    service.Dispose();
                    if (restart && exited && consistent) using (Launch(program, "--service")) { }
                }
            }
        }
    }

    static Version ReleaseVersion(string value)
    {
        Version wanted;
        if (!Version.TryParse(value, out wanted) || wanted.Build < 0 || wanted.Revision >= 0)
            throw Invalid("升级目标不是有效的正式版本。");
        return wanted;
    }

    public static void ExtractForInstall(string archivePath, string destination, string newVersion, string sha256, long expectedBytes)
    {
        string dest = Path.GetFullPath(destination);
        NoLinks(dest);
        if (Attributes(dest).HasValue) throw new IOException("首次安装的解压目录已存在。");
        string staging = Path.Combine(Path.GetDirectoryName(dest), ".extract-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(staging);
        try
        {
            Extract(archivePath, staging, ReleaseVersion(newVersion), sha256, expectedBytes);
            Directory.Move(staging, dest); // fails if another installer got there first
        }
        finally
        {
            if (Directory.Exists(staging)) RemoveStage(staging);
        }
    }

    public static void Apply(string programPath, string archivePath, string newVersion, string sha256, long expectedBytes)
    {
        ApplyWithNotice(programPath, archivePath, newVersion, sha256, expectedBytes);
    }

    public static string ApplyWithNotice(string programPath, string archivePath, string newVersion, string sha256, long expectedBytes)
    {
        string root = InstalledRoot(programPath);
        Version wanted = ReleaseVersion(newVersion);
        try
        {
            string notice = "";
            WithLock(root, () => notice = ApplyLocked(Path.GetFullPath(programPath), root, archivePath, wanted, sha256, expectedBytes));
            return notice;
        }
        catch (UnauthorizedAccessException)
        {
            throw new IOException("没有更新安装目录的权限，或旧程序文件仍在使用。请确认目录允许写入，关闭占用它的客户端后再试。");
        }
        catch (IOException e) when ((e.HResult & 0xffff) == 32 || (e.HResult & 0xffff) == 33 || (e.HResult & 0xffff) == 1224)
        {
            throw new IOException("升级文件正在使用。请先关闭此安装的困困设置或断开占用它的 MCP 客户端，再点动作重试。");
        }
    }
}
