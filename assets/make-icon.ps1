# Draws the Bemo icon (dark disk, accent volume arc, play triangle) and writes:
#   bemo.ico      - 16..256 px, embedded in both exes and used by the installer
#   icon-64.rgba  - raw 64x64 RGBA for the settings window (eframe has no PNG decoder enabled)
# Run from anywhere: powershell -File assets\make-icon.ps1
Add-Type -AssemblyName System.Drawing
$dir = $PSScriptRoot

function Draw-Icon([int]$s) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::Transparent)

    # Disk
    $p = [Math]::Max(0.5, $s * 0.02)
    $rect = New-Object System.Drawing.RectangleF $p, $p, ($s - 2 * $p), ($s - 2 * $p)
    $top = [System.Drawing.Color]::FromArgb(255, 0x3A, 0x3C, 0x42)
    $bot = [System.Drawing.Color]::FromArgb(255, 0x1F, 0x1F, 0x22)
    $fill = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect, $top, $bot, 90
    $g.FillEllipse($fill, $rect)
    if ($s -ge 32) {
        $rim = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(40, 255, 255, 255)), ([Math]::Max(1, $s / 64))
        $g.DrawEllipse($rim, $rect)
    }

    # Volume ring: faint track plus an accent arc, like the disk's outer ring
    $w = [Math]::Max(1.5, $s * 0.085)
    $r = $s * 0.33
    $c = $s / 2
    $ring = New-Object System.Drawing.RectangleF ($c - $r), ($c - $r), (2 * $r), (2 * $r)
    $track = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(45, 255, 255, 255)), $w
    $g.DrawArc($track, $ring, 135, 270)
    $arc = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 0x26, 0x94, 0xFE)), $w
    $arc.StartCap = 'Round'; $arc.EndCap = 'Round'
    $g.DrawArc($arc, $ring, 135, 190)

    # Play triangle, nudged right so it looks centred
    $h = $s * 0.27
    $x0 = $c - $h * 0.36
    $pts = [System.Drawing.PointF[]]@(
        (New-Object System.Drawing.PointF $x0, ($c - $h / 2)),
        (New-Object System.Drawing.PointF $x0, ($c + $h / 2)),
        (New-Object System.Drawing.PointF ($x0 + $h * 0.9), $c)
    )
    $g.FillPolygon((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 0xF2, 0xF4, 0xF6))), $pts)
    $g.Dispose()
    $bmp
}

# ICO: classic 32-bit DIB entries for small sizes (read by every Windows API), PNG only for 256
function Get-Dib($bmp) {
    $s = $bmp.Width
    $ms = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter $ms
    # BITMAPINFOHEADER; height is doubled to cover the AND mask
    $w.Write([UInt32]40); $w.Write([Int32]$s); $w.Write([Int32]($s * 2)); $w.Write([UInt16]1); $w.Write([UInt16]32)
    $w.Write([UInt32]0); $w.Write([UInt32]0); $w.Write([Int32]0); $w.Write([Int32]0); $w.Write([UInt32]0); $w.Write([UInt32]0)
    for ($y = $s - 1; $y -ge 0; $y--) { for ($x = 0; $x -lt $s; $x++) {
        $px = $bmp.GetPixel($x, $y); $w.Write([byte]$px.B); $w.Write([byte]$px.G); $w.Write([byte]$px.R); $w.Write([byte]$px.A)
    } }
    $w.Write((New-Object byte[] ([Math]::Ceiling($s / 32) * 4 * $s))) # AND mask, unused with alpha
    , $ms.ToArray() # the comma stops PowerShell unrolling the byte array
}
$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$pngs = foreach ($s in $sizes) {
    $bmp = Draw-Icon $s
    if ($s -ge 256) {
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $data = $ms.ToArray()
    } else { $data = Get-Dib $bmp }
    $bmp.Dispose()
    , $data
}
$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter $out
$bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $dim = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([UInt16]1); $bw.Write([UInt16]32)
    $bw.Write([UInt32]$pngs[$i].Length); $bw.Write([UInt32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($png in $pngs) { $bw.Write($png) }
[System.IO.File]::WriteAllBytes("$dir\bemo.ico", $out.ToArray())

# Raw RGBA for egui
$bmp = Draw-Icon 64
$rgba = New-Object byte[] (64 * 64 * 4)
for ($y = 0; $y -lt 64; $y++) { for ($x = 0; $x -lt 64; $x++) {
    $px = $bmp.GetPixel($x, $y); $i = ($y * 64 + $x) * 4
    $rgba[$i] = $px.R; $rgba[$i + 1] = $px.G; $rgba[$i + 2] = $px.B; $rgba[$i + 3] = $px.A
} }
[System.IO.File]::WriteAllBytes("$dir\icon-64.rgba", $rgba)

# Preview for the README / quick look
$big = Draw-Icon 256; $big.Save("$dir\icon-256.png", [System.Drawing.Imaging.ImageFormat]::Png); $big.Dispose()
