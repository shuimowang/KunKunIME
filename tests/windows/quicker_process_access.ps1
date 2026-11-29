# Exercise only a process created by this test. The IME and its production pipe are never opened.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if (-not ('KunkunPackageUpgrade' -as [type])) {
    Add-Type -Path (Join-Path $PSScriptRoot '../../quicker/KunkunPackageUpgrade.cs')
}
Add-Type @'
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class QuickerTestProcessAccess {
    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool SetKernelObjectSecurity(SafeProcessHandle process, uint information, byte[] descriptor);
}
'@

[string]$exe = Join-Path $PSHOME 'pwsh.exe'
$info = [Diagnostics.ProcessStartInfo]::new($exe)
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardInput = $true
foreach ($arg in '-NoProfile', '-NonInteractive', '-Command', '[void][Console]::ReadLine()') {
    $info.ArgumentList.Add($arg)
}
$child = [Diagnostics.Process]::Start($info)
$match = $null
try {
    # Grant query-limited and synchronize, but no module enumeration or VM reads.
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $descriptor = [Security.AccessControl.RawSecurityDescriptor]::new("D:P(A;;0x101000;;;$sid)")
    $bytes = [byte[]]::new($descriptor.BinaryLength)
    $descriptor.GetBinaryForm($bytes, 0)
    if (-not [QuickerTestProcessAccess]::SetKernelObjectSecurity($child.SafeHandle, 4, $bytes)) {
        throw [ComponentModel.Win32Exception]::new([Runtime.InteropServices.Marshal]::GetLastWin32Error())
    }
    $type = [KunkunPackageUpgrade].GetNestedType('MatchedProcess', 'NonPublic')
    $open = $type.GetMethod('Open')
    [string]$other = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetFileName($exe))
    if ($null -ne $open.Invoke($null, @($child.Id, $other))) { throw 'Accepted an executable from another directory.' }
    $match = $open.Invoke($null, @($child.Id, $exe))
    if (!$match -or $match.Id -ne $child.Id -or $match.HasExited) { throw 'Failed to identify the running child.' }
    $child.StandardInput.Close()
    if (!$match.WaitForExit(10000) -or !$match.HasExited) { throw 'Failed to wait on the original process handle.' }
    Write-Output 'Verified path matching and exit wait with limited process query and synchronize rights.'
} finally {
    if ($match) { $match.Dispose() }
    $child.StandardInput.Close()
    $null = $child.WaitForExit(10000)
    $child.Dispose()
}
