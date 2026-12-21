#requires -Version 5.1
<#
.SYNOPSIS
  Watches Discord's Phoenix builds for the maintainer (.github/workflows/phoenix-watch.yml).

.DESCRIPTION
  -Mode Detect  asks Discord's updater for the newest Phoenix build on each
                channel and lists the versions no issue mentions yet in
                phoenix-builds.json. With GITHUB_OUTPUT set, it also writes
                `new=true|false` for the workflow.
  -Mode Report  for each listed version stages the build (`FourCord.exe
                --stage-phoenix`), runs `sigscan <Discord.exe> check`, and opens
                one issue per version: "Yeni Phoenix sürümü: vX - imzalar:
                uyumlu|uyumsuz". Then it closes this workflow's older open
                issues whose channels (the "- Kanallar:" body line) are all
                covered by the new build, with a short comment pointing at it.
                Issues lacking the auto-opened footer are never touched.

  -DryRun prints what would be asked of GitHub and never creates or closes an issue, and
  Detect then treats every version as new. The same script runs by hand.
#>
param(
   [ValidateSet('Detect', 'Report')] [string]$Mode = 'Detect',
   [string]$Builds = 'phoenix-builds.json',
   [string]$FourCord = 'target/release/FourCord.exe',
   [string]$Sigscan = 'target/release/sigscan.exe',
   [string]$Work = (Join-Path ([System.IO.Path]::GetTempPath()) 'fourcord-phoenix-watch'),
   [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 offers old TLS versions only, which Discord refuses.
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$channels = 'stable', 'ptb', 'canary', 'development'
$titleStart = 'Yeni Phoenix sürümü: v'

function Get-Latest([string]$channel) {
   # PHOENIX_MANIFEST_URL points the check at a stand-in server for testing.
   $base = if ($env:PHOENIX_MANIFEST_URL) { $env:PHOENIX_MANIFEST_URL } else { 'https://discord.com/api/updates/distributions/phoenix/manifests/latest' }
   $url = "${base}?channel=$channel&platform=win&arch=x64"
   try {
      $manifest = Invoke-RestMethod -Uri $url -TimeoutSec 30
      $version = ($manifest.full.host_version -join '.')
      if ($version -notmatch '^\d+(\.\d+)+$') { return $null }
      return $version
   } catch {
      Write-Warning "$channel kanalı okunamadı: $($_.Exception.Message)"
      return $null
   }
}

function Test-Reported([string]$version) {
   if ($DryRun) { return $false }
   $found = gh issue list --state all --search "`"$titleStart$version`" in:title" --json title --limit 50 | ConvertFrom-Json
   foreach ($issue in $found) {
      if ($issue.title.StartsWith("$titleStart$version ") -or $issue.title -eq "$titleStart$version") { return $true }
   }
   return $false
}

# Closes this workflow's open issues for older builds once a newer one is reported.
# The channels come from the "- Kanallar:" body line (titles carry none); an old
# issue is closed only when all its channels moved on to the new build, so one
# still current on another channel stays open. The footer line is the ownership
# mark: issues without it were not opened by this workflow and are never touched.
function Close-Superseded([string]$version, [string[]]$channels, [int]$newNumber) {
   $footer = '`phoenix-watch` iş akışı tarafından otomatik açıldı'
   try {
      $open = gh issue list --state open --search "`"$titleStart`" in:title" --json number,title,body --limit 100 | ConvertFrom-Json
      foreach ($old in $open) {
         if ($old.number -eq $newNumber) { continue }
         if ($old.title -notmatch '^Yeni Phoenix sürümü: v(\d+(?:\.\d+)+)(?: |$)') { continue }
         $oldVersion = $Matches[1]
         if (-not "$($old.body)".Contains($footer)) { continue }
         if ("$($old.body)" -notmatch '(?m)^- Kanallar: (.+?)\s*$') { continue }
         $oldChannels = @($Matches[1] -split ',\s*' | Where-Object { $_ })
         if ($oldChannels.Count -eq 0 -or @($oldChannels | Where-Object { $channels -notcontains $_ }).Count -gt 0) { continue }
         $older = $false
         try { $older = [version]$oldVersion -lt [version]$version } catch { continue }
         if (-not $older) { continue }
         $refer = if ($newNumber -gt 0) { " (#$newNumber)" } else { '' }
         gh issue close $old.number --comment "v$version yayınlandı$refer, bu sürüm artık güncel değil."
      }
   } catch {
      Write-Warning "Eski issue'lar kapatılamadı: $($_.Exception.Message)"
   }
}

if ($Mode -eq 'Detect') {
   $byVersion = [ordered]@{}
   foreach ($channel in $channels) {
      $version = Get-Latest $channel
      if (-not $version) { continue }
      if (-not $byVersion.Contains($version)) { $byVersion[$version] = @() }
      $byVersion[$version] += $channel
   }
   $new = @()
   foreach ($version in $byVersion.Keys) {
      if (Test-Reported $version) {
         Write-Host "v$version için issue zaten var."
      } else {
         Write-Host "Yeni: v$version ($($byVersion[$version] -join ', '))"
         $new += [pscustomobject]@{ version = $version; channels = $byVersion[$version] }
      }
   }
   ConvertTo-Json -InputObject @($new) -Depth 4 | Set-Content -Encoding utf8 $Builds
   if ($env:GITHUB_OUTPUT) {
      $flag = if ($new.Count -gt 0) { 'true' } else { 'false' }
      "new=$flag" | Out-File -Append -Encoding utf8 $env:GITHUB_OUTPUT
   }
   exit 0
}

$list = @(Get-Content -Raw $Builds | ConvertFrom-Json)
foreach ($build in $list) {
   $version = $build.version
   $channel = @($build.channels)[0]
   $dir = Join-Path $Work $version
   Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
   New-Item -ItemType Directory -Force $dir | Out-Null

   $verdict = 'bilinmiyor'
   $detail = ''
   $proc = Start-Process -FilePath $FourCord -ArgumentList '--stage-phoenix', $channel, $dir -Wait -PassThru
   $record = Join-Path $dir 'staged.txt'
   if ($proc.ExitCode -ne 0 -or -not (Test-Path $record)) {
      $detail = "Build indirilemedi ya da açılamadı (çıkış kodu $($proc.ExitCode))."
   } else {
      $exe = (Get-Content -Raw $record).Trim()
      $output = & $Sigscan $exe check 2>&1 | ForEach-Object { "$_" }
      $code = $LASTEXITCODE
      $verdict = if ($code -eq 0) { 'uyumlu' } else { 'uyumsuz' }
      $tail = ($output | Select-Object -Last 150) -join "`n"
      if ($tail.Length -gt 50000) { $tail = $tail.Substring($tail.Length - 50000) }
      $detail = "``sigscan check`` çıkış kodu: $code`n`n<details><summary>Çıktı (son satırlar)</summary>`n`n``````text`n$tail`n```````n`n</details>"
   }

   $title = "$titleStart$version - imzalar: $verdict"
   $body = @"
Discord Phoenix'in yeni bir sürümü yayınlandı.

- Sürüm: ``$version``
- Kanallar: $((@($build.channels)) -join ', ')
- İmza kontrolü: **$verdict**

$detail

_Bu issue ``phoenix-watch`` iş akışı tarafından otomatik açıldı._
"@
   if ($DryRun) {
      Write-Host "--- $title"
      Write-Host $body
      Write-Host "--- (DryRun) açık, aynı kanallardaki ($((@($build.channels)) -join ', ')) daha eski phoenix-watch issue'ları v$version için kapatılırdı."
   } else {
      $file = Join-Path $dir 'issue.md'
      Set-Content -Encoding utf8 $file $body
      $url = gh issue create --title $title --body-file $file
      Write-Host $url
      $number = if ("$url" -match '/issues/(\d+)\s*$') { [int]$Matches[1] } else { 0 }
      Close-Superseded $version @($build.channels) $number
   }
}
