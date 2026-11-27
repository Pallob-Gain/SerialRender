[CmdletBinding()]
param(
    [string]$ArduinoCli,
    [string]$ArduinoData = (Join-Path $env:LOCALAPPDATA 'Arduino15'),
    [string]$PacketDevicePath,
    [string]$Fqbn = 'esp32:esp32:esp32s3',
    [ValidateSet('ESP32S3Telemetry', 'ESP32S3HighDensity')]
    [string]$Example = 'ESP32S3Telemetry',
    [int]$Jobs = 4
)
$ErrorActionPreference = 'Stop'
$repositoryRoot = Split-Path -Parent $PSScriptRoot
if (-not $ArduinoCli) {
    $cliCommand = Get-Command arduino-cli -ErrorAction SilentlyContinue
    if ($cliCommand) { $ArduinoCli = $cliCommand.Source }
    else { $ArduinoCli = 'C:\Program Files\Arduino IDE\resources\app\lib\backend\resources\arduino-cli.exe' }
}
if (-not (Test-Path -LiteralPath $ArduinoCli -PathType Leaf)) {
    throw 'arduino-cli was not found. Pass -ArduinoCli with its executable path.'
}
if (-not (Test-Path -LiteralPath $ArduinoData -PathType Container)) {
    throw 'Arduino package data was not found. Pass -ArduinoData with an installed ESP32 core directory.'
}
if (-not $PacketDevicePath) { $PacketDevicePath = Join-Path $repositoryRoot '.tools/Packet_Device' }
if (-not (Test-Path -LiteralPath (Join-Path $PacketDevicePath 'src/DevicePacketParser.h'))) {
    throw 'Packet_Device was not found. Run scripts/fetch-packet-device.ps1 or pass -PacketDevicePath.'
}
$artifacts = Join-Path $repositoryRoot '.artifacts/arduino'
$exampleArtifacts = if ($Example -eq 'ESP32S3Telemetry') { $artifacts } else { Join-Path $artifacts $Example }
$buildPath = Join-Path $exampleArtifacts 'build'
$outputPath = Join-Path $exampleArtifacts 'output'
$tempPath = Join-Path $artifacts 'tmp'
$userPath = Join-Path $artifacts 'user'
$downloadPath = Join-Path $artifacts 'downloads'
$cachePath = Join-Path $artifacts 'cache'
foreach ($directory in @($artifacts, $buildPath, $outputPath, $tempPath, $userPath, $downloadPath, $cachePath)) {
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
}
# JSON is valid YAML; ConvertTo-Json preserves Windows paths and whitespace.
$configuration = @{
    directories = @{data = $ArduinoData; downloads = $downloadPath; user = $userPath}
    build_cache = @{path = $cachePath}
    metrics = @{enabled = $false}
    updater = @{enable_notification = $false}
}
$configPath = Join-Path $artifacts 'arduino-cli.yaml'
$configuration | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $configPath -Encoding UTF8
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
try {
    $env:TEMP = $tempPath
    $env:TMP = $tempPath
    & $ArduinoCli --config-file $configPath compile --fqbn $Fqbn --jobs $Jobs `
        --build-path $buildPath --output-dir $outputPath `
        --library $PacketDevicePath `
        --library (Join-Path $repositoryRoot 'firmware/arduino/SerialRender') `
        (Join-Path $repositoryRoot "firmware/arduino/SerialRender/examples/$Example")
    if ($LASTEXITCODE -ne 0) { throw "Arduino compile failed with exit code $LASTEXITCODE" }
    Write-Output "Firmware output: $outputPath"
} finally {
    $env:TEMP = $previousTemp
    $env:TMP = $previousTmp
}
