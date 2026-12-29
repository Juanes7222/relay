#Requires -Version 7.0
param(
    [ValidateRange(2, 300)][int]$Seconds = 8,
    [string]$Executable,
    [string]$OutputFile = 'target/identity-performance.csv'
)
$ErrorActionPreference = 'Stop'
if (!$Executable) {
    $artifacts = cargo test -p relay-desktop --release --locked --no-run --message-format=json
    if ($LASTEXITCODE) { throw 'Could not build the release benchmark.' }
    $Executable = $artifacts | Where-Object { $_ -like '*"name":"relay-desktop"*' } | ConvertFrom-Json | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'relay-desktop' -and $_.profile.test
    } | Select-Object -ExpandProperty executable -Last 1
}
$Executable = (Resolve-Path -LiteralPath $Executable).Path

function Measure-IdentityView([string]$Scenario, [int]$Users) {
    $info = [Diagnostics.ProcessStartInfo]::new($Executable)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.Arguments = '--exact model::identity::benchmark::animated_roster --ignored --nocapture --test-threads=1'
    $info.Environment['RELAY_BENCH_MODE'] = $Scenario
    $info.Environment['RELAY_BENCH_USERS'] = "$Users"
    $info.Environment['RELAY_BENCH_SECONDS'] = "$Seconds"
    $process = [Diagnostics.Process]::Start($info)
    try {
        do {
            $line = $process.StandardOutput.ReadLine()
            if ($null -eq $line) { throw "No start signal for $Scenario ($Users)" }
        } until ($line.EndsWith('BEGIN'))
        $initial = $process.TotalProcessorTime
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $peak = 0
        $end = $process.StandardOutput.ReadLineAsync()
        do {
            $process.Refresh()
            $peak = [Math]::Max([long]$peak, $process.WorkingSet64)
        } until ($end.Wait(50))
        $timer.Stop()
        $process.Refresh()
        $cpu = ($process.TotalProcessorTime - $initial).TotalMilliseconds
        $privateBytes = $process.PrivateMemorySize64
        $process.WaitForExit()
        if ($process.ExitCode -ne 0 -or $end.Result -notmatch '^END (\d+) (\d+) (\d+) (\d+) (\d+)$') {
            throw "Invalid run for $Scenario ($Users). $($end.Result)"
        }
        [pscustomobject]@{
            Scenario = $Scenario
            Users = $Users
            Seconds = [math]::Round($timer.Elapsed.TotalSeconds, 3)
            CPUms = [math]::Round($cpu, 1)
            CPUPercent = [math]::Round(100 * $cpu / $timer.Elapsed.TotalMilliseconds / [Environment]::ProcessorCount, 3)
            PeakMiB = [math]::Round($peak / 1MB, 1)
            PrivateMiB = [math]::Round($privateBytes / 1MB, 1)
            Redraws = [int]$Matches[1]
            Painted = [int]$Matches[2]
            Decodes = [int]$Matches[3]
            Cache = [int]$Matches[4]
            P95ms = [int]$Matches[5] / 1000
        }
    } finally {
        if (!$process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
}

$results = @(
    foreach ($count in 10, 64, 200) { Measure-IdentityView idle $count }
    foreach ($scenario in 'hover', 'profile', 'both', 'switch', 'reduced') { Measure-IdentityView $scenario 64 }
    Measure-IdentityView both 200
)
$results | Export-Csv -LiteralPath $OutputFile
$results | Format-Table -AutoSize
