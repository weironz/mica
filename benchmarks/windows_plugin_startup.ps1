# Compare fresh-profile launches of two installed x64 clients on the same machine.
# Wait for Mica's actual first nonzero layout, alternating order across rounds.
param(
  [Parameter(Mandatory)][string]$Before,
  [Parameter(Mandatory)][string]$After,
  [ValidateRange(1,50)][int]$Rounds = 7
)
$ErrorActionPreference='Stop'
$targets = @{ before=(Resolve-Path -LiteralPath $Before).Path; after=(Resolve-Path -LiteralPath $After).Path }
$root = Join-Path ([IO.Path]::GetTempPath()) ('mica-cold-' + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($root) | Out-Null
$samples = [Collections.Generic.List[object]]::new()
try {
  for ($i=0; $i -lt $Rounds; $i++) {
    $order = if ($i % 2) { 'after','before' } else { 'before','after' }
    foreach ($name in $order) {
      $dir = Join-Path $root "$name-$i"
      $marker = Join-Path $dir 'first-frame'
      $psi = [Diagnostics.ProcessStartInfo]::new()
      $psi.FileName = $targets[$name]
      $psi.UseShellExecute = $false
      foreach ($pair in @{ APPDATA='roaming'; LOCALAPPDATA='local'; MICA_DATA_DIR='vault' }.GetEnumerator()) {
        $location = Join-Path $dir $pair.Value
        [IO.Directory]::CreateDirectory($location) | Out-Null
        $psi.EnvironmentVariables[$pair.Key] = $location
      }
      $psi.EnvironmentVariables['MICA_STARTUP_PROBE_FILE'] = $marker
      $watch = [Diagnostics.Stopwatch]::StartNew()
      $p = [Diagnostics.Process]::Start($psi)
      try {
        while (![IO.File]::Exists($marker) -and !$p.HasExited -and $watch.Elapsed.TotalSeconds -lt 75) {
          [Threading.Thread]::Sleep(2)
        }
        $ms = $watch.Elapsed.TotalMilliseconds
        if (![IO.File]::Exists($marker) -or $p.HasExited) { throw "Missing first-frame receipt for $name round $i" }
        $p.Refresh()
        $samples.Add([pscustomobject]@{
          build=$name; round=$i+1; first_frame_ms=[math]::Round($ms,2)
          peak_working_set_bytes=$p.PeakWorkingSet64
        })
      } finally {
        if (!$p.HasExited) {
          [void]$p.CloseMainWindow()
          if (!$p.WaitForExit(5000)) { $p.Kill(); $p.WaitForExit() }
        }
        $p.Dispose()
      }
    }
  }
  $samples.ToArray() | ConvertTo-Json
} finally {
  $parent = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
  $actual = (Resolve-Path -LiteralPath $root).Path
  if ((Split-Path -Parent $actual) -eq $parent -and (Split-Path -Leaf $actual) -match '^mica-cold-[a-f0-9]{32}$') {
    Remove-Item -LiteralPath $actual -Recurse -Force
  }
}
