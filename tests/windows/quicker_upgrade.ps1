# Run with PowerShell 7 on Windows and two official Windows ZIP releases.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OldArchive,
    [Parameter(Mandatory)][string]$NewArchive
)
$ErrorActionPreference = 'Stop'
$oldZip = Get-Item -LiteralPath $OldArchive
$newZip = Get-Item -LiteralPath $NewArchive
if ($newZip.Name -notmatch '^KunKunIME-(\d+\.\d+\.\d+)-Windows-x64\.zip$') {
    throw 'Expected the versioned Windows x64 release ZIP.'
}
$newVersion = $Matches[1]
$packageHash = (Get-FileHash -LiteralPath $newZip.FullName).Hash
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
Add-Type -Path (Join-Path $repo 'quicker/KunkunPackageUpgrade.cs')
Add-Type -Path (Join-Path $repo 'quicker/KunkunTsfStatus.cs')
& (Join-Path $PSScriptRoot 'quicker_process_access.ps1')

function Assert-Condition([bool]$Value, [string]$Description) {
    if (!$Value) { throw $Description }
}

function Get-Inventory([string]$Directory) {
    $hashes = @{}
    foreach ($entry in Get-ChildItem -File -Force -Recurse -LiteralPath $Directory) {
        $rel = [IO.Path]::GetRelativePath($Directory, $entry.FullName)
        $hashes[$rel] = (Get-FileHash -LiteralPath $entry.FullName).Hash
    }
    return $hashes
}

function Assert-Inventory([hashtable]$Expected, [hashtable]$Actual, [string]$Case) {
    Assert-Condition ($Actual.Count -eq $Expected.Count) "$Case changed the file count."
    foreach ($file in $Expected.Keys) {
        Assert-Condition ($Actual[$file] -eq $Expected[$file]) "$Case changed $file."
    }
}

function Invoke-TestUpgrade([string]$Digest) {
    [KunkunPackageUpgrade]::Apply($exe, $newZip.FullName, $newVersion, $Digest, $newZip.Length)
}

function Assert-Rejected([scriptblock]$Action, [string]$Case) {
    try { & $Action } catch { return }
    throw "$Case unexpectedly succeeded."
}

$tempParent = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$testName = 'KunKunIME-Quicker-update-' + [guid]::NewGuid().ToString('N')
$testDir = [IO.Path]::Combine($tempParent, $testName)
$null = [IO.Directory]::CreateDirectory($testDir)
try {
    [IO.Compression.ZipFile]::ExtractToDirectory($oldZip.FullName, $testDir)
    $app = Join-Path $testDir '困困输入法'
    $exe = Join-Path $app 'KunKunIME.exe'
    $oldVersion = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
    Assert-Condition ([version]$oldVersion -lt [version]$newVersion) 'The test requires two increasing release versions.'

    $firstInstall = Join-Path $testDir 'first-install'
    Assert-Rejected { [KunkunPackageUpgrade]::ExtractForInstall($newZip.FullName, $firstInstall, $newVersion, ('0' * 64), $newZip.Length) } 'First install with invalid SHA-256'
    Assert-Condition (!(Test-Path -LiteralPath $firstInstall)) 'Rejected package left an installation behind.'
    [KunkunPackageUpgrade]::ExtractForInstall($newZip.FullName, $firstInstall, $newVersion, $packageHash, $newZip.Length)
    Assert-Condition ((Get-Item -LiteralPath (Join-Path $firstInstall 'KunKunIME.exe')).VersionInfo.ProductVersion -eq $newVersion) 'Wrong first-install version.'

    $protected = @(
        'portable_mode', 'userdata/config.toml', 'userdata/data/pinyin/dicts/小说人物.dict.yaml',
        'data_custom/个人词表.txt', 'data_custom/custom.toml', 'data_custom/config.toml'
    )
    $dict = Join-Path $app $protected[2]
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dict))
    [IO.File]::WriteAllText((Join-Path $app $protected[0]), '')
    [IO.File]::WriteAllText((Join-Path $app $protected[1]), "[input.email]`nenabled = false`n")
    [IO.File]::WriteAllText($dict, "---`nname: 小说人物`ncolumns: [code, text, weight]`n...`nshen yan`t沈晏`t1000`nshen yan`t沈砚`t900`n")
    [IO.File]::WriteAllText((Join-Path $app $protected[3]), '个人词条')
    [IO.File]::AppendAllText((Join-Path $app $protected[4]), "`n# local customization`n")
    [IO.File]::AppendAllText((Join-Path $app $protected[5]), "`n# locally documented defaults`n")
    $before = Get-Inventory $app
    $dll = Join-Path $app 'kunkun_tsf.dll'
    $priorDll = Join-Path $testDir 'prior-tsf.dll'
    [IO.File]::Copy($dll, $priorDll)

    Assert-Rejected { Invoke-TestUpgrade ('0' * 64) } 'Corrupt download'
    Assert-Inventory $before (Get-Inventory $app) 'Rejected download'

    $locked = [IO.File]::Open($exe, 'Open', 'Read', 'Read')
    try {
        Assert-Rejected { Invoke-TestUpgrade $packageHash } 'Locked executable'
    } finally { $locked.Dispose() }
    Assert-Inventory $before (Get-Inventory $app) 'Failed update'

    $notice = [KunkunPackageUpgrade]::ApplyWithNotice($exe, $newZip.FullName, $newVersion, $packageHash, $newZip.Length)
    Assert-Condition ($notice.Contains('data_custom/config.toml') -and $notice.Contains('词组最多超出')) 'Skipped settings must be explained.'
    Assert-Condition ($notice.Contains('data_custom/custom.toml') -and !$notice.Contains('userdata/')) 'Report only affected package files.'
    Assert-Condition ((Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -eq $newVersion) 'The program was not upgraded in place.'
    $after = Get-Inventory $app
    foreach ($file in $protected) {
        $rel = $file.Replace('/', [IO.Path]::DirectorySeparatorChar)
        Assert-Condition ($before[$rel] -eq $after[$rel]) "Personal file changed: $file"
    }
    if ("$oldVersion/$newVersion" -in '0.1.13/0.1.14', '0.1.14/0.1.15', '0.1.15/0.1.16', '0.1.16/0.1.17', '0.1.17/0.1.18') {
        Assert-Condition ([KunkunTsfStatus]::SameComponent($priorDll, $dll)) 'Version-only DLL changes should not prompt for system registration.'
    }
    $bytes = [IO.File]::ReadAllBytes($dll)
    $reader = [Reflection.PortableExecutable.PEReader]::new([IO.MemoryStream]::new($bytes, $false))
    try {
        $code = $reader.PEHeaders.SectionHeaders | Where-Object Name -CEQ '.text' | Select-Object -First 1
        $bytes[$code.PointerToRawData] = $bytes[$code.PointerToRawData] -bxor 1
    } finally { $reader.Dispose() }
    $differentDll = Join-Path $testDir 'different-tsf.dll'
    [IO.File]::WriteAllBytes($differentDll, $bytes)
    Assert-Condition (![KunkunTsfStatus]::SameComponent($differentDll, $dll)) 'A change in executable code must trigger the component update notice.'
    Assert-Condition ([KunkunTsfStatus]::Notice($exe) -eq '') 'A portable copy should never request system registration.'
    Write-Output "Verified $oldVersion -> $newVersion, configuration, same-code dictionary entries, custom files, bad checksum and a locked installation."
} finally {
    $resolved = (Resolve-Path -LiteralPath $testDir).Path
    if ([IO.Path]::GetFileName($resolved) -cne $testName -or
        [IO.Path]::GetDirectoryName($resolved) -ne [IO.Path]::TrimEndingDirectorySeparator($tempParent)) {
        throw "Unexpected test directory: $resolved"
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
