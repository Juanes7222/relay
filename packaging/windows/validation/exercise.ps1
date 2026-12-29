#Requires -Version 7.0

param(
    [Parameter(Mandatory)] [string] $Fixtures,
    [Parameter(Mandatory)] [string] $Work,
    [int] $Port = 43926,
    [switch] $UseMachineTrust
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$fixturesPath = (Resolve-Path -LiteralPath $Fixtures).Path
$workPath = (New-Item -ItemType Directory -Path $Work).FullName
$install = Join-Path $workPath 'Relay installation'
$desktop = Join-Path $install 'relay-desktop.exe'
$serverUrlFile = Join-Path $install 'relay-server-url.txt'
$staging = Join-Path $install '.relay-update'
$database = Join-Path $workPath 'profile/relay.sqlite3'
$env:RELAY_DATA_DIR = Split-Path $database
$mode = Join-Path $workPath 'mode.txt'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RelayDesktop-experimental_is1'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Relay Desktop (experimental).lnk'
$currentHash = (Get-FileHash (Join-Path $fixturesPath 'current.exe')).Hash
$nextHash = (Get-FileHash (Join-Path $fixturesPath 'next.exe')).Hash
if ($currentHash -eq $nextHash -or (Test-Path $uninstallKey) -or (Test-Path -LiteralPath $shortcut)) {
    throw 'Use distinct binaries and a Windows profile without an experimental installation.'
}

function Wait-For([string] $Description, [scriptblock] $Condition, [int] $Seconds = 45) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt $Seconds) {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 200
    }
    throw "Timed out waiting for $Description."
}

function Test-InstalledHash([string] $Hash) {
    (Test-Path -LiteralPath $desktop) -and (Get-FileHash -LiteralPath $desktop).Hash -eq $Hash
}

function Install-Relay([string] $Setup, [string] $Hash, [string] $ServerUrl) {
    $arguments = @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', ('/DIR="' + $install + '"')
    )
    if ($ServerUrl) { $arguments += "/SERVERURL=$ServerUrl" }
    $result = Start-Process -FilePath (Join-Path $fixturesPath $Setup) -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
    if ($result.ExitCode -or !(Test-InstalledHash $Hash) -or
        !(Test-Path -LiteralPath (Join-Path $install 'relay-installation')) -or
        !(Test-Path -LiteralPath (Join-Path $install 'LICENSE-lucide.txt')) -or
        !(Test-Path $uninstallKey) -or !(Test-Path -LiteralPath $shortcut)) {
        throw "Installation from $Setup failed verification (exit $($result.ExitCode))."
    }
}

function Assert-ServerUrl([string] $Expected) {
    if ((Get-Content -LiteralPath $serverUrlFile -Raw).Trim() -cne $Expected) {
        throw 'Relay did not retain the expected server URL.'
    }
}

function Uninstall-Relay {
    $uninstaller = (Get-ItemProperty -LiteralPath $uninstallKey).UninstallString.Trim('"')
    if ([IO.Path]::GetDirectoryName($uninstaller) -ne $install) {
        throw 'The registered uninstaller is outside the disposable installation.'
    }
    $result = Start-Process -FilePath $uninstaller -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    ) -WindowStyle Hidden -Wait -PassThru
    Wait-For 'uninstaller cleanup' {
        !(Test-Path $uninstallKey) -and !(Test-Path -LiteralPath $shortcut) -and
        !(Test-Path -LiteralPath $desktop) -and !(Test-Path -LiteralPath $serverUrlFile)
    }
    if ($result.ExitCode -or !(Test-Path -LiteralPath $database)) {
        throw "Uninstall did not preserve the profile (exit $($result.ExitCode))."
    }
}

function Start-Relay {
    $startup = @{
        FilePath = $desktop
        WindowStyle = 'Minimized'
        RedirectStandardError = Join-Path $workPath 'desktop.log'
        PassThru = $true
    }
    $process = Start-Process @startup
    try {
        Wait-For 'the Relay window and profile' {
            $process.Refresh()
            if ($process.HasExited) { throw "Relay exited early ($($process.ExitCode))." }
            $process.MainWindowHandle -ne 0 -and (Test-Path -LiteralPath $database)
        }
        return $process
    }
    catch {
        if (!$process.HasExited) { Stop-Process -Id $process.Id }
        throw
    }
}

function Close-Relay($Process) {
    if (!$Process.CloseMainWindow() -or !$Process.WaitForExit(10000) -or $Process.ExitCode) {
        throw 'Relay did not complete a normal window close.'
    }
}

function Test-Preferences([string] $Operation) {
    python -c @'
import json
import sqlite3
import sys
from contextlib import closing

with closing(sqlite3.connect(sys.argv[1])) as database, database:
    if sys.argv[2] == "seed":
        data = json.dumps({"scale": 115, "close_to_tray": False})
        database.execute("UPDATE desktop_state SET preferences = ? WHERE id = 1", [data])
    else:
        data, = database.execute("SELECT preferences FROM desktop_state WHERE id = 1").fetchone()
        if json.loads(data)["scale"] != 115:
            raise SystemExit("The saved desktop preference changed")
'@ $database $Operation
}

$feed = $null
$app = $null
$trusted = $false
$certificate = Join-Path $workPath 'localhost.pem'
$certificateDer = Join-Path $workPath 'localhost.cer'
$privateKey = Join-Path $workPath 'localhost-key.pem'
$config = Join-Path $workPath 'localhost.cnf'
@'
[req]
distinguished_name = dn
prompt = no
x509_extensions = server
[dn]
CN = localhost
[server]
basicConstraints = critical,CA:FALSE
subjectAltName = DNS:localhost
extendedKeyUsage = serverAuth
'@ | Set-Content -LiteralPath $config -Encoding ascii
openssl req -config $config -x509 -newkey rsa:2048 -nodes -days 1 -keyout $privateKey -out $certificate 2> (Join-Path $workPath 'openssl.log')
openssl x509 -in $certificate -outform der -out $certificateDer
$leaf = [Security.Cryptography.X509Certificates.X509Certificate2]::new($certificateDer)
$location = if ($UseMachineTrust) { 'LocalMachine' } else { 'CurrentUser' }
$store = [Security.Cryptography.X509Certificates.X509Store]::new('Root', $location)
try {
    Write-Host "Trusting the disposable loopback certificate in $location."
    $store.Open('ReadWrite')
    $store.Add($leaf)
    $trusted = $true
    Write-Host 'Starting the loopback HTTPS feed.'
    'offline' | Set-Content -LiteralPath $mode -Encoding ascii
    $pythonArgs = @((Join-Path $PSScriptRoot 'feed.py'), $fixturesPath, $mode, $certificate, $privateKey, $Port)
    $feedOptions = @{
        FilePath = (Get-Command python -CommandType Application | Select-Object -First 1).Source
        ArgumentList = $pythonArgs | ForEach-Object { '"' + $_ + '"' }
        WindowStyle = 'Hidden'
        RedirectStandardError = Join-Path $workPath 'feed.log'
        PassThru = $true
    }
    $feed = Start-Process @feedOptions
    Wait-For 'the HTTPS test feed' {
        if ($feed.HasExited) { throw "The HTTPS test feed exited ($($feed.ExitCode))." }
        $PSNativeCommandUseErrorActionPreference = $false
        $probe = @(
            '--silent', '--max-time', '2', '--cacert', $certificate, '--resolve',
            "localhost:${Port}:127.0.0.1", '--output', 'NUL', '--write-out', '%{http_code}',
            "https://localhost:$Port/manifest.json"
        )
        $status = curl.exe @probe
        $LASTEXITCODE -eq 0 -and $status -eq '503'
    }
    Write-Host 'The loopback HTTPS feed is ready.'

    $customServer = 'http://127.0.0.1:1'
    $packagedServer = "https://localhost:$Port"
    Install-Relay 'current-setup.exe' $currentHash $customServer
    Assert-ServerUrl $customServer
    $app = Start-Relay
    Close-Relay $app
    Test-Preferences 'seed'
    Write-Host 'Fresh per-user install, launch, shortcut, and profile creation passed.'

    Install-Relay 'next-setup.exe' $nextHash
    Assert-ServerUrl $customServer
    $app = Start-Relay
    Close-Relay $app
    Test-Preferences 'check'
    Uninstall-Relay
    Write-Host 'Installer upgrade, launch, uninstall, and profile and server URL retention passed.'

    Install-Relay 'current-setup.exe' $currentHash
    Assert-ServerUrl $packagedServer
    'truncated' | Set-Content -LiteralPath $mode -Encoding ascii
    $app = Start-Relay
    $partial = Join-Path $staging 'package.partial'
    Wait-For 'the truncated download' { (Get-Item -LiteralPath $partial -ErrorAction SilentlyContinue).Length -eq 512KB }
    Close-Relay $app
    if (!(Test-InstalledHash $currentHash) -or (Test-Path -LiteralPath (Join-Path $staging 'manifest.json'))) {
        throw 'A truncated transfer changed the executable or committed the manifest.'
    }
    Write-Host 'The launchable previous version survived a truncated HTTPS update.'

    'full' | Set-Content -LiteralPath $mode -Encoding ascii
    $app = Start-Relay
    $manifest = Join-Path $staging 'manifest.json'
    Wait-For 'the completed signed update' { Test-Path -LiteralPath $manifest }
    $lockedExecutable = [IO.File]::Open($desktop, 'Open', 'Read', 'Read')
    try {
        Close-Relay $app
        $helper = Join-Path $staging 'relay-update.exe'
        Wait-For 'the update helper' { Test-Path -LiteralPath $helper }
        $helperProcess = Get-Process -Name 'relay-update' -ErrorAction SilentlyContinue |
            Where-Object Path -EQ $helper
        if ($helperProcess -and !$helperProcess.WaitForExit(10000)) {
            throw 'The helper did not finish its blocked replacement attempt.'
        }
        if (!(Test-InstalledHash $currentHash) -or !(Test-Path -LiteralPath $manifest)) {
            throw 'An unavailable replacement target did not preserve the cached update.'
        }
    }
    finally { $lockedExecutable.Dispose() }
    Write-Host 'A Windows file lock preserved the old executable and verified update.'

    'offline' | Set-Content -LiteralPath $mode -Encoding ascii
    $app = Start-Relay
    Close-Relay $app
    Wait-For 'the cached update to replace the executable' { Test-InstalledHash $nextHash }
    Assert-ServerUrl $packagedServer
    $app = Start-Relay
    Close-Relay $app
    Test-Preferences 'check'
    Write-Host 'The cached update applied on a later quit with the feed offline.'

    [IO.File]::WriteAllText($desktop, 'Disposable failed launch fixture')
    Install-Relay 'next-setup.exe' $nextHash
    $app = Start-Relay
    Close-Relay $app
    Test-Preferences 'check'
    Uninstall-Relay
    Write-Host 'Reinstall recovered a damaged executable and preserved settings.'
}
finally {
    if ($app -and !$app.HasExited) { Stop-Process -Id $app.Id }
    if ($feed -and !$feed.HasExited) { Stop-Process -Id $feed.Id }
    try {
        if (Test-Path $uninstallKey) { Uninstall-Relay }
    }
    finally {
        if ($trusted) { $store.Remove($leaf) }
        $store.Dispose()
        $leaf.Dispose()
        Remove-Item -LiteralPath $privateKey
    }
}
