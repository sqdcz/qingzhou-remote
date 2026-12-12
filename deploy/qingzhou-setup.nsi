; 轻舟远程 · Windows 安装包（NSIS 3）
; 在 Linux 上就能编译：
;   makensis deploy/qingzhou-setup.nsi
; 自定义已编译的 exe 路径：makensis -DBIN_PATH=... deploy/qingzhou-setup.nsi
; 产物：deploy/output/轻舟远程-1.0.0-安装.exe
;
; 需要先把客户端 exe 交叉编译好：
;   cd client/native && cargo build --release --target x86_64-pc-windows-gnu

!define APP_NAME "轻舟远程"
!define APP_VERSION "1.0.1-beta.22"
!define APP_PUBLISHER "轻舟远程开源社区"
!define APP_EXE "qingzhou-native.exe"
!define ICON_SOURCE "..\client\native\res\qz.ico"
!ifndef BIN_PATH
  !define BIN_PATH "..\client\native\target\x86_64-pc-windows-gnu\release\${APP_EXE}"
!endif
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
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Function RequireClientClosed
  check_client:
    System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "Local\qingzhou-remote-single-instance") p.r0'
    StrCmp $0 0 client_closed
    System::Call 'kernel32::CloseHandle(p r0)'
    MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "轻舟远程仍在运行。请在任务栏托盘菜单中选择「退出」，再点「重试」安装新版。关闭窗口会让旧版继续在后台运行。" /SD IDCANCEL IDRETRY check_client
    SetErrorLevel 2
    Abort
  client_closed:
FunctionEnd

Section "安装" SecInstall
  Call RequireClientClosed
  SetOutPath "$INSTDIR"
  File /oname=${APP_EXE} "${BIN_PATH}"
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

  ; 桌面快捷方式（可选，默认创建）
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

Section "开机自启（可选）" SecStartup
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" \
    "${APP_ID}" "$INSTDIR\${APP_EXE}"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${APP_EXE}"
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

  DeleteRegKey HKCU "Software\${APP_ID}"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_ID}"
SectionEnd
