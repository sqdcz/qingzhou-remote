; 先用 scripts/package-streaming-windows.py --stage-dir 生成整合载荷。
; makensis /INPUTCHARSET UTF8 /DPAYLOAD_DIR=<绝对路径> deploy\qingzhou-setup.nsi
!ifndef PAYLOAD_DIR
  !error "Generate the integrated payload with --stage-dir and pass PAYLOAD_DIR"
!endif
!include "${PAYLOAD_DIR}\suite.nsh"

!define APP_NAME "轻舟远程"
!define APP_VERSION "1.0.1-beta.31"
!define APP_PUBLISHER "轻舟远程开源社区"
!define APP_EXE "qingzhou-native.exe"
!define ICON_SOURCE "..\client\native\res\qz.ico"
!define APP_ID "QingzhouRemote"

Unicode true
Name "${APP_NAME} ${APP_VERSION}"
OutFile "output\轻舟远程-${APP_VERSION}-安装.exe"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"
RequestExecutionLevel user    ; 免管理员权限
SetCompressor /SOLID lzma

; 界面
!include "MUI2.nsh"
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_SOURCE}"
!define MUI_UNICON "${ICON_SOURCE}"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
Var startMenuFolder
!insertmacro MUI_PAGE_STARTMENU Application $startMenuFolder
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "运行轻舟远程"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowStartupChoice
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE SaveStartupChoice
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
Var startupCheckbox

; 只在交互安装的完成页处理，先保存选择再由 MUI 启动客户端。
Function ShowStartupChoice
  IfRebootFlag done
  ${NSD_CreateCheckbox} 120u 140u 195u 12u "开机自启动"
  Pop $startupCheckbox
  SetCtlColors $startupCheckbox "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
  IfErrors done
  ${NSD_Check} $startupCheckbox
  done:
FunctionEnd

Function SaveStartupChoice
  IfSilent done
  IfRebootFlag done
  ${NSD_GetState} $startupCheckbox $0
  ${If} $0 == ${BST_CHECKED}
    WriteRegStr HKCU "${RUN_KEY}" "${APP_ID}" '"$INSTDIR\${APP_EXE}" --tray'
  ${Else}
    ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
    IfErrors done
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
  ${EndIf}
  IfErrors 0 done
  MessageBox MB_ICONEXCLAMATION|MB_OK "无法保存开机自启动设置，请稍后在轻舟远程设置中重试。"
  done:
  ClearErrors
FunctionEnd

!macro RequireClosed prefix
Function ${prefix}RequireClientClosed
  check_client:
    System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "Local\qingzhou-remote-single-instance") p.r0'
    StrCmp $0 0 client_closed
    System::Call 'kernel32::CloseHandle(p r0)'
    MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "轻舟远程仍在运行。请在任务栏托盘菜单中选择「退出」，再点「重试」继续。关闭窗口会让旧版继续在后台运行。" /SD IDCANCEL IDRETRY check_client
    SetErrorLevel 2
    Abort
  client_closed:
FunctionEnd
!macroend
!insertmacro RequireClosed ""
!insertmacro RequireClosed "un."

Section "安装" SecInstall
  Call RequireClientClosed
  SetOutPath "$INSTDIR"
  !insertmacro InstallSuite
  SetOutPath "$INSTDIR"
  File "${ICON_SOURCE}"
  File "..\README.md"
  File "..\LICENSE"

  ; 开始菜单
  !insertmacro MUI_STARTMENU_WRITE_BEGIN Application
    CreateDirectory "$SMPROGRAMS\$startMenuFolder"
    CreateShortcut "$SMPROGRAMS\$startMenuFolder\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\qz.ico" 0
    CreateShortcut "$SMPROGRAMS\$startMenuFolder\卸载 ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\qz.ico" 0
    WriteRegStr HKCU "Software\${APP_ID}" "StartMenuFolder" "$startMenuFolder"
  !insertmacro MUI_STARTMENU_WRITE_END

  ; 桌面快捷方式
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\qz.ico" 0

  ; 注册表：安装路径 + 卸载信息
  WriteRegStr HKCU "Software\${APP_ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" \
    "DisplayName" "${APP_NAME} ${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" \
    "UninstallString" "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" \
    "DisplayIcon" "$INSTDIR\qz.ico"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}" \
    "NoModificationUI" 1
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  Call un.RequireClientClosed
  !insertmacro RemoveSuite
  Delete "$INSTDIR\qz.ico"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ReadRegStr $startMenuFolder HKCU "Software\${APP_ID}" "StartMenuFolder"
  IfErrors +4
  Delete "$SMPROGRAMS\$startMenuFolder\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\$startMenuFolder\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\$startMenuFolder"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  DeleteRegValue HKCU "Software\${APP_ID}" "InstallDir"
  DeleteRegValue HKCU "Software\${APP_ID}" "StartMenuFolder"
  DeleteRegKey /ifempty HKCU "Software\${APP_ID}"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
  DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
SectionEnd
