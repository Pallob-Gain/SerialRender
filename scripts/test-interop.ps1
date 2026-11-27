param(
    [string]$PacketDevicePath = '',
    [string]$Compiler = 'g++',
    [switch]$Offline
)

$ErrorActionPreference = 'Stop'
$projectRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($PacketDevicePath)) {
    $PacketDevicePath = Join-Path $projectRoot '.tools/Packet_Device'
}
$packetRoot = (Resolve-Path -LiteralPath $PacketDevicePath).Path
$packetSource = Join-Path $packetRoot 'src'
$wrapperSource = Join-Path $projectRoot 'firmware/arduino/SerialRender/src'
$testRoot = Join-Path $projectRoot 'tests/interop'
$artifactRoot = Join-Path $projectRoot '.artifacts/interop'
New-Item -ItemType Directory -Force -Path $artifactRoot | Out-Null

$executable = Join-Path $artifactRoot 'cpp-interop.exe'
$fixture = Join-Path $artifactRoot 'cpp-output.bin'
$compilerArguments = @(
    '-std=gnu++17', '-Wno-narrowing', '-static-libgcc', '-static-libstdc++',
    '-I', (Join-Path $testRoot 'shim'),
    '-I', $packetSource,
    '-I', $wrapperSource,
    (Join-Path $testRoot 'cpp/main.cpp'),
    (Join-Path $wrapperSource 'SerialRender.cpp'),
    (Join-Path $packetSource 'DevicePacketParser.cpp'),
    (Join-Path $packetSource 'CyclicRedundancyCheck.cpp'),
    '-o', $executable
)
& $Compiler @compilerArguments
if ($LASTEXITCODE -ne 0) { throw "C++ interoperability build failed ($LASTEXITCODE)." }

& $executable $fixture
if ($LASTEXITCODE -ne 0) { throw "C++ interoperability harness failed ($LASTEXITCODE)." }

$cargoArguments = @('run', '--locked', '--manifest-path', (Join-Path $testRoot 'Cargo.toml'), '--target-dir', (Join-Path $projectRoot 'target/interop'))
if ($Offline) { $cargoArguments += '--offline' }
$cargoArguments += @('--', $fixture)
& cargo @cargoArguments
if ($LASTEXITCODE -ne 0) { throw "Rust interoperability verification failed ($LASTEXITCODE)." }
