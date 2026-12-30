param([switch]$PrepareToolchain)

Remove-Item Env:LOL_LOCKFILE -ErrorAction SilentlyContinue
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or ![Environment]::Is64BitProcess -or $env:RUNNER_OS -ne 'Windows' -or
    $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') { throw 'Hosted Windows dispatch required' }
Set-Location "$PSScriptRoot/../../.."
$PSNativeCommandUseErrorActionPreference = $true
$target = 'x86_64-pc-windows-msvc'
$toolchain = "1.100.0-$target"
if ((rustup toolchain list --quiet) -notcontains $toolchain) {
    rustup toolchain install $toolchain --profile minimal --no-self-update
}
$env:RUSTUP_TOOLCHAIN = $toolchain
if ($PrepareToolchain) { return }

$notice = [IO.File]::ReadAllText((Resolve-Path ./NOTICE.txt).Path).Replace("`r`n","`n")
$mit = [regex]::Match($notice, '(?m)^LeagueAkari v1\.5\.1\n(?:(?!---)[^\n]+\n)*\n(?<license>MIT License\n[\s\S]*?^SOFTWARE\.\n)')
if (!$mit.Success -or [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData(
    [Text.Encoding]::UTF8.GetBytes($mit.Groups['license'].Value))) -ne '10fc4e0b3b20c879b62e91ca87dc0a234fc31c323794b4b4729be8c8fd32295b') {
    throw 'LeagueAkari v1.5.1 license missing or changed'
}
$base = Join-Path $PWD 'target/ux-next/ci'
$payload = "$base/payload"
$out = "$base/artifact"
New-Item -ItemType Directory -Path $payload,$out | Out-Null

$key = (Get-Content -Raw tools/installer/release/public-key.hex).TrimEnd("`r","`n")
if ($key -cnotmatch '\A[0-9a-f]{64}\z' -or $key -match '^0+$') { throw 'Invalid GitHub public key' }
$env:LOLHELPER_GH_PUBKEY_HEX = $key
# Preserve workflow identity. Sign only sequences above the last published value.
$run = [bigint]$env:GITHUB_RUN_NUMBER
$attempt = [bigint]$env:GITHUB_RUN_ATTEMPT
if ($run -lt 1 -or $attempt -lt 1 -or $attempt -ge 1000000) { throw 'Invalid run counters' }
$seq = [uint64]($run * 1000000 + $attempt)
if ($seq -le 31000001) { throw "Sequence must exceed v0.2.8 (31000001)" }
$env:LOLHELPER_GH_SEQUENCE = "$seq"
$nsis = "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
if (!(Test-Path $nsis)) {
    choco install nsis --version=3.11 --source=https://community.chocolatey.org/api/v2/ --yes --no-progress
}
if ((& $nsis /VERSION) -notmatch '^v3\.') { throw 'NSIS 3 required' }
$setup = "$out/HexScope-Setup-x64.exe"
function Get-InstallerVersion([string]$PackageVersion) {
    if ($PackageVersion -cnotmatch '\A((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))(?:-(alpha|beta|rc)\.([1-9][0-9]*)(?:\.([1-9][0-9]*))?)?\z') {
        throw 'Invalid installer version'
    }
    $core = $Matches[1]
    $stage = if ($Matches[2]) { @{alpha=0; beta=1; rc=2}[$Matches[2]] } else { 3 }
    $number = [uint16]$Matches[3]
    $patch = [uint16]$Matches[4]
    if ($number -eq 65535 -or $patch -eq 65535) { throw 'Prerelease component overflow' }

    foreach ($part in $core.Split('.')) { [void][uint16]$part }
    # Three bands of 21845 revisions. Stable owns the final WORD value.
    $revision = if ($stage -eq 3) { 65535 } else { 21845 * $stage + [Math]::Min(21844, ([int]$number - 1)) }
    [pscustomobject]@{
        Core=$core; Stage=$stage; Number=$number; Patch=$patch
        Fixed=[version]"$core.$revision"
    }
}

function New-Installer([string]$Destination, [string]$PackageVersion, [uint64]$Sequence, [string]$Source, [switch]$Diagnostic) {
    $parsed = Get-InstallerVersion $PackageVersion
    $fixed = $parsed.Fixed
    $flags = @("/DVERSION_CORE=$($parsed.Core)", "/DVERSION_STAGE=$($parsed.Stage)",
        "/DVERSION_NUMBER=$($parsed.Number)", "/DVERSION_PATCH=$($parsed.Patch)", "/DFIXED_VERSION=$fixed")
    if ($Diagnostic) { $flags += "/DCI_DIAGNOSTIC" }
    & $nsis /V2 @flags /INPUTCHARSET UTF8 "/DOUTPUT_FILE=$Destination" "/DINPUT_DIR=$Source" "/DAPP_VERSION=$PackageVersion" "/DBUILD_SEQ=$Sequence" tools/installer/windows/LolHelper.nsi
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $Destination -PathType Leaf)) {
        throw 'NSIS compilation failed'
    }
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Destination)
    if ($info.ProductVersion -cne $PackageVersion -or $info.FileVersion -cne "$PackageVersion (build $Sequence)" -or
        $info.ProductVersionRaw -ne $fixed -or $info.FileVersionRaw -ne $fixed) { throw 'Incorrect setup version resource' }
}
. "$PSScriptRoot/ocr.ps1"
$oldSeq = [uint64]([bigint]$seq - 1)
$probe = Join-Path $base ("probe-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $probe | Out-Null
try {
    Write-Host 'Installer precheck before Rust build'
    # Non-executable text fixtures. Only silent setup and its uninstaller run.
    foreach ($file in (@('LolHelper.exe','app.exe') + $ocrFiles)) {
        [IO.File]::WriteAllText("$probe/$file","fixture $file")
    }
    New-Installer "$probe/previous setup.exe" '0.2.4' $oldSeq $probe -Diagnostic
    New-Installer "$probe/current setup.exe" '0.2.8' $seq $probe -Diagnostic
    $cases = '0.2.7','0.2.8-alpha.1','0.2.8-beta.1','0.2.8-alpha.65534','0.2.8-beta.2.1','0.2.8-beta.2','0.2.8-rc.1','0.2.8-rc.2','0.2.8-rc.8','0.2.8-rc.8.1','0.2.8-rc.8.2',
        '0.2.8-rc.8.1','0.2.8-rc.8.10','0.2.8-rc.8.2','0.2.8-rc.9','0.2.8-rc.10','0.2.8-rc.2','0.2.8','0.2.8-rc.10','0.2.8-rc.9','0.2.8','0.3.0-rc.1','0.3.0','0.3.1-beta.2','0.3.1-beta.10','0.3.1-beta.4'
    for ($i = 0; $i -lt $cases.Count; $i++) {
        New-Installer "$probe/order$i.exe" $cases[$i] (20000001 + $i) $probe -Diagnostic
    }
    & ./tools/installer/windows/verify-install.ps1 -Precheck -OrderCases $cases -Setup "$probe/previous setup.exe" -InputDir $probe `
        -Version '0.2.4' -Sequence "$oldSeq" -UpgradeSetup "$probe/current setup.exe" -UpgradeVersion '0.2.8' -UpgradeSequence "$seq"
} finally {
    [IO.Directory]::Delete($probe,$true)
}

$vs = & "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe" -latest -version '[17.0,19.0)' -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ([string]::IsNullOrWhiteSpace($vs)) { throw 'Visual Studio 2022 or 2026 with x64 C++ tools required' }
$devShell = Join-Path $vs 'Common7/Tools/Microsoft.VisualStudio.DevShell.dll'
if (!(Test-Path -LiteralPath $devShell -PathType Leaf)) { throw "Missing DevShell module $devShell" }
Import-Module -Name $devShell -ErrorAction Stop
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
if ($env:VSCMD_ARG_HOST_ARCH -ne 'x64' -or $env:VSCMD_ARG_TGT_ARCH -ne 'x64') { throw 'Expected x64 host and target' }
Install-OcrPayload $payload "$base/ort.zip"
Get-Command rc.exe -ErrorAction Stop | Out-Null
foreach ($resource in 'crates/app/build.rs','tools/installer/windows/LolHelper.ico','tools/windows-launcher/github.rc','tools/windows-launcher/launcher.manifest') {
    if (!(Test-Path -LiteralPath $resource -PathType Leaf)) { throw "Missing Windows resource input $resource" }
}
$appPath = (Resolve-Path 'crates/app/Cargo.toml').Path
$meta = cargo metadata --manifest-path $appPath --locked --no-deps --format-version 1 | ConvertFrom-Json
$app = @($meta.packages | Where-Object { $_.name -ceq 'app' -and $_.manifest_path -eq $appPath })
if ($app.Count -ne 1 -or $app[0].edition -ne '2024') { throw 'Expected app with edition 2024' }
$version = $app[0].version
$null = Get-InstallerVersion $version
if (($env:LOLHELPER_GH_VERSION -and $env:LOLHELPER_GH_VERSION -cne $version) -or
    ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -cne "v$version")) { throw 'App version mismatch' }
$env:LOLHELPER_GH_VERSION = $version
$common = @('--locked','--target',$target)
$appTarget = @('--target-dir',"$base/build")
$launcher = @('--target-dir',"$base/launcher",'--manifest-path','tools/windows-launcher/Cargo.toml','--features','github')
cargo test @common @launcher github:: | Tee-Object "$out/tests.txt"
if ($LASTEXITCODE -ne 0) { throw 'GitHub tests failed' }
$results = Get-Content "$out/tests.txt"
if (!($results -match '^test result: ok\. [1-9][0-9]* passed; 0 failed; 0 ignored;')) { throw 'Expected passing GitHub tests' }
foreach ($required in 'rc_contract','app_manifest_hint','launcher_layout','startup_limits','redirects','package','strict_arguments','handoff','consent','signed_transfer') {
    if ($results -cnotcontains "test github::tests::$required ... ok") { throw "Missing passing test $required" }
}
cargo build @common @launcher --release
cargo build @common @appTarget --release -p app --bin app
# Exercise the Windows file lock. Leave live transfers and fixture replays ignored.
$cacheCases = @(
    'retention::refresh_lock_exclusive_and_reusable'
    'retention::recover_index_and_keep_untracked_objects'
    'retention::transport_failure_keeps_accepted_object'
    'tests::rejects_bad_manifest'
    'tests::loopback'
    'tests::rollover_and_retry'
    'tests::gzip_resume_probe_and_corruption'
    'tests::stalled_body_preserves_prefix'
)
$kitLines = cargo test @common @appTarget --release --offline -p meta-data --lib '--' 'kit_cache::' --format pretty --color never
if ($LASTEXITCODE -or
    !($kitLines -match '^test result: ok\. [1-9][0-9]* passed; 0 failed;')) {
    throw "Cache tests failed or missing $kitLines"
}
foreach ($cacheCase in $cacheCases) {
    if ($kitLines -cnotcontains "test kit_cache::$cacheCase ... ok") {
        throw "Missing passing cache test $cacheCase"
    }
}
$kitLines | Tee-Object "$out/tests.txt" -Append
# Keep the test binary outside payload and artifact. Select only this Cargo invocation.
$messages = cargo test @common @appTarget --release -j3 -p overlay-ocr --lib --no-run --message-format=json |
    ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -ceq 'overlay_ocr' -and $_.profile.test -and $_.executable }
if ($LASTEXITCODE -or @($messages).Count -ne 1) { throw 'Expected one OCR test executable' }
$ocrHarness = $messages.executable
function Invoke-WindowTest([string]$hudCase, [switch]$Ignored) {
    $extra = @()
    if ($Ignored) { $extra = @('--ignored') }
    & $ocrHarness --exact $hudCase --format pretty --color never --show-output @extra | Tee-Object -Variable hudLines
    if ($LASTEXITCODE -or $hudLines -cnotcontains "test $hudCase ... ok" -or
        !($hudLines -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;')) {
        throw "Window test failed ($hudCase) $hudLines"
    }
    "PASS $hudCase" | Tee-Object "$out/tests.txt" -Append
}
Invoke-WindowTest 'companion::win::tests::hidden_hud'
Invoke-WindowTest 'companion::draft_edges'
try {
    Invoke-WindowTest 'companion::win::draft_first_show_order'
} finally {
    Invoke-WindowTest 'companion::win::tests::synthetic_header_drag' -Ignored
}
# Reuse release dependencies. A successful cargo exit alone permits zero tests.
function Invoke-TrayTest([string]$Case) {
    $filter = "tray::native::tests::$Case"
    $log = "$base/$Case.txt"
    cargo test @common @appTarget --release -j3 -p app --bin app -- $filter --ignored --exact | Tee-Object $log
    if ($LASTEXITCODE -ne 0) { throw "Failed $filter" }
    $lines = Get-Content $log
    if ($lines -cnotcontains "test $filter ... ok" -or
        !($lines -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;')) { throw "Missing passing test $filter" }
    "PASS $filter" | Tee-Object "$out/tests.txt" -Append
}
Add-Type -Namespace TrayCI -Name Desktop -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr FindWindow(string className, string title);
'@
# Separate main-thread harness. Always require real HWNDs, even without Explorer.
function Invoke-DraftWindow([string]$Mode) {
    $draftArgs = @()
    if ($Mode -eq 'true') { $draftArgs = @('--shell') }
    $expected = "PASS draft_hwnd shell=$Mode"
    $log = "$base/draft-$Mode.txt"
    cargo test @common @appTarget --release -j3 -p draft-ci --features draft-ci --test draft_hwnd -- @draftArgs | Tee-Object $log
    if ($LASTEXITCODE -ne 0 -or (Get-Content $log) -cnotcontains $expected) {
        throw "Missing native window result $expected"
    }
    $expected | Tee-Object "$out/tests.txt" -Append
}
Invoke-DraftWindow 'false'
if ([TrayCI.Desktop]::FindWindow('Shell_TrayWnd',$null) -ne [IntPtr]::Zero) {
    Invoke-DraftWindow 'true'
} else {
    'SKIP draft_hwnd shell=true (Shell_TrayWnd unavailable)' | Tee-Object "$out/tests.txt" -Append
}
if ([TrayCI.Desktop]::FindWindow('Shell_TrayWnd',$null) -eq [IntPtr]::Zero) {
    'SKIP tray::native::tests::shell_roundtrip (Shell_TrayWnd unavailable)' | Tee-Object "$out/tests.txt" -Append
} else {
    Invoke-TrayTest shell_roundtrip
}
Invoke-TrayTest window_recovery
$release = "$base/build/$target/release"
Copy-Item "$base/launcher/$target/release/lolhelper-launcher.exe" "$payload/LolHelper.exe"
Copy-Item "$release/app.exe" $payload

Test-OcrPayload $payload
if ((Get-ChildItem $payload -File | Measure-Object Length -Sum).Sum -gt 536870912) { throw 'Payload exceeds 512 MiB' }
New-Installer $setup $version $seq $payload
$size = (Get-Item $setup).Length
if ($size -lt 1 -or $size -gt 268435456) { throw 'Installer outside launcher size limit' }
$hash = (Get-FileHash $setup).Hash.ToLowerInvariant()
# CI-only metadata fixture. Both wrappers embed the same release binaries.
$oldSetup = "$base/previous-$([guid]::NewGuid().ToString('N')).exe"
$manualSetup = "$base/manual-$([guid]::NewGuid().ToString('N')).exe"
try {
    New-Installer $manualSetup '0.3.0-rc.1' 29000001 $payload
    New-Installer $oldSetup '0.2.4' $oldSeq $payload
    & ./tools/installer/windows/verify-install.ps1 -OcrHarness $ocrHarness -ManualSetup $manualSetup -Setup $oldSetup -InputDir $payload -Version '0.2.4' -Sequence "$oldSeq" `
        -UpgradeSetup $setup -UpgradeInputDir $payload -UpgradeVersion $version -UpgradeSequence "$seq" |
        Tee-Object "$out/verification.txt"
} finally {
    [IO.File]::Delete($oldSetup)
    [IO.File]::Delete($manualSetup)
}
if ((Get-FileHash $setup).Hash -ne $hash) { throw 'Installer changed' }
'PASS installed LolHelper.exe and app.exe match build hashes, AMD64 PE GUI subsystem 2' |
    Tee-Object "$out/verification.txt" -Append
[ordered]@{
    schema=1; product='lolhelper'; target='windows-x86_64'; version=$version
    sequence=$seq; size=$size; sha256=$hash
} | ConvertTo-Json -Compress | Set-Content "$out/manifest.json" -Encoding utf8NoBOM -NoNewline
$manifest = Get-Content -Raw "$out/manifest.json" | ConvertFrom-Json
if ($manifest.version -cne $app[0].version -or $manifest.version -cne $env:LOLHELPER_GH_VERSION -or
    $manifest.sequence -ne $seq) { throw 'Manifest does not match launcher build' }
@(
    "commit=$env:GITHUB_SHA"
    "version=$version"
    "sequence=$seq"
    "run=$env:GITHUB_RUN_ID attempt=$attempt"
    foreach ($file in (@($setup) + @(Get-ChildItem $payload -File | Sort-Object Name | ForEach-Object FullName))) {
        "$((Get-FileHash $file).Hash.ToLowerInvariant())  $(Split-Path $file -Leaf)"
    }
) | Tee-Object "$out/build.txt"
