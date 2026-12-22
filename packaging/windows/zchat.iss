; Inno Setup script for zchat (UNTESTED). Build the tree first with
; packaging/windows/build-msys2.sh, then:  iscc /DArch=x64 packaging\windows\zchat.iss
; (/DArch=arm64 for Windows on ARM). Per-user install, no admin needed.
#ifndef Arch
  #define Arch "x64"
#endif
#define AppVersion "0.1.0"
#if Arch == "arm64"
  #define ArchAllowed "arm64"
#else
  #define ArchAllowed "x64compatible"
#endif

[Setup]
AppId={{6E0B7E41-2C1D-4F7B-9C55-1B7C3F0A2E11}
AppName=zchat
AppVersion={#AppVersion}
AppPublisher=cban1980
AppPublisherURL=https://github.com/cban1980/zchat
DefaultDirName={autopf}\zchat
DefaultGroupName=zchat
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
LicenseFile=..\..\LICENSE
OutputDir=..\..\target\windows
OutputBaseFilename=zchat-{#AppVersion}-setup-{#Arch}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\..\target\windows\zchat\zchat.ico
UninstallDisplayIcon={app}\zchat.ico

[Files]
Source: "..\..\target\windows\zchat\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
; AppUserModelID lets Windows toast notifications be attributed to zchat.
Name: "{group}\zchat"; Filename: "{app}\bin\zchat.exe"; WorkingDir: "{app}"; IconFilename: "{app}\zchat.ico"; AppUserModelID: "io.github.cban1980.zchat"
Name: "{autodesktop}\zchat"; Filename: "{app}\bin\zchat.exe"; WorkingDir: "{app}"; IconFilename: "{app}\zchat.ico"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Run]
Filename: "{app}\bin\zchat.exe"; Description: "{cm:LaunchProgram,zchat}"; Flags: nowait postinstall skipifsilent
