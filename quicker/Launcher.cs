using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using Microsoft.Win32;
using Quicker.Public;
using Quicker.Public.Extensions;

public static string Exec(IStepContext context)
{
    var owner = context.GetRootContext();
    string root = Path.GetFullPath(owner.GetActionDataDirectory());
    string mode = context.GetVarValue<string>("operation", "");
    switch (mode)
    {
        case "resolve":
            return FindProgram(ReadRegisteredRoot(), owner.ReadState("programPath", ""), root);
        case "choose":
            string chosen = context.GetVarValue<string>("selectedFile", "");
            if (!IsInstalledProgram(chosen))
                throw new InvalidDataException("请选择完整解压目录中的 KunKunIME.exe；请保留同目录的输入法 DLL、data 和 data_custom。");
            string normalized = Path.GetFullPath(chosen);
            owner.WriteState("programPath", normalized);
            return normalized;
        case "prepare":
            if (!OperatingSystem.IsWindows() || RuntimeInformation.OSArchitecture != Architecture.X64)
                throw new PlatformNotSupportedException("此安装包适用于 Windows x64，请选择适合本机的困困输入法程序。");
            return CreateStage(root);
        case "install":
            string stage = context.GetVarValue<string>("stageDir", "");
            bool downloaded = context.GetVarValue<bool>("downloaded", false);
            string installed = InstallPackage(root, stage, downloaded, context.GetVarValue<string>("newVersion", ""),
                context.GetVarValue<string>("updateSha", ""), context.GetVarValue<string>("updateSize", ""));
            owner.WriteState("programPath", installed);
            return installed;
        case "check":
        case "checkInstall":
            string[] release = mode == "checkInstall" ? KunkunReleaseCheck.FindInstall() :
                KunkunReleaseCheck.FindUpdate(context.GetVarValue<string>("selectedFile", ""));
            if (release == null) return "";
            context.SetVarValue("currentVersion", release[0]);
            context.SetVarValue("updateUrl", release[2]);
            context.SetVarValue("updateSha", release[3]);
            context.SetVarValue("updateSize", release[4]);
            return release[1];
        case "upgrade":
            return UpgradeInstalled(context, root);
        case "componentStatus":
            return KunkunTsfStatus.Notice(context.GetVarValue<string>("selectedFile", ""));
        case "refreshComponents":
            return RefreshComponents(context.GetVarValue<string>("selectedFile", ""));
        default:
            throw new ArgumentException("未知的启动操作。");
    }
}

public static string ReadRegisteredRoot()
{
    try
    {
        using (var machine = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry64))
        using (var key = machine.OpenSubKey(@"SOFTWARE\KunKunIME"))
            return key?.GetValue("InstallDir") as string;
    }
    catch (UnauthorizedAccessException) { return null; }
    catch (SecurityException) { return null; }
    catch (IOException) { return null; }
}

public static string FindProgram(string registered, string selected, string root)
{
    if (!String.IsNullOrWhiteSpace(registered))
    {
        string exe = Path.Combine(registered, "KunKunIME.exe");
        if (IsInstalledProgram(exe)) return Path.GetFullPath(exe);
    }
    if (IsInstalledProgram(selected)) return Path.GetFullPath(selected);
    string managed = Path.Combine(root, "困困输入法", "KunKunIME.exe");
    return IsInstalledProgram(managed) ? managed : "";
}

public static bool IsProgram(string exe)
{
    try
    {
        if (String.IsNullOrWhiteSpace(exe) || !Path.IsPathFullyQualified(exe) ||
            !String.Equals(Path.GetFileName(exe), "KunKunIME.exe", StringComparison.OrdinalIgnoreCase) ||
            !File.Exists(exe))
            return false;
        string dir = Path.GetDirectoryName(exe);
        var version = FileVersionInfo.GetVersionInfo(exe);
        return version.ProductName == "困困输入法"
            && File.Exists(Path.Combine(dir, "kunkun_tsf.dll"))
            && File.Exists(Path.Combine(dir, "kunkun_tsf_x86.dll"))
            && File.Exists(Path.Combine(dir, "data", "config.toml"))
            && File.Exists(Path.Combine(dir, "data", "schemas", "pinyin.schema.toml"))
            && File.Exists(Path.Combine(dir, "data_custom", "custom.toml"));
    }
    catch (ArgumentException) { return false; }
    catch (IOException) { return false; }
    catch (UnauthorizedAccessException) { return false; }
    catch (NotSupportedException) { return false; }
}

private static bool IsInstalledProgram(string exe)
{
    if (String.IsNullOrWhiteSpace(exe) || !Path.IsPathFullyQualified(exe) ||
        !String.Equals(Path.GetFileName(exe), "KunKunIME.exe", StringComparison.OrdinalIgnoreCase))
        return false;
    KunkunPackageUpgrade.Recover(exe);
    return IsProgram(exe);
}

private static string UpgradeInstalled(IStepContext context, string actionRoot)
{
    string stage = Path.GetFullPath(context.GetVarValue<string>("stageDir", ""));
    const string prefix = ".kunkun-fetch-";
    string name = Path.GetFileName(stage);
    if (!String.Equals(Path.GetDirectoryName(stage), Path.TrimEndingDirectorySeparator(actionRoot), StringComparison.OrdinalIgnoreCase)
        || !name.StartsWith(prefix, StringComparison.Ordinal) || !Guid.TryParseExact(name.Substring(prefix.Length), "N", out _)
        || !Directory.Exists(stage) || (File.GetAttributes(stage) & FileAttributes.ReparsePoint) != 0)
        return "升级暂存目录无效，请重新打开动作。";

    try
    {
        if (!context.GetVarValue<bool>("downloaded", false))
            return "下载已取消或未完成，可以稍后重新打开动作再试。";
        string notice = KunkunPackageUpgrade.ApplyWithNotice(context.GetVarValue<string>("selectedFile", ""), Path.Combine(stage, "package.zip"),
            context.GetVarValue<string>("newVersion", ""), context.GetVarValue<string>("updateSha", ""),
            Int64.Parse(context.GetVarValue<string>("updateSize", ""), System.Globalization.CultureInfo.InvariantCulture));
        context.SetVarValue("upgradeNotice", notice);
        return "";
    }
    catch (Exception error)
    {
        return error.GetBaseException().Message;
    }
    finally
    {
        try { Directory.Delete(stage, true); }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}

private static string RefreshComponents(string exe)
{
    try
    {
        if (!IsProgram(exe)) return "找不到要更新组件的困困输入法。";
        var start = new ProcessStartInfo(exe, "system register-ime") {
            WorkingDirectory = Path.GetDirectoryName(exe),
            UseShellExecute = true,
            Verb = "runas"
        };
        using (var process = Process.Start(start))
        {
            process.WaitForExit();
            if (process.ExitCode == 0) return "";
            return "系统组件更新未完成。可稍后到设置 → 关于 → 系统组件中检查并重试。";
        }
    }
    catch (System.ComponentModel.Win32Exception ex) when (ex.NativeErrorCode == 1223)
    {
        return "已取消系统授权。主程序已升级，可稍后到设置 → 关于 → 系统组件中重试。";
    }
    catch (Exception ex) { return ex.GetBaseException().Message; }
}

public static string CreateStage(string root)
{
    Directory.CreateDirectory(root);
    string stage = Path.Combine(root, ".kunkun-fetch-" + Guid.NewGuid().ToString("N"));
    Directory.CreateDirectory(stage);
    return stage;
}

public static string InstallPackage(string root, string stageDir, bool downloaded, string version, string sha256, string size)
{
    const string prefix = ".kunkun-fetch-";
    string stage = Path.GetFullPath(stageDir);
    string name = Path.GetFileName(stage);
    if (!String.Equals(Path.GetDirectoryName(stage), Path.TrimEndingDirectorySeparator(Path.GetFullPath(root)), StringComparison.OrdinalIgnoreCase)
        || !name.StartsWith(prefix, StringComparison.Ordinal) || !Guid.TryParseExact(name.Substring(prefix.Length), "N", out _)
        || (File.GetAttributes(stage) & FileAttributes.ReparsePoint) != 0)
        throw new InvalidDataException("暂存目录无效，请重新运行动作。");
    try
    {
        if (!downloaded)
            throw new IOException("下载困困输入法失败。请检查网络后重试，或选择已有程序。");
        string extracted = Path.Combine(stage, "困困输入法");
        KunkunPackageUpgrade.ExtractForInstall(Path.Combine(stage, "package.zip"), extracted, version, sha256,
            Int64.Parse(size, System.Globalization.CultureInfo.InvariantCulture));
        if (!IsProgram(Path.Combine(extracted, "KunKunIME.exe")))
            throw new InvalidDataException("解压后的困困输入法程序或数据不完整。");
        string target = Path.Combine(root, "困困输入法");
        try
        {
            Directory.Move(extracted, target);
        }
        catch (IOException) when (Directory.Exists(target) || File.Exists(target))
        {
            string existing = Path.Combine(target, "KunKunIME.exe");
            if (IsProgram(existing)) return existing;
            // 保留原来的不完整目录，改用一个新的安装目录。
            target = Path.Combine(root, "困困输入法-" + Guid.NewGuid().ToString("N"));
            Directory.Move(extracted, target);
        }
        return Path.Combine(target, "KunKunIME.exe");
    }
    finally
    {
        Directory.Delete(stage, true);
    }
}
