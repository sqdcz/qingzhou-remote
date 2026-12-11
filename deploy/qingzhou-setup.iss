; 轻舟远程 · Windows 安装包（Inno Setup 6）
;
; 这是编译脚本，不是安装包本体。两条分发路线：
;   A. 绿色版：deploy\windows\qingzhou-native.exe 已交叉编译好，拷到 Windows 双击即用，无需安装。
;      该 exe 是双模式：双击=客户端；命令行带 --server=服务端。
;   B. 正式安装包：在 Windows 上用本脚本编译出 setup.exe（带开始菜单/卸载/可选自启）。
;
; 路线 B 用法（Windows 上）：
;   cargo build --release
;   iscc /DMyAppVersion=1.0.0 deploy\qingzhou-setup.iss
; 产物：deploy\output\qingzhou-remote-1.0.0-setup.exe
;
; 二进制路径默认取 client\native\target\release\qingzhou-native.exe，
; 可用 /DBinPath=... 覆盖（比如指向已编好的交叉编译产物）。

#define MyAppName "轻舟远程"
#ifndef MyAppVersion
  #define MyAppVersion "1.0.1-beta.19"
#endif
#ifndef MyAppPublisher
  #define MyAppPublisher "轻舟远程开源社区"
#endif
#ifndef MyAppURL
  #define MyAppURL "https://github.com/sqdcz/qingzhou-remote"
#endif
#ifndef BinPath
  #define BinPath "..\client\native\target\release\qingzhou-native.exe"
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
DefaultDirName={autopf}\{#MyAppName}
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
; 单文件原生程序，无需管理员权限（装到用户目录也能用）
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
Name: "startup"; Description: "开机自动启动"; GroupDescription: "附加任务："

[Files]
Source: "{#BinPath}"; DestDir: "{app}"; DestName: "qingzhou-native.exe"; Flags: ignoreversion
Source: "{#IconPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\qingzhou-native.exe"; IconFilename: "{app}\qz.ico"
Name: "{group}\卸载 {#MyAppName}"; Filename: "{uninstallexe}"; IconFilename: "{app}\qz.ico"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\qingzhou-native.exe"; IconFilename: "{app}\qz.ico"; Tasks: desktopicon

[Registry]
; 开机自启写 Run 键（Tasks: startup 勾选时）
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "QingzhouRemote"; ValueString: "{app}\qingzhou-native.exe"; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\qingzhou-native.exe"; Description: "立即启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 卸载前先退出正在运行的实例
Filename: "taskkill"; Parameters: "/F /IM qingzhou-native.exe"; Flags: runhidden skipifdoesntexist
