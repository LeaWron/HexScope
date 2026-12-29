[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$InputDir,
    [string]$Version = $env:LOLHELPER_GH_VERSION,
    [string]$UpgradeSetup = $Setup,
    [string]$UpgradeInputDir = $InputDir,
    [string]$UpgradeVersion = $Version,
    [string]$Sequence,
    [string]$UpgradeSequence,
    [string]$ManualSetup,
    [string]$V024Setup,
    [string]$OcrHarness,
    [string[]]$OrderCases,
    [switch]$Precheck
)
$ErrorActionPreference = 'Stop'
Remove-Item Env:LOL_LOCKFILE -ErrorAction SilentlyContinue
if ($env:GITHUB_WORKFLOW_REF -cnotlike "$env:GITHUB_REPOSITORY/.github/workflows/windows.yml@*" -or
    $env:GITHUB_JOB -cne 'installer' -or $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or
    $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or ![Environment]::Is64BitProcess -or
    !([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Requires elevated x64 pwsh on a disposable GitHub-hosted Windows runner'
}
$key = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\LolHelper.Archive.x64'
$root = Join-Path $env:ProgramFiles ("LolHelper-CI-" + [guid]::NewGuid().ToString('N'))
$name = 'HexScope'
$legacyName = '峡谷档案（LolHelper）'
$legacyLinks = 'CommonDesktopDirectory','CommonPrograms' | ForEach-Object {
    Join-Path ([Environment]::GetFolderPath($_)) "$legacyName.lnk"
}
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
function Invoke-Setup($Path, [string]$Arguments, [int]$ExpectedExit = 0, [string]$Scenario = 'silent') {
    $context = "$Scenario line=$($MyInvocation.ScriptLineNumber) package=$(Split-Path $Path -Leaf) expected=$ExpectedExit"
    Write-Host "Setup $context"
    # NSIS consumes the entire unquoted tail after /D= or _?=, including spaces.
    $proc = Start-Process -FilePath (Resolve-Path -LiteralPath $Path).Path -ArgumentList $Arguments -PassThru
    try {
        if (!$proc.WaitForExit(180000)) {
            $proc.Kill()
            throw "Timeout $context"
        }
        Assert-Condition ($proc.ExitCode -eq $ExpectedExit) "Unexpected exit $($proc.ExitCode) for $context"
    } finally { $proc.Dispose() }
}
# Load only PE resources. Match actual RT_ICON bytes to the project ICO,
# so a shell fallback icon or a group with dangling IDs cannot pass.
if (!$Precheck) {
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
public static class ProductIcons {
    [StructLayout(LayoutKind.Sequential)]
    struct IconInfo { public int icon,x,y; public IntPtr mask,color; }
    [StructLayout(LayoutKind.Sequential)]
    struct BitmapInfo { public int type,width,height,stride; public ushort planes,bpp; public IntPtr bits; }
    [DllImport("user32")] static extern bool GetIconInfo(IntPtr icon,out IconInfo info);
    [DllImport("gdi32")] static extern int GetObjectW(IntPtr handle,int size,out BitmapInfo info);
    [DllImport("gdi32")] static extern int GetBitmapBits(IntPtr bitmap,int size,byte[] bytes);
    [DllImport("gdi32")] static extern bool DeleteObject(IntPtr handle);
    [DllImport("user32")] static extern bool DestroyIcon(IntPtr icon);
    [DllImport("user32")] static extern int GetSystemMetrics(int index);
    [DllImport("user32")] static extern IntPtr LoadImageW(IntPtr module,IntPtr name,uint type,int x,int y,uint flags);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
    [DllImport("user32")] static extern IntPtr SendMessageTimeoutW(IntPtr hwnd,uint msg,IntPtr kind,IntPtr data,uint flags,uint ms,out IntPtr result);

    static byte[] Pixels(IntPtr icon,int width,int height) {
        if(!GetIconInfo(icon,out var info)) throw new IOException("GetIconInfo failed");
        try {
            if(GetObjectW(info.color,Marshal.SizeOf<BitmapInfo>(),out var b)==0 ||
               b.width!=width || b.height!=height) throw new IOException("Unexpected icon dimensions");
            var bytes=new byte[checked(b.stride*b.height)];
            if(GetBitmapBits(info.color,bytes.Length,bytes)!=bytes.Length)
                throw new IOException("GetBitmapBits failed");
            return bytes;
        } finally {
            DeleteObject(info.mask);
            DeleteObject(info.color);
        }
    }
    public static bool Owned(IntPtr hwnd,int expected) {
        return GetWindowThreadProcessId(hwnd,out var pid)!=0 && pid==expected;
    }
    public static bool Ready(IntPtr hwnd,int pid,string path) {
        var module=LoadLibraryEx(path,IntPtr.Zero,0x22);
        if(module==IntPtr.Zero) throw new IOException(path);
        try {
            for(int kind=1;kind>=0;kind--) {
                int index=kind==1 ? 11 : 49;
                int w=GetSystemMetrics(index), h=GetSystemMetrics(index+1);
                if(!Owned(hwnd,pid)) throw new IOException("Main window PID changed");
                if(SendMessageTimeoutW(hwnd,0x7f,(IntPtr)kind,IntPtr.Zero,2,500,out var actual)==IntPtr.Zero ||
                   actual==IntPtr.Zero) return false;
                var expected=LoadImageW(module,(IntPtr)1,1,w,h,0);
                if(expected==IntPtr.Zero) throw new IOException("Cannot load icon resource 1");
                try {
                    if(!Pixels(actual,w,h).SequenceEqual(Pixels(expected,w,h)))
                        throw new IOException("WM_GETICON mismatch kind="+kind);
                } finally { DestroyIcon(expected); }
            }
            return true;
        } finally { FreeLibrary(module); }
    }
    delegate bool Visit(IntPtr module, IntPtr type, IntPtr name, IntPtr data);
    [DllImport("kernel32", CharSet=CharSet.Unicode)] static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("kernel32")] static extern bool FreeLibrary(IntPtr m);
    [DllImport("kernel32")] static extern bool EnumResourceNamesW(IntPtr m, IntPtr type, Visit fn, IntPtr data);
    [DllImport("kernel32")] static extern IntPtr FindResourceW(IntPtr m, IntPtr name, IntPtr type);
    [DllImport("kernel32")] static extern int SizeofResource(IntPtr m, IntPtr r);
    [DllImport("kernel32")] static extern IntPtr LoadResource(IntPtr m, IntPtr r);
    [DllImport("kernel32")] static extern IntPtr LockResource(IntPtr r);
    static byte[] Read(IntPtr m, IntPtr name, int type) {
        var r=FindResourceW(m,name,(IntPtr)type);
        if(r==IntPtr.Zero) return Array.Empty<byte>();
        var bytes=new byte[SizeofResource(m,r)];
        var ptr=LockResource(LoadResource(m,r));
        if(ptr==IntPtr.Zero) return Array.Empty<byte>();
        Marshal.Copy(ptr,bytes,0,bytes.Length);
        return bytes;
    }
    public static void Verify(string path, string ico) {
        var src=File.ReadAllBytes(ico);
        var module=LoadLibraryEx(path,IntPtr.Zero,0x22);
        if(module==IntPtr.Zero) throw new IOException(path);
        try {
            bool found=false;
            EnumResourceNamesW(module,(IntPtr)14,(m,t,name,d)=>{
                var g=Read(m,name,14);
                if(g.Length<6 || BitConverter.ToUInt16(g,2)!=1) return true;
                int count=BitConverter.ToUInt16(g,4);
                if(g.Length<6+14*count) return true;
                foreach(int size in new[]{16,32}) {
                    bool matched=false;
                    for(int i=6;i<6+14*count;i+=14) {
                        if(g[i]!=size || g[i+1]!=size) continue;
                        var image=Read(m,(IntPtr)BitConverter.ToUInt16(g,i+12),3);
                        for(int j=6;j<6+16*BitConverter.ToUInt16(src,4);j+=16) {
                            if(src[j]==size && src[j+1]==size && image.Length>0 &&
                               image.Length==BitConverter.ToInt32(src,j+8) &&
                               image.SequenceEqual(src.Skip(BitConverter.ToInt32(src,j+12)).Take(image.Length)))
                                matched=true;
                        }
                    }
                    if(!matched) return true;
                }
                found=true;
                return false;
            },IntPtr.Zero);
            if(!found) throw new InvalidDataException("Missing product icon group: "+path);
        } finally { FreeLibrary(module); }
    }
}
'@
}
function Invoke-InstalledOcr([string]$Stage, [string]$Case = 'installed_cpu') {
    if ($Precheck) { return }
    $filter = "installed_smoke::$Case"
    $probeExe = Join-Path $root ("ocr-" + [guid]::NewGuid().ToString('N') + ".exe")
    [IO.File]::Copy($OcrHarness,$probeExe,$false)
    try {
        Assert-Digest $probeExe (Get-FileHash -LiteralPath $OcrHarness).Hash
        Push-Location -LiteralPath $root
        try {
            $lines = & $probeExe --ignored --exact $filter --format pretty
            if ($LASTEXITCODE -or $lines -cnotcontains "test $filter ... ok" -or
                !($lines -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;')) {
                throw "OCR $Stage failed ($filter) $lines"
            }
        } finally { Pop-Location }
    } finally { [IO.File]::Delete($probeExe) }
    Write-Output "PASS installed OCR $Stage $filter"
}
function Test-ProductIcons {
    foreach ($file in $launcher,$app) {
        [ProductIcons]::Verify($file,"$PSScriptRoot\LolHelper.ico")
        Write-Output "PASS embedded product icon group 16/32 $file"
    }
}
$linkMask = 3
. "$PSScriptRoot/../ci/ocr.ps1"
function Test-Installation($Source, $Expected, $ExpectedSeq, [string]$Pending = '', [string]$PendingHash = '') {
    $entry = Get-ItemProperty $key
    Assert-Condition ($entry.BuildSeq -cmatch '^[0-9]+$' -and (!$ExpectedSeq -or $entry.BuildSeq -ceq $ExpectedSeq)) 'Unexpected sequence'
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Existing data changed'
    Assert-Condition ($entry.InstallLocation -eq $root -and $entry.DisplayName -eq $name -and
        $entry.DisplayVersion -ceq $Expected -and $entry.UninstallString -eq ('"' + $uninstaller + '"') -and
        $entry.Publisher -eq 'HexScope Project' -and (Test-Path $uninstaller)) 'Invalid uninstall registration'
    Assert-Condition ($entry.Owner -ceq 'LolHelper.Archive.1' -and $entry.DisplayIcon -eq "$root\LolHelper.ico" -and
        (Get-FileHash "$root\LolHelper.ico").Hash -eq (Get-FileHash "$PSScriptRoot\LolHelper.ico").Hash) 'Owner or icon mismatch'
    foreach ($field in 'BuildSeq','UpdateSeq','PendingUpdateSeq') {
        Assert-Condition ((Get-Item $key).GetValueKind($field) -eq 'String') "Expected REG_SZ $field"
    }
    Assert-Condition ($entry.UpdateSeq -ceq $entry.BuildSeq -and $entry.PendingUpdateSeq -ceq $Pending) 'Unexpected helper registration'
    Assert-Condition ($entry.FixedUpdateSeq -ceq $entry.BuildSeq -and
        (!$entry.PendingFixedSeq -or ($Pending -and $entry.PendingFixedSeq -ceq $Pending))) 'Unexpected fixed helper registration'
    $dirs = @("Update-$($entry.BuildSeq)")
    if ($entry.PendingFixedSeq) { $dirs += "Update-$Pending" }
    Assert-Condition ([IO.Directory]::GetDirectories($root,'Update-*').Length -eq $dirs.Count) 'Unexpected fixed helper inventory'
    foreach ($dir in $dirs) {
        $folder = Join-Path $root $dir
        $path = Join-Path $folder 'Update.exe'
        $fixedHash = if ($dir -ceq $dirs[0]) { (Get-FileHash $launcher).Hash }
            elseif ($PendingHash) { $PendingHash }
            else { (Get-FileHash (Join-Path $InputDir 'LolHelper.exe')).Hash }
        Assert-Condition (([int][IO.File]::GetAttributes($folder) -band 0x410) -eq 16 -and
            (Get-Acl -LiteralPath $folder).AreAccessRulesProtected -and
            [IO.Directory]::GetFileSystemEntries($folder).Length -eq 1 -and
            ([int][IO.File]::GetAttributes($path) -band 0x410) -eq 0 -and
            (Get-FileHash -LiteralPath $path).Hash -eq $fixedHash) "Invalid fixed helper $path"
    }
    $helpers = @("Update-$($entry.BuildSeq).exe")
    if ($Pending) { $helpers += "Update-$Pending.exe" }
    $files = [IO.Directory]::GetFileSystemEntries($root,'Update-*.exe')
    Assert-Condition ($files.Length -eq $helpers.Count) "Unexpected helper inventory $files"
    foreach ($helper in $helpers) {
        $path = Join-Path $root $helper
        $reference = if ($helper -ceq $helpers[0]) { $launcher } else { Join-Path $InputDir 'LolHelper.exe' }
        $expectedHash = if ($PendingHash -and $helper -ceq "Update-$Pending.exe") {
            $PendingHash
        } else { (Get-FileHash -LiteralPath $reference).Hash }
        Assert-Condition ($files -ccontains $path -and ([int][IO.File]::GetAttributes($path) -band 0x410) -eq 0 -and
            (Get-FileHash -LiteralPath $path).Hash -eq $expectedHash) "Invalid helper $path"
    }
    for ($i=0; $i -lt 2; $i++) {
        $link = $links[$i]
        if (!($linkMask -band (1 -shl $i))) {
            Assert-Absent $link
            continue
        }
        Assert-Condition (Test-Path -LiteralPath $link -PathType Leaf) "Missing link $link"
        # Read the Unicode shortcut through the Shell namespace without launching it.
        $folder = $shell.NameSpace([IO.Path]::GetDirectoryName($link))
        $item = $folder.ParseName([IO.Path]::GetFileName($link))
        $destination = $item.GetLink.Path
        $iconPath = ''
        $iconIndex = $item.GetLink.GetIconLocation([ref]$iconPath)
        Assert-Condition ($iconIndex -eq 0 -and $iconPath -eq "$root\LolHelper.ico") "Invalid shortcut icon $iconPath,$iconIndex"
        Assert-Condition ($item.IsLink -and $destination -eq $launcher) "Invalid link $link -> $destination (expected $launcher)"
    }
    Assert-Condition ($entry.NoticeOwned -eq '1' -and (Get-FileHash $notice).Hash -eq $noticeHash) 'NOTICE mismatch'
    Assert-Condition ($entry.OcrFileIds.Length -eq 24*$ocrFiles.Count) 'Incomplete OCR ownership'
    foreach ($file in $ocrFiles) {
        Assert-Condition ((Get-FileHash -LiteralPath "$root\$file").Hash -eq
            (Get-FileHash -LiteralPath "$Source\$file").Hash) "OCR mismatch $file"
    }
    foreach ($exe in $launcher,$app) {
        $original = Join-Path $Source (Split-Path $exe -Leaf)
        Assert-Condition ((Get-FileHash $exe).Hash -eq (Get-FileHash $original).Hash) "Payload mismatch $exe"
        if ($Precheck) { continue }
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
$defaultRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'HexScope'
$firstSibling = "$defaultRoot-2"
function Assert-Absent($Path) {
    # Include hidden entries and dangling junctions.
    $parent = Split-Path $Path -Parent
    $leaf = Split-Path $Path -Leaf
    Assert-Condition (!([IO.Directory]::GetFileSystemEntries($parent,$leaf).Length)) "Conflict $Path"
}
foreach ($link in $links) { Assert-Absent $link }
Assert-Absent $defaultRoot
Assert-Absent $firstSibling
Assert-Absent $root
if ($Precheck) {
    Write-Host 'NSIS exits 2 restore, 3 version, 4-7 init, 10/11 validation/commit, 12 uninstall path, 20/21 create/pin, 22 root ACL, 23 registration, 24 existing ACL, 25/26 stage create/ACL, 27/28 extract/uninstaller, 29-31 app/launcher/helper ACL+owner, 32 output, 33 owner repair, 37-39 helper metadata/pending/current, 41-45 backup and 51-55 place launcher/app/icon/uninstaller/notice, 50 place helper, 61/62 desktop/menu, 63 registry'
}
$arguments = "/S /D=$root"
Invoke-Setup $Setup "/S /D=$root\nested" $(if ($Precheck) { 10 } else { 1 }) nested-path
Assert-Condition (!(Test-Path $root)) 'Unsafe path accepted'
Invoke-Setup $Setup $arguments 0 first-install
[IO.File]::WriteAllText($sentinel,'keep')
Test-Installation $InputDir $Version $Sequence
Invoke-InstalledOcr first-install
$Sequence = (Get-ItemProperty $key).BuildSeq
$fixed = "$root\Update-$Sequence"
$refusal = if ($Precheck) { 39 } else { 1 }
[IO.File]::WriteAllText("$fixed\foreign.txt",'keep')
Invoke-Setup $Setup $arguments $refusal foreign-helper-content
Assert-Condition ([IO.File]::ReadAllText("$fixed\foreign.txt") -ceq 'keep') 'Unmanaged helper content changed'
[IO.File]::Delete("$fixed\foreign.txt")
$parked = "$root\parked-helper"
Assert-Absent $parked
[IO.Directory]::Move($fixed,$parked)
New-Item -ItemType Junction -Path $fixed -Target $parked | Out-Null
Invoke-Setup $Setup $arguments $refusal helper-junction
Assert-Condition ((Get-Item -LiteralPath $fixed -Force).LinkType -eq 'Junction' -and
    (Get-FileHash "$parked\Update.exe").Hash -eq (Get-FileHash $launcher).Hash) 'Helper junction followed'
[IO.Directory]::Delete($fixed,$false)
[IO.Directory]::Move($parked,$fixed)
$aliasFile = "$root\extra-link.exe"
Assert-Absent $aliasFile
New-Item -ItemType HardLink -Path $aliasFile -Target "$fixed\Update.exe" | Out-Null
Invoke-Setup $Setup $arguments $refusal helper-hardlink
[IO.File]::Delete($aliasFile)
$held = [IO.File]::Open("$fixed\Update.exe",'Open','Read','Read')
try { Invoke-Setup $Setup $arguments $refusal locked-fixed-repair } finally { $held.Dispose() }
Test-Installation $InputDir $Version $Sequence
[IO.File]::WriteAllText("$fixed\Update.exe",'damaged')
[IO.File]::Delete("$root\ORT-LICENSE.txt")
if (!$Precheck) {
    # Overwrite in place to preserve the installer-owned file ID.
    [IO.File]::WriteAllBytes("$root\onnxruntime.dll",[IO.File]::ReadAllBytes("$root\msvcp140.dll"))
    Invoke-InstalledOcr wrong-library damaged_runtime
}
[IO.File]::WriteAllText("$root\onnxruntime.dll",'damaged')
Invoke-InstalledOcr damaged damaged_runtime
# Prove that a same-build repair actually replaces a damaged file.
[IO.File]::WriteAllText($notice,'damaged')
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $Setup $arguments 0 repair
Test-Installation $InputDir $Version $Sequence
Invoke-InstalledOcr repair
$before = (Get-FileHash $uninstaller).Hash
$lock = [IO.File]::Open("$root\msvcp140.dll",'Open','Read','None')
try { Invoke-Setup $UpgradeSetup $arguments $(if ($Precheck) { 49 } else { 1 }) locked-crt } finally { $lock.Dispose() }
Test-Installation $InputDir $Version $Sequence
Invoke-InstalledOcr locked-rollback
# A replacement with the same name must survive rollback.
[IO.File]::Move("$root\onnxruntime.dll","$root\parked.dll")
[IO.File]::Copy("$InputDir\onnxruntime.dll","$root\onnxruntime.dll")
Invoke-Setup $Setup $arguments $(if ($Precheck) { 46 } else { 1 }) replaced-ort
Assert-Condition ((Get-FileHash "$root\onnxruntime.dll").Hash -eq (Get-FileHash "$root\parked.dll").Hash) 'Replacement changed'
[IO.File]::Delete("$root\onnxruntime.dll")
[IO.File]::Move("$root\parked.dll","$root\onnxruntime.dll")
Test-Installation $InputDir $Version $Sequence
# Simulate an installation predating OCR with an unrelated DLL.
foreach ($file in $ocrFiles) { [IO.File]::Delete("$root\$file") }
Remove-ItemProperty -LiteralPath $key -Name OcrFileIds
[IO.File]::WriteAllText("$root\onnxruntime.dll",'keep')
Invoke-Setup $UpgradeSetup $arguments $(if ($Precheck) { 46 } else { 1 }) foreign-ort
Assert-Condition ([IO.File]::ReadAllText("$root\onnxruntime.dll") -ceq 'keep') 'Foreign DLL changed'
[IO.File]::Delete("$root\onnxruntime.dll")
Invoke-Setup $Setup $arguments 0 legacy-runtime-repair
Test-Installation $InputDir $Version $Sequence
$before = (Get-FileHash $uninstaller).Hash
# The launcher has already been moved when backup of app.exe fails.
$lock = [IO.File]::Open($app,'Open','Read','None')
try { Invoke-Setup $UpgradeSetup $arguments $(if ($Precheck) { 42 } else { 1 }) locked-app } finally { $lock.Dispose() }
Test-Installation $InputDir $Version $Sequence
Assert-Condition ((Get-FileHash $uninstaller).Hash -eq $before) 'Rollback changed uninstaller'
$lock = [IO.File]::Open($notice,'Open','Read','None')
try { Invoke-Setup $UpgradeSetup $arguments $(if ($Precheck) { 45 } else { 1 }) locked-notice } finally { $lock.Dispose() }
Test-Installation $InputDir $Version $Sequence
if ($UpgradeSequence -and [uint64]$UpgradeSequence -gt [uint64]$Sequence) {
    # Reproduce the v0.2.6 layout. A same-name unregistered directory
    # must block repair even when its payload matches the launcher.
    Remove-ItemProperty -LiteralPath $key -Name 'FixedUpdateSeq','PendingFixedSeq'
    Invoke-Setup $Setup $arguments $(if ($Precheck) { 50 } else { 1 }) unregistered-fixed
    Assert-Condition ((Get-FileHash "$fixed\Update.exe").Hash -eq (Get-FileHash $launcher).Hash -and
        !(Get-ItemProperty $key).FixedUpdateSeq) 'Adopted unregistered helper'
    [IO.File]::Delete("$fixed\Update.exe")
    [IO.Directory]::Delete($fixed,$false)
    $lock = [IO.File]::Open("$root\Update-$Sequence.exe",'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup $arguments 0 locked-old-helper
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence $Sequence
    } finally { $lock.Dispose() }
    # Interrupt cleanup by locking the current helper after the pending one is staged.
    $lock = [IO.File]::Open("$root\Update-$UpgradeSequence.exe",'Open','Read','Read')
    try { Invoke-Setup $UpgradeSetup $arguments $(if ($Precheck) { 39 } else { 1 }) locked-current-helper } finally { $lock.Dispose() }
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence $Sequence
    Write-Output 'PASS locked previous helper upgrade and pending cleanup rollback'
}
Invoke-Setup $UpgradeSetup $arguments 0 upgrade
Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
Invoke-InstalledOcr upgrade
$UpgradeSequence = (Get-ItemProperty $key).BuildSeq
if (!$Precheck) { Test-ProductIcons }
Write-Output "PASS Update-$UpgradeSequence.exe hash and cleanup"
function Get-InstallerOrder([string]$PackageVersion) {
    if ($PackageVersion -cnotmatch '\A((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))(?:-(alpha|beta|rc)\.([1-9][0-9]*)(?:\.([1-9][0-9]*))?)?\z') {
        throw 'Invalid installer version'
    }
    $core = $Matches[1]
    $stage = if ($Matches[2]) { @{alpha=0; beta=1; rc=2}[$Matches[2]] } else { 3 }
    $number = [uint16]$Matches[3]
    $patch = [uint16]$Matches[4]
    if ($number -eq 65535 -or $patch -eq 65535) { throw 'Prerelease component overflow' }

    $order = [bigint]0
    foreach ($part in ($core.Split('.') + @($stage,$number,$patch))) {
        $order = $order * 65536 + [uint16]$part
    }
    return $order
}
if ((Get-InstallerOrder $Version) -lt (Get-InstallerOrder $UpgradeVersion) -or [uint64]$Sequence -lt [uint64]$UpgradeSequence) {
    $stamp = [IO.Directory]::GetLastWriteTimeUtc($root)
    $before = (Get-FileHash $uninstaller).Hash
    Invoke-Setup $Setup $arguments 3 downgrade
    Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($root) -eq $stamp -and
        (Get-FileHash $uninstaller).Hash -eq $before) 'Downgrade touched installation'
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    Write-Output 'PASS downgrade refused'
}
function Invoke-CheckedUninstall {
    # Run a copy synchronously so the installed uninstaller can be removed.
    $copy = Join-Path $env:TEMP ("uninstall-" + [guid]::NewGuid().ToString('N') + '.exe')
    [IO.File]::Copy($uninstaller,$copy,$false)
    try { Invoke-Setup $copy "/S _?=$root" 0 uninstall } catch {
        Write-Host "Uninstall failure mask=$linkMask registered=$(Test-Path $key) stage=$(Test-Path -LiteralPath "$root\.lh-stage")"
        foreach ($path in @($launcher,$app,$uninstaller,$notice)) {
            Write-Host "$(Split-Path $path -Leaf) present=$(Test-Path -LiteralPath $path)"
        }
        throw
    } finally { [IO.File]::Delete($copy) }
    foreach ($file in $ocrFiles) { Assert-Absent "$root\$file" }
    foreach ($item in (@($key,$notice,$launcher,$app,$uninstaller,"$root\LolHelper.ico","$root\.lh-stage") + $links)) {
        Assert-Condition (!(Test-Path $item)) "Uninstall residue $item"
    }
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Uninstall changed sentinel'
    Assert-Condition ([IO.Directory]::GetFileSystemEntries($root,'Update-*.exe').Length -eq 0) 'Uninstall left helper'
    Assert-Condition ([IO.Directory]::GetDirectories($root,'Update-*').Length -eq 0) 'Uninstall left fixed helper'
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($root,$false)
}
Invoke-CheckedUninstall
Write-Output 'PASS install, same-build repair, locked upgrade rollback, upgrade and uninstall'

if ($ManualSetup -and (Get-InstallerOrder $UpgradeVersion) -gt (Get-InstallerOrder '0.3.0-rc.1')) {
    $result = 'SKIP original #29 RC.1 upgrade (expired or outside release/0.3)'
    if ($env:VERIFY_ORIGINAL_RC1 -ceq '1') {
        $original = "$env:RUNNER_TEMP/rc1.exe"
        Assert-Absent $root
        Assert-Condition ((Get-Item -LiteralPath $original).Length -eq 29033894 -and
            (Get-FileHash -LiteralPath $original).Hash -eq '875183a2842ad43f3a01e32c38b976badd067855a13741a1c4acce3607bae4f4') 'Invalid #29 EXE'
        Invoke-Setup $original $arguments 0 original-rc1-install
        $entry = Get-ItemProperty $key
        Assert-Condition ($entry.DisplayVersion -ceq '0.3.0-rc.1' -and $entry.BuildSeq -ceq '29000001' -and
            $entry.InstallLocation -eq $root -and ([int][IO.File]::GetAttributes($root) -band 0x410) -eq 16 -and
            (Get-Acl -LiteralPath $root).AreAccessRulesProtected) 'Invalid #29 installation'
        [IO.File]::WriteAllText($sentinel,'keep')
        Invoke-Setup $UpgradeSetup $arguments 0 original-rc1-upgrade
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
        Invoke-InstalledOcr original-rc1-upgrade
        Invoke-CheckedUninstall
        $result = "PASS original #29 RC.1 -> $UpgradeVersion upgrade, OCR and uninstall"
    }
    Write-Output $result
    $result >> $env:GITHUB_STEP_SUMMARY
}

if ($ManualSetup) {
    # Simulate #29 metadata with the current full payload, not the original artifact.
    Assert-Condition ((Get-InstallerOrder $UpgradeVersion) -gt (Get-InstallerOrder '0.3.0-rc.1') -and
        [uint64]$UpgradeSequence -gt 29000001) 'Expected release newer than manual rc.1'
    Assert-Absent $root
    Invoke-Setup $ManualSetup $arguments 0 manual-rc1-install
    Assert-Condition (([int][IO.File]::GetAttributes($root) -band 0x410) -eq 16 -and
        (Get-Acl -LiteralPath $root).AreAccessRulesProtected) 'Invalid manual rc.1 fixture directory'
    [IO.File]::WriteAllText($sentinel,'keep')
    Test-Installation $UpgradeInputDir '0.3.0-rc.1' '29000001'
    [IO.File]::Delete("$root\ORT-LICENSE.txt")
    [IO.File]::WriteAllText("$root\onnxruntime.dll",'damaged')
    Invoke-Setup $ManualSetup $arguments 0 manual-rc1-repair
    Assert-Condition (([int][IO.File]::GetAttributes($root) -band 0x410) -eq 16 -and
        (Get-Acl -LiteralPath $root).AreAccessRulesProtected) 'Invalid manual rc.1 fixture directory'
    Test-Installation $UpgradeInputDir '0.3.0-rc.1' '29000001'
    Invoke-InstalledOcr manual-rc1-repair
    Invoke-Setup $UpgradeSetup $arguments 0 manual-rc1-upgrade
    Assert-Condition (([int][IO.File]::GetAttributes($root) -band 0x410) -eq 16 -and
        (Get-Acl -LiteralPath $root).AreAccessRulesProtected) 'Invalid manual rc.1 fixture directory'
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    Invoke-InstalledOcr manual-rc1-upgrade
    $manualStamp = [IO.Directory]::GetLastWriteTimeUtc($root)
    $manualBefore = (Get-FileHash -LiteralPath $uninstaller).Hash
    Invoke-Setup $ManualSetup $arguments 3 manual-rc1-downgrade
    Assert-Condition ([IO.Directory]::GetLastWriteTimeUtc($root) -eq $manualStamp -and
        (Get-FileHash -LiteralPath $uninstaller).Hash -eq $manualBefore) 'Manual rc.1 downgrade touched installation'
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    Invoke-CheckedUninstall
    Write-Output "PASS simulated manual 0.3.0-rc.1 seq=29000001 repair -> $UpgradeVersion downgrade refused and uninstall"
}

# Both mock wrappers use current NSIS sources. Reproduce the previous
# registration and names only on a separate, verified disposable fixture.
foreach ($case in 'rename','deleted','protected') {
    foreach ($path in ($legacyLinks + $links)) { Assert-Absent $path }
    Assert-Absent $root
    Assert-Condition (!(Test-Path $key)) 'Unexpected registration before migration'
    Invoke-Setup $Setup $arguments 0 "legacy-install-$case"
    [IO.File]::WriteAllText($sentinel,'keep')
    Test-Installation $InputDir $Version $Sequence
    $registration = Get-ItemProperty $key
    Set-ItemProperty -LiteralPath $key -Name DisplayName -Value $legacyName
    Set-ItemProperty -LiteralPath $key -Name Publisher -Value 'LolHelper Project'
    for ($i=0; $i -lt 2; $i++) { [IO.File]::Move($links[$i],$legacyLinks[$i]) }
    if ($case -eq 'deleted') {
        [IO.File]::Delete($legacyLinks[1])
        $linkMask = 1
    } elseif ($case -eq 'protected') {
        $stamp = [IO.File]::GetLastWriteTimeUtc($legacyLinks[0])
        # WScript can lose Unicode characters when saving a shortcut on an English runner.
        $editLink = Join-Path $env:RUNNER_TEMP ("edit-" + [guid]::NewGuid().ToString('N') + ".lnk")
        [IO.File]::Copy($legacyLinks[0],$editLink,$false)
        $custom = (New-Object -ComObject WScript.Shell).CreateShortcut($editLink)
        $custom.Arguments = '--custom'
        $custom.Save()
        [IO.File]::Copy($editLink,$legacyLinks[0],$true)
        [IO.File]::Delete($editLink)
        [IO.File]::SetLastWriteTimeUtc($legacyLinks[0],$stamp)
        # An identical copy at the destination is still not installer-owned.
        [IO.File]::Copy($legacyLinks[1],$links[1],$false)
        $protected = @{}
        foreach ($path in ($legacyLinks + $links[1])) { $protected[$path] = (Get-FileHash -LiteralPath $path).Hash }
        $linkMask = 0
    }
    Invoke-Setup $UpgradeSetup $arguments 0 "legacy-upgrade-$case"
    $updated = Get-ItemProperty $key
    if ($case -eq 'protected') {
        Assert-Condition ($updated.DesktopStamp -ceq '0' -and $updated.MenuStamp -ceq '0') 'Adopted custom shortcut'
        Assert-Absent $links[0]
        foreach ($path in $protected.Keys) {
            Assert-Condition ((Get-FileHash -LiteralPath $path).Hash -ceq $protected[$path]) "Changed protected file $path"
            [IO.File]::Delete($path)
        }
    } else {
        foreach ($path in $legacyLinks) { Assert-Absent $path }
        Assert-Condition ($updated.DesktopStamp -ceq $registration.DesktopStamp -and
            ($case -eq 'deleted' -or $updated.MenuStamp -ceq $registration.MenuStamp)) 'Migration changed shortcut stamp'
    }
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
    Invoke-CheckedUninstall
    $linkMask = 3
    Write-Output "PASS legacy shortcut migration $case"
}

if ($Precheck) {
    for ($i = 0; $i -lt $OrderCases.Count; $i++) {
        if ($i -gt 0 -and $i -eq ($OrderCases.Count - 1)) {
            # Try a newer setup against malformed installed versions on an older core.
            try {
                foreach ($suffix in '0.1','08.1','65535.1','8.','8.0','8.01','8.65535','8.1.1','8.１','8.-1') {
                    Set-ItemProperty $key DisplayVersion "0.2.7-rc.$suffix"
                    Invoke-Setup "$InputDir/order$i.exe" $arguments 3 "invalid-$suffix"
                }
            } finally {
                Set-ItemProperty $key DisplayVersion $OrderCases[$installed]
            }
        }
        $reject = $i -gt 0 -and (Get-InstallerOrder $OrderCases[$i]) -lt (Get-InstallerOrder $OrderCases[$installed])
        Invoke-Setup "$InputDir/order$i.exe" $arguments $(if ($reject) { 3 } else { 0 }) "order-$i"
        if (!$i) { [IO.File]::WriteAllText($sentinel,'keep') }
        if (!$reject) { $installed = $i }
        Test-Installation $InputDir $OrderCases[$installed] "$(20000001 + $installed)"
    }
    if ($OrderCases) { Invoke-CheckedUninstall }
    foreach ($item in (@($root,$defaultRoot,$firstSibling) + $links)) { Assert-Absent $item }
    return
}

# Only inspect visible controls of the launched installer. WM_GETTEXT works
# across processes for the directory edit. Post the button notification so modal errors cannot block polling.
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
    public static void Choose(uint id, IntPtr h, int control, bool wanted, bool initial) {
        if(control<1201 || control>1203 || !Mine(h,id) || Class(h)!="Button" ||
           GetDlgCtrlID(h)!=control || !IsWindowEnabled(h))
            throw new Exception("Invalid checkbox "+control);
        IntPtr state;
        if(SendMessageTimeout(h,0xF0,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           state!=(IntPtr)(initial?1:0)) throw new Exception("Unexpected checkbox state "+control);
        if(!initial && !wanted) return;
        if(!initial) throw new Exception("Unexpected request to enable "+control);
        if(!wanted && (!Mine(h,id) || GetDlgCtrlID(h)!=control ||
           SendMessageTimeout(h,0xF5,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           !Mine(h,id) || GetDlgCtrlID(h)!=control ||
           SendMessageTimeout(h,0xF0,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           state!=IntPtr.Zero)) throw new Exception("Cannot clear "+control);
    }
    [DllImport("user32")] static extern IntPtr GetParent(IntPtr h);
    public static void DismissError(uint id, IntPtr dialog, IntPtr h) {
        if(!Mine(dialog,id) || !Mine(h,id) || Class(h)!="Button" || GetParent(h)!=dialog ||
           !IsWindowEnabled(dialog) || !IsWindowEnabled(h) ||
           !PostMessage(dialog,0x111,(IntPtr)GetDlgCtrlID(h),h))
            throw new Exception("Cannot dismiss rejection");
    }
    public static void CloseAbort(uint id, IntPtr dialog, IntPtr next, IntPtr cancel) {
        if(!Mine(dialog,id) || !Mine(next,id) || !Mine(cancel,id) ||
           GetParent(next)!=dialog || GetParent(cancel)!=dialog ||
           Class(next)!="Button" || Class(cancel)!="Button" ||
           GetDlgCtrlID(next)!=1 || GetDlgCtrlID(cancel)!=2 ||
           !IsWindowEnabled(dialog) || IsWindowEnabled(next) || !IsWindowEnabled(cancel) ||
           !PostMessage(dialog,0x111,(IntPtr)2,cancel)) throw new Exception("Cannot close Abort page");
    }
    public static void Click(uint id, IntPtr dialog, IntPtr h) {
        if(!Mine(h,id) || Class(h)!="Button" || GetDlgCtrlID(h)!=1 || !IsWindowEnabled(h)
            || !Mine(dialog,id) || GetParent(h)!=dialog || !IsWindowEnabled(dialog)
            // WM_COMMAND, IDOK and BN_CLICKED. BM_CLICK can fail on an inactive desktop.
            || !PostMessage(dialog,0x111,(IntPtr)1,h)) throw new Exception("Cannot click wizard button");
    }
}
'@

function Invoke-Wizard($ExpectedRoot, [switch]$Custom, $Package = $UpgradeSetup,
    [string]$InitialRoot = '', [int]$InitialMask = 3, [switch]$Existing,
    [switch]$Migration, [switch]$ParentInput, [ValidateSet('none','locked','helper','hardlink','owner','missing','changed')]$Failure = 'none') {
    $typedPath = if ($ParentInput) { Split-Path $ExpectedRoot -Parent } else { $ExpectedRoot }
    $confirmed = $false
    $held = $null
    $linked = $false
    $altered = $false
    $expectedExit = 0
    $proc = Start-Process -FilePath (Resolve-Path -LiteralPath $Package).Path -PassThru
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
                $okButtons = @()
                $cancel = [IntPtr]::Zero
                $checks = @{}
                $edit = ''
                $labels = @([InstallerUI]::Read($proc.Id,$dialog))
                foreach ($control in [InstallerUI]::Windows($proc.Id,$dialog)) {
                    $kind = [InstallerUI]::Class($control)
                    if ($kind -notin 'Static','Button','Edit') { continue }
                    $value = [InstallerUI]::Read($proc.Id,$control)
                    if ($value) { $labels += $value }
                    if ($kind -eq 'Button') {
                        $id = [InstallerUI]::GetDlgCtrlID($control)
                        if ($value.Replace('&','') -match '^(OK|确定)$') { $okButtons += $control }
                        if ($id -eq 2) { $cancel = $control }
                        if ($id -in 1201,1202,1203) { $checks.Add($id,$control) }
                    }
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
                    if ($ParentInput -and !$confirmed -and $stage -eq 'shortcuts' -and
                        $details.Contains('确认安装到以下位置') -and $details.Contains($ExpectedRoot)) {
                        [InstallerUI]::Click($proc.Id,$dialog,$button)
                        $confirmed = $true
                        break
                    }
                    if ($stage -eq 'install' -and $Failure -ne 'none') {
                        Assert-Condition ($dialogs.Length -eq 2 -and $dialogs -contains $wizard -and
                            $dialog -ne $wizard -and ![InstallerUI]::IsWindowEnabled($wizard)) 'Unexpected rejection windows'
                        if (!$okButtons.Count) { continue }
                        Assert-Condition ($okButtons.Count -eq 1) 'Ambiguous rejection buttons'
                        $button = $okButtons[0]
                        Write-Host "Rejection button ID=$([InstallerUI]::GetDlgCtrlID($button))"
                        $pattern = if ($Failure -eq 'owner') { 'Owner.*不匹配' }
                        elseif ($Failure -eq 'missing') { '无法读取安装登记' }
                        elseif ($Failure -eq 'changed') { '登记.*(变化|更改|改变|变更|变动)' } else { '安装未完成|占用|锁定|无法迁移|迁移失败' }
                        Assert-Condition ($details -match $pattern -and $details -notmatch '更改或无法读取') "Wrong failure for $Failure"
                        Write-Host "GUI rejected $Failure controls=$details"
                        $expectedExit = 1
                        $rejection = $dialog
                        $stage = 'failed'
                        [InstallerUI]::DismissError($proc.Id,$dialog,$button)
                        break
                    }
                    if ($stage -eq 'failed' -and $dialog -eq $rejection) { continue }
                    throw "Unexpected installer dialog failure=$Failure button=$button"
                }
                if ($stage -eq 'failed') {
                    if ($dialog -ne $wizard -or $dialogs.Length -ne 1 -or $dialog -eq $rejection -or
                        !$button.ToInt64() -or !$cancel.ToInt64() -or ![InstallerUI]::IsWindowEnabled($wizard) -or
                        [InstallerUI]::IsWindowEnabled($button) -or ![InstallerUI]::IsWindowEnabled($cancel)) { continue }
                    [InstallerUI]::CloseAbort($proc.Id,$wizard,$button,$cancel)
                    Write-Host "Abort page ID2 posted wizard=$wizard controls=$details"
                    $stage = 'exit'
                    break
                }
                if (!$button.ToInt64() -or ![InstallerUI]::IsWindowEnabled($dialog) -or
                    ![InstallerUI]::IsWindowEnabled($button)) { continue }
                if ($stage -eq 'welcome' -and $caption -match '下一步' -and $details -match '欢迎') {
                    $wizard = $dialog
                    Write-Output 'GUI welcome -> Next'
                    $stage = 'directory'
                } elseif ($stage -eq 'directory' -and $caption -match '下一步' -and $edit) {
                    if (!$edited -and $InitialRoot) {
                        Assert-Condition ($edit -ceq $InitialRoot) "Unexpected suggestion $edit expected=$InitialRoot"
                    }
                    if ($Migration -and !$edited) {
                        Assert-Condition ($details -match '迁移|移至|移到|更名|改名') "Missing migration explanation"
                        if ($Custom) { [InstallerUI]::SetDirectory($proc.Id,$editHandle,$root) }
                    }
                    if ($Custom -and ($Migration -or $edit -cne $typedPath) -and !$edited) {
                        if ($InitialRoot -and ($Existing -or $Migration)) {
                            [InstallerUI]::SetDirectory($proc.Id,$editHandle,'')
                        }
                        Write-Output "GUI changing directory from=$edit to=$typedPath"
                        [InstallerUI]::SetDirectory($proc.Id,$editHandle,$typedPath)
                        $edited = $true
                        continue
                    }
                    if ($Custom) { Assert-Condition $edited 'Directory was never edited' }
                    Assert-Condition ($edit -ceq $typedPath) "Unexpected input $edit expected=$typedPath"
                    $actual = $ExpectedRoot
                    Write-Output "GUI directory=$actual"
                    if ($Existing) { Assert-PlainDirectory $ExpectedRoot } else { Assert-Absent $ExpectedRoot }
                    $stage = 'shortcuts'
                } elseif ($stage -eq 'shortcuts' -and $caption -match '^安装' -and $checks[1201] -and $checks[1202]) {
                    if ($ParentInput) { Assert-Condition $confirmed 'Missing completed path confirmation' }
                    [InstallerUI]::Choose($proc.Id,$checks[1201],1201,[bool]($linkMask -band 1),[bool]($InitialMask -band 1))
                    [InstallerUI]::Choose($proc.Id,$checks[1202],1202,[bool]($linkMask -band 2),[bool]($InitialMask -band 2))
                    if ($Failure -eq 'helper') {
                        $held = [IO.File]::Open("$root\Update-$UpgradeSequence.exe",'Open','Read','Read')
                    } elseif ($Failure -eq 'hardlink') {
                        $external = Join-Path $migrationBase "external-$token.exe"
                        Assert-Absent $external
                        $originalHash = (Get-FileHash -LiteralPath $app).Hash
                        New-Item -ItemType HardLink -Path $external -Target $app | Out-Null
                        $linked = $true
                    } elseif ($Failure -eq 'locked') {
                        $held = [IO.File]::Open($app,'Open','Read','Read')
                    } elseif ($Failure -in 'changed','owner','missing') {
                        $fixtureEntry = Get-ItemProperty $key
                        Assert-Condition ($fixtureEntry.InstallLocation -ceq $root -and
                            $fixtureEntry.Owner -ceq 'LolHelper.Archive.1' -and $root -ceq "$migrationParent\LolHelper") 'Unexpected fixture'
                        $field = if ($Failure -eq 'owner') { 'Owner' } else { 'InstallLocation' }
                        $fake = if ($Failure -eq 'owner') { "foreign-$token" } else { "$root-$token" }
                        if ($Failure -eq 'missing') {
                            Remove-ItemProperty -LiteralPath $key -Name $field
                        } else {
                            Set-ItemProperty -LiteralPath $key -Name $field -Value $fake
                        }
                        $altered = $true
                    }
                    $stage = 'install'
                } elseif ($stage -eq 'install' -and $caption -match '^完成') {
                    if (!$checks[1203]) { continue }
                    [InstallerUI]::Choose($proc.Id,$checks[1203],1203,$false,$true)
                    Assert-Condition (Test-Path -LiteralPath "$actual\LolHelper.exe" -PathType Leaf) 'Missing installed launcher'
                    Write-Output 'GUI finish -> Finish'
                    $stage = 'exit'
                } else {
                    if (!$wizard.ToInt64() -and $caption -match '确定|OK') { throw 'Installer startup error' }
                    continue
                }
                [InstallerUI]::Click($proc.Id,$dialog,$button)
            }
        }
        Assert-Condition (($stage -eq 'exit' -or $stage -eq 'failed') -and
            ($Failure -eq 'none') -eq ($expectedExit -eq 0) -and $proc.ExitCode -eq $expectedExit) "Unexpected exit $($proc.ExitCode)"
        if ($expectedExit) { Write-Output "PASS GUI $Failure exit=1"; return }
        Write-Output "PASS GUI shortcut defaults mask=$linkMask launch checked then cancelled exit=0 target=$actual"
        $script:root = $actual
    } catch {
        throw "GUI stage=$stage pid=$($proc.Id) target=$actual controls=[$details] error=$_"
    } finally {
        if (!$proc.HasExited) { $proc.Kill(); [void]$proc.WaitForExit(5000) }
        $proc.Dispose()
        if ($held) { $held.Dispose() }
        if ($linked) {
            try {
                Assert-Condition ((Get-Item -LiteralPath $external).LinkType -eq 'HardLink' -and
                    (Get-FileHash -LiteralPath $external).Hash -eq $originalHash) 'External file changed'
            } finally { [IO.File]::Delete($external) }
        }
        if ($altered) {
            $current = Get-ItemProperty $key
            $other = if ($field -eq 'Owner') { 'InstallLocation' } else { 'Owner' }
            Assert-Condition ($current.$other -ceq $fixtureEntry.$other -and
                $current.BuildSeq -ceq $fixtureEntry.BuildSeq -and $current.UninstallString -ceq $fixtureEntry.UninstallString -and
                $(if ($Failure -eq 'missing') { $null -eq $current.PSObject.Properties[$field] }
                  else { $current.$field -ceq $fake })) 'Fixture changed during refusal'
            Set-ItemProperty -LiteralPath $key -Name $field -Value $fixtureEntry.$field
        }
    }
}

function Test-ReleaseLayout {
    try {
        Assert-Condition ($UpgradeVersion -and $UpgradeVersion -ceq $env:LOLHELPER_GH_VERSION) "Unexpected release version $UpgradeVersion"
        Assert-Condition ($UpgradeSequence -and $UpgradeSequence -ceq $env:LOLHELPER_GH_SEQUENCE) "Unexpected release sequence $UpgradeSequence"
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
        $seq = (Get-ItemProperty $key).BuildSeq
        $start = [Diagnostics.ProcessStartInfo]::new("$root\Update-$seq\Update.exe",'--check-installation')
        $start.WorkingDirectory = $root
        $start.UseShellExecute = $false
        $start.RedirectStandardOutput = $true
        $proc = [Diagnostics.Process]::Start($start)
        try {
            $bytes = [IO.MemoryStream]::new()
            $read = $proc.StandardOutput.BaseStream.CopyToAsync($bytes)
            Assert-Condition ($proc.WaitForExit(30000) -and $read.Wait(1000)) "Helper timeout pid=$($proc.Id)"
            $hex = [BitConverter]::ToString($bytes.ToArray())
            Assert-Condition ($proc.ExitCode -eq 0 -and $hex -cin '4F-4B-0A','4F-4B-0D-0A') "Helper exit=$($proc.ExitCode) stdoutHex=$hex"
        } finally { $proc.Dispose() }
        Write-Output "PASS --check-installation OK release=$UpgradeVersion seq=$seq target=$root"
    } catch {
        Get-ItemProperty -LiteralPath $key -ErrorAction Continue |
            Select-Object Owner,InstallLocation,DisplayVersion,BuildSeq,UpdateSeq,PendingUpdateSeq,UninstallString |
            ConvertTo-Json -Compress | Write-Host
        foreach ($path in (@($root,$launcher,$app,$uninstaller) + @(Get-ChildItem -LiteralPath $root -Filter 'Update-*.exe' -Force -ErrorAction Continue | ForEach-Object FullName))) {
            $acl = Get-Acl -LiteralPath $path -ErrorAction Continue
            $item = Get-Item -LiteralPath $path -Force -ErrorAction Continue
            Write-Host "layout path=$path size=$($item.Length) owner=$($acl.Owner) ACL=$($acl.Sddl)"
        }
        throw
    }
}

function Invoke-ReleaseCloseDialog($proc, $hwnd, $timer) {
    # Use inbox Windows PowerShell for the .NET Framework UIAutomation assemblies.
    # Bound even a hung provider by the original shared deadline.
    $driver = {
        param([int]$ownerId, [long]$handle)
        $ErrorActionPreference = 'Stop'
        Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
        $target = [Diagnostics.Process]::GetProcessById($ownerId)
        $handlePtr = [IntPtr]$handle
        $scope = [Windows.Automation.TreeScope]::Descendants
        function Match-Control($kind, $label) {
            [Windows.Automation.AndCondition]::new(
                [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,$kind),
                [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$label))
        }
        function Assert-Main {
            $target.Refresh()
            if ($target.HasExited -or $target.MainWindowHandle -ne $handlePtr -or
                $target.MainWindowTitle -cne 'HexScope · 海克斯大乱斗') { throw 'Lost release window' }
        }
        function Assert-Visible($element) {
            $state = $element.Current
            if ($state.ProcessId -ne $ownerId -or !$state.IsEnabled -or $state.IsOffscreen -or
                $state.BoundingRectangle.IsEmpty -or $state.BoundingRectangle.Width -le 0 -or
                $state.BoundingRectangle.Height -le 0) { throw 'Unexpected UIA owner or visibility' }
        }
        # cpui exposes a virtual Window and Buttons, with literal Chinese names on all locales.
        $dialog = Match-Control ([Windows.Automation.ControlType]::Window) '关闭 HexScope'
        foreach ($action in '取消','reopen','退出应用') {
            do {
                Start-Sleep -Milliseconds 100
                Assert-Main
                $main = [Windows.Automation.AutomationElement]::FromHandle($handlePtr)
                # AccessKit sets bounds on controls but leaves the root rectangle empty.
                if ($main.Current.ProcessId -ne $ownerId) { throw 'Unexpected UIA root owner' }
                $matchesFound = $main.FindAll($scope,$dialog)
                if ($matchesFound.Count -gt 1) { throw 'Ambiguous close dialog' }
            } until ($matchesFound.Count -eq [int]($action -cne 'reopen'))
            if ($action -ceq 'reopen') {
                Assert-Main
                if (!$target.CloseMainWindow()) { throw 'Second WM_CLOSE failed' }
                continue
            }
            $panel = $matchesFound[0]
            Assert-Visible $panel
            $buttons = @{}
            foreach ($name in '最小化到托盘','退出应用','取消') {
                $condition = Match-Control ([Windows.Automation.ControlType]::Button) $name
                $items = $panel.FindAll($scope,$condition)
                if ($items.Count -ne 1) { throw "Unexpected close button count for $name" }
                Assert-Visible $items[0]
                $buttons[$name] = $items[0]
            }
            $invoke = $buttons[$action].GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
            Assert-Main
            Assert-Visible $buttons[$action]
            $invoke.Invoke()
        }
    }
    $command = "& {$driver} $($proc.Id) $($hwnd.ToInt64())"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
    $info = [Diagnostics.ProcessStartInfo]::new("$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe")
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.Arguments = "-NoProfile -NonInteractive -EncodedCommand $encoded"
    $helper = [Diagnostics.Process]::Start($info)
    try {
        if (!$helper.WaitForExit([Math]::Max(0L,45000L-$timer.ElapsedMilliseconds))) {
            $helper.Kill() # Only the UIA client, never the product.
            throw 'Close dialog UIA timeout'
        }
        Assert-Condition ($helper.ExitCode -eq 0) "Close dialog UIA failed exit=$($helper.ExitCode)"
    } finally { $helper.Dispose() }
}
function Test-ReleaseWindow {
    # dirs uses Windows known folders even when the child overrides its environment.
    foreach ($folder in 'LocalApplicationData','ApplicationData') {
        Assert-Absent (Join-Path ([Environment]::GetFolderPath($folder)) 'lolhelper')
    }
    Assert-Condition (!(Get-Process -Name app,LolHelper,LeagueClient,LeagueClientUx,RiotClientServices,'League of Legends' -ErrorAction SilentlyContinue)) 'Expected blank runner'
    $temp = Join-Path $env:RUNNER_TEMP ("LolHelper-" + [guid]::NewGuid().ToString('N'))
    Assert-Absent $temp
    $start = [Diagnostics.ProcessStartInfo]::new($app)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $root
    foreach ($var in 'LOCALAPPDATA','APPDATA') {
        $start.Environment[$var] = [IO.Directory]::CreateDirectory("$temp\$var").FullName
    }
    [void]$start.Environment.Remove('LOL_LOCKFILE')
    $start.Environment['LOLHELPER_SKIP_UPDATE_ONCE'] = '1'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $proc = [Diagnostics.Process]::Start($start)
    $hwnd = [IntPtr]::Zero
    try {
        try {
            do {
                Start-Sleep -Milliseconds 150
                $proc.Refresh()
                if ($proc.HasExited) { throw "Early app exit=$($proc.ExitCode)" }
                $hwnd = $proc.MainWindowHandle
                if ($hwnd -ne [IntPtr]::Zero -and $proc.MainWindowTitle -ceq 'HexScope · 海克斯大乱斗' -and
                    [ProductIcons]::Ready($hwnd,$proc.Id,$app)) { break }
                Assert-Condition ($timer.ElapsedMilliseconds -lt 40000) "WM_GETICON timeout title=$($proc.MainWindowTitle)"
            } while ($true)
        } finally {
            if (!$proc.HasExited -and [ProductIcons]::Owned($hwnd,$proc.Id)) {
                Assert-Condition ($proc.MainWindowHandle -eq $hwnd -and $proc.CloseMainWindow()) 'WM_CLOSE failed'
                Invoke-ReleaseCloseDialog $proc $hwnd $timer
                Assert-Condition ($proc.WaitForExit([Math]::Max(0L,45000L-$timer.ElapsedMilliseconds))) 'WM_CLOSE timeout'
            }
        }
        Assert-Condition ($proc.HasExited -and $proc.ExitCode -eq 0 -and $timer.ElapsedMilliseconds -le 45000) "Unexpected app exit=$($proc.ExitCode)"
        Write-Output "PASS WM_GETICON BIG SMALL resource=1 WM_CLOSE pid=$($proc.Id) app=$app"
    } catch {
        Write-Host "window pid=$($proc.Id) hwnd=$hwnd elapsed=$($timer.Elapsed) app=$app"
        throw
    } finally { $proc.Dispose() }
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
# Exercise the release wizard at both recommended paths, then use the CI
# previous wrapper for every mask (bit 0 desktop, bit 1 Start menu).
foreach ($scenario in 'default','empty',3,2,1,0) {
    $previous = $scenario -is [int]
    $empty = !$previous -and $scenario -eq 'empty'
    $linkMask = if ($previous) { $scenario } else { 3 }
    Assert-Clean
    Assert-Absent $defaultRoot
    Assert-Absent $firstSibling
    $expectedRoot = $defaultRoot
    if ($empty) {
        New-Item -ItemType Directory -Path $defaultRoot | Out-Null
        $stamp = [IO.Directory]::GetLastWriteTimeUtc($defaultRoot)
        $expectedRoot = $firstSibling
    }
    if ($previous) {
        Invoke-Wizard $expectedRoot -Package $Setup
    } else {
        Invoke-Wizard $expectedRoot
    }
    Assert-PlainDirectory $root
    $launcher = Join-Path $root 'LolHelper.exe'
    $notice = Join-Path $root 'NOTICE.txt'
    $app = Join-Path $root 'app.exe'
    $uninstaller = Join-Path $root 'Uninstall.exe'
    $sentinel = Join-Path $root 'unrelated.txt'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $pendingSeq = ''
    if ($previous) {
        Test-Installation $InputDir $Version $Sequence
        Invoke-Setup $Setup '/S' 0 "registered-repair-mask-$linkMask"
        Test-Installation $InputDir $Version $Sequence
        if ($linkMask -eq 0) {
            # Reproduce pre-helper registration only on this verified fixture.
            Assert-PlainDirectory $root
            Assert-Condition ((Get-ItemProperty $key).Owner -ceq 'LolHelper.Archive.1') 'Unexpected owner'
            [IO.File]::Delete("$root\Update-$Sequence.exe")
            [IO.File]::Delete("$root\Update-$Sequence\Update.exe")
            [IO.Directory]::Delete("$root\Update-$Sequence",$false)
            Remove-ItemProperty -LiteralPath $key -Name 'UpdateSeq','PendingUpdateSeq','FixedUpdateSeq','PendingFixedSeq'
        }
        if ($linkMask -eq 1 -and [uint64]$Sequence -lt [uint64]$UpgradeSequence) {
            # Leave a pending previous helper for uninstall instead of repair.
            $pendingSeq = $Sequence
            $lock = [IO.File]::Open("$root\Update-$Sequence\Update.exe",'Open','Read','Read')
            try {
                Invoke-Setup $UpgradeSetup '/S' 0 "locked-upgrade-mask-$linkMask"
                Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq $Sequence -and
                    (Get-FileHash "$root\Update-$Sequence\Update.exe").Hash -eq
                    (Get-FileHash "$InputDir\LolHelper.exe").Hash) 'Running helper was replaced'
            } finally { $lock.Dispose() }
            # Pending files have been staged when the active image blocks repair.
            $lock = [IO.File]::Open("$root\Update-$UpgradeSequence\Update.exe",'Open','Read','Read')
            try { Invoke-Setup $UpgradeSetup '/S' 1 locked-fixed-rollback } finally { $lock.Dispose() }
            Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq $Sequence -and
                (Get-FileHash "$root\Update-$Sequence\Update.exe").Hash -eq
                (Get-FileHash "$InputDir\LolHelper.exe").Hash) 'Rollback lost pending helper'
        } else {
            Invoke-Setup $UpgradeSetup '/S' 0 "upgrade-mask-$linkMask"
        }
    }
    if (!$previous -and !$empty) {
        Test-ReleaseLayout
        Test-ReleaseWindow
    } else {
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence $pendingSeq
    }
    if ($previous) {
        Write-Output "PASS GUI and silent repair/upgrade mask=$linkMask legacyWithoutHelper=$($linkMask -eq 0) seq=$Sequence->$UpgradeSequence"
    }
    if ($empty) { Assert-EmptyUnchanged $defaultRoot $stamp }
    Invoke-CheckedUninstall
    if ($pendingSeq) { Write-Output "PASS uninstall removed pending Update-$pendingSeq.exe" }
    Assert-Absent $firstSibling
    if ($empty) {
        Assert-EmptyUnchanged $defaultRoot $stamp
        [IO.Directory]::Delete($defaultRoot,$false)
    }
    Assert-Absent $defaultRoot
    Write-Output "PASS GUI install and uninstall existingEmpty=$empty target=$root"
}

$linkMask = 3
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
    Invoke-Setup $UpgradeSetup "/S /D=$fixture" 1 "conflict-$case"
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

# Require the cross-drive fixture for the release check.
Assert-Clean
Assert-Absent $defaultRoot
$systemRoot = [IO.Path]::GetPathRoot($env:SystemRoot)
$drives = [IO.DriveInfo]::GetDrives() | Where-Object {
    $_.Name -eq 'D:\' -and $_.Name -ne $systemRoot -and $_.DriveType -eq 'Fixed' -and $_.IsReady
}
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
Assert-Condition $base 'No writable fixed D: drive for custom GUI test'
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
$expectedRoot = Join-Path $parentDir 'HexScope'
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
Test-ReleaseLayout
$registration = Get-ItemProperty $key
Assert-Condition ($registration.Owner -ceq 'LolHelper.Archive.1') 'Incorrect custom install owner'
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $UpgradeSetup '/S' 0 "custom-repair"
Assert-Outside
Assert-PlainDirectory $root
Test-Installation $UpgradeInputDir $UpgradeVersion $registration.BuildSeq
Invoke-InstalledOcr unicode-repair
Assert-Condition ((Get-ItemProperty $key).Owner -ceq $registration.Owner) 'Repair changed owner'
Invoke-CheckedUninstall
Assert-Clean
Assert-Outside
Assert-Absent $expectedRoot
Write-Output "PASS GUI custom install, registered repair and uninstall target=$root"

# Repeat with just the Chinese parent and check the expanded confirmation.
Invoke-Wizard $expectedRoot -Custom -ParentInput
Assert-Outside
Assert-PlainDirectory $root
Assert-Absent $sentinel
[IO.File]::WriteAllText($sentinel,'keep')
Test-ReleaseLayout
Invoke-CheckedUninstall
Assert-Clean
Assert-Outside
Assert-Absent $expectedRoot

# The leaf is absent and valid. Only its parent is a junction.
$aliasPath = Join-Path $base 'redirect'
New-Item -ItemType Junction -Path $aliasPath -Target $parentDir | Out-Null
$stamp = [IO.Directory]::GetLastWriteTimeUtc($parentDir)
Invoke-Setup $UpgradeSetup "/S /D=$aliasPath\LolHelper" 1 junction-parent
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

# Always isolate the screenshot layout below a new GUID, never a real Program Files.
$token = [guid]::NewGuid().ToString('N')
$migrationBase = $null
foreach ($letter in 'E:\','D:\') {
    $volume = [IO.DriveInfo]::GetDrives() | Where-Object {
        $_.Name -eq $letter -and $_.Name -ne $systemRoot -and $_.DriveType -eq 'Fixed' -and $_.IsReady
    }
    if (!$volume) { continue }
    Assert-PlainDirectory $letter
    $candidate = Join-Path $letter "GameTools-CI-$token"
    Assert-Absent $candidate
    try { New-Item -ItemType Directory -Path $candidate | Out-Null }
    catch { Write-Host "Cannot create $candidate error=$_"; continue }
    $migrationBase = $candidate
    break
}
Assert-Condition $migrationBase 'No writable E: or D: migration volume'
Assert-PlainDirectory $migrationBase
$migrationParent = Join-Path $migrationBase 'Program Files'
New-Item -ItemType Directory -Path $migrationParent | Out-Null
Assert-PlainDirectory $migrationParent

function Set-FixtureRoot($Path) {
    Assert-PlainDirectory $Path
    $script:root = $Path
    $script:launcher = Join-Path $Path 'LolHelper.exe'
    $script:notice = Join-Path $Path 'NOTICE.txt'
    $script:app = Join-Path $Path 'app.exe'
    $script:uninstaller = Join-Path $Path 'Uninstall.exe'
    $script:sentinel = Join-Path $Path 'unrelated.txt'
}
function Assert-OldSentinel($Path) {
    Assert-PlainDirectory $Path
    Assert-Condition ([IO.Directory]::GetFileSystemEntries($Path).Length -eq 1 -and
        [IO.File]::ReadAllText("$Path\unrelated.txt") -ceq 'keep') "Old payload or damaged sentinel at $Path"
}

foreach ($suffix in '','-CI-2') {
    Assert-Clean
    $old = Join-Path $migrationParent "LolHelper$suffix"
    $new = Join-Path $migrationParent "HexScope$suffix"
    Write-Host "Migration fixture from=$old to=$new"
    Assert-Absent $old
    Assert-Absent $new
    New-Item -ItemType Directory -Path $old | Out-Null
    Set-FixtureRoot $old
    [IO.File]::WriteAllText($sentinel,'keep')
    Invoke-Setup $UpgradeSetup "/S /D=$old" 1 unregistered-legacy
    Assert-Clean
    Assert-OldSentinel $old
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($old,$false)
    foreach ($nested in "$old\HexScope","$new\LolHelper","$new\HexScope") {
        Invoke-Setup $UpgradeSetup "/S /D=$nested" 1 nested-product
        Assert-Clean
        Assert-Absent $old
        Assert-Absent $new
    }
    if (!$suffix) {
        foreach ($leaf in 'LolHelper','HexScope') {
            foreach ($tail in @('-', '-bad.name', ('-' + ('x' * 64)))) {
                $invalid = Join-Path $migrationParent "$leaf$tail"
                Invoke-Setup $UpgradeSetup "/S /D=$invalid" 1 invalid-suffix
                Assert-Clean
                Assert-Absent $invalid
                Assert-Absent $old
                Assert-Absent $new
            }
        }
    }
    $linkMask = 3
    Invoke-Setup $UpgradeSetup "/S /D=$old" 0 legacy-location
    Set-FixtureRoot $old
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    Test-ReleaseLayout
    Invoke-Setup $UpgradeSetup '/S' 0 silent-keep-location
    Test-ReleaseLayout
    Invoke-Setup $UpgradeSetup "/S /D=$new" 1 silent-move
    Test-ReleaseLayout
    Assert-Absent $new

    # Keep the original path when occupied and deselect one shortcut for the next wizard.
    $linkMask = if ($suffix) { 2 } else { 1 }
    $occupied = $new
    if ($suffix) {
        $occupied = Join-Path $migrationBase 'junction-target'
        New-Item -ItemType Directory -Path $occupied | Out-Null
        New-Item -ItemType Junction -Path $new -Target $occupied | Out-Null
    } else {
        New-Item -ItemType Directory -Path $new | Out-Null
    }
    $stamp = [IO.Directory]::GetLastWriteTimeUtc($occupied)
    Invoke-Wizard $old -Existing
    Test-ReleaseLayout
    Assert-EmptyUnchanged $occupied $stamp
    if ($suffix) {
        $junction = Get-Item -LiteralPath $new -Force
        Assert-Condition ($junction.LinkType -eq 'Junction' -and $junction.LinkTarget -eq $occupied) 'Changed migration junction'
        [IO.Directory]::Delete($new,$false)
    }
    [IO.Directory]::Delete($occupied,$false)
    Assert-Absent $new
    if (!$suffix) {
        Invoke-Wizard $old -InitialRoot $new -Custom -Existing -InitialMask $linkMask
        Test-ReleaseLayout
        foreach ($failureCase in 'changed','locked','helper','owner','missing','hardlink') {
            $protectedFiles = @(Get-ChildItem -LiteralPath $old -Force -File | ForEach-Object FullName) + $links[$linkMask - 1]
            $baseline = Get-FileHash -LiteralPath $protectedFiles
            Write-Host "Inject $failureCase immediately before Install"
            Invoke-Wizard $new -Migration -InitialMask $linkMask -Failure $failureCase
            Assert-Absent $new
            foreach ($saved in $baseline) {
                Assert-Condition ((Get-FileHash -LiteralPath $saved.Path).Hash -eq $saved.Hash) "Changed after $failureCase $($saved.Path)"
            }
            Test-ReleaseLayout
        }
    }
    Invoke-Wizard $new -Migration -InitialRoot $new -InitialMask $linkMask -Custom:(!$suffix)
    Assert-OldSentinel $old
    Set-FixtureRoot $new
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    Test-ReleaseLayout
    Invoke-Wizard $new -Existing -InitialMask $linkMask
    Test-ReleaseLayout
    Invoke-Setup $UpgradeSetup '/S' 0 migrated-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Assert-OldSentinel $old
    [IO.File]::Delete("$old\unrelated.txt")
    [IO.Directory]::Delete($old,$false)
    Write-Output "PASS migration, repair and uninstall target=$new mask=$linkMask"
}
# Full hosted verification only. The synthetic wrappers above never substitute for this release.
$hostOS = Get-CimInstance -ClassName Win32_OperatingSystem -Property Caption,Version,ProductType
Write-Host "Hosted verification OS=$($hostOS.Caption) version=$($hostOS.Version) sequence=$UpgradeSequence"
Assert-Condition ($env:RUNNER_ENVIRONMENT -ceq 'github-hosted' -and $env:RUNNER_OS -ceq 'Windows' -and
    $hostOS.ProductType -eq 3 -and $hostOS.Caption -match 'Windows Server 2025\b' -and
    ([version]$hostOS.Version).Build -eq 26100 -and [uint64]$UpgradeSequence -gt 12000001) 'Expected windows-2025 and a newer sequence'
Assert-Clean
foreach ($link in ($links + $legacyLinks)) { Assert-Absent $link }
$old = Join-Path $migrationParent 'LolHelper'
$new = Join-Path $migrationParent 'HexScope'
Assert-Absent $old
Assert-Absent $new
$linkMask = 3
$tempDir = [IO.Directory]::CreateTempSubdirectory('HexScope-v024-').FullName
$fixture = Join-Path $tempDir 'setup.exe'
try {
    Assert-PlainDirectory $tempDir
    Assert-Absent $fixture
    if ($V024Setup) {
        Assert-Condition ($V024Setup -match '^[A-Za-z]:\\' -and
            [IO.DriveInfo]::new([IO.Path]::GetPathRoot($V024Setup)).DriveType -eq 'Fixed') 'Expected absolute local path'
        $sourceFile = Get-Item -LiteralPath $V024Setup
        Assert-Condition ($sourceFile -is [IO.FileInfo] -and !$sourceFile.LinkType) 'Expected local v0.2.4 file'
        [IO.File]::Copy($sourceFile.FullName,$fixture,$false)
    } else {
        $url = 'https://github.com/LeaWron/HexScope/releases/download/v0.2.4/HexScope-Setup-x64.exe'
        $client = [Net.Http.HttpClient]::new()
        try {
            $bytes = $client.GetByteArrayAsync($url).GetAwaiter().GetResult()
            [IO.File]::WriteAllBytes($fixture,$bytes)
        } finally { $client.Dispose() }
    }
    $pin = '57a999e36987fbf987d9058f9cb5aa558cfff6f4ae47864d5dc3ea9362ca5e46'
    $guard = [IO.File]::Open($fixture,'Open','Read','Read')
    try {
        Assert-Condition ($guard.Length -eq 8575968 -and
            (Get-FileHash -InputStream $guard -Algorithm SHA256).Hash -eq $pin) 'Invalid v0.2.4 installer'
        Invoke-Setup $fixture "/S /D=$old" 0 official-v024
    } finally { $guard.Dispose() }
} finally {
    [IO.File]::Delete($fixture)
    [IO.Directory]::Delete($tempDir,$false)
}
Set-FixtureRoot $old
$entry024 = Get-ItemProperty -LiteralPath $key
Assert-Condition ($entry024.Owner -ceq 'LolHelper.Archive.1' -and $entry024.InstallLocation -ceq $old -and
    $entry024.DisplayVersion -ceq '0.2.4' -and $entry024.DisplayName -ceq 'HexScope' -and
    $entry024.UninstallString -ceq ('"' + $uninstaller + '"') -and $entry024.BuildSeq -ceq '12000001' -and
    $entry024.UpdateSeq -ceq '12000001' -and $entry024.PendingUpdateSeq -ceq '') 'Unexpected original v0.2.4 registration'
foreach ($file in (@($launcher,$app,$notice,$uninstaller,"$old\LolHelper.ico") + $links)) {
    Assert-Condition (Test-Path -LiteralPath $file -PathType Leaf) "Missing original v0.2.4 file $file"
}
Assert-Condition ((Get-FileHash "$old\Update-12000001.exe").Hash -eq (Get-FileHash $launcher).Hash) 'Invalid original helper'
Assert-Absent $new
Assert-Absent $sentinel
[IO.File]::WriteAllText($sentinel,'keep')
Invoke-Wizard $new -Migration -InitialRoot $new
Assert-OldSentinel $old
Set-FixtureRoot $new
Assert-Absent $sentinel
[IO.File]::WriteAllText($sentinel,'keep')
Test-ReleaseLayout
Invoke-CheckedUninstall
Assert-Clean
Assert-Absent $new
Assert-OldSentinel $old
[IO.File]::Delete("$old\unrelated.txt")
[IO.Directory]::Delete($old,$false)
Write-Output "PASS official v0.2.4 seq=12000001 sha256=$pin -> GUI $UpgradeVersion seq=$UpgradeSequence migration and uninstall"

Assert-Condition ([uint64]$UpgradeSequence -gt 18000001) 'Expected newer sequence than v0.2.6'
Assert-Clean
Assert-Absent $new
function Install-PinnedRelease($Release, $Label, $Length, $pin) {
    $tempDir = [IO.Directory]::CreateTempSubdirectory("HexScope-$Label-").FullName
    $fixture = Join-Path $tempDir 'setup.exe'
    try {
        Assert-PlainDirectory $tempDir
        Assert-Absent $fixture
        $url = "https://github.com/LeaWron/HexScope/releases/download/v$Release/HexScope-Setup-x64.exe"
        $client = [Net.Http.HttpClient]::new()
        try {
            $client.Timeout = [TimeSpan]::FromSeconds(60)
            $bytes = $client.GetByteArrayAsync($url).GetAwaiter().GetResult()
            [IO.File]::WriteAllBytes($fixture,$bytes)
        } finally { $client.Dispose() }
        $guard = [IO.File]::Open($fixture,'Open','Read','Read')
        try {
            Assert-Condition ($guard.Length -eq $Length -and
                (Get-FileHash -InputStream $guard -Algorithm SHA256).Hash -eq $pin) "Invalid v$Release installer"
            Invoke-Setup $fixture "/S /D=$new" 0 "official-$Label"
        } finally { $guard.Dispose() }
    } finally {
        [IO.File]::Delete($fixture)
        [IO.Directory]::Delete($tempDir,$false)
    }
}
Install-PinnedRelease '0.2.6' v026 8733648 '680f40d48bbbaa1b72e222a3f1ea84a34b80915d0342156914d07a6a2ae3510f'
Set-FixtureRoot $new
$entry026 = Get-ItemProperty -LiteralPath $key
Assert-Condition ($entry026.Owner -ceq 'LolHelper.Archive.1' -and $entry026.InstallLocation -ceq $new -and
    $entry026.DisplayVersion -ceq '0.2.6' -and $entry026.DisplayName -ceq 'HexScope' -and
    $entry026.UninstallString -ceq ('"' + $uninstaller + '"') -and $entry026.BuildSeq -ceq '18000001' -and
    $entry026.UpdateSeq -ceq '18000001' -and $entry026.PendingUpdateSeq -ceq '' -and
    !$entry026.FixedUpdateSeq) 'Unexpected original v0.2.6 registration'
$legacyHelper = Join-Path $root 'Update-18000001.exe'
Assert-Absent "$root\Update-18000001"
$legacyHash = (Get-FileHash -LiteralPath $launcher).Hash
Assert-Condition ((Get-FileHash -LiteralPath $legacyHelper).Hash -eq $legacyHash) 'Invalid v0.2.6 helper'
# Synthetic cache sentinel only in the newly installed disposable directory.
$sentinel = Join-Path $root 'history.db'
Assert-Absent $sentinel
[IO.File]::WriteAllText($sentinel,'keep')
$lock = [IO.File]::Open($legacyHelper,'Open','Read','Read')
try {
    Invoke-Setup $UpgradeSetup '/S' 0 locked-v026-upgrade
    Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '18000001' $legacyHash
    Assert-Condition (!(Get-ItemProperty $key).PendingFixedSeq) 'Unexpected pending fixed helper'
} finally { $lock.Dispose() }
Invoke-Setup $UpgradeSetup '/S' 0 v026-repair
Assert-Absent $legacyHelper
Test-ReleaseLayout
Invoke-CheckedUninstall
Assert-Clean
Assert-Absent $new
Write-Output 'PASS official v0.2.6 locked Update-18000001.exe upgrade, cache sentinel, repair and uninstall'

if ([uint64]$UpgradeSequence -gt 19000001) {
    Install-PinnedRelease '0.2.7' v027 8819113 '81945b8557fb05f086ecf9f8603b5b11ac138b9569eaefbc25993d91fa0d5476'
    Set-FixtureRoot $new
    $entry027 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry027.Owner -ceq 'LolHelper.Archive.1' -and $entry027.InstallLocation -ceq $new -and
        $entry027.DisplayVersion -ceq '0.2.7' -and $entry027.BuildSeq -ceq '19000001' -and
        $entry027.UpdateSeq -ceq '19000001' -and $entry027.FixedUpdateSeq -ceq '19000001' -and
        !$entry027.PendingUpdateSeq -and !$entry027.PendingFixedSeq) 'Unexpected original v0.2.7 registration'
    $fixedHelper = Join-Path $root 'Update-19000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.7 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v027-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '19000001') 'Lost locked v0.2.7 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '19000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v027-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.7 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 20000001) {
    Install-PinnedRelease '0.2.8-rc.1' v028rc1 8891366 '2a6c570ef0e45fd22b5ccf5cac8df00b8307451d7f960f723386cb56aec82bcd'
    Set-FixtureRoot $new
    $entry028rc1 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc1.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc1.InstallLocation -ceq $new -and
        $entry028rc1.DisplayVersion -ceq '0.2.8-rc.1' -and $entry028rc1.BuildSeq -ceq '20000001' -and
        $entry028rc1.UpdateSeq -ceq '20000001' -and $entry028rc1.FixedUpdateSeq -ceq '20000001' -and
        !$entry028rc1.PendingUpdateSeq -and !$entry028rc1.PendingFixedSeq) 'Unexpected original v0.2.8-rc.1 registration'
    $fixedHelper = Join-Path $root 'Update-20000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.1 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc1-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '20000001') 'Lost locked v0.2.8-rc.1 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '20000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc1-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.1 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 21000001) {
    Install-PinnedRelease '0.2.8-rc.2' v028rc2 8915084 'ed049937fdbb6b83079f992711f260ee489cb749d544568b26bfa0c2cf6d8fba'
    Set-FixtureRoot $new
    $entry028rc2 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc2.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc2.InstallLocation -ceq $new -and
        $entry028rc2.DisplayVersion -ceq '0.2.8-rc.2' -and $entry028rc2.BuildSeq -ceq '21000001' -and
        $entry028rc2.UpdateSeq -ceq '21000001' -and $entry028rc2.FixedUpdateSeq -ceq '21000001' -and
        !$entry028rc2.PendingUpdateSeq -and !$entry028rc2.PendingFixedSeq) 'Unexpected original v0.2.8-rc.2 registration'
    $fixedHelper = Join-Path $root 'Update-21000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.2 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc2-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '21000001') 'Lost locked v0.2.8-rc.2 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '21000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc2-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.2 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 23000001) {
    Install-PinnedRelease '0.2.8-rc.3' v028rc3 8917091 '86ee62938019525cd2eb132ab1f1647ea072573d7f57da185cffb810c3e6d61d'
    Set-FixtureRoot $new
    $entry028rc3 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc3.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc3.InstallLocation -ceq $new -and
        $entry028rc3.DisplayVersion -ceq '0.2.8-rc.3' -and $entry028rc3.BuildSeq -ceq '23000001' -and
        $entry028rc3.UpdateSeq -ceq '23000001' -and $entry028rc3.FixedUpdateSeq -ceq '23000001' -and
        !$entry028rc3.PendingUpdateSeq -and !$entry028rc3.PendingFixedSeq) 'Unexpected original v0.2.8-rc.3 registration'
    $fixedHelper = Join-Path $root 'Update-23000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.3 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc3-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '23000001') 'Lost locked v0.2.8-rc.3 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '23000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc3-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.3 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 24000001) {
    Install-PinnedRelease '0.2.8-rc.4' v028rc4 8918418 '83f0587199c49e9d7bb0200f97e5dccaff704bcdbef6776e64cc2687653331d6'
    Set-FixtureRoot $new
    $entry028rc4 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc4.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc4.InstallLocation -ceq $new -and
        $entry028rc4.DisplayVersion -ceq '0.2.8-rc.4' -and $entry028rc4.BuildSeq -ceq '24000001' -and
        $entry028rc4.UpdateSeq -ceq '24000001' -and $entry028rc4.FixedUpdateSeq -ceq '24000001' -and
        !$entry028rc4.PendingUpdateSeq -and !$entry028rc4.PendingFixedSeq) 'Unexpected original v0.2.8-rc.4 registration'
    $fixedHelper = Join-Path $root 'Update-24000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.4 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc4-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '24000001') 'Lost locked v0.2.8-rc.4 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '24000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc4-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.4 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 25000001) {
    Install-PinnedRelease '0.2.8-rc.5' v028rc5 8945364 '841a8d10a477216a35e0e99d375e5105a09896050e238e7d4124e5ca344f1195'
    Set-FixtureRoot $new
    $entry028rc5 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc5.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc5.InstallLocation -ceq $new -and
        $entry028rc5.DisplayVersion -ceq '0.2.8-rc.5' -and $entry028rc5.BuildSeq -ceq '25000001' -and
        $entry028rc5.UpdateSeq -ceq '25000001' -and $entry028rc5.FixedUpdateSeq -ceq '25000001' -and
        !$entry028rc5.PendingUpdateSeq -and !$entry028rc5.PendingFixedSeq) 'Unexpected original v0.2.8-rc.5 registration'
    $fixedHelper = Join-Path $root 'Update-25000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.5 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc5-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '25000001') 'Lost locked v0.2.8-rc.5 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '25000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc5-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.5 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 26000001) {
    Install-PinnedRelease '0.2.8-rc.6' v028rc6 8954568 'fec45d12d99c36f2aff135d18d88477df79541b3318cdf67d32dcd9e0ea6d3d5'
    Set-FixtureRoot $new
    $entry028rc6 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc6.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc6.InstallLocation -ceq $new -and
        $entry028rc6.DisplayVersion -ceq '0.2.8-rc.6' -and $entry028rc6.BuildSeq -ceq '26000001' -and
        $entry028rc6.UpdateSeq -ceq '26000001' -and $entry028rc6.FixedUpdateSeq -ceq '26000001' -and
        !$entry028rc6.PendingUpdateSeq -and !$entry028rc6.PendingFixedSeq) 'Unexpected original v0.2.8-rc.6 registration'
    $fixedHelper = Join-Path $root 'Update-26000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.6 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc6-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '26000001') 'Lost locked v0.2.8-rc.6 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '26000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc6-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.6 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 27000001) {
    Install-PinnedRelease '0.2.8-rc.7' v028rc7 8963109 'ac2baef71e83ff30158008bbfa59cf27e1fd69bcb74805a1dcd4026e74c6b2a2'
    Set-FixtureRoot $new
    $entry028rc7 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc7.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc7.InstallLocation -ceq $new -and
        $entry028rc7.DisplayVersion -ceq '0.2.8-rc.7' -and $entry028rc7.BuildSeq -ceq '27000001' -and
        $entry028rc7.UpdateSeq -ceq '27000001' -and $entry028rc7.FixedUpdateSeq -ceq '27000001' -and
        !$entry028rc7.PendingUpdateSeq -and !$entry028rc7.PendingFixedSeq) 'Unexpected original v0.2.8-rc.7 registration'
    $fixedHelper = Join-Path $root 'Update-27000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.7 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc7-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '27000001') 'Lost locked v0.2.8-rc.7 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '27000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc7-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.7 locked Update.exe in-place upgrade, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 30000001) {
    Install-PinnedRelease '0.2.8-rc.8' v028rc8 8981396 '3d5159727493c9eedcd1cae684a62fd32e67641f399f645256d09cba23de1d57'
    Set-FixtureRoot $new
    $entry028rc8 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028rc8.Owner -ceq 'LolHelper.Archive.1' -and $entry028rc8.InstallLocation -ceq $new -and
        $entry028rc8.DisplayVersion -ceq '0.2.8-rc.8' -and $entry028rc8.BuildSeq -ceq '30000001' -and
        $entry028rc8.UpdateSeq -ceq '30000001' -and $entry028rc8.FixedUpdateSeq -ceq '30000001' -and
        !$entry028rc8.PendingUpdateSeq -and !$entry028rc8.PendingFixedSeq) 'Unexpected original v0.2.8-rc.8 registration'
    $fixedHelper = Join-Path $root 'Update-30000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8-rc.8 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028rc8-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '30000001') 'Lost locked v0.2.8-rc.8 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '30000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-Setup $UpgradeSetup '/S' 0 v028rc8-repair
    Test-ReleaseLayout
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8-rc.8 locked Update.exe in-place upgrade, repair and uninstall'
}

# Windows #31 (run 51951877763, attempt 1): 31 * 1000000 + 1 = 31000001.
if ([uint64]$UpgradeSequence -gt 31000001) {
    Install-PinnedRelease '0.2.8' v028stable 8981478 '0d56e712a24949b3605ac1280d8dd2785a6e987adf6309a2ddf7277062aa9627'
    Set-FixtureRoot $new
    $entry028stable = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry028stable.Owner -ceq 'LolHelper.Archive.1' -and $entry028stable.InstallLocation -ceq $new -and
        $entry028stable.DisplayVersion -ceq '0.2.8' -and $entry028stable.BuildSeq -ceq '31000001' -and
        $entry028stable.UpdateSeq -ceq '31000001' -and $entry028stable.FixedUpdateSeq -ceq '31000001' -and
        !$entry028stable.PendingUpdateSeq -and !$entry028stable.PendingFixedSeq) 'Unexpected original v0.2.8 registration'
    $fixedHelper = Join-Path $root 'Update-31000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.2.8 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v028stable-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '31000001') 'Lost locked v0.2.8 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '31000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v028stable-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v028stable-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v028stable-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.2.8 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 32000001) {
    Install-PinnedRelease '0.3.0-rc.2' v030rc2 29045876 'ba38cabfcc9b71b6fb05bc81a51cb362936a4f19c842824d69b088d0404ff89b'
    Set-FixtureRoot $new
    $entry030rc2 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc2.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc2.InstallLocation -ceq $new -and
        $entry030rc2.DisplayVersion -ceq '0.3.0-rc.2' -and $entry030rc2.BuildSeq -ceq '32000001' -and
        $entry030rc2.UpdateSeq -ceq '32000001' -and $entry030rc2.FixedUpdateSeq -ceq '32000001' -and
        !$entry030rc2.PendingUpdateSeq -and !$entry030rc2.PendingFixedSeq) 'Unexpected original v0.3.0-rc.2 registration'
    $fixedHelper = Join-Path $root 'Update-32000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.2 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc2-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '32000001') 'Lost locked v0.3.0-rc.2 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '32000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc2-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc2-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc2-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.2 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 33000001) {
    Install-PinnedRelease '0.3.0-rc.3' v030rc3 29320953 '3b3aada4d66ac1bf9fcebdc5ed1c7c4ba099b2049e1f688fcfc2980dcb19f274'
    Set-FixtureRoot $new
    $entry030rc3 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc3.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc3.InstallLocation -ceq $new -and
        $entry030rc3.DisplayVersion -ceq '0.3.0-rc.3' -and $entry030rc3.BuildSeq -ceq '33000001' -and
        $entry030rc3.UpdateSeq -ceq '33000001' -and $entry030rc3.FixedUpdateSeq -ceq '33000001' -and
        !$entry030rc3.PendingUpdateSeq -and !$entry030rc3.PendingFixedSeq) 'Unexpected original v0.3.0-rc.3 registration'
    $fixedHelper = Join-Path $root 'Update-33000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.3 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc3-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '33000001') 'Lost locked v0.3.0-rc.3 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '33000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc3-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc3-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc3-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.3 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 34000001) {
    Install-PinnedRelease '0.3.0-rc.4' v030rc4 29324960 'c3fd62b7eabe4a5f03cf6060da86423b2b898b02fe5017793ada9aa160a302ea'
    Set-FixtureRoot $new
    $entry030rc4 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc4.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc4.InstallLocation -ceq $new -and
        $entry030rc4.DisplayVersion -ceq '0.3.0-rc.4' -and $entry030rc4.BuildSeq -ceq '34000001' -and
        $entry030rc4.UpdateSeq -ceq '34000001' -and $entry030rc4.FixedUpdateSeq -ceq '34000001' -and
        !$entry030rc4.PendingUpdateSeq -and !$entry030rc4.PendingFixedSeq) 'Unexpected original v0.3.0-rc.4 registration'
    $fixedHelper = Join-Path $root 'Update-34000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.4 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc4-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '34000001') 'Lost locked v0.3.0-rc.4 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '34000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc4-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc4-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc4-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.4 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 39000001) {
    Install-PinnedRelease '0.3.0-rc.5' v030rc5 29521768 '7059c47d907cb62bc878f00eefee4b7b4469ff3d937d99a26be644d8143bbc44'
    Set-FixtureRoot $new
    $entry030rc5 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc5.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc5.InstallLocation -ceq $new -and
        $entry030rc5.DisplayVersion -ceq '0.3.0-rc.5' -and $entry030rc5.BuildSeq -ceq '39000001' -and
        $entry030rc5.UpdateSeq -ceq '39000001' -and $entry030rc5.FixedUpdateSeq -ceq '39000001' -and
        !$entry030rc5.PendingUpdateSeq -and !$entry030rc5.PendingFixedSeq) 'Unexpected original v0.3.0-rc.5 registration'
    $fixedHelper = Join-Path $root 'Update-39000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.5 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc5-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '39000001') 'Lost locked v0.3.0-rc.5 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '39000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc5-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc5-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc5-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.5 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

if ([uint64]$UpgradeSequence -gt 40000001) {
    Install-PinnedRelease '0.3.0-rc.6' v030rc6 29633538 '1308b00108b18fe90db329b952e85cc530d03733f240b061a2e2507acf7648e0'
    Set-FixtureRoot $new
    $entry030rc6 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc6.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc6.InstallLocation -ceq $new -and
        $entry030rc6.DisplayVersion -ceq '0.3.0-rc.6' -and $entry030rc6.BuildSeq -ceq '40000001' -and
        $entry030rc6.UpdateSeq -ceq '40000001' -and $entry030rc6.FixedUpdateSeq -ceq '40000001' -and
        !$entry030rc6.PendingUpdateSeq -and !$entry030rc6.PendingFixedSeq) 'Unexpected original v0.3.0-rc.6 registration'
    $fixedHelper = Join-Path $root 'Update-40000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.6 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc6-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '40000001') 'Lost locked v0.3.0-rc.6 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '40000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc6-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc6-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc6-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.6 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}
if ([uint64]$UpgradeSequence -gt 41000001) {
    Install-PinnedRelease '0.3.0-rc.7' v030rc7 30206971 '8881ee14b8e0a794b3c01e7a25e1a6fae5f8139f3207cccfe449d28d2b87180c'
    Set-FixtureRoot $new
    $entry030rc7 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc7.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc7.InstallLocation -ceq $new -and
        $entry030rc7.DisplayVersion -ceq '0.3.0-rc.7' -and $entry030rc7.BuildSeq -ceq '41000001' -and
        $entry030rc7.UpdateSeq -ceq '41000001' -and $entry030rc7.FixedUpdateSeq -ceq '41000001' -and
        !$entry030rc7.PendingUpdateSeq -and !$entry030rc7.PendingFixedSeq) 'Unexpected original v0.3.0-rc.7 registration'
    $fixedHelper = Join-Path $root 'Update-41000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.7 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc7-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '41000001') 'Lost locked v0.3.0-rc.7 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '41000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc7-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc7-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc7-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.7 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}
if ([uint64]$UpgradeSequence -gt 42000001) {
    Install-PinnedRelease '0.3.0-rc.8' v030rc8 30329630 '9846be5591e5fe5570305e95babc4d3af6d9db81a391e833302ba7fe290e32a1'
    Set-FixtureRoot $new
    $entry030rc8 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc8.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc8.InstallLocation -ceq $new -and
        $entry030rc8.DisplayVersion -ceq '0.3.0-rc.8' -and $entry030rc8.BuildSeq -ceq '42000001' -and
        $entry030rc8.UpdateSeq -ceq '42000001' -and $entry030rc8.FixedUpdateSeq -ceq '42000001' -and
        !$entry030rc8.PendingUpdateSeq -and !$entry030rc8.PendingFixedSeq) 'Unexpected original v0.3.0-rc.8 registration'
    $fixedHelper = Join-Path $root 'Update-42000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.8 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc8-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '42000001') 'Lost locked v0.3.0-rc.8 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '42000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc8-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc8-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc8-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.8 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}
if ([uint64]$UpgradeSequence -gt 47000001) {
    Install-PinnedRelease '0.3.0-rc.9' v030rc9 30492430 '29805520518deb7ee4b20e329674c710a5a846bee9ae9aef97c62f5c1c87b055'
    Set-FixtureRoot $new
    $entry030rc9 = Get-ItemProperty -LiteralPath $key
    Assert-Condition ($entry030rc9.Owner -ceq 'LolHelper.Archive.1' -and $entry030rc9.InstallLocation -ceq $new -and
        $entry030rc9.DisplayVersion -ceq '0.3.0-rc.9' -and $entry030rc9.BuildSeq -ceq '47000001' -and
        $entry030rc9.UpdateSeq -ceq '47000001' -and $entry030rc9.FixedUpdateSeq -ceq '47000001' -and
        !$entry030rc9.PendingUpdateSeq -and !$entry030rc9.PendingFixedSeq) 'Unexpected original v0.3.0-rc.9 registration'
    $fixedHelper = Join-Path $root 'Update-47000001\Update.exe'
    $originalHash = (Get-FileHash -LiteralPath $launcher).Hash
    Assert-Condition ((Get-FileHash -LiteralPath $fixedHelper).Hash -eq $originalHash) 'Invalid v0.3.0-rc.9 helper'
    $sentinel = Join-Path $root 'history.db'
    Assert-Absent $sentinel
    [IO.File]::WriteAllText($sentinel,'keep')
    $lock = [IO.File]::Open($fixedHelper,'Open','Read','Read')
    try {
        Invoke-Setup $UpgradeSetup '/S' 0 locked-v030rc9-upgrade
        Assert-Condition ((Get-ItemProperty $key).PendingFixedSeq -ceq '47000001') 'Lost locked v0.3.0-rc.9 helper'
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence '47000001' $originalHash
    } finally { $lock.Dispose() }
    Invoke-InstalledOcr v030rc9-upgrade
    Invoke-Setup $UpgradeSetup '/S' 0 v030rc9-repair
    Test-ReleaseLayout
    Invoke-InstalledOcr v030rc9-repair
    Invoke-CheckedUninstall
    Assert-Clean
    Assert-Absent $new
    Write-Output 'PASS official v0.3.0-rc.9 locked Update.exe in-place upgrade, OCR, repair and uninstall'
}

[IO.Directory]::Delete($migrationParent,$false)
[IO.Directory]::Delete($migrationBase,$false)
