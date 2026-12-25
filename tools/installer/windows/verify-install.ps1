[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$InputDir,
    [string]$Version = '0.2.0',
    [string]$UpgradeSetup = $Setup,
    [string]$UpgradeInputDir = $InputDir,
    [string]$UpgradeVersion = $Version,
    [string]$Sequence,
    [string]$UpgradeSequence
)
$ErrorActionPreference = 'Stop'
Remove-Item Env:LOL_LOCKFILE -ErrorAction SilentlyContinue
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or ![Environment]::Is64BitProcess -or
    !([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Requires elevated x64 pwsh on a disposable GitHub-hosted Windows runner'
}
$key = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\LolHelper.Archive.x64'
$root = Join-Path $env:ProgramFiles ("LolHelper-CI-" + [guid]::NewGuid().ToString('N'))
$name = '峡谷档案（LolHelper）'
$links = 'CommonDesktopDirectory','CommonPrograms' | ForEach-Object {
    Join-Path ([Environment]::GetFolderPath($_)) "$name.lnk"
}
$launcher = Join-Path $root 'LolHelper.exe'
$notice = Join-Path $root 'NOTICE.txt'
$noticeHash = (Get-FileHash "$PSScriptRoot/../../../NOTICE.txt").Hash
$app = Join-Path $root 'app.exe'
$uninstaller = Join-Path $root 'Uninstall.exe'
$sentinel = Join-Path $root 'unrelated.txt'
$shell = New-Object -ComObject Shell.Application
function Assert-Condition($Condition, $Reason) {
    if (!$Condition) { throw $Reason }
}
function Invoke-Setup($Path, [string]$Arguments, [int]$ExpectedExit = 0) {
    # NSIS consumes the entire unquoted tail after /D= or _?=, including spaces.
    $proc = Start-Process -FilePath (Resolve-Path -LiteralPath $Path).Path -ArgumentList $Arguments -PassThru
    try {
        if (!$proc.WaitForExit(180000)) {
            $proc.Kill()
            throw "Timeout running $Path"
        }
        Assert-Condition ($proc.ExitCode -eq $ExpectedExit) "Unexpected exit $($proc.ExitCode) from $Path"
    } finally { $proc.Dispose() }
}
function Test-Installation($Source, $Expected, $ExpectedSeq) {
    $entry = Get-ItemProperty $key
    Assert-Condition ($entry.BuildSeq -cmatch '^[0-9]+$' -and (!$ExpectedSeq -or $entry.BuildSeq -ceq $ExpectedSeq)) 'Unexpected sequence'
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Existing data changed'
    Assert-Condition ($entry.InstallLocation -eq $root -and $entry.DisplayName -eq $name -and
        $entry.DisplayVersion -eq $Expected -and $entry.UninstallString -eq ('"' + $uninstaller + '"') -and
        $entry.Publisher -eq 'LolHelper Project' -and (Test-Path $uninstaller)) 'Invalid uninstall registration'
    foreach ($link in $links) {
        Assert-Condition (Test-Path -LiteralPath $link -PathType Leaf) "Missing link $link"
        # Read the Unicode shortcut through the Shell namespace without launching it.
        $folder = $shell.NameSpace([IO.Path]::GetDirectoryName($link))
        $item = $folder.ParseName([IO.Path]::GetFileName($link))
        $destination = $item.GetLink.Path
        Assert-Condition ($item.IsLink -and $destination -eq $launcher) "Invalid link $link -> $destination (expected $launcher)"
    }
    Assert-Condition ($entry.NoticeOwned -eq '1' -and (Get-FileHash $notice).Hash -eq $noticeHash) 'NOTICE mismatch'
    foreach ($exe in $launcher,$app) {
        $original = Join-Path $Source (Split-Path $exe -Leaf)
        Assert-Condition ((Get-FileHash $exe).Hash -eq (Get-FileHash $original).Hash) "Payload mismatch $exe"
        $stream = [IO.BinaryReader]::new([IO.File]::OpenRead($exe))
        try {
            Assert-Condition ($stream.ReadUInt16() -eq 0x5a4d) 'Missing MZ'
            $stream.BaseStream.Position = 60
            $pe = $stream.ReadUInt32()
            $stream.BaseStream.Position = $pe
            Assert-Condition ($stream.ReadUInt32() -eq 0x4550 -and $stream.ReadUInt16() -eq 0x8664) 'Expected AMD64 PE'
            $stream.BaseStream.Position = $pe + 24 + 68
            Assert-Condition ($stream.ReadUInt16() -eq 2) "Expected GUI subsystem $exe"
        } finally { $stream.Dispose() }
    }
    Assert-Condition (!(Test-Path "$root\.lh-stage")) 'Staging residue'
}
foreach ($item in (@($key,$root) + $links)) {
    Assert-Condition (!(Test-Path $item)) "Existing installation or conflict $item"
}
$arguments = "/S /D=$root"
Invoke-Setup $Setup "/S /D=$root\nested" 1
Assert-Condition (!(Test-Path $root)) 'Unsafe path accepted'
Invoke-Setup $Setup $arguments
[IO.File]::WriteAllText($sentinel,'keep')
Test-Installation $InputDir $Version $Sequence
$Sequence = (Get-ItemProperty $key).BuildSeq
# Prove that a same-build repair actually replaces a damaged file.
[IO.File]::WriteAllText($notice,'damaged')
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $Setup $arguments
Test-Installation $InputDir $Version $Sequence
$before = (Get-FileHash $uninstaller).Hash
# The launcher has already been moved when backup of app.exe fails.
$lock = [IO.File]::Open($app,'Open','Read','None')
try { Invoke-Setup $UpgradeSetup $arguments 1 } finally { $lock.Dispose() }
Test-Installation $InputDir $Version $Sequence
Assert-Condition ((Get-FileHash $uninstaller).Hash -eq $before) 'Rollback changed uninstaller'
$lock = [IO.File]::Open($notice,'Open','Read','None')
try { Invoke-Setup $UpgradeSetup $arguments 1 } finally { $lock.Dispose() }
Test-Installation $InputDir $Version $Sequence
Invoke-Setup $UpgradeSetup $arguments
Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
$UpgradeSequence = (Get-ItemProperty $key).BuildSeq
if ([version]$Version -lt [version]$UpgradeVersion -or [uint64]$Sequence -lt [uint64]$UpgradeSequence) {
    $stamp = [IO.Directory]::GetLastWriteTimeUtc($root)
    $before = (Get-FileHash $uninstaller).Hash
    Invoke-Setup $Setup $arguments 3
    Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($root) -eq $stamp -and
        (Get-FileHash $uninstaller).Hash -eq $before) 'Downgrade touched installation'
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    Write-Output 'PASS downgrade refused'
}
# Run a copy synchronously so the installed uninstaller can be removed.
$copy = Join-Path $env:TEMP ("uninstall-" + [guid]::NewGuid().ToString('N') + '.exe')
Copy-Item -LiteralPath $uninstaller -Destination $copy
try { Invoke-Setup $copy "/S _?=$root" } finally { [IO.File]::Delete($copy) }
foreach ($item in (@($key,$notice,$launcher,$app,$uninstaller,"$root\LolHelper.ico","$root\.lh-stage") + $links)) {
    Assert-Condition (!(Test-Path $item)) "Uninstall residue $item"
}
Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Uninstall changed sentinel'
[IO.File]::Delete($sentinel)
[IO.Directory]::Delete($root,$false)
Write-Output 'PASS install, same-build repair, locked upgrade rollback, upgrade and uninstall'
