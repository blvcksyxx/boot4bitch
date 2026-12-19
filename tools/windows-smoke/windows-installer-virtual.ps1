$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$tempRoot = Join-Path $env:RUNNER_TEMP ("boot4bitch-windows-installer-{0}" -f [guid]::NewGuid())
$isoPath = Join-Path $env:RUNNER_TEMP 'windows-installer-smoke/windows-installer-smoke.iso'
$diskPath = Join-Path $tempRoot 'virtual-usb.img'
if (-not (Test-Path -LiteralPath $isoPath -PathType Leaf)) { throw "Missing generated ISO fixture: $isoPath" }
New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null

try {
    Push-Location $repoRoot
    try {
        cargo run --quiet -p boot4bitch --no-default-features --example windows_installer_virtual -- $isoPath $diskPath
        if ($LASTEXITCODE -ne 0) { throw "Windows-host installer strategy smoke test failed ($LASTEXITCODE)." }
    } finally {
        Pop-Location
    }

    $captureRoot = Join-Path $tempRoot 'wim-capture'
    $splitRoot = Join-Path $tempRoot 'wim-parts'
    New-Item -ItemType Directory -Path $captureRoot, $splitRoot -Force | Out-Null
    $randomPayload = New-Object byte[] (8 * 1024 * 1024)
    $random = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try { $random.GetBytes($randomPayload) } finally { $random.Dispose() }
    [System.IO.File]::WriteAllBytes((Join-Path $captureRoot 'payload.bin'), $randomPayload)
    $testWim = Join-Path $tempRoot 'split-test.wim'
    & dism.exe /English /Capture-Image "/ImageFile:$testWim" "/CaptureDir:$captureRoot" /Name:Smoke /Compress:none /CheckIntegrity
    if ($LASTEXITCODE -ne 0) { throw "DISM could not create the split-test image ($LASTEXITCODE)." }
    $swmPath = Join-Path $splitRoot 'install.swm'
    & dism.exe /English /Split-Image "/ImageFile:$testWim" "/SWMFile:$swmPath" /FileSize:1 /CheckIntegrity
    if ($LASTEXITCODE -ne 0) { throw "DISM could not split the test WIM ($LASTEXITCODE)." }
    if (@(Get-ChildItem -LiteralPath $splitRoot -Filter 'install*.swm' -File).Count -lt 2) {
        throw 'DISM did not produce multiple split-WIM parts.'
    }
    Write-Output 'Windows Mount-DiskImage extraction and FAT32 virtual-disk creation passed.'
    Write-Output 'DISM split a valid test WIM into multiple SWM parts.'
} finally {
    Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
}
