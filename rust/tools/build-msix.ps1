param(
    [string]$Version = "1.0.1.0",
    [string]$Publisher = "CN=AliothADHDLabs",
    [string]$IdentityName = "AliothADHDLabs.AliothDockbar",
    [switch]$SkipCargoBuild,
    [switch]$SelfSign,
    [string]$CertThumbprint = ""
)

$ErrorActionPreference = "Stop"

$rustDir = Split-Path -Parent $PSScriptRoot
$repoDir = Split-Path -Parent $rustDir
$releaseDir = Join-Path $rustDir "target\release"
$msixOutDir = Join-Path $rustDir "target\msix"
$stageDir = Join-Path $msixOutDir "stage"
$manifestTpl = Join-Path $rustDir "msix\AppxManifest.xml"
$outMsix = Join-Path $msixOutDir ("AliothDockbar_{0}_x64.msix" -f $Version)

if (-not $SkipCargoBuild) {
    $env:PATH = "C:\Users\aliot\.cargo\bin;" + $env:PATH
    Push-Location $rustDir
    try {
        cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release --workspace falló ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

$makeappx = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Filter "makeappx.exe" -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -like "*\x64\*" } |
    Sort-Object FullName |
    Select-Object -Last 1 -ExpandProperty FullName
if (-not $makeappx) {
    throw "No se encontró makeappx.exe (Windows 10/11 SDK x64 requerido)."
}

if (Test-Path $stageDir) { Remove-Item -LiteralPath $stageDir -Recurse -Force }
$null = New-Item -ItemType Directory -Path $stageDir -Force
$storeAssetsDir = Join-Path $stageDir "StoreAssets"
$null = New-Item -ItemType Directory -Path $storeAssetsDir -Force

# Copiar binarios release y recursos runtime
foreach ($bin in @("alioth-dock.exe", "alioth-todo.exe", "alioth-todo-mcp.exe")) {
    $src = Join-Path $releaseDir $bin
    if (-not (Test-Path $src)) {
        throw "Falta binario release: $src"
    }
    Copy-Item -LiteralPath $src -Destination (Join-Path $stageDir $bin) -Force
}

$settingsSrc = Join-Path $repoDir "settings.html"
if (-not (Test-Path $settingsSrc)) { throw "Falta settings.html en $repoDir" }
Copy-Item -LiteralPath $settingsSrc -Destination (Join-Path $stageDir "settings.html") -Force

$assetsSrc = Join-Path $repoDir "assets"
$assetsDst = Join-Path $stageDir "assets"
if (Test-Path $assetsSrc) {
    Copy-Item -LiteralPath $assetsSrc -Destination $assetsDst -Recurse -Force
    Get-ChildItem -LiteralPath $assetsDst -Filter "*.tmp" -Recurse -ErrorAction SilentlyContinue | Remove-Item -Force
}

# Generar iconos requeridos por Store/MSIX desde assets\logo.png
Add-Type -AssemblyName System.Drawing
$logoSrc = Join-Path $repoDir "assets\logo.png"
if (-not (Test-Path $logoSrc)) { throw "Falta assets\logo.png en $repoDir" }

function New-StorePng([string]$srcFile, [string]$dstFile, [int]$w, [int]$h) {
    $srcBmp = [System.Drawing.Bitmap]::FromFile($srcFile)
    try {
        $dstBmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $g = [System.Drawing.Graphics]::FromImage($dstBmp)
            try {
                $g.Clear([System.Drawing.Color]::Transparent)
                $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $s = [Math]::Min($w, $h)
                $pad = [int][Math]::Round($s * 0.08)
                $drawS = [Math]::Max(1, $s - 2 * $pad)
                $ox = [int](($w - $drawS) / 2)
                $oy = [int](($h - $drawS) / 2)
                $g.DrawImage($srcBmp, $ox, $oy, $drawS, $drawS)
            } finally {
                $g.Dispose()
            }
            $dstBmp.Save($dstFile, [System.Drawing.Imaging.ImageFormat]::Png)
        } finally {
            $dstBmp.Dispose()
        }
    } finally {
        $srcBmp.Dispose()
    }
}

New-StorePng $logoSrc (Join-Path $storeAssetsDir "StoreLogo.png") 50 50
New-StorePng $logoSrc (Join-Path $storeAssetsDir "Square44x44Logo.png") 44 44
New-StorePng $logoSrc (Join-Path $storeAssetsDir "Square150x150Logo.png") 150 150
New-StorePng $logoSrc (Join-Path $storeAssetsDir "Wide310x150Logo.png") 310 150
New-StorePng $logoSrc (Join-Path $storeAssetsDir "SplashScreen.png") 620 300

# Instanciar AppxManifest.xml
$manifest = Get-Content -LiteralPath $manifestTpl -Raw -Encoding UTF8
$manifest = $manifest.Replace("__IDENTITY_NAME__", $IdentityName)
$manifest = $manifest.Replace("__PUBLISHER__", $Publisher)
$manifest = $manifest.Replace("__VERSION__", $Version)
[System.IO.File]::WriteAllText((Join-Path $stageDir "AppxManifest.xml"), $manifest, (New-Object System.Text.UTF8Encoding($false)))

if (Test-Path $outMsix) { Remove-Item -LiteralPath $outMsix -Force }
& $makeappx pack /o /d $stageDir /p $outMsix
if ($LASTEXITCODE -ne 0) {
    throw "makeappx.exe falló ($LASTEXITCODE)"
}

if ($SelfSign) {
    $signtool = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Filter "signtool.exe" -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -like "*\x64\*" } |
        Sort-Object FullName |
        Select-Object -Last 1 -ExpandProperty FullName
    if (-not $signtool) { throw "No se encontró signtool.exe" }
    $thumb = $CertThumbprint
    if ([string]::IsNullOrWhiteSpace($thumb)) {
        $cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher -KeyUsage DigitalSignature -FriendlyName "Alioth Dockbar Local Test" -CertStoreLocation "Cert:\CurrentUser\My" -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
        $thumb = $cert.Thumbprint
    }
    & $signtool sign /fd SHA256 /sha1 $thumb $outMsix
    if ($LASTEXITCODE -ne 0) { throw "signtool.exe falló ($LASTEXITCODE)" }
}

$sizeKb = [Math]::Round(((Get-Item -LiteralPath $outMsix).Length / 1024.0), 1)
Write-Host "[MSIX OK] Paquete creado: $outMsix ($sizeKb KB)"
