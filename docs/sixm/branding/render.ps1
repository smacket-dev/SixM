# SixM: renders SixM's pictures from their sources with headless Edge (or Chrome):
#   docs/sixm/branding/banner.png  (1920x600)  from banner-source.html
#   docs/sixm/branding/social.png  (1152x576)  from social-source.html, for GitHub's social preview
#   launcher/assets/sixm.png       (512x512)   from logo.svg, the launcher's logo and window icon
#   launcher/assets/sixm.ico       (16-256)    from logo.svg, the exe's icon
#   launcher/assets/sixm-header.png (780x248) from the shared banner header
# Run from anywhere: powershell -File docs/sixm/branding/render.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$here = $PSScriptRoot
$assets = Join-Path $here '..\..\..\launcher\assets' | Resolve-Path
$browser = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $browser) { throw 'Needs Microsoft Edge or Google Chrome.' }
$tmp = Join-Path ([IO.Path]::GetTempPath()) "sixm-render-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null

function Invoke-Shot($url, $w, $h, $scale, $out) {
    $ErrorActionPreference = 'Continue'   # the browser logs harmless errors on stderr
    & $browser --headless=new --disable-gpu --hide-scrollbars "--user-data-dir=$tmp\profile" `
        --default-background-color=00000000 "--force-device-scale-factor=$scale" "--window-size=$w,$h" `
        "--screenshot=$out" $url 2>$null | Out-Null
    if (-not (Test-Path $out)) { throw "No picture from $url" }
}

Invoke-Shot ([Uri](Join-Path $here 'banner-source.html')).AbsoluteUri 1280 400 1.5 (Join-Path $here 'banner.png')
Invoke-Shot ([Uri](Join-Path $here 'social-source.html')).AbsoluteUri 1280 640 0.9 (Join-Path $here 'social.png')

Invoke-Shot ([Uri](Join-Path $here 'social-source.html')).AbsoluteUri 1200 630 1 (Join-Path $here '..\..\..\site\assets\social.png')
Invoke-Shot ([Uri](Join-Path $here 'nav-source.html')).AbsoluteUri 1280 160 1 (Join-Path $assets 'sixm-nav.png')

# Render the same two SVGs and spacing as the banners on a transparent canvas.
Invoke-Shot ([Uri](Join-Path $here 'header-source.html')).AbsoluteUri 390 124 2 (Join-Path $assets 'sixm-header.png')

# The logo at 512, on a transparent page.
$svg = ([Uri](Join-Path $here 'logo.svg')).AbsoluteUri
Set-Content -Encoding utf8 "$tmp\logo.html" "<html><body style='margin:0;background:transparent'><img src='$svg' width='512' height='512' style='display:block;box-sizing:border-box;padding:48px;background:linear-gradient(155deg,#652d43,#11131e 68%);border-bottom:14px solid #ff713b;border-radius:112px'></body></html>"
$png = Join-Path $assets 'sixm.png'
Invoke-Shot ([Uri]"$tmp\logo.html").AbsoluteUri 512 512 1 $png

# The .ico: PNG entries at each size, scaled down from the 512 with high-quality resampling.
$src = [Drawing.Image]::FromFile($png)
$entries = foreach ($s in 256, 128, 64, 48, 32, 24, 16) {
    $bmp = New-Object Drawing.Bitmap $s, $s
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'; $g.SmoothingMode = 'HighQuality'
    $g.DrawImage($src, 0, 0, $s, $s)
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    , @($s, $ms.ToArray())
}
$src.Dispose()
$ico = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter $ico
$w.Write([UInt16]0); $w.Write([UInt16]1); $w.Write([UInt16]$entries.Count)
$offset = 6 + 16 * $entries.Count
foreach ($e in $entries) {
    $s = $e[0]; $data = $e[1]
    $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256)); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([UInt16]1); $w.Write([UInt16]32); $w.Write([UInt32]$data.Length); $w.Write([UInt32]$offset)
    $offset += $data.Length
}
foreach ($e in $entries) { $w.Write([byte[]]$e[1]) }
[IO.File]::WriteAllBytes((Join-Path $assets 'sixm.ico'), $ico.ToArray())
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
'Rendered banner.png, social.png, launcher/assets/sixm.png, sixm-header.png and sixm.ico.'
