# Run on a Windows machine with Microsoft Word, using the downloaded CI sample.
param([Parameter(Mandatory)][string]$Path)
$ErrorActionPreference = 'Stop'
$sample = (Resolve-Path -LiteralPath $Path).Path
$copy = Join-Path ([IO.Path]::GetTempPath()) ("mica-word-edit-" + [guid]::NewGuid() + ".docx")
Copy-Item -LiteralPath $sample -Destination $copy
$word = $null
$doc = $null
try {
  $word = New-Object -ComObject Word.Application
  $word.Visible = $false
  $word.DisplayAlerts = 0
  $word.AutomationSecurity = 3
  $doc = $word.Documents.Open($copy, $false, $false, $false)
  $doc.Repaginate()
  $headings = @($doc.Paragraphs | Where-Object { $_.OutlineLevel -le 9 })
  if ($headings.Count -lt 3) { throw 'Missing navigable headings in Word' }
  if (!$doc.Tables.Count) { throw 'Missing editable tables in Word' }
  if ($doc.InlineShapes.Count -lt 5) { throw 'Missing offline images in Word' }
  foreach ($shape in $doc.InlineShapes) {
    if ($shape.Type -ne 3) { throw "Expected an embedded picture, got type $($shape.Type)" }
    $page = $shape.Range.Sections.Item(1).PageSetup
    if ($shape.Width -gt ($page.PageWidth - $page.LeftMargin - $page.RightMargin + 1)) {
      throw 'A rendered picture is wider than the page text area'
    }
  }
  $tables = $doc.Tables.Count
  $images = $doc.InlineShapes.Count
  $cell = $doc.Tables.Item(1).Cell(2, 2).Range
  $cell.End = $cell.End - 1
  $cell.Text = 'Mica Word edit receipt'
  $doc.Save()
  $doc.Close(0)
  $doc = $word.Documents.Open($copy, $false, $true, $false)
  if ($doc.Tables.Item(1).Cell(2, 2).Range.Text -notmatch 'Mica Word edit receipt') {
    throw 'Table edit did not survive saving and reopening'
  }
  Write-Output "Word $($word.Version) verified $($headings.Count) headings, $tables tables and $images embedded pictures; edited cell survived reopen."
} finally {
  if ($doc) { $doc.Close(0) }
  if ($word) { $word.Quit() }
  Remove-Item -LiteralPath $copy -ErrorAction SilentlyContinue
}
