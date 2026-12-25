Unicode true
!include MUI2.nsh
!include x64.nsh
!include LogicLib.nsh
AllowSkipFiles off
!define PRODUCT "峡谷档案（LolHelper）"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LolHelper.Archive.x64"
!define LINK "${PRODUCT}.lnk"
!define MUI_ICON "LolHelper.ico"
!define MUI_UNICON "LolHelper.ico"
Name "${PRODUCT}"
OutFile "${OUTPUT_FILE}"
; Leave INSTDIR empty until .onInit unless NSIS supplied /D=.
RequestExecutionLevel admin
ManifestSupportedOS all
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "CompanyName" "LolHelper Project"
VIAddVersionKey "LegalCopyright" "Copyright LolHelper contributors"
VIAddVersionKey "FileDescription" "${PRODUCT} 安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION} (build ${BUILD_SEQ})"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
!insertmacro MUI_PAGE_WELCOME
Var targetHandle
Var explicitPath
Var choice
Var parent
Var commitPath
Var suggestionRoot
!define MUI_DIRECTORYPAGE_VARIABLE $choice
!define MUI_DIRECTORYPAGE_VERIFYONLEAVE
!define MUI_DIRECTORYPAGE_TEXT_TOP "可选 D 盘等本地固定磁盘。选择盘根或父目录后会补上 LolHelper，确认位置后再安装。升级沿用原位置。"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryLeave
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Var previous
Var moved
Var placed
Var desktopMade
Var menuMade
Var oldVersion
Var oldSeq
Var ownsNotice

Var root64
Var registered
Var reason
Var recommended
Var created

!macro initialize prefix callback
Function ${callback}
  SetRegView 64
  SetShellVarContext all
  ${IfNot} ${RunningX64}
    SetErrorLevel 1
    Abort
  ${EndIf}
  ; Read the native view even in the x86 installer.
  ClearErrors
  ReadRegStr $root64 HKLM "Software\Microsoft\Windows\CurrentVersion" "ProgramFilesDir"
  IfErrors badRoot
  StrCmp $root64 "" badRoot
  System::Call 'kernel32::GetFileAttributesW(w "$root64") i.r0'
  IntOp $0 $0 & 0x410
  IntCmp $0 16 rootOK badRoot badRoot
badRoot:
  MessageBox MB_ICONSTOP "无法访问系统的 64 位程序目录。$\r$\n$root64" /SD IDOK
  SetErrorLevel 1
  Abort
rootOK:
  Call ${prefix}Registration
  IfErrors 0 loaded
  MessageBox MB_ICONSTOP "无法核实原安装信息。$\r$\n$registered" /SD IDOK
  SetErrorLevel 1
  Abort
loaded:
  StrCpy $previous $registered
!if "${prefix}" == ""
  ; NSIS consumes /D= before .onInit. Recover the original tail before
  ; any filename cleanup and fail closed on an oversized command line.
  System::Call 'kernel32::GetCommandLineW() p.r0'
  System::Call 'kernel32::lstrlenW(p r0) i.r1'
  IntCmp $1 ${NSIS_MAX_STRLEN} badArgs +1 badArgs
  System::Call 'shlwapi::StrStrW(p r0, w " /D=") p.r1'
  StrCmp $1 0 implicit
  System::Call 'kernel32::lstrcpynW(w .r2, p r1, i ${NSIS_MAX_STRLEN})'
  StrCpy $explicitPath 1
  StrCpy $choice $2 "" 4
  StrCmp $choice "" badArgs
  Goto initialized
badArgs:
  MessageBox MB_ICONSTOP "安装参数过长或 /D= 路径为空。" /SD IDOK
  SetErrorLevel 1
  Abort
implicit:
  StrCmp $INSTDIR "" 0 ready
  StrCpy $INSTDIR $previous
  StrCmp $previous "" 0 ready
  StrCpy $INSTDIR "$root64\LolHelper"
  StrCpy $suggestionRoot $root64
  IfSilent ready
  Call Recommend
  StrCmp $recommended "" ready
  StrCpy $INSTDIR $recommended
ready:
  StrCpy $choice $INSTDIR
initialized:
!else
  StrCpy $choice $INSTDIR
!endif
  ClearErrors
FunctionEnd

Function ${prefix}Registration
  StrCpy $registered ""
  StrCpy $ownsNotice ""
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000002, w "${KEY}", i 0, i 0x20119, *p .r1) i.r0'
  StrCmp $0 2 ok
  StrCmp $0 0 0 bad
  System::Call 'advapi32::RegCloseKey(p r1)'
  ReadRegStr $ownsNotice HKLM "${KEY}" "NoticeOwned"
  ClearErrors
  ReadRegStr $registered HKLM "${KEY}" "InstallLocation"
  ReadRegStr $0 HKLM "${KEY}" "Owner"
  IfErrors bad
  StrCmp $registered "" bad
  StrCmp $0 "LolHelper.Archive.1" ok
bad:
  SetErrors
  Return
ok:
  ClearErrors
FunctionEnd

Function ${prefix}Validate
  StrCpy $reason "安装登记信息已更改或无法读取，请重新运行安装程序。"
  Call ${prefix}Registration
  IfErrors invalid
  StrCmp $registered $previous 0 invalid
  StrCpy $suggestionRoot ""
  StrCpy $reason "请选择本地固定盘的绝对路径，长度不超过 210 个字符。"
  StrLen $0 $choice
  IntCmp $0 210 +1 +1 invalid
  StrCpy $0 $choice 2 1
  StrCmpS $0 ":\" 0 invalid
  StrCpy $0 $choice 1
  System::Call 'kernel32::FindStringOrdinal(i 0x400000,w "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",i -1,w r0,i 1,i 0) i.r1'
  StrCmp $1 -1 invalid
  StrCpy $0 $choice 3
  System::Call 'kernel32::GetDriveTypeW(w r0) i.r1'
  StrCmp $1 3 0 invalid
  StrCpy $1 $choice 2
  System::Call 'kernel32::QueryDosDeviceW(w r1, w .r2, i ${NSIS_MAX_STRLEN}) i.r3'
  StrCmp $3 0 invalid
  StrCpy $2 $2 8
  StrCmp $2 "\Device\" 0 invalid
  StrCpy $reason "磁盘必须支持文件访问权限（如 NTFS）。"
  System::Call 'kernel32::GetVolumeInformationW(w r0,p 0,i 0,p 0,p 0,*i .r2,p 0,i 0) i.r1'
  StrCmp $1 1 0 invalid
  IntOp $2 $2 & 8
  StrCmp $2 8 0 invalid
  StrCpy $reason "路径含无效字符、保留名称、空目录名或相对路径。"
  StrCpy $0 $choice 1 -1
  StrCmpS $0 "\" 0 +2
  StrCpy $choice $choice -1
  StrCpy $parent $choice 2
  StrCpy $R0 $choice "" 3
  StrCmp $R0 "" appendLeaf
component:
  StrCpy $R1 ""
character:
  StrCpy $0 $R0 1
  StrCmp $0 "" endComponent
  StrCpy $R0 $R0 "" 1
  StrCmpS $0 "\" separator
  StrCpy $2 '$\"<>:/|?*'
  System::Call 'kernel32::FindStringOrdinal(i 0x400000,w r2,i -1,w r0,i 1,i 0) i.r1'
  StrCmp $1 -1 0 invalid
  System::Call 'kernel32::GetStringTypeW(i 1,w r0,i 1,*i .r1)'
  IntOp $1 $1 & 32
  StrCmp $1 0 0 invalid
  StrCpy $R1 "$R1$0"
  Goto character
separator:
  StrCmp $R0 "" invalid
endComponent:
  StrCmp $R1 "" invalid
  StrCpy $0 $R1 1 -1
  StrCmp $0 "." invalid
  StrCmp $0 " " invalid
  System::Call 'ntdll::RtlIsDosDeviceName_U(w "$R1") i.r0'
  StrCmp $0 0 0 invalid
  StrCpy $0 "LolHelper"
  StrCpy $2 $R1 9
  System::Call 'kernel32::CompareStringOrdinal(w r2,i -1,w r0,i -1,i 1) i.r3'
  StrCmp $3 2 0 ancestor
  StrCmp $R0 "" dedicated
  StrCpy $reason "请勿在已有的 LolHelper 专用路径下嵌套安装。"
  Goto invalid
ancestor:
  StrCpy $parent "$parent\$R1"
  StrCmp $parent $WINDIR unsafe
  System::Call 'kernel32::GetFileAttributesW(w "$parent") i.r0 ?e'
  Pop $1
  StrCmp $0 -1 missing
  IntOp $0 $0 & 0x410
  StrCmp $0 16 lockParent unsafe
missing:
  StrCmp $1 2 newParent
  StrCmp $1 3 0 unsafe
newParent:
  StrCmp $commitPath 1 0 advance
  StrCmp $previous "" 0 unsafe
  StrCpy $R3 $parent
  Call ${prefix}CreatePrivate
  StrCmp $0 1 0 unsafe
lockParent:
  StrCmp $commitPath 1 0 advance
  StrCpy $R3 $parent
  Call ${prefix}Pin
  IfErrors unsafe
advance:
  StrCmp $R0 "" appendLeaf component
unsafe:
  StrCpy $reason "父目录不可访问、不是普通目录或包含重解析点。$\r$\n$parent"
  Goto invalid
appendLeaf:
  StrCpy $reason "升级或卸载必须指定原安装目录。"
!if "${prefix}" == ""
  StrCmp $previous "" +2
  StrCmp $explicitPath 1 invalid
!else
  Goto invalid
!endif
  StrCpy $reason "补全后的路径超过 210 个字符。"
  StrLen $0 $parent
  IntCmp $0 200 +1 +1 invalid
  StrCpy $R1 "LolHelper"
  StrCpy $choice "$parent\$R1"
dedicated:
  StrCpy $INSTDIR $choice
  StrCmpS $INSTDIR $choice 0 invalid
  ${If} $previous != ""
    StrCpy $reason "升级或卸载必须使用原安装位置。$\r$\n$previous"
    System::Call 'kernel32::CompareStringOrdinal(w "$previous",i -1,w "$INSTDIR",i -1,i 1) i.r3'
    StrCmp $3 2 0 invalid
    StrCpy $INSTDIR $previous
  ${EndIf}
  StrCpy $reason "LolHelper 后仅可加短横线和 1 至 63 个英文字母、数字、短横线或下划线。"
  StrCpy $0 "$parent\LolHelper"
  StrLen $1 $0
  StrCpy $2 $INSTDIR $1
  ; Avoid locale-dependent prefix comparisons. Handle the exact default
  ; without taking a substring at the end of the input.
  System::Call 'kernel32::CompareStringOrdinal(w r2, i -1, w r0, i -1, i 1) i.r3'
  StrCmp $3 2 0 invalid
  StrLen $3 $INSTDIR
  IntCmp $3 $1 pathOK invalid +1
  StrCpy $2 $INSTDIR "" $1
  StrCpy $3 $2 1
  StrCmp $3 "-" 0 invalid
  StrLen $3 $2
  IntCmp $3 2 checkLen invalid checkLen
checkLen:
  IntCmp $3 64 pathOKLen pathOKLen invalid
pathOKLen:
  StrCpy $4 "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
nextChar:
  StrCpy $5 $2 1
  StrCmp $5 "" pathOK
  StrCpy $6 0
scan:
  StrCpy $7 $4 1 $6
  StrCmp $7 "" invalid
  StrCmpS $7 $5 found
  IntOp $6 $6 + 1
  Goto scan
found:
  StrCpy $2 $2 "" 1
  Goto nextChar
pathOK:
  StrCpy $reason "无法访问此位置，请检查目录和权限。"
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0 ?e'
  Pop $1
!if "${prefix}" == ""
  ${If} $previous == ""
    StrCmp $0 -1 0 occupied
    StrCmp $1 3 valid
    StrCmp $1 2 valid invalid
occupied:
    StrCpy $suggestionRoot $parent
    StrCpy $reason "此位置已有文件或文件夹，安装程序会保留原有内容。"
    Goto invalid
  ${EndIf}
!endif
  StrCmp $previous "" invalid
  StrCpy $reason "原安装目录不存在、无法访问或是重解析点。"
  IntOp $0 $0 & 0x410
  IntCmp $0 16 +1 invalid invalid
  StrCmp $commitPath 1 0 valid
  StrCpy $R3 $INSTDIR
  Call ${prefix}Pin
  IfErrors invalid valid
invalid:
  SetErrors
  Return
valid:
  ClearErrors
FunctionEnd

; Hold directory handles without delete sharing until the process exits.
; Check the opened object itself, without following a junction.
Function ${prefix}Pin
  System::Call 'kernel32::CreateFileW(w "$R3",i 128,i 3,p 0,i 3,i 0x02200000,p 0) p.r4'
  StrCmp $4 -1 denied
  StrCpy $targetHandle $4
  System::Alloc 8
  Pop $5
  System::Call 'kernel32::GetFileInformationByHandleEx(p r4,i 9,p r5,i 8) i.r6'
  System::Call '*$5(i .r7)'
  System::Free $5
  StrCmp $6 1 0 denied
  IntOp $7 $7 & 0x410
  StrCmp $7 16 0 denied
  ClearErrors
  Return
denied:
  SetErrors
FunctionEnd

; SECURITY_ATTRIBUTES for the 32-bit installer. Never reset an existing ACL.
Function ${prefix}CreatePrivate
  System::Call 'advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorW(w "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)",i 1,*p .r4,p 0) i.r0'
  StrCmp $0 1 0 finish
  System::Call '*(i 12,p r4,i 0) p.r5'
  System::Call 'kernel32::CreateDirectoryW(w "$R3",p r5) i.r0'
  System::Free $5
  System::Call 'kernel32::LocalFree(p r4)'
finish:
FunctionEnd
!macroend
!insertmacro initialize "" .onInit
!insertmacro initialize "un." un.onInit

Var installedPart
Var incomingPart
Var comparison
Var versionOrder

; Compare canonical decimal strings by length and then digit by digit.
; Never coerce a full uint64 into an NSIS integer. Incoming values are
; validated by the build. Reject malformed installed values even in a
; less significant version component.
Function ComparePart
  StrCpy $comparison 0
  StrLen $0 $installedPart
  StrLen $1 $incomingPart
  IntCmp $0 0 malformed
  StrCpy $2 $installedPart 1
  StrCmp $2 "0" 0 lengths
  IntCmp $0 1 lengths malformed malformed
lengths:
  IntCmp $0 $1 digits shorter longer
shorter:
  StrCpy $comparison -1
  Goto digits
longer:
  StrCpy $comparison 1
digits:
  StrCpy $2 0
nextDigit:
  StrCpy $3 $installedPart 1 $2
  StrCmp $3 "" finished
  StrCpy $4 0
lookup:
  StrCpy $5 "0123456789" 1 $4
  StrCmp $5 "" malformed
  StrCmpS $5 $3 foundDigit
  IntOp $4 $4 + 1
  Goto lookup
foundDigit:
  StrCmp $comparison 0 0 advance
  StrCpy $5 $incomingPart 1 $2
  IntCmp $4 $5 advance less greater
less:
  StrCpy $comparison -1
  Goto advance
greater:
  StrCpy $comparison 1
advance:
  IntOp $2 $2 + 1
  Goto nextDigit
malformed:
  StrCpy $comparison 2
finished:
FunctionEnd

Function CheckUpgrade
  ClearErrors
  ReadRegStr $oldVersion HKLM "${KEY}" "DisplayVersion"
  ReadRegStr $oldSeq HKLM "${KEY}" "BuildSeq"
  IfErrors reject
  StrCpy $installedPart $oldSeq
  StrCpy $incomingPart "${BUILD_SEQ}"
  Call ComparePart
  IntCmp $comparison 0 checkVersion checkVersion reject
checkVersion:
  StrCpy $R0 $oldVersion
  StrCpy $R1 "${APP_VERSION}"
  StrCpy $versionOrder 0

component:
  StrCpy $installedPart ""
  StrCpy $incomingPart ""
readOld:
  StrCpy $R3 $R0 1
  StrCmp $R3 "" oldEnd
  StrCpy $R0 $R0 "" 1
  StrCmp $R3 "." readNew
  StrCpy $installedPart "$installedPart$R3"
  Goto readOld
oldEnd:
  IntCmp $R2 2 readNew reject reject
readNew:
  StrCpy $R4 $R1 1
  StrCmp $R4 "" compare
  StrCpy $R1 $R1 "" 1
  StrCmp $R4 "." compare
  StrCpy $incomingPart "$incomingPart$R4"
  Goto readNew
compare:
  StrCmp $R3 $R4 0 reject
  Call ComparePart
  StrCmp $comparison 2 reject
  StrCmp $versionOrder 0 0 ordered
  StrCpy $versionOrder $comparison
ordered:
  IntOp $R2 $R2 + 1
  IntCmp $R2 3 complete component reject
complete:
  StrCmp $versionOrder 1 reject
  ClearErrors
  Return
reject:
  SetErrors
FunctionEnd

Function Recommend
  StrCpy $recommended "$suggestionRoot\LolHelper"
  StrCpy $2 1
probe:
  System::Call 'kernel32::GetFileAttributesW(w "$recommended") i.r0 ?e'
  Pop $1
  StrCmp $0 -1 0 next
  StrCmp $1 2 available unavailable
next:
  IntOp $2 $2 + 1
  IntCmp $2 100 unavailable +1 unavailable
  StrCpy $recommended "$suggestionRoot\LolHelper-$2"
  Goto probe
unavailable:
  StrCpy $recommended ""
available:
FunctionEnd

Function DirectoryLeave
  SendMessage $mui.DirectoryPage.Directory ${WM_GETTEXTLENGTH} 0 0 $0
  IntCmp $0 210 +1 +1 tooLong
  StrCpy $1 $mui.DirectoryPage.Directory
  System::Call 'user32::GetWindowTextW(p r1,w .r2,i ${NSIS_MAX_STRLEN}) i.r3'
  StrCpy $choice $2
  StrCpy $R9 $choice
  Call Validate
  IfErrors rejected
  StrCmpS $R9 $choice done
  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "确认安装到以下位置？$\r$\n$choice" IDOK done
  Goto stay
tooLong:
  MessageBox MB_ICONSTOP "所选路径超过 210 个字符，请缩短路径。"
  Goto stay
rejected:
  StrCmp $registered $previous 0 explain
  StrCpy $recommended $previous
  StrCmp $previous "" 0 offer
  StrCmp $suggestionRoot "" explain
  Call Recommend
offer:
  StrCmp $recommended "" explain
  StrCmp $recommended $INSTDIR explain
  MessageBox MB_YESNO|MB_ICONQUESTION "$reason$\r$\n所选位置：$choice$\r$\n$\r$\n是否改用以下位置？$\r$\n$recommended" IDNO stay
  StrCpy $INSTDIR $recommended
  StrCpy $choice $recommended
  SendMessage $mui.DirectoryPage.Directory ${WM_SETTEXT} 0 "STR:$INSTDIR"
  Goto stay
explain:
  MessageBox MB_ICONSTOP "$reason$\r$\n所选位置：$choice"
stay:
  Abort
done:
FunctionEnd

!macro move from to fail
  System::Call 'kernel32::MoveFileW(w "${from}", w "${to}") i.r9'
  StrCmp $9 1 +2
  Goto ${fail}
!macroend
!macro backup file count
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${file}") i.r0'
  IntOp $0 $0 & 0x410
  IntCmp $0 0 +1 failed failed
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\${file}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r8'
  StrCmp $8 -1 failed
  System::Call 'kernel32::CloseHandle(p r8)'
  !insertmacro move "$INSTDIR\${file}" "$INSTDIR\.lh-stage\${file}.old" failed
  StrCpy $moved ${count}
!macroend
!macro place file count
  !insertmacro move "$INSTDIR\.lh-stage\${file}" "$INSTDIR\${file}" failed
  StrCpy $placed ${count}
!macroend
!macro rollback file count
  ${If} $placed >= ${count}
    Delete "$INSTDIR\${file}"
  ${EndIf}
  ${If} $moved >= ${count}
    !insertmacro move "$INSTDIR\.lh-stage\${file}.old" "$INSTDIR\${file}" +1
  ${EndIf}
!macroend
!macro files action
  !insertmacro ${action} "LolHelper.exe" 1
  !insertmacro ${action} "app.exe" 2
  !insertmacro ${action} "LolHelper.ico" 3
  !insertmacro ${action} "Uninstall.exe" 4
!if "${action}" == "backup"
  ; Older installations do not own any existing NOTICE.txt.
  ${If} $ownsNotice == "1"
    IfFileExists "$INSTDIR\NOTICE.txt" 0 skipNotice
    !insertmacro backup "NOTICE.txt" 5
skipNotice:
  ${EndIf}
!else
  !insertmacro ${action} "NOTICE.txt" 5
!endif
!macroend
!macro clean file count
  Delete "$INSTDIR\.lh-stage\${file}"
!macroend
!macro discard file count
  Delete "$INSTDIR\.lh-stage\${file}.old"
!macroend

Section
  Call Validate
  IfErrors pathError
  StrCpy $commitPath 1
  Call Validate
  IfErrors 0 validated
pathError:
  MessageBox MB_ICONSTOP "$reason$\r$\n所选位置：$choice" /SD IDOK
  SetErrorLevel 1
  Abort
validated:
  StrCpy $created 0
  ${If} $previous != ""
    Call CheckUpgrade
    IfErrors 0 accepted
    MessageBox MB_ICONSTOP "无法核实已安装版本，或安装包的版本或构建序号过低。" /SD IDOK
    SetErrorLevel 3
    Abort
accepted:
  ${EndIf}
  StrCpy $placed 0
  StrCpy $moved 0
  ${If} $previous == ""
    IfFileExists "$DESKTOP\${LINK}" stop
    IfFileExists "$SMPROGRAMS\${LINK}" stop
    StrCpy $R3 $INSTDIR
    Call CreatePrivate
    StrCmp $0 1 +2
    Goto createFailed
    StrCpy $created 1
    Call Pin
    IfErrors createFailed
  ${EndIf}
  StrCpy $R3 "$INSTDIR\.lh-stage"
  Call CreatePrivate
  StrCmp $0 1 +2
  Goto removeEmpty
  ClearErrors
  SetOutPath "$INSTDIR\.lh-stage"
  IfErrors failed
  SetOverwrite off
  File "${INPUT_DIR}\LolHelper.exe"
  File "${INPUT_DIR}\app.exe"
  File "LolHelper.ico"
  File "..\..\..\NOTICE.txt"
  WriteUninstaller "$OUTDIR\Uninstall.exe"
  IfErrors failed
  SetOutPath "$INSTDIR"
  ${If} $previous != ""
    !insertmacro files backup
  ${EndIf}
  !insertmacro files place
  ClearErrors
  ${If} $previous == ""
    CreateShortcut "$DESKTOP\${LINK}" "$INSTDIR\LolHelper.exe" "" "$INSTDIR\LolHelper.ico"
    IfErrors failed
    StrCpy $desktopMade 1
    CreateShortcut "$SMPROGRAMS\${LINK}" "$INSTDIR\LolHelper.exe" "" "$INSTDIR\LolHelper.ico"
    IfErrors failed
    StrCpy $menuMade 1
    GetFileTime "$DESKTOP\${LINK}" $0 $1
    WriteRegStr HKLM "${KEY}" "DesktopStamp" "$0:$1"
    GetFileTime "$SMPROGRAMS\${LINK}" $0 $1
    WriteRegStr HKLM "${KEY}" "MenuStamp" "$0:$1"
    WriteRegStr HKLM "${KEY}" "Owner" "LolHelper.Archive.1"
    WriteRegStr HKLM "${KEY}" "DisplayName" "${PRODUCT}"
    WriteRegStr HKLM "${KEY}" "Publisher" "LolHelper Project"
    WriteRegStr HKLM "${KEY}" "DisplayIcon" "$INSTDIR\LolHelper.ico"
    WriteRegStr HKLM "${KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKLM "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKLM "${KEY}" "NoModify" 1
    WriteRegDWORD HKLM "${KEY}" "NoRepair" 1
  ${EndIf}
  WriteRegStr HKLM "${KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${KEY}" "BuildSeq" "${BUILD_SEQ}"
  IfErrors regFailed
  WriteRegStr HKLM "${KEY}" "NoticeOwned" "1"
  IfErrors regFailed
  !insertmacro files discard
  RMDir "$INSTDIR\.lh-stage"
  Goto done
regFailed:
  ${If} $previous == ""
    DeleteRegKey HKLM "${KEY}"
  ${Else}
    WriteRegStr HKLM "${KEY}" "DisplayVersion" "$oldVersion"
    WriteRegStr HKLM "${KEY}" "BuildSeq" "$oldSeq"
  ${EndIf}
failed:
  ${If} $desktopMade == 1
    Delete "$DESKTOP\${LINK}"
  ${EndIf}
  ${If} $menuMade == 1
    Delete "$SMPROGRAMS\${LINK}"
  ${EndIf}
  SetOutPath "$root64"
  !insertmacro files rollback
  !insertmacro files clean
  RMDir "$INSTDIR\.lh-stage"
removeEmpty:
  ${If} $created == 1
    System::Call 'kernel32::CloseHandle(p "$targetHandle")'
    RMDir "$INSTDIR"
  ${EndIf}
  Goto stop
createFailed:
  MessageBox MB_ICONSTOP "无法创建目录，位置已被占用或没有写入权限。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel 1
  Abort
stop:
  MessageBox MB_ICONSTOP "安装未完成。请退出峡谷档案，检查同名快捷方式、目录冲突和磁盘空间后重试。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel 1
  Abort
done:
SectionEnd

!macro removeLink folder stamp
  ReadRegStr $2 HKLM "${KEY}" "${stamp}"
  ClearErrors
  GetFileTime "${folder}\${LINK}" $0 $1
  IfErrors +3
  StrCmp "$0:$1" $2 0 +2
  Delete "${folder}\${LINK}"
!macroend

Section "Uninstall"
  StrCpy $commitPath 1
  Call un.Validate
  IfErrors 0 +4
  MessageBox MB_ICONSTOP "$reason$\r$\n$choice" /SD IDOK
  SetErrorLevel 1
  Abort
  StrCpy $R3 "$INSTDIR\.lh-stage"
  Call un.CreatePrivate
  StrCmp $0 1 +2
  Goto stop
  StrCpy $placed 0
  StrCpy $moved 0
  !insertmacro files backup
  ClearErrors
  !insertmacro files discard
  RMDir "$INSTDIR\.lh-stage"
  !insertmacro removeLink "$DESKTOP" DesktopStamp
  !insertmacro removeLink "$SMPROGRAMS" MenuStamp
  DeleteRegKey HKLM "${KEY}"
  System::Call 'kernel32::CloseHandle(p "$targetHandle")'
  RMDir "$INSTDIR"
  Goto done
failed:
  !insertmacro files rollback
  RMDir "$INSTDIR\.lh-stage"
stop:
  MessageBox MB_ICONSTOP "卸载未完成，请退出峡谷档案并检查安装目录后重试。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel 1
  Abort
done:
SectionEnd
