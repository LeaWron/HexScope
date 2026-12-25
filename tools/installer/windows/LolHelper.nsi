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
InstallDir "$PROGRAMFILES64\LolHelper"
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
!define MUI_DIRECTORYPAGE_TEXT_TOP "请选择 64 位 Program Files 下的新目录 LolHelper 或 LolHelper-名称（名称限英文字母、数字、短横线和下划线）。升级时请使用原目录，先退出正在运行的程序。"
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

!macro initialize prefix callback
Function ${callback}
  SetRegView 64
  SetShellVarContext all
  ${IfNot} ${RunningX64}
    Abort
  ${EndIf}
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000002, w "${KEY}", i 0, i 0x20119, *p .r1) i.r0'
  StrCmp $0 2 absent
  StrCmp $0 0 +2
  Abort
  System::Call 'advapi32::RegCloseKey(p r1)'
  ReadRegStr $ownsNotice HKLM "${KEY}" "NoticeOwned"
  ClearErrors
  ReadRegStr $previous HKLM "${KEY}" "InstallLocation"
  StrCmp $previous "" 0 +2
  Abort
  ${If} $previous != ""
    ReadRegStr $0 HKLM "${KEY}" "Owner"
    StrCmp $0 "LolHelper.Archive.1" +2
    Abort
  ${EndIf}
absent:
!if "${prefix}" == ""
  ; Preserve explicit /D= paths for validation.
  ${If} $previous != ""
  ${AndIfNot} ${Silent}
  ${AndIf} $INSTDIR == "$PROGRAMFILES64\LolHelper"
    StrCpy $INSTDIR "$previous"
  ${EndIf}
!endif
FunctionEnd

Function ${prefix}Validate
  StrCpy $0 "$PROGRAMFILES64\LolHelper"
  StrLen $1 $0
  StrCpy $2 $INSTDIR $1
  StrCmp $2 $0 0 invalid
  StrCpy $2 $INSTDIR "" $1
  StrCmp $2 "" pathOK
  StrCpy $3 $2 1
  StrCmp $3 "-" 0 invalid
  StrLen $3 $2
  IntCmp $3 2 checkLen invalid checkLen
checkLen:
  IntCmp $3 64 pathOKLen pathOKLen invalid
pathOKLen:
  StrCpy $4 "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"
nextChar:
  StrCpy $5 $2 1
  StrCmp $5 "" pathOK
  StrCpy $6 0
scan:
  StrCpy $7 $4 1 $6
  StrCmp $7 "" invalid
  StrCmp $7 $5 found
  IntOp $6 $6 + 1
  Goto scan
found:
  StrCpy $2 $2 "" 1
  Goto nextChar
pathOK:
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0'
!if "${prefix}" == ""
  ${If} $previous == ""
    StrCmp $0 -1 valid invalid
  ${EndIf}
!endif
  StrCmp $previous $INSTDIR 0 invalid
  IntOp $0 $0 & 0x410
  IntCmp $0 16 valid invalid invalid
invalid:
  MessageBox MB_ICONSTOP "目录无效或已被占用。请选择 Program Files 下未使用的 LolHelper-名称 目录，升级时使用原目录。" /SD IDOK
  SetErrors
  Return
valid:
  ClearErrors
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
  StrCpy $R2 0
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

Function DirectoryLeave
  Call Validate
  IfErrors 0 +2
  Abort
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
  IfErrors stop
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
    System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR", p 0) i.r0'
    StrCmp $0 1 +2
    Goto stop
  ${EndIf}
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR\.lh-stage", p 0) i.r0'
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
  SetOutPath "$PROGRAMFILES64"
  !insertmacro files rollback
  !insertmacro files clean
  RMDir "$INSTDIR\.lh-stage"
removeEmpty:
  ${If} $previous == ""
    RMDir "$INSTDIR"
  ${EndIf}
stop:
  MessageBox MB_ICONSTOP "安装未完成。请退出峡谷档案，检查同名快捷方式、目录冲突和磁盘空间后重试。" /SD IDOK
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
  Call un.Validate
  IfErrors stop
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR\.lh-stage", p 0) i.r0'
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
  RMDir "$INSTDIR"
  Goto done
failed:
  !insertmacro files rollback
  RMDir "$INSTDIR\.lh-stage"
stop:
  MessageBox MB_ICONSTOP "卸载未完成，请退出峡谷档案并检查安装目录后重试。" /SD IDOK
  SetErrorLevel 1
  Abort
done:
SectionEnd
