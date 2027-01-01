# Mica CLI installer for Windows.
#
#   irm https://raw.githubusercontent.com/weironz/mica/main/install.ps1 | iex
#
# Re-run any time to update to the latest release. To pin a version:
#   $env:MICA_VERSION='0.5.4'; irm https://raw.githubusercontent.com/weironz/mica/main/install.ps1 | iex
#
# Installs mica.exe to %LOCALAPPDATA%\Mica\bin and puts it on your PATH.
# Downloads the prebuilt binary from the GitHub release — nothing is built.

$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 defaults to old TLS; the GitHub API/CDN need 1.2.
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$repo = 'weironz/mica'
$installDir = Join-Path $env:LOCALAPPDATA 'Mica\bin'
$exe = Join-Path $installDir 'mica.exe'
$ua = @{ 'User-Agent' = 'mica-installer' }  # GitHub's API 403s a request with no UA.

# The release to install: MICA_VERSION, or the latest.
if ($env:MICA_VERSION) {
  $version = $env:MICA_VERSION -replace '^v', ''
  $rel = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/tags/v$version" -Headers $ua
} else {
  $rel = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers $ua
  $version = $rel.tag_name -replace '^v', ''
}
# Up to 0.15.27 the command was called mica-cli, and so were its release assets.
$asset = foreach ($name in "mica-$version-windows-x64.exe", "mica-cli-$version-windows-x64.exe") {
  $rel.assets | Where-Object { $_.name -eq $name }
}
$asset = $asset | Select-Object -First 1
if (-not $asset) { throw "no windows-x64 binary in release $($rel.tag_name)" }
$url = $asset.browser_download_url

Write-Host "Installing mica $version -> $exe"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

# Download beside the target first, then swap it in. Writing straight to $exe
# fails with "being used by another process" whenever an MCP client has
# mica running — the normal state for anyone actually using it, so
# "re-run to update" used to break exactly when it mattered. Windows refuses to
# OVERWRITE a running image but is happy to RENAME it: move the old one aside
# and put the new one in its place. The running process keeps its handle to the
# renamed file and exits normally.
$tmp = "$exe.new"
Invoke-WebRequest -Uri $url -OutFile $tmp -UseBasicParsing
# A UNIQUE name for the displaced binary, not a fixed `.old`.
#
# The fixed name deadlocked with the very situation this dance exists for: the
# previous update left `.old` behind precisely BECAUSE something was holding it,
# and if that something is still running, the Remove-Item that used to be here
# fails silently (-ErrorAction SilentlyContinue) and the rename then lands on a
# file that is still present — "当文件已存在时，无法创建该文件", update refused.
# So updating worked once and then blocked, for exactly the users who keep an
# MCP client running. Windows renames a running image to any FREE name; give it
# one that cannot collide.
$old = "$exe.old-$([guid]::NewGuid().ToString('N').Substring(0,8))"
if (Test-Path $exe) { Move-Item $exe $old -Force }
Move-Item $tmp $exe -Force
# Best-effort sweep of this and any earlier displaced binaries: each disappears
# only once nothing holds it, and leaving one behind is harmless.
Get-ChildItem -Path "$exe.old*" -ErrorAction SilentlyContinue |
  Remove-Item -Force -ErrorAction SilentlyContinue

# Add the install dir to the USER PATH once (idempotent), and to THIS session so
# `mica` works without reopening the terminal.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $installDir) {
  $joined = if ([string]::IsNullOrEmpty($userPath)) { $installDir } else { "$userPath;$installDir" }
  [Environment]::SetEnvironmentVariable('Path', $joined, 'User')
  Write-Host "Added $installDir to your PATH (new terminals pick it up automatically)."
}
if (($env:Path -split ';') -notcontains $installDir) { $env:Path = "$env:Path;$installDir" }

& $exe --version
Write-Host ""
Write-Host "Installed. Next:"
Write-Host "  mica auth login --server https://your-server.example.com --email you@example.com"
Write-Host "Re-run this line any time to update."
$previous = Join-Path $installDir 'mica-cli.exe'
if (Test-Path $previous) {
  Write-Host ""
  Write-Host "mica-cli is now called mica. The old $previous is still there:"
  Write-Host "point scripts and MCP client configs at $exe, then delete it."
}
