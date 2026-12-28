#Requires -Version 7.0

[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Backup', 'Restore')]
    [string] $Action,
    [Parameter(Mandatory)]
    [ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_.-]*$')]
    [string] $Container,
    [Parameter(Mandatory)]
    [ValidatePattern('^[a-z_][a-z_0-9]{0,62}$')]
    [string] $Database,
    [Parameter(Mandatory)]
    [string] $Archive,
    [ValidatePattern('^[a-z_][a-z_0-9]{0,62}$')]
    [string] $User = 'relay'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

function Invoke-Docker {
    & docker @args
    if ($LASTEXITCODE -ne 0) {
        throw "PostgreSQL recovery command failed with exit code $LASTEXITCODE."
    }
}

$archivePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Archive)
$stagingDirectory = Invoke-Docker exec --user postgres $Container mktemp -d /tmp/relay-recovery.XXXXXXXX
$containerPath = "$stagingDirectory/backup.pgcustom"
try {
    if ($Action -eq 'Backup') {
        if (Test-Path -LiteralPath $archivePath) {
            throw 'Choose a new archive path. Existing files are preserved.'
        }
        $temporaryPath = "$archivePath.partial-$([guid]::NewGuid().ToString('N'))"
        try {
            Invoke-Docker exec --user postgres $Container pg_dump --format=custom --no-password "--username=$User" "--dbname=$Database" "--file=$containerPath"
            Invoke-Docker cp "${Container}:$containerPath" $temporaryPath
            [IO.File]::Move($temporaryPath, $archivePath)
        }
        finally {
            if (Test-Path -LiteralPath $temporaryPath) {
                Remove-Item -LiteralPath $temporaryPath
            }
        }
    }
    else {
        if (!(Test-Path -LiteralPath $archivePath -PathType Leaf)) {
            throw 'Archive file does not exist.'
        }
        Invoke-Docker cp $archivePath "${Container}:$containerPath"
        Invoke-Docker exec --user root $Container chown postgres:postgres -- $containerPath
        Invoke-Docker exec --user postgres $Container pg_restore --list $containerPath | Out-Null
        Invoke-Docker exec --user postgres $Container createdb --no-password "--username=$User" --template=template0 $Database
        try {
            Invoke-Docker exec --user postgres $Container pg_restore --exit-on-error --single-transaction --no-owner --no-privileges --no-password "--username=$User" "--dbname=$Database" $containerPath
        }
        catch {
            throw "Restore failed. Review the isolated database '$Database' before any cutover."
        }
    }
}
finally {
    Invoke-Docker exec --user postgres $Container rm -f -- $containerPath
    Invoke-Docker exec --user postgres $Container rmdir -- $stagingDirectory
}
