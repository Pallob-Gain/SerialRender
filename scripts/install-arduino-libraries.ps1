[CmdletBinding()]
param(
    [string]$Sketchbook,
    [string]$ArduinoCli,
    [string]$ArduinoConfig = (Join-Path $env:USERPROFILE '.arduinoIDE/arduino-cli.yaml')
)

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') {
    throw 'This installer uses Windows directory junctions. On other systems, install the two libraries into your sketchbook libraries directory.'
}
$repositoryRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if (-not $Sketchbook) {
    if ($env:ARDUINO_DIRECTORIES_USER) {
        $Sketchbook = $env:ARDUINO_DIRECTORIES_USER
    } else {
        if (-not $ArduinoCli) {
            $cliCommand = Get-Command arduino-cli -ErrorAction SilentlyContinue
            $ArduinoCli = if ($cliCommand) { $cliCommand.Source } else { 'C:\Program Files\Arduino IDE\resources\app\lib\backend\resources\arduino-cli.exe' }
        }
        if ((Test-Path -LiteralPath $ArduinoConfig -PathType Leaf) -and (Test-Path -LiteralPath $ArduinoCli -PathType Leaf)) {
            $configuration = & $ArduinoCli --config-file $ArduinoConfig config dump --format json
            if ($LASTEXITCODE -ne 0) { throw 'Cannot read Arduino configuration. Pass -Sketchbook explicitly.' }
            $configuration = ($configuration -join "`n") | ConvertFrom-Json
            $Sketchbook = $configuration.config.directories.user
        }
        if (-not $Sketchbook) {
            $Sketchbook = Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'Arduino'
        }
    }
}
$sketchbookRoot = [IO.Path]::GetFullPath($Sketchbook)
New-Item -ItemType Directory -Force -Path $sketchbookRoot | Out-Null
$sketchbookRoot = (Resolve-Path -LiteralPath $sketchbookRoot).Path
$librariesRoot = Join-Path $sketchbookRoot 'libraries'
New-Item -ItemType Directory -Force -Path $librariesRoot | Out-Null
$librariesRoot = (Resolve-Path -LiteralPath $librariesRoot).Path

$packetSource = Join-Path $repositoryRoot '.tools/Packet_Device'
# The helper also validates the recorded pin when the dependency already exists.
& (Join-Path $PSScriptRoot 'fetch-packet-device.ps1')
$sources = [ordered]@{
    SerialRender = Join-Path $repositoryRoot 'firmware/arduino/SerialRender'
    Packet_Device = $packetSource
}
# Validate both libraries before making any changes to the sketchbook.
foreach ($entry in $sources.GetEnumerator()) {
    if (-not (Test-Path -LiteralPath (Join-Path $entry.Value 'library.properties') -PathType Leaf)) {
        throw "Invalid library source: $($entry.Value)"
    }
}

$runId = [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$backupRoot = [IO.Path]::GetFullPath((Join-Path $sketchbookRoot 'SerialRender-library-backups'))
$runRoot = Join-Path $backupRoot $runId

foreach ($entry in $sources.GetEnumerator()) {
    $source = (Resolve-Path -LiteralPath $entry.Value).Path
    $destination = [IO.Path]::GetFullPath((Join-Path $librariesRoot $entry.Key))
    # Only these direct library children may be moved. Never traverse a junction
    # target for deletion/copying: installation moves directory entries only.
    if ([IO.Path]::GetDirectoryName($destination) -ne $librariesRoot) {
        throw "Library destination escaped the sketchbook libraries directory: $destination"
    }
    $existing = Get-Item -LiteralPath $destination -Force -ErrorAction SilentlyContinue
    if ($existing -and $existing.LinkType -eq 'Junction') {
        $target = [string](@($existing.Target)[0])
        if ([IO.Path]::GetFullPath($target).TrimEnd('\') -eq $source.TrimEnd('\')) {
            Write-Output "Already installed: $destination -> $source"
            continue
        }
    }

    $staging = [IO.Path]::GetFullPath((Join-Path $runRoot ('new-' + $entry.Key)))
    $backup = [IO.Path]::GetFullPath((Join-Path $runRoot $entry.Key))
    foreach ($pathToMove in @($staging, $backup)) {
        if (-not $pathToMove.StartsWith($backupRoot + '\', [StringComparison]::OrdinalIgnoreCase)) {
            throw "Backup path escaped the intended backup directory: $pathToMove"
        }
    }
    New-Item -ItemType Directory -Force -Path $runRoot | Out-Null
    # Create the link first so a junction-creation failure cannot remove an
    # existing installation. Staging and backups are outside Arduino's search path.
    New-Item -ItemType Junction -Path $staging -Target $source | Out-Null
    $backedUp = $false
    try {
        if ($existing) {
            Move-Item -LiteralPath $destination -Destination $backup
            $backedUp = $true
            Write-Output "Preserved previous library: $backup"
        }
        Move-Item -LiteralPath $staging -Destination $destination
    } catch {
        if ($backedUp -and -not (Test-Path -LiteralPath $destination)) {
            Move-Item -LiteralPath $backup -Destination $destination
        }
        throw
    }
    Write-Output "Installed: $destination -> $source"
}
Write-Output 'Restart Arduino IDE, then open File > Examples > SerialRender > ESP32S3Telemetry and compile.'
Write-Output 'Keep this checkout and .tools/Packet_Device in place; the installed libraries refer to them.'
