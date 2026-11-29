# The production service has a per-session singleton. Only exercise its lifecycle on a disposable hosted VM.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OldArchive,
    [Parameter(Mandatory)][string]$NewArchive
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    !$env:RUNNER_TEMP -or (Get-Process -Name KunKunIME -ErrorAction SilentlyContinue)) {
    throw 'This running-service test requires an unused GitHub-hosted Windows runner.'
}
$oldZip = Get-Item -LiteralPath $OldArchive
$newZip = Get-Item -LiteralPath $NewArchive
$archiveName = '^KunKunIME-(\d+\.\d+\.\d+)-Windows-x64\.zip$'
if ($oldZip.Name -notmatch $archiveName) { throw "Expected a versioned release archive: $($oldZip.Name)" }
$oldVersion = $Matches[1]
if ($newZip.Name -notmatch $archiveName) { throw "Expected a versioned release archive: $($newZip.Name)" }
$newVersion = $Matches[1]
if ([version]$newVersion -le [version]$oldVersion) { throw 'The running-service test needs an upgrade to a newer release.' }
$root = Join-Path $env:RUNNER_TEMP ('quicker-service-' + [guid]::NewGuid().ToString('N'))
[IO.Compression.ZipFile]::ExtractToDirectory($oldZip.FullName, $root)
$app = Join-Path $root '困困输入法'
$exe = Join-Path $app 'KunKunIME.exe'
[IO.File]::WriteAllText((Join-Path $app 'portable_mode'), '')
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
Add-Type -Path (Join-Path $repo 'quicker/KunkunPackageUpgrade.cs')
Add-Type @'
using Microsoft.Win32.SafeHandles;
using System.Runtime.InteropServices;
public static class QuickerTestPipe {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint pid);
}
'@

function Wait-TestService {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($watch.Elapsed.TotalSeconds -lt 35) {
        $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'kunkun_ime_ctrl', [IO.Pipes.PipeDirection]::InOut)
        try {
            $pipe.Connect(400)
            [uint32]$serviceId = 0
            if (![QuickerTestPipe]::GetNamedPipeServerProcessId($pipe.SafePipeHandle, [ref]$serviceId)) {
                throw 'Could not read control pipe owner.'
            }
            $ownerProcess = Get-Process -Id $serviceId -ErrorAction Stop
            if ($ownerProcess.Path -ne $exe) { throw "Unexpected service owns the control pipe: $($ownerProcess.Path)" }
            return $ownerProcess
        } catch [TimeoutException] {
            Start-Sleep -Milliseconds 150
        } finally {
            $pipe.Dispose()
        }
    }
    throw 'The expected IME service did not become ready.'
}

function Test-PersistedData([string]$Stage) {
    # Reuse the packaged-EXE stdio transport. The small oracle is outside the installation.
    @'
import json, pathlib, sys
sys.path.insert(0, sys.argv[1])
from mcp_stdio import exchange, request

exe, stage, oracle = pathlib.Path(sys.argv[2]), sys.argv[3], pathlib.Path(sys.argv[4])
key = "input.email.enabled"
entries = [{"text": "沈晏", "code": "shen yan", "weight": 817},
           {"text": "沈砚", "code": "shen yan", "weight": 291}]
def call(name, args):
    init = {"protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "quicker-upgrade-test", "version": "1"}}
    _, reply = exchange(exe, [request(1, "initialize", init),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        request(2, "tools/call", {"name": name, "arguments": args})])
    if "error" in reply or reply["result"].get("isError"):
        raise ValueError((name, reply))
    return reply["result"]["structuredContent"]

def setting():
    value = call("settings_get", {"keys": [key]})["values"][key]
    assert isinstance(value, bool), value
    return value

if stage == "seed":
    expected = not setting()
    oracle.write_text(json.dumps(expected), encoding="ascii")
    call("settings_set", {"values": {key: expected}})
    call("dictionary_import", {"schema":"pinyin", "entries":entries})
else:
    expected = json.loads(oracle.read_text(encoding="ascii"))
assert setting() == expected, "The non-default setting was lost"
words = call("dictionary_search", {"schema":"pinyin", "query":"shen yan", "limit":50})["items"]
actual = {v["text"]: v["weight"] for v in words}
assert all(actual.get(e["text"]) == e["weight"] for e in entries), actual
print(stage, "verified a non-default setting and two same-code personal entries with distinct weights")
'@ | python -X utf8 - $PSScriptRoot $exe $Stage (Join-Path $root 'expected-setting.json')
    if ($LASTEXITCODE -ne 0) { throw "Service data test failed at $Stage" }
}

try {
    $prior = Start-Process -FilePath $exe -ArgumentList '--service' -WorkingDirectory $app -WindowStyle Hidden -PassThru
    $before = Wait-TestService
    if ($before.Id -ne $prior.Id -or $before.MainModule.FileVersionInfo.ProductVersion -ne $oldVersion) {
        throw "The control pipe is not owned by the original $oldVersion process."
    }
    Test-PersistedData 'seed'
    [KunkunPackageUpgrade]::Apply($exe, $newZip.FullName, $newVersion, (Get-FileHash -LiteralPath $newZip.FullName).Hash, $newZip.Length)
    # Check the replacement before making any MCP call, since MCP could otherwise auto-start a missing service.
    $after = Wait-TestService
    if (!$prior.HasExited -or $after.Id -eq $before.Id -or $after.MainModule.FileVersionInfo.ProductVersion -ne $newVersion) {
        throw 'The updater did not replace and restart the running service.'
    }
    Test-PersistedData 'readback'
    Write-Output "Verified control-pipe service PID $($before.Id) -> $($after.Id) and per-user data after the upgrade."
} finally {
    # The normal shutdown RPC checks that this executable owns the service.
    if (Test-Path -LiteralPath $exe) {
        $stop = Start-Process -FilePath $exe -ArgumentList @('system', 'uninstall', '--stop-service') -WindowStyle Hidden -PassThru
        $null = $stop.WaitForExit(5000)
    }
}
