Unicode true
!include MUI2.nsh
!include x64.nsh
!include LogicLib.nsh
AllowSkipFiles off
!define PRODUCT "HexScope"
!define LEGACY "峡谷档案（LolHelper）"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LolHelper.Archive.x64"
!define LINK "${PRODUCT}.lnk"
!define MUI_ICON "LolHelper.ico"
!define MUI_UNICON "LolHelper.ico"
Name "${PRODUCT}"
Caption "${PRODUCT} ${APP_VERSION} 安装程序"
OutFile "${OUTPUT_FILE}"
; Leave INSTDIR empty until .onInit unless NSIS supplied /D=.
RequestExecutionLevel user
ManifestSupportedOS all
VIProductVersion "${FIXED_VERSION}"
VIFileVersion "${FIXED_VERSION}"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "CompanyName" "HexScope Project"
VIAddVersionKey "LegalCopyright" "Copyright HexScope contributors"
VIAddVersionKey "FileDescription" "${PRODUCT} 安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION} (build ${BUILD_SEQ})"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
!insertmacro MUI_PAGE_WELCOME
; Keep CI telemetry out of release installers and uninstallers.
!ifdef CI_DIAGNOSTIC
Var ciStep
Var ciCheck
Var ciDosError
Var ciFile
!define FAILURE "$ciStep"
!else
!define FAILURE 1
!endif
!macro step code
!ifdef CI_DIAGNOSTIC
  StrCpy $ciStep ${code}
  StrCpy $ciCheck section
!endif
!macroend
!macro check name
!ifdef CI_DIAGNOSTIC
  StrCpy $ciCheck "${name}"
!endif
!macroend
Var volumeError
Var targetHandle
!include FileFunc.nsh
Var directoryText
Var migrationPath
Var migrate
Var selectedMigration
Var originalHandle
Var leaf
Var registrationOK
Var explicitPath
Var choice
Var parent
Var commitPath
Var suggestionRoot
!define MUI_DIRECTORYPAGE_VARIABLE $choice
!define MUI_DIRECTORYPAGE_VERIFYONLEAVE
!define MUI_DIRECTORYPAGE_TEXT_TOP "$directoryText"
!define MUI_PAGE_CUSTOMFUNCTION_PRE "DirectoryEnter"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryLeave
!insertmacro MUI_PAGE_DIRECTORY
Page custom ShortcutPage ShortcutLeave
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "启动 HexScope"
!define MUI_FINISHPAGE_RUN_FUNCTION Launch
!define MUI_PAGE_CUSTOMFUNCTION_SHOW FinishShow
!insertmacro MUI_PAGE_FINISH
UninstPage custom un.Confirm un.ConfirmLeave
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Var previous
Var moved
Var placed
!include Win\COM.nsh
Var committed
Var linkPath
Var stamp
Var owned
!macro linkVars id
  Var ${id}Renamed
  Var ${id}Made
  Var ${id}Removed
  Var ${id}Check
  Var ${id}Want
  Var ${id}Old
  Var ${id}New
!macroend
!insertmacro linkVars Desktop
!insertmacro linkVars Menu
Var sourceLink
Var oldName
Var oldPublisher
Var oldVersion
Var oldSeq
Var ownsNotice
Var oldRuntime
Var objectId

Var programsRoot
Var userSid
Var sidText
Var securityKind
Var securityMode
Var legacyImage
Var legacyPath
Var legacyPending
Var registered
Var reason
Var recommended
Var created


!ifdef CI_DIAGNOSTIC
!macro diagnostic prefix
Function ${prefix}ReportFailure
  ReadEnvStr $ciFile HEXSCOPE_PRECHECK_LOG
  StrCmp $ciFile "" done
  FileOpen $9 "$ciFile" w
  IfErrors done
  FileWriteUTF16LE $9 "step=$ciStep check=$ciCheck commit=$commitPath choice=[$choice] parent=[$parent]$\r$\n"
  StrCmp $ciCheck section reasonOnly
  StrCmp $ciCheck restore reasonOnly
  FileWriteUTF16LE $9 "component=[$R1] leaf=[$leaf] r0=[$0] r1=[$1] r2=[$2] r3=[$3] lastError=[$volumeError] dosDeviceError=[$ciDosError]$\r$\n"
reasonOnly:
  FileWriteUTF16LE $9 "reason=$reason$\r$\n"
  FileClose $9
done:
FunctionEnd
!macroend
!insertmacro diagnostic ""
!insertmacro diagnostic "un."
!endif

Function FinishShow
  System::Call 'user32::SetWindowLongW(p "$mui.FinishPage.Run", i -12, i 1203)'
FunctionEnd

Function Launch
  IfSilent end
  StrCmp $committed 1 0 end
  Call Registration
  IfErrors end
  StrCmpS $registered $INSTDIR 0 end
  SetOutPath "$INSTDIR"
  Exec '"$INSTDIR\LolHelper.exe"'
end:
FunctionEnd

Function ShortcutPage
  !insertmacro MUI_HEADER_TEXT "快捷方式" "选择要创建的快捷方式"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error 0 +2
  Abort
  ${NSD_CreateCheckbox} 0 10u 100% 16u "创建桌面快捷方式"
  Pop $DesktopCheck
  ${NSD_CreateCheckbox} 0 32u 100% 16u "在开始菜单中添加图标"
  Pop $MenuCheck
  System::Call 'user32::SetWindowLongW(p "$DesktopCheck", i -12, i 1201)'
  System::Call 'user32::SetWindowLongW(p "$MenuCheck", i -12, i 1202)'
  ${NSD_SetState} $DesktopCheck $DesktopWant
  ${NSD_SetState} $MenuCheck $MenuWant
  nsDialogs::Show
FunctionEnd

Function ShortcutLeave
  ${NSD_GetState} $DesktopCheck $DesktopWant
  ${NSD_GetState} $MenuCheck $MenuWant
FunctionEnd

; Legacy stamps remain valid. "0" means absent or relinquished.
!macro loadLink id folder
  StrCpy $${id}Want 1
  ${If} $previous != ""
    ReadRegStr $${id}Old HKCU "${KEY}" "${id}Stamp"
    StrCpy $stamp $${id}Old
    StrCpy $linkPath "${folder}\$sourceLink"
    Call InspectLink
    StrCpy $${id}Want $owned
  ${EndIf}
!macroend

!macro validateVolume path failure
  StrCpy $reason "请选择本地固定盘的绝对路径，长度不超过 210 个字符。"
  !insertmacro check length
  StrLen $0 ${path}
  IntCmp $0 210 +1 +1 ${failure}
  !insertmacro check absolute
  StrCpy $0 ${path} 2 1
  StrCmpS $0 ":\" 0 ${failure}
  !insertmacro check drive-letter
  StrCpy $0 ${path} 1
  System::Call 'kernel32::FindStringOrdinal(i 0x400000,w "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",i -1,w r0,i 1,i 0) i.r1'
  StrCmp $1 -1 ${failure}
  !insertmacro check drive-type
  StrCpy $0 ${path} 3
  System::Call 'kernel32::GetDriveTypeW(w r0) i.r1'
  StrCmp $1 3 0 ${failure}
  !insertmacro check dos-device
  StrCpy $1 ${path} 2
  ; Capacity is in WCHARs. Only the first (current) MULTI_SZ mapping matters.
  System::Call 'kernel32::QueryDosDeviceW(w r1, w .r2, i ${NSIS_MAX_STRLEN}) i.r3 ?e'
  Pop $volumeError
!ifdef CI_DIAGNOSTIC
  StrCpy $ciDosError 0
!endif
  ${If} $3 == 0
!ifdef CI_DIAGNOSTIC
    StrCpy $ciDosError $volumeError
!endif
    StrCmp $volumeError 5 0 ${failure}
    !insertmacro check open-volume-root
    System::Call 'kernel32::CreateFileW(w r0,i 0x80,i 7,p 0,i 3,i 0x02000000,p 0) p.r1 ?e'
    Pop $volumeError
    StrCmp $1 -1 ${failure}
    !insertmacro check final-volume-path
    System::Call 'kernel32::GetFinalPathNameByHandleW(p r1,w .r2,i ${NSIS_MAX_STRLEN},i 2) i.r3 ?e'
    Pop $volumeError
    System::Call 'kernel32::CloseHandle(p r1)'
    IntCmpU $3 0 ${failure}
    IntCmpU $3 ${NSIS_MAX_STRLEN} ${failure} 0 ${failure}
    ; A SUBST root resolves below the volume. Allow only one nonempty segment.
    !insertmacro check volume-root
    StrCpy $1 $2 1 -1
    ${If} $1 == "\"
      StrCpy $2 $2 -1
    ${EndIf}
    StrCpy $1 $2 "" 8
    StrCmp $1 "" ${failure}
    System::Call 'kernel32::FindStringOrdinal(i 0x400000,w r1,i -1,w "\",i 1,i 0) i.r3'
    StrCmp $3 -1 0 ${failure}
  ${EndIf}
  StrCpy $volumeError 0
  !insertmacro check device-prefix
  StrCpy $2 $2 8
  StrCmp $2 "\Device\" 0 ${failure}
  StrCpy $reason "磁盘必须支持文件访问权限（如 NTFS）。"
  !insertmacro check volume-info
  System::Call 'kernel32::GetVolumeInformationW(w r0,p 0,i 0,p 0,p 0,*i .r2,p 0,i 0) i.r1'
  ; BOOL success is any nonzero value.
  IntCmp $1 0 ${failure}
  !insertmacro check persistent-acls
  IntOp $2 $2 & 8
  StrCmp $2 8 0 ${failure}
!macroend

; $9 carries the wait result through handle cleanup.
!macro waitLegacy handle cleanup
  System::Call 'kernel32::WaitForSingleObject(p ${handle},i -1) i.r8'
  StrCmp $8 0 0 ${cleanup}
  System::Call 'kernel32::GetExitCodeProcess(p ${handle},*i .r8) i.r2'
  StrCmp $2 1 0 ${cleanup}
  StrCmp $8 0 +3
  StrCpy $9 failed
  Goto ${cleanup}
  StrCpy $9 ok
!macroend

; Keep the process handle until its temporary NSIS child has been identified.
; SHELLEXECUTEINFOW is 60 bytes in the x86 installer.
Function RunLegacy
  System::Call 'shlwapi::SHStrDupW(w "runas",*p .r0) i.r4'
  StrCmp $4 0 0 failed
  System::Call 'shlwapi::SHStrDupW(w "$legacyPath\Uninstall.exe",*p .r1) i.r4'
  StrCmp $4 0 0 failed
  System::Call 'shlwapi::SHStrDupW(w "/S",*p .r2) i.r4'
  StrCmp $4 0 0 failed
  System::Call '*(i 60,i 0x540,p $HWNDPARENT,p r0,p r1,p r2,p 0,i 1,p 0,p 0,p 0,p 0,i 0,p 0,p 0) p.r3'
  StrCmp $3 0 failed
  System::Call 'shell32::ShellExecuteExW(p r3) i.r4'
  ; Release only once the shell has started the verified image.
  System::Call 'kernel32::CloseHandle(p "$legacyImage")'
  System::Call 'kernel32::CloseHandle(p "$targetHandle")'
  System::Call 'ole32::CoTaskMemFree(p r0)'
  System::Call 'ole32::CoTaskMemFree(p r1)'
  System::Call 'ole32::CoTaskMemFree(p r2)'
  IntOp $5 $3 + 56
  System::Call '*$5(p .r6)'
  System::Free $3
  StrCmp $4 1 0 failed
  StrCpy $9 wait
  StrCmp $6 0 failed
  System::Call 'kernel32::GetProcessId(p r6) i.r7'
  StrCmp $7 0 finish
  !insertmacro waitLegacy r6 finish
  StrCpy $9 wait
  System::Call 'kernel32::CreateToolhelp32Snapshot(i 2,i 0) p.r0'
  StrCmp $0 -1 finish
  System::Alloc 556
  Pop $1
  StrCmp $1 0 closeSnapshot
  System::Call '*$1(i 556)'
  System::Call 'kernel32::Process32FirstW(p r0,p r1) i.r2'
  StrCmp $2 1 0 freeEntry
scan:
  System::Call '*$1(i,i,i .r3,i,i,i,i .r4)'
  StrCmp $4 $7 0 next
  ; SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION
  System::Call 'kernel32::OpenProcess(i 0x101000,i 0,i r3) p.r5'
  StrCmp $5 0 freeEntry
  !insertmacro waitLegacy r5 closeChild
closeChild:
  System::Call 'kernel32::CloseHandle(p r5)'
  StrCmp $9 ok 0 freeEntry
  StrCpy $9 wait
next:
  System::Call 'kernel32::Process32NextW(p r0,p r1) i.r2 ?e'
  Pop $3
  StrCmp $2 1 scan
  ; ERROR_NO_MORE_FILES. A short-lived child may already have exited.
  StrCmp $3 18 0 freeEntry
  StrCpy $9 ok
freeEntry:
  System::Free $1
closeSnapshot:
  System::Call 'kernel32::CloseHandle(p r0)'
finish:
  System::Call 'kernel32::CloseHandle(p r6)'
  StrCmp $9 ok 0 failed
  ClearErrors
  Return
failed:
  SetErrors
FunctionEnd

Function DetectLegacy
  StrCpy $legacyPending 0
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000002,w "${KEY}",i 0,i 0x101,*p .r0) i.r1'
  StrCmp $1 2 done
  StrCmp $1 0 0 failed
  System::Call 'advapi32::RegCloseKey(p r0)'
  IfSilent failed
  ClearErrors
  ReadRegStr $legacyPath HKLM "${KEY}" "InstallLocation"
  ReadRegStr $oldVersion HKLM "${KEY}" "DisplayVersion"
  ReadRegStr $oldSeq HKLM "${KEY}" "BuildSeq"
  IfErrors failed
  StrCmp $legacyPath "" failed
  StrCpy $legacyPending 1
  Call CheckUpgrade
  IfErrors 0 done
  MessageBox MB_ICONSTOP "无法核实旧版信息或安装包版本过低，请下载最新安装包。"
  SetErrorLevel 3
  Abort
failed:
  MessageBox MB_ICONSTOP "请先在 Windows 已安装的应用中卸载旧版 HexScope，再重新安装。" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
done:
  ClearErrors
FunctionEnd

Function LegacyInstall
  ClearErrors
  ReadRegStr $0 HKLM "${KEY}" "UninstallString"
  ReadRegStr $1 HKLM "${KEY}" "Owner"
  ReadRegStr $2 HKLM "${KEY}" "InstallLocation"
  ReadRegStr $3 HKLM "${KEY}" "DisplayVersion"
  ReadRegStr $4 HKLM "${KEY}" "BuildSeq"
  IfErrors failed
  StrCmpS $1 "LolHelper.Archive.1" 0 failed
  StrCmpS $2 $legacyPath 0 failed
  StrCmpS $3 $oldVersion 0 failed
  StrCmpS $4 $oldSeq 0 failed
  StrCmpS $0 '"$legacyPath\Uninstall.exe"' 0 failed
  !insertmacro validateVolume $legacyPath failed
  GetFullPathName $0 "$legacyPath"
  StrCmpS $0 $legacyPath 0 failed
  ${GetParent} "$legacyPath" $R3
  ClearErrors
  Call PinAncestors
  IfErrors failed
  StrCpy $R3 $legacyPath
  Call Pin
  IfErrors failed
  StrCpy $securityKind 16
  StrCpy $securityMode 5
  Call SecureObject
  IfErrors failed
  StrCpy $R3 "$legacyPath\Uninstall.exe"
  System::Call 'kernel32::CreateFileW(w "$R3",i 128,i 1,p 0,i 3,i 0x00200000,p 0) p.r0'
  StrCmp $0 -1 failed
  StrCpy $legacyImage $0
  StrCpy $securityKind 0
  Call SecureObject
  IfErrors failed
  MessageBox MB_YESNO|MB_ICONQUESTION "卸载旧版需要管理员授权。将保留战绩和设置。$\r$\n现在卸载 $legacyPath 中的旧版？" IDNO cancel
  StrCpy $9 launch
  Call RunLegacy
  IfErrors 0 verify
  StrCmp $9 wait waitError
  StrCmp $9 failed exitError
  MessageBox MB_ICONSTOP "无法启动旧版卸载程序，请重新安装并允许管理员授权。"
  Goto cancel
verify:
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000002,w "${KEY}",i 0,i 0x101,*p .r0) i.r1'
  StrCmp $1 2 done
  StrCmp $1 0 0 failed
  System::Call 'advapi32::RegCloseKey(p r0)'
  MessageBox MB_ICONSTOP "旧版安装登记仍存在，请在 Windows 已安装的应用中卸载旧版后重试。"
  Goto cancel
waitError:
  MessageBox MB_ICONSTOP "无法等待旧版卸载程序完成，请检查卸载状态后重试。"
  Goto cancel
exitError:
  MessageBox MB_ICONSTOP "旧版卸载失败（退出码 $8），请退出 HexScope 后重试。"
  Goto cancel
failed:
  MessageBox MB_ICONSTOP "无法核实旧版安装，请在 Windows 已安装的应用中卸载旧版后重试。"
cancel:
  SetErrorLevel ${FAILURE}
  Abort
done:
  ClearErrors
FunctionEnd

!macro initialize prefix callback
Function ${callback}
  !insertmacro step 4
  SetRegView 64
  SetShellVarContext current
  ${IfNot} ${RunningX64}
    SetErrorLevel ${FAILURE}
    Abort
  ${EndIf}
  StrCpy $programsRoot "$LOCALAPPDATA\Programs"
  !insertmacro step 5
  System::Alloc 80
  Pop $0
  StrCmp $0 0 tokenError
  System::Call 'advapi32::GetTokenInformation(p -4,i 1,p r0,i 80,*i .r1) i.r2'
  StrCmp $2 1 0 tokenError
  System::Call '*$0(p .r1)'
  StrCpy $userSid $1
  System::Call 'advapi32::ConvertSidToStringSidW(p r1,*p .r2) i.r3'
  StrCmp $3 1 0 tokenError
  System::Call 'kernel32::lstrcpynW(w .r1,p r2,i 128)'
  StrCpy $sidText $1
  System::Call 'kernel32::LocalFree(p r2)'
  Goto tokenOK
tokenError:
  MessageBox MB_ICONSTOP "无法读取当前用户，请重新登录后重试。" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
tokenOK:
  !insertmacro step 6
  Call ${prefix}Registration
  IfErrors 0 loaded
  MessageBox MB_ICONSTOP "$reason" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
loaded:
  StrCpy $previous $registered
!if "${prefix}" == ""
  !insertmacro step 7
  StrCmp $previous "" 0 +2
  Call DetectLegacy
  StrCpy $directoryText "选择盘根或父目录后会补上 HexScope。"
  StrCmp $previous "" +2
  StrCpy $directoryText "升级请保留原安装位置。$\r$\n$previous"
  Push $INSTDIR
  StrCpy $INSTDIR $previous
  StrCpy $sourceLink "${LINK}"
  ${If} $previous != ""
    ReadRegStr $oldName HKCU "${KEY}" "DisplayName"
    ReadRegStr $oldPublisher HKCU "${KEY}" "Publisher"
    ${If} $oldName == "${LEGACY}"
      StrCpy $sourceLink "${LEGACY}.lnk"
    ${EndIf}
  ${EndIf}
  !insertmacro loadLink Desktop "$DESKTOP"
  !insertmacro loadLink Menu "$SMPROGRAMS"
  Pop $INSTDIR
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
  SetErrorLevel ${FAILURE}
  Abort
implicit:
  StrCmp $INSTDIR "" 0 ready
  StrCpy $INSTDIR $previous
  StrCmp $previous "" fresh
  IfSilent ready
  ${GetParameters} $0
  StrCmp $0 "" 0 ready
  ; Derive the sibling only from a fully validated registered path.
  StrCpy $choice $previous
  Call Validate
  StrCmp $registrationOK 1 0 badRegistration
  IfErrors ready
  StrCmp $leaf LolHelper 0 ready
  StrCpy $0 $R1 "" 9
  StrCpy $migrationPath "$parent\HexScope$0"
  StrCpy $choice $migrationPath
  Call Validate
  StrCmp $registrationOK 1 0 badRegistration
  IfErrors occupiedOriginal ready
badRegistration:
  MessageBox MB_ICONSTOP "$reason" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
occupiedOriginal:
  StrCpy $migrationPath ""
  StrCpy $INSTDIR $previous
  StrCpy $directoryText "新目录不可用，将在原位置升级。$\r$\n$previous"
  Goto ready
fresh:
  StrCpy $INSTDIR "$programsRoot\HexScope"
  StrCpy $suggestionRoot $programsRoot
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

Function ${prefix}InspectLink
  StrCpy $owned 0
  StrCmp $stamp "" end
  StrCmp $stamp 0 end
  System::Call 'kernel32::GetFileAttributesW(w "$linkPath") i.r0'
  IntOp $0 $0 & 0x410
  StrCmp $0 0 0 end
  ClearErrors
  GetFileTime "$linkPath" $0 $1
  IfErrors end
  StrCmp "$0:$1" $stamp 0 end
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  StrCmp $0 0 end
  ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1).r2'
  StrCmp $2 0 0 release
  ${IPersistFile::Load} $1 '("$linkPath",0).r2'
  ${IUnknown::Release} $1 ""
  StrCmp $2 0 0 release
  ${IShellLink::GetPath} $0 '(.r3,${NSIS_MAX_STRLEN},0,4).r2'
  StrCmp $2 0 0 release
  StrCmp $3 "$INSTDIR\LolHelper.exe" 0 release
  ${IShellLink::GetArguments} $0 '(.r3,${NSIS_MAX_STRLEN}).r2'
  StrCmp $2 0 0 release
  StrCmp $3 "" 0 release
  ${IShellLink::GetIconLocation} $0 '(.r3,${NSIS_MAX_STRLEN},.r4).r2'
  StrCmp $2 0 0 release
  StrCmp $3 "$INSTDIR\LolHelper.ico" 0 release
  StrCmp $4 0 0 release
  StrCpy $owned 1
release:
  ${IUnknown::Release} $0 ""
end:
FunctionEnd

Function ${prefix}Registration
  SetRegView 64
  ClearErrors
  StrCpy $reason "无法读取安装登记，请检查注册表权限。"
  StrCpy $registered ""
  StrCpy $ownsNotice ""
  StrCpy $oldRuntime ""
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000001, w "${KEY}", i 0, i 0x20119, *p .r1) i.r0'
  StrCmp $0 2 ok
  StrCmp $0 0 0 bad
  System::Call 'advapi32::RegCloseKey(p r1)'
  ReadRegStr $oldRuntime HKCU "${KEY}" "OcrFileIds"
  ReadRegStr $ownsNotice HKCU "${KEY}" "NoticeOwned"
  ClearErrors
  ReadRegStr $registered HKCU "${KEY}" "InstallLocation"
  IfErrors bad
  StrCmp $registered "" bad
  StrCpy $reason "安装登记的 Owner 缺失或不匹配。"
  ClearErrors
  ReadRegStr $0 HKCU "${KEY}" "Owner"
  IfErrors bad
  StrCmpS $0 "LolHelper.Archive.1" ok
bad:
  SetErrors
  Return
ok:
  ClearErrors
FunctionEnd

Function ${prefix}Validate
  !insertmacro check registration
  StrCpy $migrate 0
  StrCpy $registrationOK 0
  Call ${prefix}Registration
  IfErrors invalid
  StrCpy $reason "安装登记已变化，请关闭并重新打开安装程序。"
  StrCmpS $registered $previous 0 invalid
  StrCpy $registrationOK 1
  StrCpy $suggestionRoot ""
  !insertmacro validateVolume $choice invalid
!if "${prefix}" == ""
  ${If} $previous != ""
  ${AndIf} $explicitPath == 1
    StrCpy $reason "升级参数 /D= 必须与原安装位置一致。"
    !insertmacro check upgrade-path
    StrCmpS $choice $previous 0 invalid
  ${EndIf}
!endif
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
  !insertmacro check character
  StrCpy $0 $R0 1
  StrCmp $0 "" endComponent
  StrCpy $R0 $R0 "" 1
  StrCmpS $0 "\" separator
  StrCpy $2 '$\"<>:/|?*'
  System::Call 'kernel32::FindStringOrdinal(i 0x400000,w r2,i -1,w r0,i 1,i 0) i.r1'
  StrCmp $1 -1 0 invalid
  !insertmacro check character-type
  System::Call 'kernel32::GetStringTypeW(i 1,w r0,i 1,*i .r1) i.r3'
  IntCmp $3 0 invalid
  IntOp $1 $1 & 32
  StrCmp $1 0 0 invalid
  StrCpy $R1 "$R1$0"
  Goto character
separator:
  !insertmacro check separator
  StrCmp $R0 "" invalid
endComponent:
  !insertmacro check component
  StrCmp $R1 "" invalid
  StrCpy $0 $R1 1 -1
  StrCmp $0 "." invalid
  StrCmp $0 " " invalid
  !insertmacro check dos-name
  System::Call 'ntdll::RtlIsDosDeviceName_U(w R1) i.r0'
  StrCmp $0 0 0 invalid
  StrCpy $leaf "HexScope"
  StrCpy $2 $R1 8
  System::Call 'kernel32::CompareStringOrdinal(w r2,i -1,w "HexScope",i -1,i 1) i.r3'
  !insertmacro check hexscope-prefix
  IntCmp $3 0 invalid
  StrCmp $3 2 reserved
  StrCpy $leaf "LolHelper"
  StrCpy $0 $leaf
  StrCpy $2 $R1 9
  System::Call 'kernel32::CompareStringOrdinal(w r2,i -1,w r0,i -1,i 1) i.r3'
  !insertmacro check lolhelper-prefix
  IntCmp $3 0 invalid
  StrCmp $3 2 0 ancestor
reserved:
  !insertmacro check nested-product
  StrCmp $R0 "" dedicated
  StrCpy $reason "请勿在 HexScope 或 LolHelper 专用路径下嵌套安装。"
  Goto invalid
ancestor:
  StrCpy $parent "$parent\$R1"
  !insertmacro check windows-directory
  StrCmp $parent $WINDIR notWritable
  !insertmacro check parent-attributes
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
  !insertmacro check parent-create
  StrCpy $R3 $parent
  Call ${prefix}CreatePrivate
  StrCmp $0 1 0 notWritable
lockParent:
  StrCmp $commitPath 1 0 advance
  !insertmacro check parent-pin
  StrCpy $R3 $parent
  Call ${prefix}Pin
  IfErrors unsafe
advance:
  StrCmp $R0 "" appendLeaf component
notWritable:
  StrCpy $reason "所选目录需要管理员权限或无法写入，请改选其他目录。"
  Goto invalid
unsafe:
  StrCpy $reason "父目录不可访问、不是普通目录或包含重解析点。$\r$\n$parent"
  Goto invalid
appendLeaf:
  !insertmacro check append-leaf
  StrCpy $reason "升级或卸载必须指定原安装目录。"
!if "${prefix}" == ""
  StrCmp $previous "" +2
  StrCmp $explicitPath 1 invalid
!else
  Goto invalid
!endif
  StrCpy $reason "补全后的路径超过 210 个字符。"
  StrCpy $leaf HexScope
  StrCpy $R1 $leaf
  StrCpy $choice "$parent\$R1"
  StrLen $0 $choice
  IntCmp $0 210 +1 +1 invalid
dedicated:
  StrCpy $INSTDIR $choice
  !insertmacro check normalized-path
  StrCmpS $INSTDIR $choice 0 invalid
  ${If} $previous != ""
    !insertmacro check registered-location
    StrCpy $reason "不支持移到此目录。原安装位置：$\r$\n$previous"
    System::Call 'kernel32::CompareStringOrdinal(w "$previous",i -1,w "$INSTDIR",i -1,i 1) i.r3'
    StrCmp $3 2 inplace
!if "${prefix}" == ""
    IfSilent invalid
    StrCmp $migrationPath "" invalid
    StrCmpS $choice $migrationPath 0 invalid
    StrCpy $migrate 1
    Goto checkLeaf
!else
    Goto invalid
!endif
inplace:
    StrCpy $INSTDIR $previous
  ${EndIf}
!if "${prefix}" == ""
checkLeaf:
!endif
  StrCpy $reason "HexScope 或 LolHelper 后仅可加短横线和 1 至 63 个英文字母、数字、短横线或下划线。"
  !insertmacro check leaf-prefix
  StrCpy $0 "$parent\$leaf"
  StrLen $1 $0
  StrCpy $2 $INSTDIR $1
  ; Avoid locale-dependent prefix comparisons. Handle the exact default
  ; without taking a substring at the end of the input.
  System::Call 'kernel32::CompareStringOrdinal(w r2, i -1, w r0, i -1, i 1) i.r3'
  StrCmp $3 2 0 invalid
  !insertmacro check leaf-length
  StrLen $3 $INSTDIR
  IntCmp $3 $1 pathOK invalid +1
  !insertmacro check suffix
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
  !insertmacro check suffix-character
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
  StrCpy $reason "所选目录需要管理员权限或无法写入，请改选其他目录。"
  !insertmacro check target-attributes
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0 ?e'
  Pop $1
!if "${prefix}" == ""
  ${If} $previous == ""
    StrCmp $0 -1 0 occupied
    StrCmp $1 3 valid
    StrCmp $1 2 valid invalid
occupied:
    StrCpy $suggestionRoot $parent
    StrCpy $reason "此路径已被占用，请选择尚不存在的新目录。"
    Goto invalid
  ${EndIf}
!endif
  StrCmp $previous "" invalid
  ${If} $migrate == 1
    StrCpy $reason "新目录已存在或不可访问，请保留原位置。"
    StrCmp $0 -1 0 invalid
    StrCmp $1 2 0 invalid
    System::Call 'kernel32::GetFileAttributesW(w "$previous") i.r0'
  ${EndIf}
  StrCpy $reason "原安装目录不存在、无法访问或是重解析点。"
  IntOp $0 $0 & 0x410
  IntCmp $0 16 +1 invalid invalid
  StrCmp $commitPath 1 0 valid
  !insertmacro check target-pin
  StrCpy $R3 $previous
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
  System::Alloc 8
  Pop $5
  StrCmp $5 0 closePin
  System::Call 'kernel32::GetFileInformationByHandleEx(p r4,i 9,p r5,i 8) i.r6'
  System::Call '*$5(i .r7)'
  System::Free $5
  StrCmp $6 1 0 closePin
  IntOp $7 $7 & 0x410
  StrCmp $7 16 0 closePin
  StrCpy $targetHandle $4
  ClearErrors
  Return
closePin:
  System::Call 'kernel32::CloseHandle(p r4)'
denied:
  SetErrors
FunctionEnd

; SECURITY_ATTRIBUTES for the 32-bit installer. Never reset an existing ACL.
Function ${prefix}CreatePrivate
  System::Call 'advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorW(w "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;$sidText)",i 1,*p .r4,p 0) i.r0'
  StrCmp $0 1 0 finish
  System::Call '*(i 12,p r4,i 0) p.r5'
  StrCpy $0 0
  StrCmp $5 0 freeDescriptor
  System::Call 'kernel32::CreateDirectoryW(w "$R3",p r5) i.r0'
  System::Free $5
freeDescriptor:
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
!macro decimalCompare prefix
Function ${prefix}ComparePart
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

!macroend
!insertmacro decimalCompare ""
!insertmacro decimalCompare "un."

; Validate both fields even if an earlier component decided the order.
Function ComparePrereleaseField
  StrCmp $installedPart "0" invalid
  Call ComparePart
  StrCmp $comparison 2 invalid
  StrCmp $versionOrder 0 0 bounds
  StrCpy $versionOrder $comparison
bounds:
  StrCpy $incomingPart "65534"
  Call ComparePart
  StrCmp $comparison 1 invalid
  ClearErrors
  Return
invalid:
  SetErrors
FunctionEnd

Function CheckUpgrade
  StrCpy $installedPart $oldSeq
  StrCpy $incomingPart "${BUILD_SEQ}"
  Call ComparePart
  IntCmp $comparison 0 sameSequence checkVersion reject
sameSequence:
  StrCmpS $oldVersion "${APP_VERSION}" checkVersion reject
checkVersion:
  StrCpy $R0 $oldVersion
  StrCpy $R1 "${VERSION_CORE}"
  StrCpy $R5 ""
  StrCpy $R7 3 ; stable
  StrCpy $R2 0
  StrCpy $versionOrder 0

component:
  StrCpy $installedPart ""
  StrCpy $incomingPart ""
readOld:
  StrCpy $R3 $R0 1
  StrCmp $R3 "" oldEnd
  StrCmp $R3 "-" 0 normalDigit
  StrCpy $R5 $R0 4
  StrCmpS $R5 "-rc." 0 tryBeta
  StrCpy $R7 2
  StrCpy $R5 $R0 "" 4
  Goto suffix
tryBeta:
  StrCpy $R5 $R0 6
  StrCmpS $R5 "-beta." 0 tryAlpha
  StrCpy $R7 1
  StrCpy $R5 $R0 "" 6
  Goto suffix
tryAlpha:
  StrCpy $R5 $R0 7
  StrCmpS $R5 "-alpha." 0 reject
  StrCpy $R7 0
  StrCpy $R5 $R0 "" 7
suffix:
  StrCmp $R5 "" reject
  StrCmp $R5 "0" reject
  StrCpy $R3 ""
  Goto oldEnd
normalDigit:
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
  StrCpy $incomingPart "65535"
  Call ComparePart
  StrCmp $comparison 1 reject
  IntOp $R2 $R2 + 1
  IntCmp $R2 3 complete component reject
complete:
  StrCpy $installedPart $R7
  StrCpy $incomingPart "${VERSION_STAGE}"
  Call ComparePart
  StrCmp $versionOrder 0 0 stageCompared
  StrCpy $versionOrder $comparison
stageCompared:
  StrCmp $R7 3 decided
  StrCpy $incomingPart "${VERSION_NUMBER}"
  StrCpy $installedPart ""
splitPrerelease:
  StrCpy $R6 $R5 1
  StrCmp $R6 "" comparePrerelease
  StrCpy $R5 $R5 "" 1
  StrCmp $R6 "." comparePrerelease
  StrCpy $installedPart "$installedPart$R6"
  Goto splitPrerelease
comparePrerelease:
  Call ComparePrereleaseField
  IfErrors reject
  StrCmp $R6 "" decided
  StrCpy $installedPart $R5
  StrCpy $incomingPart "${VERSION_PATCH}"
  Call ComparePrereleaseField
  IfErrors reject decided
decided:
  StrCmp $versionOrder 1 reject
  ClearErrors
  Return
reject:
  SetErrors
FunctionEnd

Function Recommend
  StrCpy $recommended "$suggestionRoot\HexScope"
  StrCpy $2 1
probe:
  System::Call 'kernel32::GetFileAttributesW(w "$recommended") i.r0 ?e'
  Pop $1
  StrCmp $0 -1 0 next
  StrCmp $1 2 available unavailable
next:
  IntOp $2 $2 + 1
  IntCmp $2 100 unavailable +1 unavailable
  StrCpy $recommended "$suggestionRoot\HexScope-$2"
  Goto probe
unavailable:
  StrCpy $recommended ""
available:
FunctionEnd

Function DirectoryEnter
  Call Validate
  StrCmp $registrationOK 1 +4
  MessageBox MB_ICONSTOP "$reason"
  SetErrorLevel ${FAILURE}
  Quit
  StrCmp $migrationPath "" done
  StrCpy $directoryText "可迁移到同级 HexScope 目录。若要原地升级，请填回原位置。$\r$\n$previous"
done:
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
  ${If} $previous == ""
    ; Check the closest existing parent before leaving the directory page.
    StrCpy $R3 $parent
probeParent:
    StrLen $0 $R3
    IntCmp $0 2 parentOK parentOK
    System::Call 'kernel32::CreateFileW(w "$R3",i 4,i 7,p 0,i 3,i 0x02200000,p 0) p.r0 ?e'
    Pop $1
    StrCmp $0 -1 0 writable
    StrCmp $1 2 higher
    StrCmp $1 3 higher
    MessageBox MB_ICONSTOP "所选目录需要管理员权限或无法写入，请改选其他目录。"
    Goto stay
higher:
    ${GetParent} "$R3" $R3
    Goto probeParent
writable:
    System::Call 'kernel32::CloseHandle(p r0)'
parentOK:
  ${EndIf}
  StrCmpS $R9 $choice done
  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "确认安装到以下位置？$\r$\n$choice" IDOK done
  Goto stay
tooLong:
  MessageBox MB_ICONSTOP "所选路径超过 210 个字符，请缩短路径。"
  Goto stay
rejected:
  StrCmp $registrationOK 1 0 explain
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
  StrCpy $selectedMigration $migrate
FunctionEnd

!macro move from to fail
  System::Call 'kernel32::MoveFileW(w "${from}", w "${to}") i.r9'
  StrCmp $9 1 +2
  Goto ${fail}
!macroend
!macro verifyOriginal file count failure
  !insertmacro secure "$previous\${file}" 0 ${failure}
!macroend

!macro inspectOriginal file count
  !insertmacro verifyOriginal "${file}" ${count} stop
!macroend

!macro backup file count
  !insertmacro step 4${count}
!ifndef UNINSTALL_BACKUP
  ${If} $migrate == 1
    !insertmacro verifyOriginal "${file}" ${count} failed
  ${Else}
!endif
    System::Call 'kernel32::GetFileAttributesW(w "$previous\${file}") i.r0'
    IntOp $0 $0 & 0x410
    IntCmp $0 0 +1 failed failed
    System::Call 'kernel32::CreateFileW(w "$previous\${file}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r8'
    StrCmp $8 -1 failed
    System::Call 'kernel32::CloseHandle(p r8)'
!ifndef UNINSTALL_BACKUP
  ${EndIf}
!endif
  !insertmacro move "$previous\${file}" "$INSTDIR\.lh-stage\${file}.old" failed
  StrCpy $moved ${count}
!macroend
!macro place file count
  !insertmacro step 5${count}
  !insertmacro move "$INSTDIR\.lh-stage\${file}" "$INSTDIR\${file}" failed
  StrCpy $placed ${count}
!macroend
Var restoreFailed
!macro restore from to
  System::Call 'kernel32::MoveFileW(w "${from}", w "${to}") i.r9'
  StrCmp $9 1 +2
  StrCpy $restoreFailed 1
!macroend
!macro checkRestore prefix
  ${If} $restoreFailed == 1
!ifdef CI_DIAGNOSTIC
    StrCpy $ciCheck "restore"
    Call ${prefix}ReportFailure
!endif
    MessageBox MB_ICONSTOP "部分文件未能恢复。备份位置：$\r$\n$INSTDIR\.lh-stage" /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
!macroend
!macro rollback file count
  ${If} $placed >= ${count}
    ClearErrors
    Delete "$INSTDIR\${file}"
    IfErrors 0 +2
    StrCpy $restoreFailed 1
  ${EndIf}
  ${If} $moved >= ${count}
    !insertmacro restore "$INSTDIR\.lh-stage\${file}.old" "$previous\${file}"
  ${EndIf}
!macroend

; A fixed 24-character slot binds each owned file to volume and file ID.
; Append only. Missing files may be repaired, replacements are never adopted.
Var newRuntime
Var savedMoved
!macro runtimeFile action file count offset
!if "${action}" == "declare"
  Var backed${count}
!else if "${action}" == "extract"
  File "${INPUT_DIR}\${file}"
!else if "${action}" == "normalize"
  !insertmacro secure "$INSTDIR\.lh-stage\${file}" 0 failed
  StrCpy $newRuntime "$newRuntime$objectId"
!else if "${action}" == "backup"
  !insertmacro step 4${count}
  StrCpy $backed${count} 0
  StrCpy $R3 "$previous\${file}"
  System::Call 'kernel32::GetFileAttributesW(w "$R3") i.r0 ?e'
  Pop $1
  ${If} $0 == -1
    StrCmp $1 2 0 failed
  ${Else}
    StrCpy $securityKind 0
    StrCpy $securityMode 0
!ifdef UNINSTALL_BACKUP
    Call un.SecureObject
!else
    Call SecureObject
!endif
    IfErrors failed
    StrCpy $0 $oldRuntime 24 ${offset}
    StrCmpS $0 $objectId 0 failed
    StrCpy $savedMoved $moved
    !insertmacro backup "${file}" ${count}
    StrCpy $moved $savedMoved
    StrCpy $backed${count} 1
  ${EndIf}
!else if "${action}" == "rollback"
  ${If} $placed >= ${count}
    ClearErrors
    Delete "$INSTDIR\${file}"
    IfErrors 0 +2
    StrCpy $restoreFailed 1
  ${EndIf}
  ${If} $backed${count} == 1
    !insertmacro restore "$INSTDIR\.lh-stage\${file}.old" "$previous\${file}"
  ${EndIf}
!else if "${action}" != "inspectOriginal"
  !insertmacro ${action} "${file}" ${count}
!endif
!macroend
!macro runtimeFiles action
  !insertmacro runtimeFile "${action}" "onnxruntime.dll" 6 0
  !insertmacro runtimeFile "${action}" "ORT-LICENSE.txt" 7 24
  !insertmacro runtimeFile "${action}" "ORT-ThirdPartyNotices.txt" 8 48
  !insertmacro runtimeFile "${action}" "msvcp140.dll" 9 72
  !insertmacro runtimeFile "${action}" "msvcp140_1.dll" 10 96
  !insertmacro runtimeFile "${action}" "msvcp140_2.dll" 11 120
  !insertmacro runtimeFile "${action}" "msvcp140_atomic_wait.dll" 12 144
  !insertmacro runtimeFile "${action}" "msvcp140_codecvt_ids.dll" 13 168
  !insertmacro runtimeFile "${action}" "vcruntime140.dll" 14 192
  !insertmacro runtimeFile "${action}" "vcruntime140_1.dll" 15 216
  !insertmacro runtimeFile "${action}" "vcruntime140_threads.dll" 16 240
  !insertmacro runtimeFile "${action}" "concrt140.dll" 17 264
  !insertmacro runtimeFile "${action}" "PP-OCRv5-LICENSE" 18 288
  !insertmacro runtimeFile "${action}" "PP-OCRv5-MODEL_LICENSES.md" 19 312
  !insertmacro runtimeFile "${action}" "PP-OCRv5-SOURCES.txt" 20 336
!macroend
!insertmacro runtimeFiles declare
!macro files action
  !insertmacro ${action} "LolHelper.exe" 1
  !insertmacro ${action} "app.exe" 2
  !insertmacro ${action} "LolHelper.ico" 3
  !insertmacro ${action} "Uninstall.exe" 4
!if "${action}" == "inspectOriginal"
  ${If} $ownsNotice == "1"
    System::Call 'kernel32::GetFileAttributesW(w "$previous\NOTICE.txt") i.r0 ?e'
    Pop $1
    ${If} $0 == -1
      StrCmp $1 2 0 stop
    ${Else}
      !insertmacro inspectOriginal "NOTICE.txt" 5
    ${EndIf}
  ${EndIf}
!else if "${action}" == "backup"
  ; Older installations do not own any existing NOTICE.txt.
  ${If} $ownsNotice == "1"
  ${AndIf} ${FileExists} "$previous\NOTICE.txt"
    !insertmacro backup "NOTICE.txt" 5
  ${EndIf}
!else
  !insertmacro ${action} "NOTICE.txt" 5
!endif
  !insertmacro runtimeFiles "${action}"
!macroend
!macro clean file count
  Delete "$INSTDIR\.lh-stage\${file}"
!macroend
!macro discard file count
  Delete "$INSTDIR\.lh-stage\${file}.old"
!macroend

!macro updateLink id folder
  StrCpy $linkPath "${folder}\$sourceLink"
  StrCpy $stamp $${id}Old
  Push $INSTDIR
  StrCpy $INSTDIR $previous
  Call InspectLink
  Pop $INSTDIR
  StrCpy $${id}New 0
  ${If} $migrate == 1
  ${AndIf} $owned == 1
    !insertmacro move "$linkPath" "$linkPath.lh-old" failed
    StrCpy $${id}Removed 1
    StrCpy $owned 0
  ${EndIf}
  ${If} $owned == 1
    ${If} $${id}Want == 1
      ${If} $sourceLink != "${LINK}"
        ; Same-directory rename preserves the original shortcut and stamp.
        ; Never adopt the destination, even if its contents look identical.
        System::Call 'kernel32::MoveFileW(w "$linkPath",w "${folder}\${LINK}") i.r9 ?e'
        Pop $8
        ${If} $9 != 1
          StrCmp $8 80 conflict${id}
          StrCmp $8 183 conflict${id}
          Goto failed
conflict${id}:
          DetailPrint "同名文件已存在，已保留原快捷方式：$linkPath"
          Goto skip${id}
        ${EndIf}
        StrCpy $${id}Renamed 1
      ${EndIf}
      StrCpy $${id}New $stamp
    ${Else}
      !insertmacro move "$linkPath" "$linkPath.lh-old" failed
      StrCpy $${id}Removed 1
    ${EndIf}
  ${ElseIf} $${id}Want == 1
    StrCpy $linkPath "${folder}\${LINK}"
    ; Silent upgrades never recreate a link lost during setup.
    ${If} $previous != ""
      IfSilent skip${id}
    ${EndIf}
    ClearErrors
    CreateShortcut "$INSTDIR\.lh-stage\${id}.lnk" "$INSTDIR\LolHelper.exe" "" "$INSTDIR\LolHelper.ico"
    IfErrors failed
    System::Call 'kernel32::CopyFileW(w "$INSTDIR\.lh-stage\${id}.lnk",w "$linkPath",i 1) i.r0'
    StrCmp $0 1 0 failed
    StrCpy $${id}Made 1
    ClearErrors
    GetFileTime "$linkPath" $0 $1
    IfErrors failed
    StrCpy $${id}New "$0:$1"
skip${id}:
  ${EndIf}
!macroend

!macro finishLink id folder rollback
  Delete "$INSTDIR\.lh-stage\${id}.lnk"
  StrCpy $linkPath "${folder}\$sourceLink"
!if ${rollback}
  StrCpy $linkPath "${folder}\${LINK}"
  ${If} $${id}Renamed == 1
    StrCpy $stamp $${id}Old
    Call InspectLink
    ${If} $owned == 1
      !insertmacro restore "$linkPath" "${folder}\$sourceLink"
    ${Else}
      StrCpy $restoreFailed 1
    ${EndIf}
  ${EndIf}
  ${If} $${id}Made == 1
    StrCpy $stamp $${id}New
    Call InspectLink
    ${If} $owned == 1
      ClearErrors
      Delete "$linkPath"
      IfErrors 0 +2
      StrCpy $restoreFailed 1
    ${Else}
      StrCpy $restoreFailed 1
    ${EndIf}
  ${EndIf}
!endif
  ${If} $${id}Removed == 1
    StrCpy $linkPath "${folder}\$sourceLink"
!if ${rollback}
    !insertmacro restore "$linkPath.lh-old" "$linkPath"
!else
    Delete "$linkPath.lh-old"
!endif
  ${EndIf}
!macroend

Var currentUpdate
Var pendingUpdate
Var keepUpdate
Var currentSaved
Var pendingSaved
Var updatePlaced
Var fixedPlaced
Var fixedCreated
Var fixedSeq
Var fixedPending
Var fixedSaved
Var pendingDirSaved
Var keepFixed

; Both REG_SZ values are absent on legacy installs. Never infer ownership
; from BuildSeq alone. RRF_SUBKEY_WOW6464KEY | RRF_RT_REG_SZ.
!macro readUpdate name dest code
  ; Query stored bytes exactly. RegGetValueW can reserve an extra terminator.
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000001,w "${KEY}",i 0,i 0x101,*p .r3) i.r0'
  StrCmp $0 0 0 failed
  System::Call 'advapi32::RegQueryValueExW(p r3,w "${name}",p 0,*i .r2,p 0,*i .r1) i.r0'
  System::Call 'advapi32::RegCloseKey(p r3)'
  StrCmp $2 1 0 failed
!ifdef CI_DIAGNOSTIC
  IntOp $ciStep $0 + ${code}000
!endif
  StrCmp $0 0 0 failed
  !insertmacro step ${code}1
  IntCmp $1 42 +1 +1 failed
  !insertmacro step ${code}2
  ClearErrors
  ReadRegStr ${dest} HKCU "${KEY}" "${name}"
  IfErrors failed
  StrLen $2 ${dest}
  IntOp $2 $2 + 1
  IntOp $2 $2 * 2
!ifdef CI_DIAGNOSTIC
  IntOp $ciStep $1 + ${code}300
!endif
  IntCmp $2 $1 +1 failed failed
!macroend

!macro saveUpdate prefix seq saved fixed
!if ${fixed}
  ; Only registered, private, single-payload directories may be moved.
  StrCpy $R3 "$previous\Update-${seq}"
  StrCpy $securityKind 16
  StrCpy $securityMode 0
  Call ${prefix}SecureObject
  IfErrors failed
  ClearErrors
  FindFirst $4 $5 "$R3\*"
  IfErrors failed
  ${Do}
    ${If} $5 != "."
    ${AndIf} $5 != ".."
    ${AndIf} $5 != "Update.exe"
      FindClose $4
      Goto failed
    ${EndIf}
    FindNext $4 $5
  ${LoopUntil} ${Errors}
  FindClose $4
  ClearErrors
  StrCpy $7 "$R3\Update.exe"
!else
  StrCpy $7 "$previous\Update-${seq}.exe"
!endif
  System::Call 'kernel32::GetFileAttributesW(w r7) i.r0 ?e'
  Pop $1
  ${If} $0 == -1
    StrCmp $1 2 0 failed
!if ${fixed}
    !insertmacro move "$previous\Update-${seq}" "$INSTDIR\.lh-stage\fixed-${seq}" failed
    StrCpy ${saved} 1
!endif
  ${Else}
    IntOp $0 $0 & 0x411
    StrCmp $0 0 0 failed
!if ${fixed}
    ; Verify the original ACL even when the running image is read-locked.
    StrCpy $R3 "$7"
    StrCpy $securityKind 0
    StrCpy $securityMode 4
    Call ${prefix}SecureObject
    IfErrors failed
    StrCpy $7 "$R3"
!else if "${prefix}" == ""
    ${If} $migrate == 1
      !insertmacro secure "$7" 0 failed
      StrCpy $7 "$R3"
    ${EndIf}
!endif
    ; Open the entry itself and reject hard links (nNumberOfLinks at 40).
    System::Call 'kernel32::CreateFileW(w r7,i 0,i 7,p 0,i 3,i 0x200000,p 0) p.r8'
    StrCmp $8 -1 failed
    System::Alloc 52
    Pop $6
    ${If} $6 == 0
      System::Call 'kernel32::CloseHandle(p r8)'
      Goto failed
    ${EndIf}
    System::Call 'kernel32::GetFileInformationByHandle(p r8,p r6) i.r9'
    System::Call 'kernel32::CloseHandle(p r8)'
    System::Call '*$6(i .r0,i,i,i,i,i,i,i,i,i,i .r3)'
    System::Free $6
    StrCmp $9 1 0 failed
    IntOp $0 $0 & 0x411
    StrCmp $0 0 0 failed
    StrCmp $3 1 0 failed
    System::Call 'kernel32::CreateFileW(w r7,i 0x40000000,i 0,p 0,i 3,i 0x200000,p 0) p.r8 ?e'
    Pop $1
    ${If} $8 == -1
!if "${prefix}" == ""
      StrCmp $migrate 1 failed
      StrCmp $1 32 +2
      StrCmp $1 5 0 failed
      StrCmpS ${seq} "${BUILD_SEQ}" failed
      ${If} $keepUpdate != ""
        StrCmp $keepUpdate ${seq} 0 failed
      ${EndIf}
!if ${fixed}
      StrCpy $keepFixed ${seq}
!endif
      StrCpy $keepUpdate ${seq}
!else
      Goto failed
!endif
    ${Else}
      System::Call 'kernel32::CloseHandle(p r8)'
!if ${fixed}
      !insertmacro move "$previous\Update-${seq}" "$INSTDIR\.lh-stage\fixed-${seq}" failed
      StrCpy ${saved} 1
!else
      ${If} $keepFixed != ${seq}
        !insertmacro move "$7" "$INSTDIR\.lh-stage\Update-${seq}.old" failed
        StrCpy ${saved} 1
      ${EndIf}
!endif
    ${EndIf}
  ${EndIf}
!macroend

!macro saveFixed prefix seq saved
  ${If} ${seq} != ""
    System::Call 'kernel32::GetFileAttributesW(w "$previous\Update-${seq}") i.r0 ?e'
    Pop $1
    ${If} $0 == -1
      ; Repair a missing directory, but never follow a redirect.
      StrCmp $1 2 0 failed
    ${Else}
      !insertmacro saveUpdate "${prefix}" ${seq} ${saved} 1
    ${EndIf}
  ${EndIf}
!macroend

!macro prepareUpdates prefix
  !insertmacro step 37
  System::Call 'advapi32::RegGetValueW(p 0x80000001,w "${KEY}",w "FixedUpdateSeq",i 0x10002,p 0,p 0,p 0) i.r0'
  ${If} $0 != 2
    !insertmacro readUpdate FixedUpdateSeq $fixedSeq 7
    StrCmp $fixedSeq "" failed
    !insertmacro readUpdate PendingFixedSeq $fixedPending 8
  ${Else}
    System::Call 'advapi32::RegGetValueW(p 0x80000001,w "${KEY}",w "PendingFixedSeq",i 0x10002,p 0,p 0,p 0) i.r0'
    StrCmp $0 2 0 failed
  ${EndIf}
  System::Call 'advapi32::RegGetValueW(p 0x80000001,w "${KEY}",w "UpdateSeq",i 0x10002,p 0,p 0,p 0) i.r0'
  ${If} $0 == 2
    System::Call 'advapi32::RegGetValueW(p 0x80000001,w "${KEY}",w "PendingUpdateSeq",i 0x10002,p 0,p 0,p 0) i.r0'
    StrCmp $fixedSeq "" 0 failed
    !insertmacro step 90
    StrCmp $0 2 0 failed
  ${Else}
    !insertmacro readUpdate UpdateSeq $currentUpdate 7
    !insertmacro readUpdate PendingUpdateSeq $pendingUpdate 8
    !insertmacro step 91
    ReadRegStr $incomingPart HKCU "${KEY}" "BuildSeq"
    IfErrors failed
    !insertmacro step 92
    StrCmpS $currentUpdate $incomingPart 0 failed
    ${If} $fixedSeq != ""
      StrCmpS $fixedSeq $currentUpdate 0 failed
      ${If} $fixedPending != ""
        StrCmpS $fixedPending $pendingUpdate 0 failed
      ${EndIf}
    ${EndIf}
    !insertmacro step 93
    StrCpy $installedPart $currentUpdate
    StrCpy $incomingPart "18446744073709551615"
    Call ${prefix}ComparePart
    IntCmp $comparison 0 +1 +1 failed
    ${If} $pendingUpdate != ""
      !insertmacro step 94
      StrCpy $installedPart $pendingUpdate
      StrCpy $incomingPart $currentUpdate
      Call ${prefix}ComparePart
      StrCmp $comparison -1 0 failed
      !insertmacro step 38
      !insertmacro saveFixed "${prefix}" $fixedPending $pendingDirSaved
      !insertmacro saveUpdate "${prefix}" $pendingUpdate $pendingSaved 0
    ${EndIf}
    !insertmacro step 39
    !insertmacro saveFixed "${prefix}" $fixedSeq $fixedSaved
    !insertmacro saveUpdate "${prefix}" $currentUpdate $currentSaved 0
  ${EndIf}
!macroend

!macro finishFixed seq saved rollback
  ${If} ${saved} == 1
!if ${rollback}
    !insertmacro restore "$INSTDIR\.lh-stage\fixed-${seq}" "$previous\Update-${seq}"
!else
    Delete "$INSTDIR\.lh-stage\fixed-${seq}\Update.exe"
    RMDir "$INSTDIR\.lh-stage\fixed-${seq}"
!endif
  ${EndIf}
!macroend
!macro finishUpdates rollback
  !insertmacro finishFixed $currentUpdate $fixedSaved ${rollback}
  !insertmacro finishFixed $pendingUpdate $pendingDirSaved ${rollback}
  !insertmacro finishUpdate $currentUpdate $currentSaved ${rollback}
  !insertmacro finishUpdate $pendingUpdate $pendingSaved ${rollback}
!macroend
!macro finishUpdate seq saved rollback
  ${If} ${saved} == 1
!if ${rollback}
    !insertmacro restore "$INSTDIR\.lh-stage\Update-${seq}.old" "$previous\Update-${seq}.exe"
!else
    Delete "$INSTDIR\.lh-stage\Update-${seq}.old"
!endif
  ${EndIf}
!macroend

; Match the protected installer DACL exactly on directories. Files inherit
; these three ACEs without OI/CI. Never rewrite an existing ACL or owner.
Var securityOK

!macro checkAllow index sid mask
  System::Call 'advapi32::GetAce(p r2,i ${index},*p .r4) i.r0'
  StrCmp $0 1 0 releaseSD
  System::Call '*$4(i .r5,i .r6)'
  IntOp $5 $5 & 0xffff
  ${If} $securityKind == 16
    StrCmp $5 768 0 releaseSD
  ${Else}
    ; INHERITED_ACE may be absent on volumes without auto-inheritance.
    IntOp $5 $5 & 0xefff
    StrCmp $5 0 0 releaseSD
  ${EndIf}
  IntCmp $6 ${mask} +1 releaseSD releaseSD
  IntOp $4 $4 + 8
!if ${sid} == 0
  System::Call 'advapi32::EqualSid(p r4,p "$userSid") i.r0'
!else
  System::Call 'advapi32::IsWellKnownSid(p r4,i ${sid}) i.r0'
!endif
  StrCmp $0 1 0 releaseSD
!macroend

!macro objectCheck prefix
Function ${prefix}SecureObject
  StrCpy $securityOK 0
  ; READ_CONTROL | FILE_READ_ATTRIBUTES.
  StrCpy $0 0x20080
  StrCpy $1 3
  StrCmp $securityKind 16 +3
  StrCmp $securityMode 4 +2
  StrCpy $1 0
  ; Probe exclusive write access on the same no-follow handle.
  ${If} $migrate == 1
  ${AndIf} $securityKind == 0
    StrCpy $0 0x40020080
  ${EndIf}
  System::Call 'kernel32::CreateFileW(w "$R3",i r0,i r1,p 0,i 3,i 0x02200000,p 0) p.r8'
  StrCmp $8 -1 denied
  System::Alloc 52
  Pop $6
  StrCmp $6 0 closeObject
  System::Call 'kernel32::GetFileInformationByHandle(p r8,p r6) i.r9'
  Push $4
  Push $7
  System::Call '*$6(i .r0,i,i,i,i,i,i,i .r4,i,i,i .r3,i .r5,i .r7)'
  IntFmt $4 "%08X" $4
  IntFmt $5 "%08X" $5
  IntFmt $7 "%08X" $7
  StrCpy $objectId "$4$5$7"
  Pop $7
  Pop $4
  System::Free $6
  StrCmp $9 1 0 closeObject
  IntOp $0 $0 & 0x410
  StrCmp $0 $securityKind 0 closeObject
  StrCmp $securityKind 16 inspect
  StrCmp $3 1 0 closeObject
inspect:
  System::Call 'advapi32::GetSecurityInfo(p r8,i 1,i 5,*p .r1,p 0,*p .r2,p 0,*p .r3) i.r0'
  StrCmp $0 0 0 closeObject
  StrCmp $1 0 releaseSD
  StrCmp $2 0 releaseSD
  ${If} $securityKind == 16
    System::Call 'advapi32::GetSecurityDescriptorControl(p r3,*i .r5,*i .r6) i.r0'
    StrCmp $0 1 0 releaseSD
    IntOp $5 $5 & 0x1000
    StrCmp $5 4096 0 releaseSD
  ${EndIf}
  System::Call '*$2(i,i .r5)'
  IntOp $5 $5 & 0xffff
  StrCmp $5 3 0 releaseSD
  !insertmacro checkAllow 0 22 0x1f01ff
  !insertmacro checkAllow 1 26 0x1f01ff
  ${If} $securityMode == 5
    !insertmacro checkAllow 2 27 0x1200a9
  ${Else}
    !insertmacro checkAllow 2 0 0x1f01ff
  ${EndIf}
  System::Call 'advapi32::IsWellKnownSid(p r1,i 22) i.r0'
  StrCmp $0 1 verified
  System::Call 'advapi32::IsWellKnownSid(p r1,i 26) i.r0'
  StrCmp $0 1 verified
  StrCmp $securityMode 5 releaseSD
  System::Call 'advapi32::EqualSid(p r1,p "$userSid") i.r0'
  StrCmp $0 1 0 releaseSD
verified:
  StrCpy $securityOK 1
releaseSD:
  System::Call 'kernel32::LocalFree(p r3) p'
closeObject:
  System::Call 'kernel32::CloseHandle(p r8) i.r0'
  StrCmp $0 1 0 denied
  StrCmp $securityOK 1 0 denied
  ClearErrors
  Return
denied:
  SetErrors
FunctionEnd

!macroend
!insertmacro objectCheck ""
!insertmacro objectCheck "un."

!macro secure path kind failure
  StrCpy $R3 "${path}"
  StrCpy $securityKind ${kind}
  StrCpy $securityMode 0
  Call SecureObject
  IfErrors ${failure}
!macroend

Var oldIcon
Var oldQuiet
Section "Install"
  !insertmacro step 10
!ifdef CI_DIAGNOSTIC
  StrCpy $commitPath 0
!endif
  Call Validate
  IfErrors pathError
  StrCpy $commitPath 1
  !insertmacro step 11
  Call Validate
  IfErrors 0 validated
pathError:
!ifdef CI_DIAGNOSTIC
  Call ReportFailure
!endif
  MessageBox MB_ICONSTOP "$reason$\r$\n所选位置：$choice" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
validated:
  !insertmacro check section
!ifdef CI_DIAGNOSTIC
  StrCpy $reason ""
!endif
  StrCpy $restoreFailed 0
  StrCpy $created 0
  ${If} $migrate == 1
    StrCmp $selectedMigration 1 0 stop
    StrCpy $originalHandle $targetHandle
  ${EndIf}
  ${If} $previous != ""
    ClearErrors
    ReadRegStr $oldVersion HKCU "${KEY}" "DisplayVersion"
    ReadRegStr $oldSeq HKCU "${KEY}" "BuildSeq"
    IfErrors versionError
    Call CheckUpgrade
    IfErrors 0 accepted
versionError:
!ifdef CI_DIAGNOSTIC
    StrCpy $ciStep 3
    Call ReportFailure
!endif
    MessageBox MB_ICONSTOP "无法核实已安装版本，或安装包的版本或构建序号过低。" /SD IDOK
    SetErrorLevel 3
    Abort
accepted:
  ${EndIf}
  StrCpy $placed 0
  StrCpy $moved 0
  ${If} $previous != ""
    ClearErrors
    !insertmacro step 23
    ReadRegStr $0 HKCU "${KEY}" "UninstallString"
    IfErrors stop
    StrCmpS $0 '"$previous\Uninstall.exe"' 0 stop
    !insertmacro step 24
    ${If} $migrate == 1
      !insertmacro secure "$previous" 16 stop
      !insertmacro files inspectOriginal
      ClearErrors
      ReadRegStr $oldIcon HKCU "${KEY}" "DisplayIcon"
      ReadRegStr $oldQuiet HKCU "${KEY}" "QuietUninstallString"
      IfErrors stop
    ${Else}
      !insertmacro secure "$previous" 16 stop
    ${EndIf}
  ${EndIf}
  ${If} $legacyPending == 1
    StrCpy $R3 $parent
    StrLen $0 $R3
    StrCmp $0 2 0 +2
    StrCpy $R3 "$R3\"
    System::Call 'kernel32::CreateFileW(w "$R3",i 4,i 7,p 0,i 3,i 0x02200000,p 0) p.r0'
    StrCmp $0 -1 createFailed
    System::Call 'kernel32::CloseHandle(p r0)'
    Call LegacyInstall
  ${EndIf}
  ${If} $previous == ""
  ${OrIf} $migrate == 1
    StrCpy $R3 $INSTDIR
    !insertmacro step 20
    Call CreatePrivate
    StrCmp $0 1 +2
    Goto createFailed
    StrCpy $created 1
    !insertmacro step 21
    Call Pin
    IfErrors createFailed
    !insertmacro step 22
    !insertmacro secure "$INSTDIR" 16 removeEmpty
  ${EndIf}
  !insertmacro step 25
  StrCpy $R3 "$INSTDIR\.lh-stage"
  Call CreatePrivate
  StrCmp $0 1 +2
  Goto removeEmpty
  !insertmacro step 26
  !insertmacro secure "$INSTDIR\.lh-stage" 16 emptyStage
  ClearErrors
  !insertmacro step 27
  SetOutPath "$INSTDIR\.lh-stage"
  IfErrors failed
  SetOverwrite off
  File "${INPUT_DIR}\LolHelper.exe"
  File /oname=Update-${BUILD_SEQ}.exe "${INPUT_DIR}\LolHelper.exe"
  File "${INPUT_DIR}\app.exe"
  !insertmacro runtimeFiles extract
  File "LolHelper.ico"
  File "..\..\..\NOTICE.txt"
  !insertmacro step 28
  WriteUninstaller "$OUTDIR\Uninstall.exe"
  IfErrors failed
  !insertmacro step 29
  !insertmacro secure "$INSTDIR\.lh-stage\app.exe" 0 failed
  StrCpy $newRuntime ""
  !insertmacro runtimeFiles normalize
  !insertmacro step 30
  !insertmacro secure "$INSTDIR\.lh-stage\LolHelper.exe" 0 failed
  !insertmacro step 31
  !insertmacro secure "$INSTDIR\.lh-stage\Update-${BUILD_SEQ}.exe" 0 failed
  StrCpy $R3 "$INSTDIR\.lh-stage\fixed"
  Call CreatePrivate
  StrCmp $0 1 0 failed
  StrCpy $fixedCreated 1
  !insertmacro secure "$INSTDIR\.lh-stage\fixed" 16 failed
  SetOutPath "$INSTDIR\.lh-stage\fixed"
  IfErrors failed
  File /oname=Update.exe "${INPUT_DIR}\LolHelper.exe"
  IfErrors failed
  !insertmacro secure "$INSTDIR\.lh-stage\fixed\Update.exe" 0 failed
  !insertmacro step 32
  SetOutPath "$INSTDIR"
  IfErrors failed
  ${If} $previous != ""
  ${AndIf} $migrate != 1
    !insertmacro prepareUpdates ""
    !insertmacro files backup
    ; Recheck the pinned root before placing files.
    !insertmacro step 33
    !insertmacro secure "$INSTDIR" 16 failed
  ${EndIf}
  !insertmacro step 50
  !insertmacro move "$INSTDIR\.lh-stage\Update-${BUILD_SEQ}.exe" "$INSTDIR\Update-${BUILD_SEQ}.exe" failed
  StrCpy $updatePlaced 1
  !insertmacro move "$INSTDIR\.lh-stage\fixed" "$INSTDIR\Update-${BUILD_SEQ}" failed
  StrCpy $fixedPlaced 1
  !insertmacro files place
  ; The sibling is now populated. Keep every original in protected
  ; staging until both links and all registration writes commit.
  ${If} $migrate == 1
    !insertmacro prepareUpdates ""
    !insertmacro files backup
  ${EndIf}
  !insertmacro step 61
  !insertmacro updateLink Desktop "$DESKTOP"
  !insertmacro step 62
  !insertmacro updateLink Menu "$SMPROGRAMS"
  ClearErrors
  !insertmacro step 63
  Call Registration
  IfErrors registrationFailed
  StrCpy $reason "安装登记已变化，请关闭并重新打开安装程序。"
  StrCmpS $registered $previous 0 registrationFailed
  ClearErrors
  WriteRegStr HKCU "${KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${KEY}" "Publisher" "HexScope Project"
  WriteRegStr HKCU "${KEY}" "DesktopStamp" "$DesktopNew"
  WriteRegStr HKCU "${KEY}" "MenuStamp" "$MenuNew"
  ${If} $previous == ""
    WriteRegStr HKCU "${KEY}" "Owner" "LolHelper.Archive.1"
  ${EndIf}
  ${If} $previous == ""
  ${OrIf} $migrate == 1
    WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\LolHelper.ico"
    WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  ${EndIf}
  ${If} $previous == ""
    WriteRegDWORD HKCU "${KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ${EndIf}
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${KEY}" "BuildSeq" "${BUILD_SEQ}"
  IfErrors regFailed
  WriteRegStr HKCU "${KEY}" "UpdateSeq" "${BUILD_SEQ}"
  WriteRegStr HKCU "${KEY}" "PendingUpdateSeq" "$keepUpdate"
  WriteRegStr HKCU "${KEY}" "FixedUpdateSeq" "${BUILD_SEQ}"
  WriteRegStr HKCU "${KEY}" "PendingFixedSeq" "$keepFixed"
  IfErrors regFailed
  WriteRegStr HKCU "${KEY}" "OcrFileIds" "$newRuntime"
  IfErrors regFailed
  WriteRegStr HKCU "${KEY}" "NoticeOwned" "1"
  IfErrors regFailed
  !insertmacro finishLink Desktop "$DESKTOP" 0
  !insertmacro finishLink Menu "$SMPROGRAMS" 0
  StrCpy $committed 1
  SetErrorLevel 0
  !insertmacro finishUpdates 0
  !insertmacro files discard
  RMDir "$INSTDIR\.lh-stage"
  ${If} $migrate == 1
    System::Call 'kernel32::CloseHandle(p "$originalHandle")'
    RMDir "$previous"
  ${EndIf}
  Goto done
registrationFailed:
  StrCpy $registrationOK 0
  Goto failed
regFailed:
  ClearErrors
  ${If} $previous == ""
    DeleteRegKey HKCU "${KEY}"
  ${Else}
    ${If} $migrate == 1
      WriteRegStr HKCU "${KEY}" "DisplayIcon" "$oldIcon"
      WriteRegStr HKCU "${KEY}" "InstallLocation" "$previous"
      WriteRegStr HKCU "${KEY}" "UninstallString" '"$previous\Uninstall.exe"'
      WriteRegStr HKCU "${KEY}" "QuietUninstallString" "$oldQuiet"
    ${EndIf}
    WriteRegStr HKCU "${KEY}" "OcrFileIds" "$oldRuntime"
    WriteRegStr HKCU "${KEY}" "DisplayName" "$oldName"
    WriteRegStr HKCU "${KEY}" "Publisher" "$oldPublisher"
    WriteRegStr HKCU "${KEY}" "DesktopStamp" "$DesktopOld"
    WriteRegStr HKCU "${KEY}" "MenuStamp" "$MenuOld"
    WriteRegStr HKCU "${KEY}" "DisplayVersion" "$oldVersion"
    WriteRegStr HKCU "${KEY}" "BuildSeq" "$oldSeq"
    ${If} $fixedSeq == ""
      DeleteRegValue HKCU "${KEY}" "FixedUpdateSeq"
      DeleteRegValue HKCU "${KEY}" "PendingFixedSeq"
    ${Else}
      WriteRegStr HKCU "${KEY}" "FixedUpdateSeq" "$fixedSeq"
      WriteRegStr HKCU "${KEY}" "PendingFixedSeq" "$fixedPending"
    ${EndIf}
    ${If} $currentUpdate == ""
      DeleteRegValue HKCU "${KEY}" "UpdateSeq"
      DeleteRegValue HKCU "${KEY}" "PendingUpdateSeq"
    ${Else}
      WriteRegStr HKCU "${KEY}" "UpdateSeq" "$currentUpdate"
      WriteRegStr HKCU "${KEY}" "PendingUpdateSeq" "$pendingUpdate"
    ${EndIf}
  ${EndIf}
  IfErrors 0 failed
  StrCpy $restoreFailed 1
failed:
  !insertmacro finishLink Desktop "$DESKTOP" 1
  !insertmacro finishLink Menu "$SMPROGRAMS" 1
  SetOutPath "$TEMP"
  ${If} $fixedPlaced == 1
    ClearErrors
    Delete "$INSTDIR\Update-${BUILD_SEQ}\Update.exe"
    RMDir "$INSTDIR\Update-${BUILD_SEQ}"
    IfErrors 0 +2
    StrCpy $restoreFailed 1
  ${ElseIf} $fixedCreated == 1
    Delete "$INSTDIR\.lh-stage\fixed\Update.exe"
    RMDir "$INSTDIR\.lh-stage\fixed"
  ${EndIf}
  ${If} $updatePlaced == 1
    ClearErrors
    Delete "$INSTDIR\Update-${BUILD_SEQ}.exe"
    IfErrors 0 +2
    StrCpy $restoreFailed 1
  ${EndIf}
  Delete "$INSTDIR\.lh-stage\Update-${BUILD_SEQ}.exe"
  !insertmacro finishUpdates 1
  !insertmacro files rollback
  !insertmacro checkRestore ""
  !insertmacro files clean
emptyStage:
  RMDir "$INSTDIR\.lh-stage"
removeEmpty:
  ${If} $created == 1
    System::Call 'kernel32::CloseHandle(p "$targetHandle")'
    RMDir "$INSTDIR"
  ${EndIf}
  Goto stop
createFailed:
!ifdef CI_DIAGNOSTIC
  Call ReportFailure
!endif
  MessageBox MB_ICONSTOP "所选目录需要管理员权限或无法写入，请改选其他目录。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
stop:
!ifdef CI_DIAGNOSTIC
  Call ReportFailure
!endif
  StrCmp $registrationOK 1 +4
  MessageBox MB_ICONSTOP "$reason" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
  MessageBox MB_ICONSTOP "安装未完成。请退出 HexScope，检查同名快捷方式、目录冲突和磁盘空间后重试。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
done:
SectionEnd

!macro removeLink folder stamp
  ReadRegStr $stamp HKCU "${KEY}" "${stamp}"
  StrCpy $linkPath "${folder}\${LINK}"
  Call un.InspectLink
  StrCmp $owned 1 0 +2
  Delete "$linkPath"
!macroend

Var purge
Var purgeCheck
Var purgeFailed

Function un.Confirm
  !insertmacro MUI_HEADER_TEXT "卸载 HexScope" "$INSTDIR"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error 0 +2
  Abort
  ${NSD_CreateLabel} 0 10u 100% 16u "确定卸载 HexScope？"
  Pop $0
  ${NSD_CreateCheckbox} 0 34u 100% 20u "同时删除两处 lolhelper 目录中的全部战绩、设置与缓存"
  Pop $purgeCheck
  System::Call 'user32::SetWindowLongW(p "$purgeCheck",i -12,i 1204)'
  ${NSD_SetState} $purgeCheck ${BST_UNCHECKED}
  nsDialogs::Show
FunctionEnd

Function un.ConfirmLeave
  ${NSD_GetState} $purgeCheck $purge
FunctionEnd

; Pin from the drive down. Never follow a redirected known folder.
!macro pinAncestors prefix
Function ${prefix}PinAncestors
  StrLen $0 $R3
  IntCmp $0 3 done done
  Push $R3
  ${GetParent} "$R3" $R3
  Call ${prefix}PinAncestors
  Pop $R3
  IfErrors done
  Call ${prefix}Pin
done:
FunctionEnd
!macroend
!insertmacro pinAncestors ""
!insertmacro pinAncestors "un."

; The parent stays pinned while each child is opened without following links.
; Delete by handle, so a path swap cannot redirect the deletion.
Function un.RemoveDataEntry
  System::Call 'kernel32::CreateFileW(w "$R3",i 0x10080,i 3,p 0,i 3,i 0x02200000,p 0) p.r0'
  StrCmp $0 -1 failed
  System::Call 'kernel32::GetFileInformationByHandleEx(p r0,i 9,*l .r1,i 8) i.r2'
  StrCmp $2 1 0 reject
  IntOp $1 $1 & 0x410
  StrCmp $1 0 dispose
  StrCmp $1 16 0 reject
  ClearErrors
  FindFirst $2 $3 "$R3\*"
  IfErrors reject
next:
  StrCmp $3 "." advance
  StrCmp $3 ".." advance
  StrLen $4 $R3
  StrLen $5 $3
  IntOp $4 $4 + $5
  IntOp $4 $4 + 2
  IntCmp $4 ${NSIS_MAX_STRLEN} descend descend tooLong
tooLong:
  StrCpy $purgeFailed 1
  Goto advance
descend:
  Push $0
  Push $2
  Push $R3
  StrCpy $R3 "$R3\$3"
  Call un.RemoveDataEntry
  Pop $R3
  Pop $2
  Pop $0
advance:
  ClearErrors
  FindNext $2 $3
  IfErrors 0 next
  FindClose $2
dispose:
  System::Call 'kernel32::SetFileInformationByHandle(p r0,i 4,*i 1,i 4) i.r1'
  StrCmp $1 1 close
reject:
  StrCpy $purgeFailed 1
close:
  System::Call 'kernel32::CloseHandle(p r0)'
  Return
failed:
  StrCpy $purgeFailed 1
FunctionEnd

Function un.RemoveData
  StrCpy $0 $R3 2 1
  StrCmp $0 ":\" 0 failed
  ClearErrors
  Call un.PinAncestors
  IfErrors failed
  StrCpy $R3 "\\?\$R3\lolhelper"
  System::Call 'kernel32::GetFileAttributesW(w "$R3") i.r0 ?e'
  Pop $1
  StrCmp $0 -1 0 exists
  StrCmp $1 2 done failed
exists:
  IntOp $0 $0 & 0x410
  StrCmp $0 16 0 failed
  Call un.RemoveDataEntry
  Return
failed:
  StrCpy $purgeFailed 1
done:
FunctionEnd

!macro checkRemoved file count
  !if "${file}" == "NOTICE.txt"
    ${If} $ownsNotice == 1
      IfFileExists "$INSTDIR\${file}" cleanupError
    ${EndIf}
  !else
    IfFileExists "$INSTDIR\${file}" cleanupError
  !endif
!macroend

Section "Uninstall"
  StrCpy $commitPath 1
  !insertmacro step 12
  Call un.Validate
  IfErrors 0 uninstallValidated
!ifdef CI_DIAGNOSTIC
  Call un.ReportFailure
!endif
  MessageBox MB_ICONSTOP "$reason$\r$\n$choice" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
uninstallValidated:
!ifdef CI_DIAGNOSTIC
  StrCpy $ciCheck section
  StrCpy $reason ""
!endif
  StrCpy $R3 $INSTDIR
  StrCpy $securityKind 16
  StrCpy $securityMode 0
  Call un.SecureObject
  IfErrors stop
  !insertmacro step 25
  StrCpy $R3 "$INSTDIR\.lh-stage"
  Call un.CreatePrivate
  StrCmp $0 1 +2
  Goto stop
  StrCpy $placed 0
  StrCpy $moved 0
  !insertmacro prepareUpdates "un."
!define UNINSTALL_BACKUP
  !insertmacro files backup
!undef UNINSTALL_BACKUP
  ClearErrors
  !insertmacro finishUpdates 0
  !insertmacro files discard
  RMDir "$INSTDIR\.lh-stage"
  !insertmacro removeLink "$DESKTOP" DesktopStamp
  !insertmacro removeLink "$SMPROGRAMS" MenuStamp
  ClearErrors
  DeleteRegKey HKCU "${KEY}"
  IfErrors stop
  System::Call 'kernel32::CloseHandle(p "$targetHandle")'
  ClearErrors
  RMDir "$INSTDIR"
  IfErrors 0 removed
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0 ?e'
  Pop $1
  ${If} $0 == -1
    StrCmp $1 2 removed
    StrCmp $1 3 removed cleanupError
  ${EndIf}
  IntOp $0 $0 & 0x410
  StrCmp $0 16 0 cleanupError
  IfFileExists "$INSTDIR\.lh-stage" cleanupError
  !insertmacro files checkRemoved
  ${If} $currentSaved == 1
    IfFileExists "$INSTDIR\Update-$currentUpdate.exe" cleanupError
  ${EndIf}
  ${If} $pendingSaved == 1
    IfFileExists "$INSTDIR\Update-$pendingUpdate.exe" cleanupError
  ${EndIf}
  ${If} $fixedSaved == 1
    IfFileExists "$INSTDIR\Update-$currentUpdate" cleanupError
  ${EndIf}
  ${If} $pendingDirSaved == 1
    IfFileExists "$INSTDIR\Update-$pendingUpdate" cleanupError
  ${EndIf}
  FindFirst $0 $1 "$INSTDIR\*"
  StrCmp $0 "" cleanupError
scanRoot:
  StrCmp $1 "" emptyRoot
  StrCmp $1 "." nextRoot
  StrCmp $1 ".." nextRoot
  FindClose $0
  Goto removed
nextRoot:
  FindNext $0 $1
  Goto scanRoot
emptyRoot:
  FindClose $0
  MessageBox MB_ICONSTOP "无法删除空的安装目录，请关闭占用该目录的程序后手动删除。$\r$\n$INSTDIR" /SD IDOK
  Goto cleanupFailed
cleanupError:
  MessageBox MB_ICONSTOP "无法清理安装目录，请关闭占用文件的程序后手动清理。$\r$\n$INSTDIR" /SD IDOK
cleanupFailed:
!ifdef CI_DIAGNOSTIC
  Call un.ReportFailure
!endif
  SetErrorLevel ${FAILURE}
  Abort
removed:
  ClearErrors
  IfSilent done
  StrCmp $purge ${BST_CHECKED} 0 done
  StrCpy $R3 "$APPDATA"
  Call un.RemoveData
  StrCpy $R3 "$LOCALAPPDATA"
  Call un.RemoveData
  StrCmp $purgeFailed 1 0 done
  MessageBox MB_ICONSTOP "部分数据被占用或路径包含链接，请检查 AppData 下的 lolhelper 目录。"
  SetErrorLevel 1
  Goto done
failed:
  !insertmacro finishUpdates 1
  !insertmacro files rollback
  !insertmacro checkRestore "un."
  RMDir "$INSTDIR\.lh-stage"
stop:
!ifdef CI_DIAGNOSTIC
  Call un.ReportFailure
!endif
  MessageBox MB_ICONSTOP "卸载未完成，请退出 HexScope 并检查安装目录后重试。$\r$\n$INSTDIR" /SD IDOK
  SetErrorLevel ${FAILURE}
  Abort
done:
SectionEnd
