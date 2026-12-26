<#
.SYNOPSIS
Tests Night Relay on a Windows desktop with both graphics backends and WASAPI.

.DESCRIPTION
Runs the generated device input, records it, and replays it on the virtual
clock. Each run keeps its own saves, recording, and logs under OutputDirectory.
Run from the active desktop with a default playback device and both GPU APIs
available. For a packaged executable, game.pak next to it is used by default.

.EXAMPLE
.\platform\windows\test-device.ps1 -EnginePath .\target\release\engine.exe
#>
[CmdletBinding()]
param(
    [string]$EnginePath = (Join-Path $PSScriptRoot '..\..\target\release\engine.exe'),
    [string]$ProjectPath,
    [string]$OutputDirectory = [System.IO.Path]::GetTempPath(),
    [ValidateRange(1, 3600)]
    [int]$TimeoutSeconds = 120
)

$ErrorActionPreference = 'Stop'
$engine = (Resolve-Path -LiteralPath $EnginePath).ProviderPath
$package = Join-Path (Split-Path -Parent $engine) 'game.pak'
if ($ProjectPath) {
    $content = @('--project', (Resolve-Path -LiteralPath $ProjectPath).ProviderPath)
} elseif (Test-Path -LiteralPath $package -PathType Leaf) {
    $content = @('--pak', $package)
} else {
    $project = Join-Path $PSScriptRoot '..\..\examples\night-relay'
    $content = @('--project', (Resolve-Path -LiteralPath $project).ProviderPath)
}

$runDirectory = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$runDirectory = (New-Item -ItemType Directory -Path (
    Join-Path $runDirectory ('relay-device-' + [guid]::NewGuid().ToString('N'))
)).FullName
Write-Host "Night Relay device logs and recordings are in $runDirectory"

function Invoke-Engine {
    param(
        [string[]]$Arguments,
        [string]$LogName
    )

    $stdout = Join-Path $runDirectory "$LogName.json"
    $stderr = Join-Path $runDirectory "$LogName.stderr.txt"
    # Windows PowerShell uses a single command-line string. Account for
    # both spaces and trailing directory separators inside quoted arguments.
    $quoted = foreach ($argument in $Arguments) {
        '"' + ($argument -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
    }
    $process = [System.Diagnostics.Process]::new()
    $process.StartInfo.FileName = $engine
    $process.StartInfo.Arguments = $quoted -join ' '
    $process.StartInfo.WorkingDirectory = Split-Path -Parent $engine
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.CreateNoWindow = $true
    $process.StartInfo.RedirectStandardOutput = $true
    $process.StartInfo.RedirectStandardError = $true
    $process.StartInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $process.StartInfo.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    try {
        [void]$process.Start()
        $outRead = $process.StandardOutput.ReadToEndAsync()
        $errRead = $process.StandardError.ReadToEndAsync()
        $timedOut = !$process.WaitForExit($TimeoutSeconds * 1000)
        if ($timedOut -and !$process.HasExited) {
            $process.Kill()
            $process.WaitForExit()
        }
        $json = $outRead.GetAwaiter().GetResult()
        $diagnostic = $errRead.GetAwaiter().GetResult()
        [System.IO.File]::WriteAllText($stdout, $json)
        [System.IO.File]::WriteAllText($stderr, $diagnostic)
        if ($timedOut) {
            throw "$LogName exceeded $TimeoutSeconds seconds. See $stdout and $stderr"
        }

        if ($process.ExitCode -ne 0) {
            if ($json) {
                try {
                    $failure = ConvertFrom-Json -InputObject $json -ErrorAction Stop
                    if ($failure.error) {
                        $diagnostic = "$($failure.error) $diagnostic"
                    }
                } catch {
                    # Keep the raw output in its log when the child emitted no JSON.
                }
            }
            throw "$LogName exited with code $($process.ExitCode). $diagnostic See $stdout and $stderr"
        }
        ConvertFrom-Json -InputObject $json -ErrorAction Stop
    } finally {
        $process.Dispose()
    }
}

$failures = foreach ($backend in @('dx12', 'vulkan')) {
    try {
        $record = Join-Path $runDirectory "$backend-input.json"
        $liveStore = Join-Path $runDirectory "$backend-device-save"
        $replayStore = Join-Path $runDirectory "$backend-replay-save"
        $device = Invoke-Engine -LogName "$backend-device" -Arguments (
            $content + @('test', '--device', '--graphics-backend', $backend, '--storage-dir', $liveStore,
                '--record', $record, '--json')
        )
        if (!$device.passed -or !$device.complete -or $device.validation_scope -cne 'device') {
            throw 'The live device run did not complete successfully.'
        }
        if ($device.metrics.backend -cne $backend -or $device.metrics.audio_backend -cne 'wasapi' -or
            $device.metrics.frames -le 0 -or $device.metrics.audio_frames -le 0) {
            throw 'The requested GPU backend and WASAPI must both submit frames.'
        }
        if ($device.metrics.device_underruns -ne 0 -or $device.music_underrun_frames -ne 0 -or
            $device.metrics.input_drops -ne 0) {
            throw 'The live run reported missing counters, underruns, or dropped input.'
        }
        if (!(Test-Path -LiteralPath $record -PathType Leaf)) {
            throw 'The live run did not create its input recording.'
        }

        $replay = Invoke-Engine -LogName "$backend-replay" -Arguments (
            $content + @('replay', $record, '--headless', '--storage-dir', $replayStore, '--json')
        )
        if (!$replay.passed -or !$replay.complete -or $replay.validation_scope -cne 'replay' -or
            $replay.checks -lt 1 -or $replay.checks -ne $replay.checks_expected) {
            throw 'The headless replay did not complete all recorded checks.'
        }
        if ($device.chart_id -cne $replay.chart_id -or $device.seed -ne $replay.seed) {
            throw 'The headless replay used a different chart or seed.'
        }
        # Replaying the recording must reproduce the entire final checkpoint.
        foreach ($field in @('screen', 'sample', 'tick', 'song_sample', 'score', 'combo', 'max_combo', 'perfect',
                'good', 'miss', 'best', 'wall', 'render')) {
            if ($null -eq $device.state.$field -or $device.state.$field -cne $replay.state.$field) {
                throw "State differs for $field. Device $($device.state.$field), replay $($replay.state.$field)."
            }
        }
        Write-Host "$backend passed with WASAPI, $($device.metrics.frames) GPU frames, and score $($device.state.score)."
    } catch {
        "$backend failed. $($_.Exception.Message)"
    }
}

if ($failures) {
    throw ($failures -join [Environment]::NewLine)
}
