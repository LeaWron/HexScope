[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$InputDir,
    [string]$Version = '0.2.4',
    [string]$UpgradeSetup = $Setup,
    [string]$UpgradeInputDir = $InputDir,
    [string]$UpgradeVersion = $Version,
    [string]$Sequence,
    [string]$UpgradeSequence,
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
function Test-ProductIcons {
    foreach ($file in $launcher,$app) {
        [ProductIcons]::Verify($file,"$PSScriptRoot\LolHelper.ico")
        Write-Output "PASS embedded product icon group 16/32 $file"
    }
}
$linkMask = 3
function Test-Installation($Source, $Expected, $ExpectedSeq, [string]$Pending = '') {
    $entry = Get-ItemProperty $key
    Assert-Condition ($entry.BuildSeq -cmatch '^[0-9]+$' -and (!$ExpectedSeq -or $entry.BuildSeq -ceq $ExpectedSeq)) 'Unexpected sequence'
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Existing data changed'
    Assert-Condition ($entry.InstallLocation -eq $root -and $entry.DisplayName -eq $name -and
        $entry.DisplayVersion -eq $Expected -and $entry.UninstallString -eq ('"' + $uninstaller + '"') -and
        $entry.Publisher -eq 'HexScope Project' -and (Test-Path $uninstaller)) 'Invalid uninstall registration'
    Assert-Condition ($entry.Owner -ceq 'LolHelper.Archive.1' -and $entry.DisplayIcon -eq "$root\LolHelper.ico" -and
        (Get-FileHash "$root\LolHelper.ico").Hash -eq (Get-FileHash "$PSScriptRoot\LolHelper.ico").Hash) 'Owner or icon mismatch'
    foreach ($field in 'BuildSeq','UpdateSeq','PendingUpdateSeq') {
        Assert-Condition ((Get-Item $key).GetValueKind($field) -eq 'String') "Expected REG_SZ $field"
    }
    Assert-Condition ($entry.UpdateSeq -ceq $entry.BuildSeq -and $entry.PendingUpdateSeq -ceq $Pending) 'Unexpected helper registration'
    $helpers = @("Update-$($entry.BuildSeq).exe")
    if ($Pending) { $helpers += "Update-$Pending.exe" }
    $files = [IO.Directory]::GetFileSystemEntries($root,'Update-*.exe')
    Assert-Condition ($files.Length -eq $helpers.Count) "Unexpected helper inventory $files"
    foreach ($helper in $helpers) {
        $path = Join-Path $root $helper
        $reference = if ($helper -ceq $helpers[0]) { $launcher } else { Join-Path $InputDir 'LolHelper.exe' }
        Assert-Condition ($files -ccontains $path -and ([int][IO.File]::GetAttributes($path) -band 0x410) -eq 0 -and
            (Get-FileHash -LiteralPath $path).Hash -eq (Get-FileHash -LiteralPath $reference).Hash) "Invalid helper $path"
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
        Assert-Condition ($item.IsLink -and $destination -eq $launcher) "Invalid link $link -> $destination (expected $launcher)"
    }
    Assert-Condition ($entry.NoticeOwned -eq '1' -and (Get-FileHash $notice).Hash -eq $noticeHash) 'NOTICE mismatch'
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
$defaultRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'LolHelper'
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
$Sequence = (Get-ItemProperty $key).BuildSeq
# Prove that a same-build repair actually replaces a damaged file.
[IO.File]::WriteAllText($notice,'damaged')
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $Setup $arguments 0 repair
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
$UpgradeSequence = (Get-ItemProperty $key).BuildSeq
if (!$Precheck) { Test-ProductIcons }
Write-Output "PASS Update-$UpgradeSequence.exe hash and cleanup"
if ([version]$Version -lt [version]$UpgradeVersion -or [uint64]$Sequence -lt [uint64]$UpgradeSequence) {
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
    try { Invoke-Setup $copy "/S _?=$root" 0 uninstall } finally { [IO.File]::Delete($copy) }
    foreach ($item in (@($key,$notice,$launcher,$app,$uninstaller,"$root\LolHelper.ico","$root\.lh-stage") + $links)) {
        Assert-Condition (!(Test-Path $item)) "Uninstall residue $item"
    }
    Assert-Condition ([IO.File]::ReadAllText($sentinel) -ceq 'keep') 'Uninstall changed sentinel'
    Assert-Condition ([IO.Directory]::GetFileSystemEntries($root,'Update-*.exe').Length -eq 0) 'Uninstall left helper'
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($root,$false)
}
Invoke-CheckedUninstall
Write-Output 'PASS install, same-build repair, locked upgrade rollback, upgrade and uninstall'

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
    public static void Choose(uint id, IntPtr h, int control, bool wanted) {
        if(control<1201 || control>1203 || !Mine(h,id) || Class(h)!="Button" ||
           GetDlgCtrlID(h)!=control || !IsWindowEnabled(h))
            throw new Exception("Invalid checkbox "+control);
        IntPtr state;
        if(SendMessageTimeout(h,0xF0,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           state!=(IntPtr)1) throw new Exception("Expected checked "+control);
        if(!wanted && (!Mine(h,id) || GetDlgCtrlID(h)!=control ||
           SendMessageTimeout(h,0xF5,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           !Mine(h,id) || GetDlgCtrlID(h)!=control ||
           SendMessageTimeout(h,0xF0,IntPtr.Zero,(string)null,2,1000,out state)==IntPtr.Zero ||
           state!=IntPtr.Zero)) throw new Exception("Cannot clear "+control);
    }
    [DllImport("user32")] static extern IntPtr GetParent(IntPtr h);
    public static void Click(uint id, IntPtr dialog, IntPtr h) {
        if(!Mine(h,id) || Class(h)!="Button" || GetDlgCtrlID(h)!=1 || !IsWindowEnabled(h)
            || !Mine(dialog,id) || GetParent(h)!=dialog || !IsWindowEnabled(dialog)
            // WM_COMMAND, IDOK and BN_CLICKED. BM_CLICK can fail on an inactive desktop.
            || !PostMessage(dialog,0x111,(IntPtr)1,h)) throw new Exception("Cannot click wizard button");
    }
}
'@

function Invoke-Wizard($ExpectedRoot, [switch]$Custom, $Package = $UpgradeSetup) {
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
                    throw 'Unexpected installer dialog'
                }
                if (!$button.ToInt64() -or ![InstallerUI]::IsWindowEnabled($dialog) -or
                    ![InstallerUI]::IsWindowEnabled($button)) { continue }
                if ($stage -eq 'welcome' -and $caption -match '下一步' -and $details -match '欢迎') {
                    $wizard = $dialog
                    Write-Output 'GUI welcome -> Next'
                    $stage = 'directory'
                } elseif ($stage -eq 'directory' -and $caption -match '下一步' -and $edit) {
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
                    $stage = 'shortcuts'
                } elseif ($stage -eq 'shortcuts' -and $caption -match '^安装' -and $checks[1201] -and $checks[1202]) {
                    [InstallerUI]::Choose($proc.Id,$checks[1201],1201,[bool]($linkMask -band 1))
                    [InstallerUI]::Choose($proc.Id,$checks[1202],1202,[bool]($linkMask -band 2))
                    $stage = 'install'
                    Write-Output 'GUI clicking Install'
                } elseif ($stage -eq 'install' -and $caption -match '^完成') {
                    if (!$checks[1203]) { continue }
                    [InstallerUI]::Choose($proc.Id,$checks[1203],1203,$false)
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
        Assert-Condition ($stage -eq 'exit' -and $proc.ExitCode -eq 0) "Unexpected exit $($proc.ExitCode)"
        Write-Output "PASS GUI shortcut defaults mask=$linkMask launch checked then cancelled exit=0 target=$actual"
        $script:root = $actual
    } catch {
        throw "GUI stage=$stage pid=$($proc.Id) target=$actual controls=[$details] error=$_"
    } finally {
        if (!$proc.HasExited) { $proc.Kill() }
        $proc.Dispose()
    }
}

function Test-ReleaseLayout {
    try {
        Assert-Condition ($UpgradeVersion -and $UpgradeVersion -ceq $env:LOLHELPER_GH_VERSION) "Unexpected release version $UpgradeVersion"
        Assert-Condition ($UpgradeSequence -and $UpgradeSequence -ceq $env:LOLHELPER_GH_SEQUENCE) "Unexpected release sequence $UpgradeSequence"
        Test-Installation $UpgradeInputDir $UpgradeVersion $UpgradeSequence
        $seq = (Get-ItemProperty $key).BuildSeq
        $start = [Diagnostics.ProcessStartInfo]::new("$root\Update-$seq.exe",'--check-installation')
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
            Remove-ItemProperty -LiteralPath $key -Name 'UpdateSeq','PendingUpdateSeq'
        }
        if ($linkMask -eq 1 -and [uint64]$Sequence -lt [uint64]$UpgradeSequence) {
            # Leave a pending previous helper for uninstall instead of repair.
            $pendingSeq = $Sequence
            $lock = [IO.File]::Open("$root\Update-$Sequence.exe",'Open','Read','Read')
            try { Invoke-Setup $UpgradeSetup '/S' 0 "locked-upgrade-mask-$linkMask" } finally { $lock.Dispose() }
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
Test-ReleaseLayout
$registration = Get-ItemProperty $key
Assert-Condition ($registration.Owner -ceq 'LolHelper.Archive.1') 'Incorrect custom install owner'
[IO.File]::WriteAllText($launcher,'damaged')
Invoke-Setup $UpgradeSetup '/S' 0 "custom-repair"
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
