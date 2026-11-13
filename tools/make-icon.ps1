# Gera assets/app.ico (16/24/32/48/64/256 px, PNG dentro do ICO)
Add-Type -AssemblyName System.Drawing
$out = Join-Path $PSScriptRoot "..\assets\app.ico"
$sizes = 16, 24, 32, 48, 64, 256

function New-RoundPath([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $r * 2
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    return $p
}

# Estilo "Monitor de Atividade": moldura prateada, tela preta, graficos verde e vermelho
function New-Frame([int]$s) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)

    # moldura (gradiente prata)
    $outer = New-RoundPath 0 0 ($s - 1) ($s - 1) ($s * 0.22)
    $rect = New-Object System.Drawing.RectangleF 0, 0, $s, $s
    $lg = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect, ([System.Drawing.Color]::FromArgb(255, 226, 228, 232)), ([System.Drawing.Color]::FromArgb(255, 128, 132, 140)), 90
    $g.FillPath($lg, $outer)

    # tela preta
    $m = $s * 0.075
    $inner = New-RoundPath $m $m ($s - 1 - 2 * $m) ($s - 1 - 2 * $m) ($s * 0.15)
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 14, 16, 18))), $inner)

    $g.SetClip($inner)
    # grade discreta (so em tamanhos maiores)
    if ($s -ge 48) {
        $gp = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(45, 255, 255, 255)), ([single][Math]::Max(1, $s / 128))
        for ($i = 1; $i -lt 4; $i++) {
            $y = $m + ($s - 2 * $m) * $i / 4
            $x = $m + ($s - 2 * $m) * $i / 4
            $g.DrawLine($gp, $m, $y, $s - $m, $y)
            $g.DrawLine($gp, $x, $m, $x, $s - $m)
        }
    }

    function Draw-Line($pts, $color, [single]$width) {
        $arr = foreach ($p in $pts) { New-Object System.Drawing.PointF ([single]($p[0] * $s)), ([single]($p[1] * $s)) }
        if ($s -ge 32) {  # brilho
            $glow = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(70, $color.R, $color.G, $color.B)), ([single]($width * 2.6))
            $glow.LineJoin = 'Round'; $glow.StartCap = 'Round'; $glow.EndCap = 'Round'
            $g.DrawCurve($glow, [System.Drawing.PointF[]]$arr, 0.25)
        }
        $pen = New-Object System.Drawing.Pen $color, $width
        $pen.LineJoin = 'Round'; $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
        $g.DrawCurve($pen, [System.Drawing.PointF[]]$arr, 0.25)
    }

    $lw = [single][Math]::Max(1.4, $s * 0.045)
    # vermelho (atras)
    Draw-Line @(@(0.12,0.66), @(0.28,0.58), @(0.40,0.68), @(0.56,0.50), @(0.70,0.62), @(0.88,0.46)) ([System.Drawing.Color]::FromArgb(255, 255, 82, 82)) $lw
    # verde (na frente)
    Draw-Line @(@(0.12,0.46), @(0.26,0.52), @(0.38,0.32), @(0.52,0.62), @(0.66,0.28), @(0.78,0.44), @(0.88,0.36)) ([System.Drawing.Color]::FromArgb(255, 80, 230, 120)) $lw
    $g.ResetClip()
    $g.Dispose()
    return $bmp
}

$pngs = foreach ($s in $sizes) {
    $b = New-Frame $s
    $ms = New-Object System.IO.MemoryStream
    $b.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    , $ms.ToArray()
}

$fs = [System.IO.File]::Create($out)
$w = New-Object System.IO.BinaryWriter $fs
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]
    $dim = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($p in $pngs) { $w.Write($p) }
$w.Close(); $fs.Close()
"ok: $out"
