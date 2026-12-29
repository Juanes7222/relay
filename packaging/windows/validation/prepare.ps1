#Requires -Version 7.0

param(
    [Parameter(Mandatory)] [string] $Compiler,
    [Parameter(Mandatory)] [string] $Fixtures,
    [Parameter(Mandatory)] [string] $BuildDirectory,
    [int] $Port = 43926
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$compilerPath = (Resolve-Path -LiteralPath $Compiler).Path
$fixturePath = (New-Item -ItemType Directory -Path $Fixtures).FullName
$buildPath = (New-Item -ItemType Directory -Path $BuildDirectory).FullName
$sourcePath = (New-Item -ItemType Directory -Path (Join-Path $buildPath 'source')).FullName
$archive = Join-Path $buildPath 'source.tar'
$privateKey = Join-Path $buildPath 'validation-key.pem'
$publicKey = Join-Path $buildPath 'validation-public.der'
$serverUrlFile = Join-Path $buildPath 'relay-server-url.txt'
Set-Content -LiteralPath $serverUrlFile -Value "https://localhost:$Port" -Encoding utf8NoBOM -NoNewline

git archive --format=tar --output=$archive HEAD
tar -xf $archive -C $sourcePath
Remove-Item -LiteralPath $archive

function Build-Package([string] $Name, [string] $Version) {
    & ./packaging/windows/build-desktop.ps1
    $binary = Join-Path $sourcePath 'target/x86_64-pc-windows-msvc/release/relay-desktop.exe'
    Copy-Item -LiteralPath $binary -Destination (Join-Path $fixturePath "$Name.exe")
    $compilerArgs = @(
        "/DRelayVersion=$Version", '/DRelayChannel=experimental', "/DRelayPackage=$binary",
        "/DRelayServerUrlFile=$serverUrlFile",
        "/O$fixturePath", "/F$Name-setup", 'packaging/windows/relay.iss'
    )
    & $compilerPath @compilerArgs
}

Push-Location $sourcePath
try {
    openssl genpkey -algorithm ED25519 -out $privateKey
    openssl pkey -in $privateKey -pubout -outform DER -out $publicKey
    $keyBytes = [IO.File]::ReadAllBytes($publicKey)
    $env:RELAY_UPDATE_PUBLIC_KEY = [Convert]::ToHexString($keyBytes[-32..-1])
    $env:RELAY_UPDATE_CHANNEL = 'experimental'
    $env:RELAY_UPDATE_FEED = "https://localhost:$Port/manifest.json"

    $metadata = cargo metadata --no-deps --locked --format-version 1 | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'relay-desktop').version
    $semver = [System.Management.Automation.SemanticVersion]$version
    $nextVersion = "$($semver.Major).$($semver.Minor).$($semver.Patch + 1)-validation.1"
    Build-Package 'current' $version

    $manifestPath = Join-Path $sourcePath 'apps/desktop/Cargo.toml'
    $manifest = Get-Content -LiteralPath $manifestPath -Raw
    $versionPattern = '(?m)^version\.workspace = true\r?$'
    if ($manifest -notmatch $versionPattern) {
        throw 'Expected Relay Desktop to inherit the workspace version.'
    }
    [IO.File]::WriteAllText($manifestPath, ($manifest -replace $versionPattern, ('version = "' + $nextVersion + '"')))
    cargo update --workspace --offline
    Build-Package 'next' $nextVersion

    $env:RELAY_UPDATE_SIGNING_KEY = Get-Content -LiteralPath $privateKey -Raw
    $signArgs = @(
        'packaging/windows/sign_update.py', '--version', $nextVersion, '--channel', 'experimental',
        '--package', (Join-Path $fixturePath 'next.exe'),
        '--output', (Join-Path $fixturePath 'manifest.json'),
        '--url', "https://localhost:$Port/relay-desktop.exe"
    )
    python @signArgs
}
finally {
    Pop-Location
    Remove-Item Env:RELAY_UPDATE_SIGNING_KEY -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $privateKey) { Remove-Item -LiteralPath $privateKey }
}
