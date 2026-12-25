[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$InputDir,
    [string]$Version = '0.2.1',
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
$defaultRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'LolHelper'
$firstSibling = "$defaultRoot-2"
function Assert-Absent($Path) {
    # Include hidden entries and dangling junctions.
    $parent = Split-Path $Path -Parent
    $leaf = Split-Path $Path -Leaf
    Assert-Condition (!([IO.Directory]::GetFileSystemEntries($parent,$leaf).Length)) "Conflict $Path"
}
Assert-Absent $defaultRoot
Assert-Absent $firstSibling
Assert-Absent $root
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
function Invoke-CheckedUninstall {
    # Run a copy synchronously so the installed uninstaller can be removed.
    $copy = Join-Path $env:TEMP ("uninstall-" + [guid]::NewGuid().ToString('N') + '.exe')
    [IO.File]::Copy($uninstaller,$copy,$false)
    try { Invoke-Setup $copy "/S _?=$root" } finally { [IO.File]::Delete($copy) }
    foreach ($item in (@($key,$notice,$launcher,$app,$uninstaller,"$root\LolHelper.ico","$root\.lh-stage") + $links)) {
        Assert-Condition (!(Test-Path $item)) "Uninstall residue $item"
    }
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Uninstall changed sentinel'
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($root,$false)
}
Invoke-CheckedUninstall
Write-Output 'PASS install, same-build repair, locked upgrade rollback, upgrade and uninstall'

# Only inspect visible controls of the launched installer. WM_GETTEXT works
# across processes for the directory edit. Post BM_CLICK so modal errors cannot block polling.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class InstallerUI {
    delegate bool Visit(IntPtr h, IntPtr data);
    [DllImport("user32")] static extern bool EnumWindows(Visit fn, IntPtr data);
    [DllImport("user32")] static extern bool EnumChildWindows(IntPtr parent, Visit fn, IntPtr data);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32")] public static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32")] public static extern int GetDlgCtrlID(IntPtr h);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeout(
        IntPtr h, uint msg, IntPtr size, [Out] StringBuilder s, uint flags, uint ms, out IntPtr result);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    static bool Mine(IntPtr h, uint id) {
        uint owner;
        return GetWindowThreadProcessId(h,out owner)!=0 && owner==id && IsWindowVisible(h);
    }
    public static string Class(IntPtr h) {
        var s=new StringBuilder(128);
        GetClassName(h,s,s.Capacity);
        return s.ToString();
    }
    public static IntPtr[] Windows(uint id, IntPtr parent) {
        var list=new List<IntPtr>();
        Visit add=(h,d)=>{
            if(Mine(h,id) && (parent!=IntPtr.Zero || Class(h)=="#32770")) list.Add(h);
            return true;
        };
        if(parent==IntPtr.Zero) EnumWindows(add,IntPtr.Zero);
        else EnumChildWindows(parent,add,IntPtr.Zero);
        return list.ToArray();
    }
    public static string Read(uint id, IntPtr h) {
        var s=new StringBuilder(1024);
        IntPtr result;
        if(Mine(h,id) && SendMessageTimeout(h,13,(IntPtr)s.Capacity,s,2,500,out result)!=IntPtr.Zero)
            return s.ToString();
        return "";
    }
    [DllImport("user32", CharSet=CharSet.Unicode)]
    static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, string text,
        uint flags, uint ms, out IntPtr result);
    public static void SetDirectory(uint id, IntPtr h, string path) {
        IntPtr result;
        if(!Mine(h,id) || Class(h)!="Edit" || GetDlgCtrlID(h)!=1019 || !IsWindowEnabled(h)
            || SendMessageTimeout(h,12,IntPtr.Zero,path,2,1000,out result)==IntPtr.Zero
            || result==IntPtr.Zero || Read(id,h)!=path)
            throw new Exception("Directory edit failed: "+path);
    }
    public static void Click(uint id, IntPtr h) {
        if(!Mine(h,id) || Class(h)!="Button" || GetDlgCtrlID(h)!=1 || !IsWindowEnabled(h)
            || !PostMessage(h,0xF5,IntPtr.Zero,IntPtr.Zero)) throw new Exception("Cannot click wizard button");
    }
}
'@

function Invoke-Wizard($ExpectedRoot, [switch]$Custom) {
    $proc = Start-Process -FilePath (Resolve-Path -LiteralPath $UpgradeSetup).Path -PassThru
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $edited = $false
    $stage = 'welcome'
    $wizard = [IntPtr]::Zero
    $actual = ''
    $details = ''
    try {
        while (!$proc.WaitForExit(100)) {
            if ($timer.Elapsed.TotalSeconds -ge 180) { throw 'Wizard timeout' }
            $dialogs = [InstallerUI]::Windows($proc.Id,[IntPtr]::Zero)
            foreach ($dialog in $dialogs) {
                $button = [IntPtr]::Zero
                $edit = ''
                $labels = @([InstallerUI]::Read($proc.Id,$dialog))
                foreach ($control in [InstallerUI]::Windows($proc.Id,$dialog)) {
                    $kind = [InstallerUI]::Class($control)
                    if ($kind -notin 'Static','Button','Edit') { continue }
                    $value = [InstallerUI]::Read($proc.Id,$control)
                    if ($value) { $labels += $value }
                    if ($kind -eq 'Edit' -and [InstallerUI]::GetDlgCtrlID($control) -eq 1019) {
                        $editHandle = $control
                        $edit = $value
                    }
                    if ($kind -eq 'Button' -and [InstallerUI]::GetDlgCtrlID($control) -eq 1) {
                        $button = $control
                        $caption = $value.Replace('&','')
                    }
                }
                if ($dialogs.Length -gt 1 -and ![InstallerUI]::IsWindowEnabled($dialog)) { continue }
                $details = $labels -join ' | '
                if (($wizard -ne [IntPtr]::Zero -and $dialog -ne $wizard) -or
                    ($dialogs.Length -gt 1 -and [InstallerUI]::IsWindowEnabled($dialog))) {
                    throw 'Unexpected installer dialog'
                }
                if (!$button.ToInt64() -or ![InstallerUI]::IsWindowEnabled($dialog) -or
                    ![InstallerUI]::IsWindowEnabled($button)) { continue }
                if ($stage -eq 'welcome' -and $caption -match '下一步' -and $details -match '欢迎') {
                    $wizard = $dialog
                    Write-Output 'GUI welcome -> Next'
                    $stage = 'directory'
                } elseif ($stage -eq 'directory' -and $caption -match '^安装' -and $edit) {
                    if ($Custom -and $edit -cne $ExpectedRoot -and !$edited) {
                        Write-Output "GUI changing directory from=$edit to=$ExpectedRoot"
                        [InstallerUI]::SetDirectory($proc.Id,$editHandle,$ExpectedRoot)
                        $edited = $true
                        continue
                    }
                    if ($Custom) { Assert-Condition $edited 'Directory was never edited' }
                    $actual = $edit
                    Write-Output "GUI directory=$actual"
                    Assert-Condition ($actual -ceq $ExpectedRoot) "Unexpected target $actual (expected $ExpectedRoot)"
                    Assert-Absent $ExpectedRoot
                    $stage = 'install'
                    Write-Output 'GUI clicking Install'
                } elseif ($stage -eq 'install' -and $caption -match '^完成') {
                    Assert-Condition (!($labels | Where-Object { $_ -match '^(运行|启动)' })) 'Unexpected launch option'
                    Assert-Condition (Test-Path -LiteralPath "$actual\LolHelper.exe" -PathType Leaf) 'Missing installed launcher'
                    Write-Output 'GUI finish -> Finish'
                    $stage = 'exit'
                } else {
                    if (!$wizard.ToInt64() -and $caption -match '确定|OK') { throw 'Installer startup error' }
                    continue
                }
                [InstallerUI]::Click($proc.Id,$button)
            }
        }
        Assert-Condition ($stage -eq 'exit' -and $proc.ExitCode -eq 0) "Unexpected exit $($proc.ExitCode)"
        Write-Output "GUI exit=0 target=$actual"
        $script:root = $actual
    } catch {
        throw "GUI stage=$stage pid=$($proc.Id) target=$actual controls=[$details] error=$_"
    } finally {
        if (!$proc.HasExited) { $proc.Kill() }
        $proc.Dispose()
    }
}

function Assert-Clean {
    foreach ($item in (@($key) + $links)) {
        Assert-Condition (!(Test-Path -LiteralPath $item)) "Unexpected registration or shortcut $item"
    }
}
function Assert-PlainDirectory($Path) {
    Assert-Condition (([int][IO.File]::GetAttributes($Path) -band 0x410) -eq 16) "Unsafe directory $Path"
}
function Assert-EmptyUnchanged($Path, $Stamp) {
    Assert-PlainDirectory $Path
    Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($Path) -eq $Stamp -and
        [IO.Directory]::GetFileSystemEntries($Path).Length -eq 0) "Empty fixture changed $Path"
}
foreach ($empty in $false,$true) {
    Assert-Clean
    Assert-Absent $defaultRoot
    Assert-Absent $firstSibling
    $expectedRoot = $defaultRoot
    if ($empty) {
        New-Item -ItemType Directory -Path $defaultRoot | Out-Null
        $stamp = [IO.Directory]::GetLastWriteTimeUtc($defaultRoot)
        $expectedRoot = $firstSibling
    }
    Write-Output "GUI start version=$UpgradeVersion existingEmpty=$empty"
    Invoke-Wizard $expectedRoot
    Assert-PlainDirectory $root
    $launcher = Join-Path $root 'LolHelper.exe'
    $notice = Join-Path $root 'NOTICE.txt'
    $app = Join-Path $root 'app.exe'
    $uninstaller = Join-Path $root 'Uninstall.exe'
    $sentinel = Join-Path $root 'unrelated.txt'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    if ($empty) { Assert-EmptyUnchanged $defaultRoot $stamp }
    Invoke-CheckedUninstall
    Assert-Absent $firstSibling
    if ($empty) {
        Assert-EmptyUnchanged $defaultRoot $stamp
        [IO.Directory]::Delete($defaultRoot,$false)
    }
    Assert-Absent $defaultRoot
    Write-Output "PASS GUI install and uninstall existingEmpty=$empty target=$root"
}

# Leave failed fixtures for runner disposal. Never recursively remove a test path.
foreach ($case in 'ordinary','hidden','junction','empty') {
    Assert-Clean
    $token = [guid]::NewGuid().ToString('N')
    $fixture = Join-Path $env:ProgramFiles "LolHelper-CI-$token"
    Assert-Absent $fixture
    if ($case -eq 'junction') {
        $target = "$fixture-target"
        Assert-Absent $target
        New-Item -ItemType Directory -Path $target | Out-Null
        New-Item -ItemType Junction -Path $fixture -Target $target | Out-Null
        $stamp = [IO.Directory]::GetLastWriteTimeUtc($target)
    } elseif ($case -eq 'empty') {
        New-Item -ItemType Directory -Path $fixture | Out-Null
        $stamp = [IO.Directory]::GetLastWriteTimeUtc($fixture)
    } else {
        New-Item -ItemType Directory -Path $fixture | Out-Null
        $file = Join-Path $fixture 'unrelated.txt'
        [IO.File]::WriteAllText($file,$token)
        if ($case -eq 'hidden') { [IO.File]::SetAttributes($file,[IO.FileAttributes]::Hidden) }
        $attrs = [IO.File]::GetAttributes($file)
        $stamp = [IO.Directory]::GetLastWriteTimeUtc($fixture)
    }
    Invoke-Setup $UpgradeSetup "/S /D=$fixture" 1
    Assert-Clean
    if ($case -eq 'junction') {
        $junction = Get-Item -LiteralPath $fixture -Force
        Assert-Condition ($junction.LinkType -eq 'Junction' -and $junction.LinkTarget -eq $target) 'Junction changed'
        Assert-PlainDirectory $target
        Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($target) -eq $stamp -and
            [IO.Directory]::GetFileSystemEntries($target).Length -eq 0) 'Junction target touched'
        [IO.Directory]::Delete($fixture,$false)
        [IO.Directory]::Delete($target,$false)
    } elseif ($case -eq 'empty') {
        Assert-EmptyUnchanged $fixture $stamp
        [IO.Directory]::Delete($fixture,$false)
    } else {
        Assert-PlainDirectory $fixture
        Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($fixture) -eq $stamp -and
            [IO.Directory]::GetFileSystemEntries($fixture).Length -eq 1 -and
            [IO.File]::GetAttributes($file) -eq $attrs -and
            [IO.File]::ReadAllText($file) -ceq $token) "Changed $case fixture"
        [IO.File]::Delete($file)
        [IO.Directory]::Delete($fixture,$false)
    }
    Write-Output "PASS refused $case exit=1 fixture unchanged"
}

# Prefer D:, then another fixed volume, then an isolated system-drive directory.
Assert-Clean
Assert-Absent $defaultRoot
$systemRoot = [IO.Path]::GetPathRoot($env:SystemRoot)
$drives = [IO.DriveInfo]::GetDrives() | Where-Object {
    $_.DriveType -eq 'Fixed' -and $_.IsReady
} | Sort-Object { if ($_.Name -eq 'D:\') { 0 } elseif ($_.Name -eq $systemRoot) { 2 } else { 1 } }
$base = $null
$token = [guid]::NewGuid().ToString('N')
foreach ($drive in $drives) {
    $candidate = Join-Path $drive.Name "GameTools-CI-$token"
    try {
        Assert-PlainDirectory $drive.Name
        Assert-Absent $candidate
        New-Item -ItemType Directory -Path $candidate | Out-Null
    } catch {
        Write-Output "Cannot create fixture at $candidate error=$_"
        continue
    }
    $base = $candidate
    break
}
Assert-Condition $base 'No writable fixed drive for custom GUI test'
Assert-PlainDirectory $base
$parentDir = Join-Path $base '游戏 工具'
New-Item -ItemType Directory -Path $parentDir | Out-Null
Assert-PlainDirectory $parentDir
$guard = Join-Path $base 'outside.txt'
[IO.File]::WriteAllText($guard,$token)
$outside = Join-Path $parentDir 'keep.txt'
[IO.File]::WriteAllText($outside,$token)
$outsideStamp = [IO.File]::GetLastWriteTimeUtc($outside)
function Assert-Outside {
    Assert-PlainDirectory $base
    Assert-PlainDirectory $parentDir
    Assert-Condition ([IO.File]::ReadAllText($guard) -ceq $token) "Outer sentinel changed $guard"
    Assert-Condition ([IO.File]::GetLastWriteTimeUtc($outside) -eq $outsideStamp -and
        [IO.File]::ReadAllText($outside) -ceq $token) "Sibling sentinel changed $outside"
    Assert-Absent $defaultRoot
    Assert-Absent $firstSibling
}
$expectedRoot = Join-Path $parentDir 'LolHelper'
Assert-Absent $expectedRoot
Write-Output "GUI custom target=$expectedRoot drive=$($drive.Name) system=$systemRoot changedDrive=$($drive.Name -ne $systemRoot)"
Invoke-Wizard $expectedRoot -Custom
Assert-Outside
Assert-PlainDirectory $root
$launcher = Join-Path $root 'LolHelper.exe'
$notice = Join-Path $root 'NOTICE.txt'
$app = Join-Path $root 'app.exe'
$uninstaller = Join-Path $root 'Uninstall.exe'
$sentinel = Join-Path $root 'unrelated.txt'
Assert-Absent $sentinel
[IO.File]::WriteAllText($sentinel,'keep')
Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
$registration = Get-ItemProperty $key
Assert-Condition ($registration.Owner -ceq 'LolHelper.Archive.1') 'Incorrect custom install owner'
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $UpgradeSetup '/S'
Assert-Outside
Assert-PlainDirectory $root
Test-Installation $UpgradeInputDir $UpgradeVersion $registration.BuildSeq
Assert-Condition ((Get-ItemProperty $key).Owner -ceq $registration.Owner) 'Repair changed owner'
Invoke-CheckedUninstall
Assert-Clean
Assert-Outside
Assert-Absent $expectedRoot
Write-Output "PASS GUI custom install, registered repair and uninstall target=$root"

# The leaf is absent and valid. Only its parent is a junction.
$aliasPath = Join-Path $base 'redirect'
New-Item -ItemType Junction -Path $aliasPath -Target $parentDir | Out-Null
$stamp = [IO.Directory]::GetLastWriteTimeUtc($parentDir)
Invoke-Setup $UpgradeSetup "/S /D=$aliasPath\LolHelper" 1
Assert-Clean
Assert-Outside
$junction = Get-Item -LiteralPath $aliasPath -Force
Assert-Condition ($junction.LinkType -eq 'Junction' -and $junction.LinkTarget -eq $parentDir -and
    [IO.Directory]::GetLastWriteTimeUtc($parentDir) -eq $stamp -and
    [IO.Directory]::GetFileSystemEntries($parentDir).Length -eq 1) 'Redirect or target changed'
[IO.Directory]::Delete($aliasPath,$false)
[IO.File]::Delete($outside)
[IO.Directory]::Delete($parentDir,$false)
[IO.File]::Delete($guard)
[IO.Directory]::Delete($base,$false)
Write-Output "PASS refused junction parent exit=1 sentinel unchanged path=$aliasPath"
