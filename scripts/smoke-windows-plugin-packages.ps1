# Exercise the installed desktop application through Windows UI Automation and its
# native file chooser. All selectors are scoped to the verified process and profile.
param(
  [Parameter(Mandatory)][string]$ExePath,
  [string]$Packages,
  [switch]$KeepProfile
)
$ErrorActionPreference = 'Stop'
if (!$Packages) { $Packages = Join-Path $PSScriptRoot '..\examples\extensions' }
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class MicaFileChooser {
  delegate bool EnumProc(IntPtr hwnd, IntPtr data);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
  public static IntPtr[] WindowsOf(int pid) {
    var result = new System.Collections.Generic.List<IntPtr>();
    EnumWindows((hwnd,data) => {
      uint owner;
      GetWindowThreadProcessId(hwnd, out owner);
      if (owner != (uint)pid || !IsWindowVisible(hwnd)) return true;
      result.Add(hwnd);
      return true;
    }, IntPtr.Zero);
    return result.ToArray();
  }
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint message, IntPtr w, IntPtr l);
  public static void Accept(IntPtr hwnd) {
    if (!PostMessage(hwnd, 0x0100, new IntPtr(13), new IntPtr(1)) ||
        !PostMessage(hwnd, 0x0101, new IntPtr(13), new IntPtr(0xC0000001L)))
      throw new InvalidOperationException("The test file chooser closed");
  }
}
'@
$exe = (Resolve-Path -LiteralPath $ExePath).Path
$packageDir = (Resolve-Path -LiteralPath $Packages).Path
$profile = Join-Path ([IO.Path]::GetTempPath()) ('mica-plugin-smoke-' + [guid]::NewGuid().ToString('N'))
if ($exe -match '\\target\\(debug|release)\\') {
  # Keep the build output available to Cargo during a local rehearsal.
  $copy = Join-Path $profile 'app'
  [IO.Directory]::CreateDirectory($copy) | Out-Null
  Copy-Item -LiteralPath $exe -Destination (Join-Path $copy 'mica-rust.exe')
  $exe = Join-Path $copy 'mica-rust.exe'
}
$expected = 'paper', 'calendar', 'timeline', 'reading-workflow'
$tree = [Windows.Automation.TreeScope]
$ae = [Windows.Automation.AutomationElement]
$invokePattern = [Windows.Automation.InvokePattern]::Pattern
$valuePattern = [Windows.Automation.ValuePattern]::Pattern
$proc = $null

function Wait-For([string]$Label, [scriptblock]$Probe) {
  $time = [Diagnostics.Stopwatch]::StartNew()
  do {
    if ($proc -and $proc.HasExited) { throw "Application exited while waiting for $Label" }
    try { $value = & $Probe; if ($value) { return $value } }
    catch [Windows.Automation.ElementNotAvailableException] {}
    Start-Sleep -Milliseconds 150
  } while ($time.Elapsed.TotalSeconds -lt 65)
  throw "Timed out waiting for $Label"
}
function Child-By($Root, $Property, $Value) {
  $condition = [Windows.Automation.PropertyCondition]::new($Property, $Value)
  $Root.FindFirst($tree::Descendants, $condition)
}
function Get-Button([string]$Id) {
  Wait-For $Id { Child-By $app $ae::AutomationIdProperty $Id }
}
function Get-EnabledButton([string]$Id) {
  Wait-For "enabled $Id" {
    $control = Child-By $app $ae::AutomationIdProperty $Id
    if ($control -and $control.Current.IsEnabled) { $control }
  }
}
function Invoke-Button([string]$Id) {
  $first = Get-EnabledButton $Id
  $label = $first.Current.Name
  $button = $first
  for ($attempt = 0; $attempt -lt 4; $attempt++) {
    try { $button.GetCurrentPattern($invokePattern).Invoke(); return }
    catch [Windows.Automation.ElementNotEnabledException] {
      $button = Get-EnabledButton $Id
    }
    catch [Windows.Automation.ElementNotAvailableException] {
      Start-Sleep -Milliseconds 150
      $button = Child-By $app $ae::AutomationIdProperty $Id
      # Navigation or a changed toggle label can mean the action was delivered
      # while UIA was replying. Each caller waits for its expected outcome.
      if (!$button -or $button.Current.Name -ne $label) { return }
    }
  }
  throw "Control kept being replaced during invocation: $Id"
}
function Wait-Name([string]$Text) {
  [void](Wait-For $Text { Child-By $app $ae::NameProperty $Text })
}
function Start-App {
  $psi = [Diagnostics.ProcessStartInfo]::new()
  $psi.FileName = $exe
  $psi.UseShellExecute = $false
  $psi.EnvironmentVariables['MICA_STARTUP_PROBE_FILE'] = Join-Path $profile 'frame.marker'
  foreach ($pair in @{ APPDATA='roaming'; LOCALAPPDATA='local'; MICA_DATA_DIR='vault' }.GetEnumerator()) {
    $dir = Join-Path $profile $pair.Value
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $psi.EnvironmentVariables[$pair.Key] = $dir
  }
  $script:proc = [Diagnostics.Process]::Start($psi)
  $script:app = Wait-For 'Mica main window' {
    $proc.Refresh()
    if ($proc.MainWindowHandle -ne [IntPtr]::Zero) { return $ae::FromHandle($proc.MainWindowHandle) }
    $scope = [Windows.Automation.PropertyCondition]::new($ae::ProcessIdProperty, $proc.Id)
    $ae::RootElement.FindFirst($tree::Children, $scope)
  }
}
function Stop-App {
  if ($proc -and !$proc.HasExited) {
    foreach ($child in (Find-TestPicker)) {
      foreach ($hwnd in [MicaFileChooser]::WindowsOf($child.ProcessId)) {
        [void][MicaFileChooser]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
      }
    }
    [void]$proc.CloseMainWindow()
    if (!$proc.WaitForExit(5000)) { $proc.Kill(); $proc.WaitForExit() }
  }
}
function Find-TestPicker {
  Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id) AND Name='rustyfiles.exe'" |
    Where-Object { $_.CommandLine -match '\s--pick\b' }
}
function Open-Extensions {
  Invoke-Button 'open-settings-btn'
  Invoke-Button 'settings-tab-extensions'
  [void](Get-Button 'extension-import')
}
function Import-Package([string]$Path) {
  $previous = @((Find-TestPicker) | ForEach-Object ProcessId)
  Invoke-Button 'extension-import'
  $dialog = Wait-For 'the test application file dialog' {
    # RustyFiles can be registered as IFileOpenDialog. Only accept a fresh
    # --pick child of this Mica process; owned modals lack MainWindowHandle.
    foreach ($child in (Find-TestPicker)) {
      if ($previous -contains $child.ProcessId) { continue }
      foreach ($hwnd in [MicaFileChooser]::WindowsOf($child.ProcessId)) {
        $window = $ae::FromHandle($hwnd)
        if ((Child-By $window $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Edit))) {
          return $window
        }
      }
    }
    $owned = [Windows.Automation.PropertyCondition]::new($ae::ProcessIdProperty, $proc.Id)
    $top = $ae::RootElement.FindAll($tree::Children, $owned)
    foreach ($win in $top) {
      if ($win.Current.ClassName -eq '#32770') { return $win }
      $nested = Child-By $win $ae::ClassNameProperty '#32770'
      if ($nested) { return $nested }
    }
  }
  if ($dialog.Current.ClassName -eq 'Zed::Window') {
    $edit = Wait-For 'picker file name' { Child-By $dialog $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Edit) }
    $edit.GetCurrentPattern($valuePattern).SetValue((Resolve-Path -LiteralPath $Path).Path)
    $edit.SetFocus()
    [MicaFileChooser]::Accept([IntPtr]$dialog.Current.NativeWindowHandle)
    return
  }
  $edit = Wait-For 'file name input' {
    $combo = Child-By $dialog $ae::AutomationIdProperty '1148'
    if ($combo) {
      $item = Child-By $combo $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Edit)
      if ($item) { return $item }
      if ($combo.GetSupportedPatterns().Id -contains $valuePattern.Id) { return $combo }
    }
    Child-By $dialog $ae::AutomationIdProperty '1001'
  }
  $edit.GetCurrentPattern($valuePattern).SetValue((Resolve-Path -LiteralPath $Path).Path)
  (Child-By $dialog $ae::AutomationIdProperty '1').GetCurrentPattern($invokePattern).Invoke()
}
function Toggle-Labels([bool]$Enabled) {
  if ($Enabled) { 'Disable', ([string]([char]0x505c)+[char]0x7528) } else { 'Enable', ([string]([char]0x542f)+[char]0x7528) }
}
function Assert-Toggle([string]$Id, [bool]$Enabled) {
  $names = Toggle-Labels $Enabled
  Wait-For "state $Id=$Enabled" {
    $button = Child-By $app $ae::AutomationIdProperty "extension-toggle-$Id"
    if ($button -and $names -contains $button.Current.Name) { return $true }
  } | Out-Null
}
function Set-PackageEnabled([string]$Id, [bool]$Enabled) {
  $wanted = Toggle-Labels $Enabled
  $opposite = Toggle-Labels (!$Enabled)
  $retry = [Diagnostics.Stopwatch]::new()
  Wait-For "toggle $Id to $Enabled" {
    $button = Child-By $app $ae::AutomationIdProperty "extension-toggle-$Id"
    if (!$button -or !$button.Current.IsEnabled) { return }
    if ($wanted -contains $button.Current.Name) { return $true }
    # The panel recreates rows after async operations. Only invoke the action
    # whose current label describes the desired change, even after a stale reply.
    if (($opposite -contains $button.Current.Name) -and (!$retry.IsRunning -or $retry.Elapsed.TotalSeconds -ge 6)) {
      $retry.Restart()
      try { $button.GetCurrentPattern($invokePattern).Invoke() }
      catch [Windows.Automation.ElementNotEnabledException] {}
    }
  } | Out-Null
}
function Grant([string]$Package, [string]$Command, [string]$Permission) {
  $suffix = "$Package-$Command-$Permission"
  Invoke-Button "extension-grant-$suffix"
  [void](Get-Button "extension-revoke-$suffix")
}
function Page-Row([string]$Title) {
  $openPage = -join ([char[]](0x6253,0x5F00,0x9875,0x9762))
  $row = Wait-For "workspace page $Title" { Child-By $app $ae::NameProperty "$openPage $Title" }
  $row.Current.AutomationId
}
function Observe-Process([string]$Stage) {
  $proc.Refresh()
  Write-Host ("process stage={0} working_set={1} peak_set={2} private_bytes={3} threads={4} handles={5}" -f
    $Stage,$proc.WorkingSet64,$proc.PeakWorkingSet64,$proc.PrivateMemorySize64,$proc.Threads.Count,$proc.HandleCount)
}
function Import-Markdown([string]$Path) {
  Invoke-Button 'open-settings-btn'
  Invoke-Button 'settings-tab-data'
  (Get-Button 'settings-import-path-input').GetCurrentPattern($valuePattern).SetValue($Path)
  Invoke-Button 'settings-import-md-btn'
  if (Child-By $app $ae::AutomationIdProperty 'settings-close-btn') { Invoke-Button 'settings-close-btn' }
}
function Upgrade-Package([string]$Slug) {
  $id = "example.$Slug"
  $archive = [IO.File]::ReadAllText((Join-Path $packageDir "$Slug.micaext")) | ConvertFrom-Json
  $next = [regex]::Replace($archive.manifest, '(?m)^version\s*=\s*"1\.0\.0"', 'version = "1.0.1"')
  if ($next -eq $archive.manifest) { throw "Unknown example version in $id" }
  $archive.manifest = $next
  $utf8 = [Text.UTF8Encoding]::new($false)
  $hash = [Security.Cryptography.SHA256]::Create()
  try {
    $archive.manifest_sha256 = [BitConverter]::ToString($hash.ComputeHash($utf8.GetBytes($next))).Replace('-','').ToLowerInvariant()
  } finally { $hash.Dispose() }
  $path = Join-Path $profile "$Slug-upgrade.micaext"
  [IO.File]::WriteAllText($path, ($archive | ConvertTo-Json -Compress -Depth 8), $utf8)
  Import-Package $path
  $packageName = [regex]::Match($next, '(?m)^name\s*=\s*"([^"]+)"').Groups[1].Value
  Wait-Name ($packageName + " " + [char]0xB7 + " 1.0.1")
  Assert-Toggle $id $false
}
function Exercise-Extensions {
  Invoke-Button 'settings-tab-appearance'
  Invoke-Button 'theme-preview-example.paper/paper'
  Invoke-Button 'theme-apply'
  [void](Get-Button 'theme-default')
  Write-Host 'Applied the Paper theme'

  Invoke-Button 'settings-tab-extensions'
  Invoke-Button 'extension-permissions-example.calendar'
  Grant 'example.calendar' 'calendar' 'pages.metadata.read'
  Grant 'example.calendar' 'calendar' 'pages.open'
  Invoke-Button 'extension-permissions-example.reading-workflow'
  Grant 'example.reading-workflow' 'append-reflection' 'editor.insert'
  Grant 'example.reading-workflow' 'create-reading-page' 'pages.create'
  Invoke-Button 'settings-close-btn'
  Invoke-Button 'extension-view-example.calendar-calendar'
  Invoke-Button 'extension-action-date-field'
  Invoke-Button 'extension-option-date-field-created'
  Invoke-Button 'extension-action-following'
  Write-Host 'Ran the calendar guest, selected date field and navigated to another month'

  $fixture = Join-Path $profile 'timeline-acceptance.md'
  [IO.File]::WriteAllLines($fixture, @('# Timeline', '', '```mica-example-timeline-events', '2001-01-01 | Sample event', '```'))
  Import-Markdown $fixture
  Wait-Name ("2001-01-01 " + [char]0xB7 + " Sample event")
  Write-Host 'Rendered the imported Markdown fence using the timeline guest'

  Invoke-Button 'ed-more'
  Invoke-Button 'page-extension-commands'
  Invoke-Button 'ext-palette-example.reading-workflow-append-reflection'
  $reflection = -join ([char[]](0x9605,0x8BFB,0x611F,0x60F3))
  Wait-Name $reflection
  Invoke-Button 'ed-undo'
  Wait-For 'undo of the reading workflow append' { !(Child-By $app $ae::NameProperty $reflection) } | Out-Null
  Write-Host 'Appended and undid a reading reflection using the authorized command'
  Invoke-Button 'ed-more'
  Invoke-Button 'page-extension-commands'
  Invoke-Button 'ext-palette-example.reading-workflow-create-reading-page'
  [void](Page-Row $readingTitle)
  Write-Host 'Created a reading note in the default workspace using the authorized command'
}
function Exercise-LongDocument {
  # Reopen the page by its name in the on-disk folder tree after a process restart.
  $rootFolder = Get-Button 'sidebar-row-0'
  if (!(Child-By $app $ae::AutomationIdProperty 'sidebar-row-1')) {
    Invoke-Button $rootFolder.Current.AutomationId
  }
  $reading = Page-Row $readingTitle
  $excerpt = -join ([char[]](0x6458,0x5F55))
  $reflection = -join ([char[]](0x9605,0x8BFB,0x611F,0x60F3))
  Invoke-Button $reading
  Wait-Name $excerpt
  Wait-Name $reflection
  Write-Host 'Reopened the persisted reading note and verified both template headings'
  Observe-Process 'short-note'

  $title = 'timeline-long-receipt'
  $fixture = Join-Path $profile "$title.md"
  $lines = [Collections.Generic.List[string]]::new()
  foreach ($line in @("# $title", '', '```mica-example-timeline-events','2002-02-02 | Long document event','```','')) {
    $lines.Add($line)
  }
  foreach ($index in 1..1000) { $lines.Add("Long notebook paragraph $index."); $lines.Add('') }
  [IO.File]::WriteAllLines($fixture, $lines)
  $rendered = "2002-02-02 " + [char]0xB7 + " Long document event"
  $timer = [Diagnostics.Stopwatch]::StartNew()
  Import-Markdown $fixture
  Wait-Name $rendered
  Write-Host "timeline_import_to_preview_ms=$($timer.ElapsedMilliseconds) paragraphs=1000"
  Observe-Process 'long-note-active'

  # Each transition must actually replace the visible body.
  foreach ($round in 1..3) {
    $timer.Restart()
    Invoke-Button (Page-Row $readingTitle)
    Wait-Name $excerpt
    $shortMs = $timer.ElapsedMilliseconds
    $timer.Restart()
    Invoke-Button (Page-Row $title)
    Wait-Name $rendered
    Write-Host "page_switch round=$round long_to_short_ms=$shortMs short_to_preview_ms=$($timer.ElapsedMilliseconds)"
  }
  Open-Extensions
  Set-PackageEnabled 'example.timeline' $false
  Invoke-Button 'settings-close-btn'
  [void](Get-Button 'code-block-editor')
  Wait-For 'preview removed when the renderer is disabled' { !(Child-By $app $ae::NameProperty $rendered) } | Out-Null
  Observe-Process 'long-note-disabled'
  Open-Extensions
  Set-PackageEnabled 'example.timeline' $true
  Invoke-Button 'settings-close-btn'
  Wait-Name $rendered
  Observe-Process 'long-note-reenabled'
}
$readingTitle = -join ([char[]](0x8BFB,0x4E66,0x7B14,0x8BB0))
try {
  Start-App
  Open-Extensions
  foreach ($slug in $expected) {
    $id = "example.$slug"
    Import-Package (Join-Path $packageDir "$slug.micaext")
    Assert-Toggle $id $false
    Set-PackageEnabled $id $true
    Write-Host "Installed and enabled $id"
  }
  Exercise-Extensions
  Stop-App
  Start-App
  Exercise-LongDocument
  Open-Extensions
  foreach ($slug in $expected) {
    $id = "example.$slug"
    Assert-Toggle $id $true
    Upgrade-Package $slug
    Set-PackageEnabled $id $true
    Set-PackageEnabled $id $false
    Invoke-Button "extension-remove-$id"
    Invoke-Button 'extension-uninstall-clear'
    Wait-For "removal of $id" {
      !(Child-By $app $ae::AutomationIdProperty "extension-toggle-$id")
    } | Out-Null
    Write-Host "Restored, updated, enabled, disabled and removed $id"
  }
} finally {
  Stop-App
  if ($KeepProfile) { Write-Host "Isolated profile: $profile" }
  elseif (Test-Path -LiteralPath $profile) {
    $parent = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
    $actual = (Resolve-Path -LiteralPath $profile).Path
    if ((Split-Path -Parent $actual) -eq $parent -and (Split-Path -Leaf $actual) -match '^mica-plugin-smoke-[a-f0-9]{32}$') {
      Remove-Item -LiteralPath $actual -Recurse -Force
    }
  }
}
