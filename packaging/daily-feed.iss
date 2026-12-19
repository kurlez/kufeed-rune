#define MyAppName "每日推荐"
#define MyAppVersion "0.1.0"
#define MyAppExe "daily-feed.exe"

[Setup]
AppId={{8F3C1A62-6B2E-4D71-9C40-DFEED0100001}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
DefaultDirName={autopf}\每日推荐
DefaultGroupName={#MyAppName}
OutputDir=..\dist
OutputBaseFilename=每日推荐-setup
Compression=lzma
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64
PrivilegesRequired=lowest

[Files]
Source: "..\dist\daily-feed.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"

[Run]
Filename: "{app}\{#MyAppExe}"; Description: "启动每日推荐"; Flags: nowait postinstall skipifsilent
