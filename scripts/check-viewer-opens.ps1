# Starts the viewer, keeps a picture of the screen, and fails if the viewer closed, has no
# window or looks blank. GitHub's Windows machines have no graphics driver, so this is what
# someone in a virtual machine gets.
param(
    [Parameter(Mandatory)][string]$Exe,
    [string[]]$Open = @(),
    [string]$Picture = 'viewer.png',
    [int]$Seconds = 25
)
$ErrorActionPreference = 'Stop'
$start = @{ FilePath = $Exe; PassThru = $true; RedirectStandardError = 'viewer.txt' }
if ($Open) { $start.ArgumentList = $Open }
$p = Start-Process @start
# Without this the exit code is not kept.
$null = $p.Handle
Start-Sleep $Seconds
$p.Refresh()
Get-Content viewer.txt
if ($p.HasExited) { throw "the viewer closed with exit code $($p.ExitCode)" }
if ($p.MainWindowHandle -eq 0) { throw 'the viewer has no window' }
"window: $($p.MainWindowTitle)"

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$shot = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
$g = [System.Drawing.Graphics]::FromImage($shot)
$g.CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
$shot.Save((Join-Path $PWD $Picture))
$p.Kill()
$p.WaitForExit()
$colours = @{}
for ($x = $screen.Width / 2 - 200; $x -lt $screen.Width / 2 + 200; $x += 2) {
    for ($y = $screen.Height / 2 - 150; $y -lt $screen.Height / 2 + 150; $y += 2) {
        $colours[$shot.GetPixel($x, $y).ToArgb()] = 1
    }
}
"colours in the middle of the screen: $($colours.Count)"
if ($colours.Count -lt 20) { throw 'the viewer looks blank' }
