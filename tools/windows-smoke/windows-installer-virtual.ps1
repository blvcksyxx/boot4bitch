$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$tempRoot = Join-Path $env:RUNNER_TEMP ("boot4bitch-windows-installer-{0}" -f [guid]::NewGuid())
$sourceRoot = Join-Path $tempRoot 'iso-tree'
$isoPath = Join-Path $tempRoot 'installer.iso'
$diskPath = Join-Path $tempRoot 'virtual-usb.img'
New-Item -ItemType Directory -Path (Join-Path $sourceRoot 'EFI/BOOT') -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $sourceRoot 'sources') -Force | Out-Null
Set-Content -Path (Join-Path $sourceRoot 'EFI/BOOT/BOOTX64.EFI') -Value 'synthetic EFI loader' -Encoding ascii
Set-Content -Path (Join-Path $sourceRoot 'sources/install.wim') -Value 'synthetic installation image' -Encoding ascii

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class Boot4BitchIsoStreams {
    [DllImport("shlwapi.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
    public static extern void SHCreateStreamOnFileEx(string path, uint mode, uint attributes,
        bool create, IStream template, out IStream stream);

    public static void CopyToFile(object sourceObject, string path, long bytes) {
        IStream source = (IStream)sourceObject;
        IStream output;
        SHCreateStreamOnFileEx(path, 0x1001, 0x80, true, null, out output);
        try {
            source.CopyTo(output, bytes, IntPtr.Zero, IntPtr.Zero);
            output.Commit(0);
        } finally {
            Marshal.ReleaseComObject(output);
        }
    }
}
'@

try {
    $filesystem = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
    $filesystem.FileSystemsToCreate = 3 # ISO9660 + Joliet
    $filesystem.VolumeName = 'BOOT4BITCH'
    $filesystem.FreeMediaBlocks = 8192
    $filesystem.Root.AddTree($sourceRoot, $false)
    $result = $filesystem.CreateResultImage()
    try {
        [Boot4BitchIsoStreams]::CopyToFile($result.ImageStream, $isoPath, [long]($result.BlockSize * $result.TotalBlocks))
    } finally {
        if ($result) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($result) }
        if ($filesystem) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($filesystem) }
    }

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
