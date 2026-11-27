[CmdletBinding()]
param(
    [ValidateSet('Build', 'Run', 'Check', 'Test', 'Clippy', 'SmokeTest')]
    [string]$Action = 'Run',
    [string]$GtkRoot = 'C:\gtk',
    [string]$Port,
    [uint32]$Baud = 115200,
    [ValidateSet('None', 'Odd', 'Even')]
    [string]$Parity = 'None',
    [ValidateSet(1, 2)]
    [int]$StopBits = 1,
    [ValidateSet('None', 'Hardware')]
    [string]$FlowControl = 'None',
    [string]$ChannelProfile,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArguments = @()
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = Split-Path -Parent $PSScriptRoot
$gtkRootPath = (Resolve-Path -LiteralPath $GtkRoot).Path
$gtkBin = Join-Path $gtkRootPath 'bin'
$gtkPcSource = Join-Path $gtkRootPath 'lib/pkgconfig'
$pkgConfig = Join-Path $gtkBin 'pkg-config.exe'
if (-not (Test-Path -LiteralPath $pkgConfig -PathType Leaf)) {
    $pkgConfigCommand = Get-Command pkg-config -ErrorAction SilentlyContinue
    if (-not $pkgConfigCommand) { throw 'pkg-config was not found. Install GTK development tools or add pkg-config to PATH.' }
    $pkgConfig = $pkgConfigCommand.Source
}
if (-not (Test-Path -LiteralPath (Join-Path $gtkPcSource 'gtk4.pc') -PathType Leaf)) {
    throw "GTK4 development metadata was not found under $gtkPcSource. Pass -GtkRoot with your GTK installation directory."
}

# Some Windows GTK bundles retain the packager's build prefix. Relocate copies
# inside this checkout; the installed GTK files and system environment stay intact.
$gtkPcLocal = Join-Path $repositoryRoot '.tools/gtk/pkgconfig'
$artifactPath = Join-Path $repositoryRoot '.artifacts/desktop'
New-Item -ItemType Directory -Force -Path $gtkPcLocal, $artifactPath | Out-Null
$gtkPrefix = $gtkRootPath.Replace('\', '/')
foreach ($pcFile in Get-ChildItem -LiteralPath $gtkPcSource -Filter '*.pc' -File) {
    $pcText = [IO.File]::ReadAllText($pcFile.FullName)
    $prefixMatch = [regex]::Match($pcText, '(?m)^prefix=([^\r\n]+)')
    if ($prefixMatch.Success) {
        $oldPrefix = $prefixMatch.Groups[1].Value
        if ([IO.Path]::IsPathRooted($oldPrefix)) {
            $pcText = $pcText.Replace($oldPrefix, $gtkPrefix)
            $pcText = $pcText.Replace($oldPrefix.Replace('\', '/'), $gtkPrefix)
            $pcText = $pcText.Replace($oldPrefix.Replace('/', '\'), $gtkPrefix)
        } else {
            $pcText = [regex]::Replace($pcText, '(?m)^prefix=[^\r\n]+', "prefix=$gtkPrefix")
        }
    }
    [IO.File]::WriteAllText((Join-Path $gtkPcLocal $pcFile.Name), $pcText)
}

$previousPath = $env:PATH
$previousPkgPath = $env:PKG_CONFIG_PATH
$previousPkgConfig = $env:PKG_CONFIG
$previousDefinePrefix = $env:PKG_CONFIG_DONT_DEFINE_PREFIX
Push-Location -LiteralPath $repositoryRoot
try {
    $env:PATH = "$gtkBin;$previousPath"
    $env:PKG_CONFIG_PATH = if ($previousPkgPath) { "$gtkPcLocal;$gtkPcSource;$previousPkgPath" } else { "$gtkPcLocal;$gtkPcSource" }
    $env:PKG_CONFIG = $pkgConfig
    # Windows pkgconf otherwise guesses a prefix from the copied .pc location.
    $env:PKG_CONFIG_DONT_DEFINE_PREFIX = '1'
    & $pkgConfig --atleast-version=4.12 gtk4
    if ($LASTEXITCODE -ne 0) { throw 'GTK 4.12 or newer and its development dependencies are required.' }

    $cargoAction = switch ($Action) { 'Check' { 'check' } 'Test' { 'test' } 'Clippy' { 'clippy' } default { 'build' } }
    if ($Action -eq 'Clippy') {
        & cargo clippy -p serialrender-desktop --features gtk-ui --all-targets --locked -- -D warnings
    } else {
        & cargo $cargoAction -p serialrender-desktop --features gtk-ui --locked
    }
    if ($LASTEXITCODE -ne 0) { throw "Desktop $cargoAction failed with exit code $LASTEXITCODE" }

    if ($Action -in @('Build', 'Check', 'Test', 'Clippy')) { return }
    $targetDirectory = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repositoryRoot 'target' }
    $desktopExe = Join-Path $targetDirectory 'debug/serialrender-desktop.exe'
    if ($Action -eq 'Run') {
        $launchArguments = @($AppArguments)
        $launchArguments += @('--baud', $Baud.ToString(), '--parity', $Parity.ToLowerInvariant(), '--stop-bits', $StopBits.ToString(), '--flow-control', $FlowControl.ToLowerInvariant())
        if ($Port) { $launchArguments += @('--port', $Port) }
        if ($ChannelProfile) { $launchArguments += @('--channel-profile', $ChannelProfile) }
        & $desktopExe @launchArguments
        if ($LASTEXITCODE -ne 0) { throw "Desktop exited with code $LASTEXITCODE" }
    } else {
        $stdoutPath = Join-Path $artifactPath 'smoke.stdout.log'
        $stderrPath = Join-Path $artifactPath 'smoke.stderr.log'
        $smokeArguments = @('--smoke-test')
        $smokeArguments += @('--baud', $Baud.ToString(), '--parity', $Parity.ToLowerInvariant(), '--stop-bits', $StopBits.ToString(), '--flow-control', $FlowControl.ToLowerInvariant())
        if ($Port) { $smokeArguments += @('--port', $Port) }
        if ($ChannelProfile) {
            # Start-Process joins ArgumentList on Windows; quote the resolved
            # existing filename so profile paths containing spaces remain one argument.
            $profilePath = (Resolve-Path -LiteralPath $ChannelProfile).Path
            $smokeArguments += @('--channel-profile', ('"' + $profilePath + '"'))
        }
        $smokeProcess = Start-Process -FilePath $desktopExe -ArgumentList $smokeArguments `
            -WorkingDirectory $repositoryRoot -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath
        # Retain the native handle before exit; Windows PowerShell can otherwise
        # return a null ExitCode for an already-finished Start-Process child.
        $null = $smokeProcess.Handle
        if (-not $smokeProcess.WaitForExit(30000)) {
            $smokeProcess.Kill()
            $smokeProcess.WaitForExit()
            throw "GTK smoke test timed out. Logs: $artifactPath"
        }
        $smokeProcess.WaitForExit()
        $stdoutText = [IO.File]::ReadAllText($stdoutPath)
        $stderrText = [IO.File]::ReadAllText($stderrPath)
        if ($stdoutText) { Write-Output $stdoutText.TrimEnd() }
        if ($stderrText) { Write-Output $stderrText.TrimEnd() }
        if ($smokeProcess.ExitCode -ne 0 -or $stdoutText -notmatch 'GTK smoke test passed:') {
            throw "GTK smoke test failed with exit code $($smokeProcess.ExitCode). Logs: $artifactPath"
        }
        Write-Output "Smoke-test logs: $artifactPath"
    }
} finally {
    $env:PATH = $previousPath
    $env:PKG_CONFIG_PATH = $previousPkgPath
    $env:PKG_CONFIG = $previousPkgConfig
    $env:PKG_CONFIG_DONT_DEFINE_PREFIX = $previousDefinePrefix
    Pop-Location
}
