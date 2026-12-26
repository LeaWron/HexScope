# Before distribution, verify that your Visual Studio license permits redistribution of the bundled x64 CRT.
# https://learn.microsoft.com/visualstudio/releases/2022/redistribution
# https://learn.microsoft.com/visualstudio/releases/2026/redistribution
# https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files
$crtFiles = @('msvcp140.dll','msvcp140_1.dll','msvcp140_2.dll','msvcp140_atomic_wait.dll',
    'msvcp140_codecvt_ids.dll','vcruntime140.dll','vcruntime140_1.dll','vcruntime140_threads.dll','concrt140.dll')
$modelFiles = @('LICENSE','MODEL_LICENSES.md','SOURCES.txt')
$ocrFiles = @('onnxruntime.dll','ORT-LICENSE.txt','ORT-ThirdPartyNotices.txt') + $crtFiles + @($modelFiles | ForEach-Object { "PP-OCRv5-$_" })

function Assert-Digest($Path,$Expected) {
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Expected) { throw "Unexpected SHA256 $Path" }
}
function Expand-Ort($Archive,$Destination) {
    Assert-Digest $Archive d571e63a2329baacb713f441e65ad75284de354db6e1ac435fe4bebbb417986a
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        $entries = @('runtimes/win-x64/native/onnxruntime.dll','LICENSE','ThirdPartyNotices.txt')
        $digests = @('579b636403983254346a5c1d80bd28f1519cd1e284cd204f8d4ff41f8d711559',
            'c250d6278f0b47a6439fb7592b08b58a55eb9f535aa49a1db63211c3f982b674',
            'e00f828e0a33de591a355ae6606d2625f5758da7d2c844db7821c9dd3e3647b6')
        for ($i=0; $i -lt $entries.Count; $i++) {
            $path = Join-Path $Destination $ocrFiles[$i]
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($entries[$i]),$path)
            Assert-Digest $path $digests[$i]
        }
    } finally { $zip.Dispose() }
}
function Copy-ModelsNotices($Destination) {
    $dir = 'crates/overlay-ocr/models'
    Assert-Digest "$dir/ppocr_v5.onnx" 5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5
    Assert-Digest 'crates/overlay-ocr/src/ppocr_v5.txt' 17665d27ed39f0deb82007859992d626d3105d0ee4578c120b7c72138dc04d05
    foreach ($file in $modelFiles) { Copy-Item "$dir/$file" "$Destination/PP-OCRv5-$file" }
}
function Install-OcrPayload($Destination,$Archive) {
    Copy-ModelsNotices $Destination
    $url = 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.22.0/microsoft.ml.onnxruntime.1.22.0.nupkg'
    Invoke-WebRequest -Uri $url -MaximumRedirection 0 -OutFile $Archive
    Expand-Ort $Archive $Destination
    # NuGet 1.22.0 carries a date-stamped Windows version resource.
    if ((Get-Item "$Destination/onnxruntime.dll").VersionInfo.ProductVersion -cne '1.22.20250508.2.f217402') {
        throw 'Unexpected ONNX Runtime build'
    }
    if ([string]::IsNullOrWhiteSpace($env:VCToolsRedistDir)) { throw 'Missing VCToolsRedistDir' }
    $redist = foreach ($crt in 'Microsoft.VC145.CRT','Microsoft.VC143.CRT') {
        $dir = Join-Path $env:VCToolsRedistDir "x64/$crt"
        if (Test-Path -LiteralPath $dir -PathType Container) { $dir }
    }
    if (@($redist).Count -ne 1) { throw 'Expected one x64 VC143 or VC145 CRT directory' }
    foreach ($file in $crtFiles) {
        $path = Join-Path $redist $file
        $sig = Get-AuthenticodeSignature -LiteralPath $path
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)' -or
            (Get-Item $path).VersionInfo.FileMajorPart -ne 14) { throw "Invalid Microsoft CRT $file" }
        Copy-Item $path $Destination
        Assert-Digest "$Destination/$file" (Get-FileHash -LiteralPath $path).Hash
    }
}
function Test-OcrPayload($Destination) {
    $expected = @('LolHelper.exe','app.exe') + $ocrFiles
    $actual = @(Get-ChildItem -LiteralPath $Destination -Force -Name)
    if (Compare-Object $expected $actual) { throw 'Unexpected OCR payload inventory' }
    foreach ($file in (@('LolHelper.exe','app.exe','onnxruntime.dll') + $crtFiles)) {
        $path = Join-Path $Destination $file
        if (!(dumpbin /headers $path | Select-String '8664 machine')) { throw "Expected AMD64 $file" }
        $imports = dumpbin /dependents $path
        if ($LASTEXITCODE) { throw "Invalid imports $file" }
        $dependencies = @($imports | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^[^\s]+\.dll$' })
        if (!$dependencies.Count) { throw "Empty imports $file" }
        foreach ($line in $dependencies) {
            if ($line -in $crtFiles) { continue }
            if ($line -notmatch '^(api|ext)-ms-' -and
                !(Test-Path -LiteralPath (Join-Path ([Environment]::SystemDirectory) $line) -PathType Leaf)) {
                throw "Unresolved import of $file $line"
            }
            if ($line -match '^(msvcp|vcruntime|concrt|vcomp|msvcr)[0-9].*\.dll$') {
                throw "Missing dependency of $file $line"
            }
        }
    }
}
