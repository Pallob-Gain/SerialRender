[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$repositoryRoot = Split-Path -Parent $PSScriptRoot
$dependencyPath = Join-Path $repositoryRoot '.tools/Packet_Device'
$commit = '153518bf3369dc5b91512bc7558886442d043f8f'
$marker = Join-Path $dependencyPath 'PINNED_COMMIT'
if (Test-Path -LiteralPath $dependencyPath) {
    if ((Test-Path -LiteralPath $marker) -and ((Get-Content -LiteralPath $marker -Raw).Trim() -eq $commit)) {
        Write-Output "Packet_Device already prepared at $dependencyPath ($commit)"
        return
    }
    throw 'The dependency directory already exists without the expected pin. Pass its path to build-firmware.ps1 or use a fresh checkout.'
}
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dependencyPath) | Out-Null
& git clone --no-checkout https://github.com/Pallob-Gain/packet_device.git $dependencyPath
if ($LASTEXITCODE -ne 0) { throw 'Packet_Device clone failed.' }
& git -C $dependencyPath checkout --detach $commit
if ($LASTEXITCODE -ne 0) { throw 'Packet_Device checkout failed.' }
$commit | Set-Content -LiteralPath $marker -Encoding ASCII
Write-Output "Packet_Device pinned to $commit at $dependencyPath"
