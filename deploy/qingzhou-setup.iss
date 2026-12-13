; 先用 scripts/package-streaming-windows.py --stage-dir 生成整合载荷。
; iscc /DPayloadDir=<绝对路径> deploy\qingzhou-setup.iss
#ifndef PayloadDir
  #error Generate the integrated payload with --stage-dir and pass PayloadDir
#endif

#define MyAppName "轻舟远程"
#ifndef MyAppVersion
  #define MyAppVersion "1.0.1-beta.25"
#endif
#ifndef MyAppPublisher
  #define MyAppPublisher "轻舟远程开源社区"
#endif
#ifndef MyAppURL
  #define MyAppURL "https://github.com/sqdcz/qingzhou-remote"
#endif

#define IconPath "..\client\native\res\qz.ico"

[Setup]
AppMutex=Local\qingzhou-remote-single-instance
AppId={{A7E3C2B1-5D6F-4E8A-9C31-72F4B0D5E6A8}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
SetupIconFile={#IconPath}
UninstallDisplayIcon={app}\qz.ico
OutputDir=output
OutputBaseFilename=qingzhou-remote-{#MyAppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64
MinVersion=10.0
CloseApplications=no
RestartApplications=no
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE

[Languages]
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
Name: "chinese"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："

[Files]
#include AddBackslash(PayloadDir) + "suite.iss"
Source: "{#IconPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\qingzhou-native.exe"; IconFilename: "{app}\qz.ico"
Name: "{group}\卸载 {#MyAppName}"; Filename: "{uninstallexe}"; IconFilename: "{app}\qz.ico"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\qingzhou-native.exe"; IconFilename: "{app}\qz.ico"; Tasks: desktopicon
