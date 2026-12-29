#Requires -Version 7.0

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$target = 'x86_64-pc-windows-msvc'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
cargo build -p relay-desktop --release --locked --target $target --target-dir target

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$query = @(
    '-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
    '-find', 'VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe'
)
$dumpbin = & $vswhere @query | Select-Object -First 1
if (!$dumpbin) { throw 'MSVC dumpbin.exe is required to check the release binary imports.' }

$artifact = Join-Path $PWD "target/$target/release/relay-desktop.exe"
$imports = & $dumpbin /dependents $artifact
$redistributable = $imports | Select-String '(?i)^\s*(msvcp140[^\s]*|vcruntime140[^\s]*|concrt140|vcomp140)\.dll\s*$'
if ($redistributable) {
    throw "The desktop imports an external Visual C++ runtime. $redistributable"
}
