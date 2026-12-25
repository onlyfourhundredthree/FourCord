<#
.SYNOPSIS
Build, launch and live-debug CLI for FourCord on Desktop Phoenix (Windows).

.EXAMPLE
.\scripts\dev.ps1                       # dev-fast build of FourCord.exe + fourcord_core.dll, restart Discord with it
.\scripts\dev.ps1 -Release              # Same with the release profile
.\scripts\dev.ps1 -SkipBuild            # Restart Discord with the last build
.\scripts\dev.ps1 -NoLaunch             # Build only
.\scripts\dev.ps1 -NoRuntime            # Start with the access gate only (no plugin runtime)
.\scripts\dev.ps1 -Test                 # Unit tests (CI set + runtime crates)
.\scripts\dev.ps1 -HotReload message-logger          # PUT official-plugins/message-logger.js into the running Discord
.\scripts\dev.ps1 -HotReload C:\path\my-plugin.js    # PUT any standalone plugin file (name = file name)
.\scripts\dev.ps1 -Logs                 # Live console from the debug shell (127.0.0.1:4242)
.\scripts\dev.ps1 -Health               # Desktop health report
.\scripts\dev.ps1 -Events MESSAGE       # Gateway events, Discord's API requests and native hook hits
.\scripts\dev.ps1 -Clear                # Clear recorded events and HTTP traffic
.\scripts\dev.ps1 -Eval "phoenix.native.strings('MESSAGE_CREATE')"
.\scripts\dev.ps1 -ResetOnboarding      # Delete launcher.conf, then build + launch
.\scripts\dev.ps1 -Sigscan strings "some text"   # Offline Discord.exe lookups: check, strings, refs, dis
#>
[CmdletBinding()]
param(
   [switch]$Release,
   [switch]$SkipBuild,
   [switch]$NoLaunch,
   [switch]$NoRuntime,
   [switch]$Test,
   [string]$HotReload,
   [string]$Eval,
   [switch]$Logs,
   [switch]$Health,
   [switch]$Events,
   [switch]$Clear,
   [switch]$ResetOnboarding,
   [switch]$Sigscan,
   # Accepted for old command lines; desktop is the only target now.
   [switch]$Desktop,
   [Parameter(Position = 0)]
   [string]$Arg,
   [Parameter(Position = 1, ValueFromRemainingArguments = $true)]
   [string[]]$Rest
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $RepoRoot "target" }
$DebugShell = "http://127.0.0.1:4242"

# The loader writes a per-start token under the running install's data folder:
# DiscordPhoenix for the official install, <channel>\phoenix for a Discord
# channel install. Take the most recently written, which is the live one.
function Get-DebugHeaders {
   $roots = @("DiscordPhoenix\fourcord")
   foreach ($ch in 'Discord', 'DiscordCanary', 'DiscordPTB', 'DiscordDevelopment') {
      $roots += "$ch\phoenix\fourcord"
   }
   $tokenFile = $roots |
      ForEach-Object { Join-Path $env:LOCALAPPDATA "$_\debug-shell-token" } |
      Where-Object { Test-Path $_ } |
      Sort-Object { (Get-Item $_).LastWriteTime } -Descending |
      Select-Object -First 1
   if (-not $tokenFile) { return @{} }
   @{ "X-FourCord-Token" = (Get-Content $tokenFile -Raw).Trim() }
}

function Invoke-DebugGet([string]$Path) {
   Invoke-RestMethod -Uri "$DebugShell$Path" -Headers (Get-DebugHeaders)
}

function Invoke-DebugPost([string]$Path, [string]$Body = "", [string]$ContentType = "text/plain") {
   Invoke-RestMethod -Uri "$DebugShell$Path" -Method Post -Body $Body -ContentType $ContentType -Headers (Get-DebugHeaders)
}

function Stop-PhoenixDiscord {
   Get-Process Discord, DiscordDevelopment, DiscordCanary -ErrorAction SilentlyContinue |
      Where-Object { $_.Path -like "*DiscordPhoenix*" } |
      Stop-Process -Force
   Start-Sleep -Milliseconds 500
}

if ($Test) {
   Push-Location $RepoRoot
   try {
      $env:CARGO_TARGET_DIR = $TargetDir
      cargo test -p phoenix-hook -p phoenix-sigs -p phoenix-themes -p phoenix-ui-desktop -p phoenix-runtime -p phoenix-runtime-desktop -p phoenix-shortcuts -p phoenix-inject
      exit $LASTEXITCODE
   } finally {
      Pop-Location
   }
}

# Debug shell commands, against the running Desktop Phoenix.
if ($Clear) {
   Invoke-DebugPost "/clear" | ConvertTo-Json -Depth 4
   exit 0
}
if ($Logs) {
   Invoke-DebugGet "/logs"
   exit 0
}
if ($Health) {
   Invoke-DebugGet "/health" | ConvertTo-Json -Depth 6
   exit 0
}
if ($Eval) {
   Invoke-DebugPost "/eval" $Eval
   exit 0
}
if ($Events) {
   $q = if ($Arg) { "?match=$([uri]::EscapeDataString($Arg))" } else { "" }
   Invoke-DebugGet "/events$q" | ConvertTo-Json -Depth 12
   exit 0
}

# Plugins are standalone JS files: no bundling, the file is sent as is.
if ($HotReload) {
   $file = if ($HotReload -like "*.js" -and (Test-Path $HotReload)) {
      (Resolve-Path $HotReload).Path
   } else {
      Join-Path $RepoRoot "official-plugins\$HotReload.js"
   }
   if (-not (Test-Path $file)) { throw "Plugin file not found: $file" }
   $name = [System.IO.Path]::GetFileNameWithoutExtension($file)
   $body = [System.IO.File]::ReadAllBytes($file)
   $resp = Invoke-RestMethod -Uri "$DebugShell/plugins/$name" -Method Put -Body $body -ContentType "text/javascript; charset=utf-8" -Headers (Get-DebugHeaders)
   Write-Host "Hot-reloaded $name`: $($resp | ConvertTo-Json -Compress)"
   exit 0
}

if ($Sigscan) {
   Push-Location $RepoRoot
   try {
      $env:CARGO_TARGET_DIR = $TargetDir
      & cargo build -q --release -p sigscan
      if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
   } finally {
      Pop-Location
   }
   # Package 2.0.2 renamed the executable and Canary packages name it DiscordCanary;
   # the newest one wins when several are there.
   # FileVersionRaw has 16-bit parts (2.0.100825 reads 2.0.35289.0), so the
   # FileVersion string decides when it parses.
   $exe = Get-Item (Join-Path $env:LOCALAPPDATA "DiscordPhoenix\app\*") -Include Discord.exe, DiscordDevelopment.exe, DiscordCanary.exe |
      Sort-Object {
         $parsed = $null
         $text = "$($_.VersionInfo.FileVersion)".Trim() -split '\s+' | Select-Object -First 1
         if ([version]::TryParse($text, [ref]$parsed)) { $parsed } else { $_.VersionInfo.FileVersionRaw }
      }, Name | Select-Object -Last 1 -ExpandProperty FullName
   if (-not $exe) { throw "No Desktop Phoenix Discord.exe under $env:LOCALAPPDATA\DiscordPhoenix\app" }
   $sigscanArgs = @($exe)
   if ($Arg) { $sigscanArgs += $Arg }
   if ($Rest) { $sigscanArgs += $Rest }
   & (Join-Path $TargetDir "release\sigscan.exe") @sigscanArgs
   exit $LASTEXITCODE
}

if ($ResetOnboarding) {
   $conf = Join-Path $env:LOCALAPPDATA "DiscordPhoenix\fourcord\launcher.conf"
   Remove-Item $conf -ErrorAction SilentlyContinue
   Write-Host "Removed $conf"
}

# Build the launcher and the DLL, then restart Discord through the launcher.
# Official plugins are compiled into the DLL (crates/runtime/src/official.rs).
$profileName = if ($Release) { "release" } else { "dev-fast" }
$outDir = Join-Path $TargetDir $profileName
$dll = Join-Path $outDir "fourcord_core.dll"
$launcher = Join-Path $outDir "FourCord.exe"

if (-not $SkipBuild) {
   Push-Location $RepoRoot
   try {
      $env:CARGO_TARGET_DIR = $TargetDir
      # A running Phoenix maps the DLL, so cargo can't replace it, but Windows
      # lets a mapped file be renamed.
      if (Test-Path $dll) {
         Remove-Item "$dll.old" -Force -ErrorAction SilentlyContinue
         Move-Item $dll "$dll.old" -Force -ErrorAction SilentlyContinue
      }
      Write-Host "Building phoenix-loader and phoenix-inject (profile=$profileName)..."
      $cargoArgs = @("build", "-p", "phoenix-loader", "-p", "phoenix-inject")
      if ($Release) { $cargoArgs += "--release" } else { $cargoArgs += @("--profile", "dev-fast") }
      & cargo @cargoArgs
      if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
   } finally {
      Pop-Location
   }
}

if ($NoLaunch) { exit 0 }

if (-not (Test-Path $dll) -or -not (Test-Path $launcher)) {
   throw "No build in $outDir; run without -SkipBuild first."
}
Stop-PhoenixDiscord
$injectArgs = @()
if ($NoRuntime) { $injectArgs += "--no-runtime" }
# The debug shell otherwise waits for DevTools to open; -Eval and friends need it.
$env:FOURCORD_DEVTOOLS = "1"
$injectArgs += $dll
& $launcher @injectArgs
exit $LASTEXITCODE
