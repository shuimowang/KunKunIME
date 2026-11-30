# Run with three increasing official release ZIPs. Only MCP processes started
# in this disposable installation are held open; no user service is started.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OldArchive,
    [Parameter(Mandatory)][string]$MiddleArchive,
    [Parameter(Mandatory)][string]$NewArchive
)
$ErrorActionPreference = 'Stop'
$source = Get-Item -LiteralPath $OldArchive
$middle = Get-Item -LiteralPath $MiddleArchive
$latest = Get-Item -LiteralPath $NewArchive
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
Add-Type -Path (Join-Path $repo 'quicker/KunkunPackageUpgrade.cs')

function Assert-True([bool]$Condition, [string]$Message) {
    if (!$Condition) { throw $Message }
}
function VersionOf($zip) {
    if ($zip.Name -notmatch '^KunKunIME-(\d+\.\d+\.\d+)-Windows-x64\.zip$') { throw "Invalid archive name: $($zip.Name)" }
    $Matches[1]
}
function Upgrade($zip) {
    [KunkunPackageUpgrade]::Apply($exe, $zip.FullName, (VersionOf $zip), (Get-FileHash -LiteralPath $zip.FullName).Hash, $zip.Length)
    Assert-True ((Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -eq (VersionOf $zip)) 'Incorrect installed version'
}
function Open-Mcp {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $app
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.ArgumentList.Add('mcp')
    $client = [Diagnostics.Process]::Start($start)
    try {
        $client.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"upgrade-test","version":"1"}}}')
        $client.StandardInput.Flush()
        $read = $client.StandardOutput.ReadLineAsync()
        if (!$read.Wait(8000) -or !(($read.Result | ConvertFrom-Json).result.serverInfo)) { throw 'MCP process did not initialize' }
        return $client
    } catch {
        Close-Mcp $client
        throw
    }
}
function Close-Mcp($client) {
    if ($null -ne $client) {
        $client.StandardInput.Close()
        if (!$client.WaitForExit(8000)) { throw "Test MCP PID $($client.Id) did not exit after EOF" }
        $client.Dispose()
    }
}
function New-JournalPath {
    Join-Path $app ('.kunkun-quicker-update-v1.txn-' + [guid]::NewGuid().ToString('N'))
}
$temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath([IO.Path]::GetTempPath()))
$name = 'KunKunIME-consecutive-' + [guid]::NewGuid().ToString('N')
$fixture = Join-Path $temp $name
$null = [IO.Directory]::CreateDirectory($fixture)
$first = $null
$second = $null
try {
    Assert-True (([version](VersionOf $source) -lt [version](VersionOf $middle)) -and ([version](VersionOf $middle) -lt [version](VersionOf $latest))) 'Use three increasing versions'
    [IO.Compression.ZipFile]::ExtractToDirectory($source.FullName, $fixture)
    $app = Join-Path $fixture '困困输入法'
    $exe = Join-Path $app 'KunKunIME.exe'
    [IO.File]::WriteAllText((Join-Path $app 'portable_mode'), '')
    $canonical = Join-Path $app '.kunkun-quicker-update-v1'
    $first = Open-Mcp
    Upgrade $middle
    Assert-True (!$first.HasExited -and (Test-Path -LiteralPath (Join-Path $canonical 'done'))) 'Old client and committed journal should still exist'

    $foreign = New-JournalPath
    $null = [IO.Directory]::CreateDirectory($foreign)
    $foreignFile = Join-Path $foreign 'owner.txt'
    [IO.File]::WriteAllText($foreignFile, 'unrelated directory')
    [KunkunPackageUpgrade]::Recover($exe)
    $rejected = $false
    try { Upgrade $latest } catch { $rejected = $_.Exception.ToString().Contains('已被其他文件占用') }
    Assert-True ($rejected -and [IO.File]::ReadAllText($foreignFile) -ceq 'unrelated directory') 'Foreign directory was not preserved'
    [IO.File]::Delete($foreignFile)
    [IO.Directory]::Delete($foreign)

    # Model a crash after the file move in a later, not-yet-committed journal.
    $pending = New-JournalPath
    $relative = 'data_custom/test-recovery.txt'
    $saved = Join-Path $pending "old/$relative"
    $current = Join-Path $app $relative
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($saved))
    [IO.File]::WriteAllText((Join-Path $pending 'owner.txt'), 'KunKunIME Quicker update 1')
    [IO.File]::WriteAllText($saved, 'before')
    [IO.File]::WriteAllText($current, 'after')
    $plan = @([ordered]@{ Path=$relative; Before=(Get-FileHash $saved).Hash; After=(Get-FileHash $current).Hash })
    [IO.File]::WriteAllText((Join-Path $pending 'plan.json'), (ConvertTo-Json -InputObject $plan -Compress))
    [KunkunPackageUpgrade]::Recover($exe)
    Assert-True (!(Test-Path -LiteralPath $pending) -and [IO.File]::ReadAllText($current) -ceq 'before') 'Interrupted journal was not rolled back'

    $second = Open-Mcp
    Upgrade $latest
    $extra = @(Get-ChildItem -LiteralPath $app -Force -Directory -Filter '.kunkun-quicker-update-v1.txn-*')
    Assert-True (!$first.HasExited -and !$second.HasExited -and $extra.Count -eq 1) 'Both MCP processes should survive the second upgrade'
    Assert-True (Test-Path -LiteralPath (Join-Path $extra[0].FullName 'done')) 'Second journal must have committed'
    Assert-True ([IO.File]::ReadAllText($current) -ceq 'before') 'Unlisted user data changed'
    Close-Mcp $first
    $first = $null
    [KunkunPackageUpgrade]::Recover($exe)
    Assert-True (!(Test-Path -LiteralPath $canonical) -and (Test-Path -LiteralPath $extra[0].FullName)) 'Only the first journal should be released'
    Close-Mcp $second
    $second = $null
    [KunkunPackageUpgrade]::Recover($exe)
    Assert-True (!(Test-Path -LiteralPath $extra[0].FullName)) 'The released secondary journal should be cleaned up'
    Write-Output "Verified consecutive $(VersionOf $source) -> $(VersionOf $middle) -> $(VersionOf $latest) upgrades with two live MCP clients, rollback and deferred cleanup."
} finally {
    Close-Mcp $second
    Close-Mcp $first
    $resolved = (Resolve-Path -LiteralPath $fixture).Path
    if ([IO.Path]::GetFileName($resolved) -cne $name -or [IO.Path]::GetDirectoryName($resolved) -ne $temp) { throw 'Unexpected test directory' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
