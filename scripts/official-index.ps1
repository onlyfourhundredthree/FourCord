# Official plugins are managed in the site's admin panel; official-plugins/ is
# only the copy built into FourCord for a first run without a network. This
# recomputes `version` and `sha256` for every plugin listed in
# official-plugins/index.json from the files beside it. Run it after changing
# that copy; `cargo test -p phoenix-runtime` fails when the index is stale.
#
# Adding a plugin: put <id>.js in official-plugins/, add an entry with its id,
# name, description and tags to index.json (version and sha256 can be any
# text, this script fills them in), then run:
#
#   powershell -File scripts/official-index.ps1
#
# Removing a plugin: delete its file and its entry, then run the script.

$ErrorActionPreference = 'Stop'
$dir = Join-Path (Split-Path -Parent $PSScriptRoot) 'official-plugins'
$indexPath = Join-Path $dir 'index.json'
$utf8 = New-Object System.Text.UTF8Encoding $false

function ConvertTo-JsonText([string] $text) {
   '"' + ($text -replace '\\', '\\' -replace '"', '\"' -replace "`r", '\r' -replace "`n", '\n' -replace "`t", '\t') + '"'
}

$entries = [IO.File]::ReadAllText($indexPath, $utf8) | ConvertFrom-Json
$listed = @{}
$blocks = @()
foreach ($entry in $entries) {
   $file = Join-Path $dir "$($entry.id).js"
   if (-not (Test-Path $file)) {
      throw "$($entry.id): $file does not exist; remove the entry or add the file"
   }
   $bytes = [IO.File]::ReadAllBytes($file)
   if ($bytes -contains 13) {
      Write-Warning "$($entry.id).js has CRLF line endings; the repository keeps LF, so the hash would differ on GitHub"
   }
   $sha = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)) -replace '-', '').ToLowerInvariant()
   $version = $null
   foreach ($line in [Text.Encoding]::UTF8.GetString($bytes) -split "`n") {
      $line = $line.Trim()
      if ($line -eq '') { continue }
      if (-not $line.StartsWith('//')) { break }
      if ($line -match '^//\s*@version\s+(\S+)') { $version = $Matches[1]; break }
   }
   if (-not $version) { throw "$($entry.id).js: missing // @version in its header" }
   $listed[$entry.id] = $true
   $tags = ($entry.tags | ForEach-Object { ConvertTo-JsonText $_ }) -join ', '
   # name_en / description_en are optional English texts; kept only when present,
   # trimmed and at most 200 characters, as the runtime and the site keep them.
   $english = @()
   foreach ($key in 'name_en', 'description_en') {
      $text = "$($entry.$key)".Trim()
      if ($text -and $text.Length -le 200) { $english += "    `"$key`": $(ConvertTo-JsonText $text)," }
   }
   $lines = @(
      '  {',
      "    `"id`": $(ConvertTo-JsonText $entry.id),",
      "    `"name`": $(ConvertTo-JsonText $entry.name),",
      "    `"description`": $(ConvertTo-JsonText $entry.description),"
   ) + $english + @(
      "    `"tags`": [$tags],",
      "    `"version`": $(ConvertTo-JsonText $version),",
      "    `"sha256`": $(ConvertTo-JsonText $sha)",
      '  }'
   )
   $blocks += ($lines -join "`n")
   Write-Host "$($entry.id) $version $sha"
}

foreach ($file in Get-ChildItem $dir -Filter '*.js') {
   if (-not $listed.ContainsKey($file.BaseName)) {
      Write-Warning "$($file.Name) is not listed in index.json, so FourCord will not offer it"
   }
}

$text = "[`n" + ($blocks -join ",`n") + "`n]`n"
[IO.File]::WriteAllText($indexPath, $text, $utf8)
