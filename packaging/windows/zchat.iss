; Inno Setup script for the Windows client. Make target/windows/zchat first
; (packaging/windows/bundle.sh), then: iscc /DAppVersion=1.2.3 zchat.iss
;
; Installs for the current user without admin rights. GTK and everything else
; zchat links is included; two separate programs it can use are offered when
; missing:
;   Ruby            runs scripts (downloaded from rubyinstaller.org's GitHub)
;   OpenSSH Client  connects to a bouncer (an optional Windows feature)
; A silent install leaves them out unless asked: /PREREQS=ruby,ssh

#ifndef AppVersion
  #error Pass /DAppVersion=<version>
#endif
; Ruby without the development kit. Bump version and checksum together.
#define RubyVersion "3.4.13-1"
#define RubySha256 "506d66c30cd27b704de8587ff7e8e42ba67cb630caa97369d4a187383ac6a008"
#define RubyFile "rubyinstaller-" + RubyVersion + "-x64.exe"
#define RubyUrl "https://github.com/oneclick/rubyinstaller2/releases/download/RubyInstaller-" + RubyVersion + "/" + RubyFile

[Setup]
AppId={{6E0B7E41-2C1D-4F7B-9C55-1B7C3F0A2E11}
AppName=zchat
AppVersion={#AppVersion}
AppPublisher=cban1980
AppPublisherURL=https://github.com/cban1980/zchat
DefaultDirName={autopf}\zchat
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
LicenseFile=..\..\LICENSE
OutputDir=..\..\target\windows
OutputBaseFilename=zchat-{#AppVersion}-windows-x64-setup
SetupIconFile=zchat.ico
UninstallDisplayIcon={app}\bin\zchat.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=yes

[InstallDelete]
; An update must not leave libraries of the previous version behind.
Type: filesandordirs; Name: "{app}\bin"
Type: filesandordirs; Name: "{app}\lib"
Type: filesandordirs; Name: "{app}\share"

[Files]
Source: "..\..\target\windows\zchat\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\zchat"; Filename: "{app}\bin\zchat.exe"; AppUserModelID: "io.github.cban1980.zchat"
Name: "{autodesktop}\zchat"; Filename: "{app}\bin\zchat.exe"; AppUserModelID: "io.github.cban1980.zchat"; Tasks: desktopicon

[Run]
Filename: "{app}\bin\zchat.exe"; Description: "{cm:LaunchProgram,zchat}"; Flags: nowait postinstall skipifsilent

[Code]
{ Whether Exe runs from our folder; ends it when Stop is set. }
function Running(const Exe: String; Stop: Boolean): Boolean;
var
  Locator, Service, Found, Item: Variant;
  Path: String;
  I: Integer;
begin
  Result := False;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Found := Service.ExecQuery('SELECT * FROM Win32_Process WHERE Name = "' + Exe + '"');
    for I := 0 to Found.Count - 1 do begin
      Item := Found.ItemIndex(I);
      if not VarIsNull(Item.ExecutablePath) then begin
        Path := Item.ExecutablePath;
        if CompareText(Path, ExpandConstant('{app}\bin\') + Exe) = 0 then begin
          Result := True;
          if Stop then
            Item.Terminate;
        end;
      end;
    end;
  except
    Log('Could not look for ' + Exe + ': ' + GetExceptionMessage);
  end;
end;

{ Files of running programs can't be replaced or deleted. Has the user close
  zchat; False when they won't (or in a silent run). }
function ZchatClosed: Boolean;
begin
  Result := True;
  while Running('zchat.exe', False) do
    if SuppressibleMsgBox('zchat is running. Close it (Quit in its tray menu), then click OK.',
        mbError, MB_OKCANCEL, IDCANCEL) <> IDOK then begin
      Result := False;
      Exit;
    end;
  { GLib's message bus, which stays for a while after zchat. }
  if Running('gdbus.exe', True) then
    Sleep(1000);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not ZchatClosed then
    Result := 'zchat is still running.';
end;

function InitializeUninstall: Boolean;
begin
  Result := ZchatClosed;
end;

var
  PrereqPage: TInputOptionWizardPage;
  DownloadPage: TDownloadWizardPage;
  { Positions on the page, or -1 when already installed. }
  RubyItem, SshItem: Integer;
  RubyDownloaded: Boolean;

{ Ruby 3 or newer, on PATH or where RubyInstaller puts it; zchat looks in the
  same places (src/windows/platform.rs). }
function HasRuby: Boolean;
var
  F: TFindRec;
  Root: String;
begin
  Result := FileSearch('ruby.exe', GetEnv('PATH')) <> '';
  Root := ExpandConstant('{sd}\');
  if not Result and FindFirst(Root + 'Ruby*', F) then
  try
    repeat
      if (Length(F.Name) > 4) and (F.Name[5] >= '3') and (F.Name[5] <= '9') and
         FileExists(Root + F.Name + '\bin\ruby.exe') then
        Result := True;
    until Result or not FindNext(F);
  finally
    FindClose(F);
  end;
end;

function HasSsh: Boolean;
begin
  Result := (FileSearch('ssh.exe', GetEnv('PATH')) <> '') or
    FileExists(ExpandConstant('{sysnative}\OpenSSH\ssh.exe'));
end;

{ Silent installs choose with /PREREQS=ruby,ssh. }
function AskedFor(const Name: String): Boolean;
begin
  Result := Pos(',' + Name + ',', ',' + Lowercase(ExpandConstant('{param:prereqs|}')) + ',') > 0;
end;

procedure InitializeWizard;
begin
  PrereqPage := CreateInputOptionPage(wpSelectTasks, 'Additional Software',
    'zchat can use programs that are not installed on this computer.',
    'Setup can install these for you now. zchat works without them, and you can also install them later.',
    False, False);
  RubyItem := -1;
  SshItem := -1;
  if not HasRuby then begin
    RubyItem := PrereqPage.Add('Ruby {#RubyVersion}: needed to run zchat scripts (22 MB download)');
    PrereqPage.Values[RubyItem] := (not WizardSilent) or AskedFor('ruby');
  end;
  if not HasSsh then begin
    SshItem := PrereqPage.Add('OpenSSH Client: needed for a zchat bouncer (asks for permission; up to 15 minutes)');
    PrereqPage.Values[SshItem] := (not WizardSilent) or AskedFor('ssh');
  end;
  DownloadPage := CreateDownloadPage(SetupMessage(msgWizardPreparing),
    SetupMessage(msgPreparingDesc), nil);
end;

function Wanted(Item: Integer): Boolean;
begin
  Result := (Item >= 0) and PrereqPage.Values[Item];
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = PrereqPage.ID) and (RubyItem < 0) and (SshItem < 0);
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
var
  Extra: String;
begin
  Extra := '';
  if Wanted(RubyItem) then
    Extra := Extra + NewLine + Space + 'Ruby {#RubyVersion}';
  if Wanted(SshItem) then
    Extra := Extra + NewLine + Space + 'OpenSSH Client';
  Result := MemoDirInfo;
  if MemoTasksInfo <> '' then
    Result := Result + NewLine + NewLine + MemoTasksInfo;
  if Extra <> '' then
    Result := Result + NewLine + NewLine + 'Additional software:' + Extra;
end;

{ A failed extra never stops the installation of zchat. }
procedure Failed(const What, Why, Later: String);
begin
  Log(What + ' failed: ' + Why);
  SuppressibleMsgBox(What + ' could not be installed: ' + Why + #13#10#13#10 +
    'zchat is installed all the same. ' + Later, mbInformation, MB_OK, IDOK);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID <> wpReady) or not Wanted(RubyItem) or RubyDownloaded then
    Exit;
  DownloadPage.Clear;
  { The checksum is verified: a different file is refused. }
  DownloadPage.Add('{#RubyUrl}', '{#RubyFile}', '{#RubySha256}');
  DownloadPage.Show;
  try
    try
      DownloadPage.Download;
      RubyDownloaded := True;
    except
      Failed('Ruby', GetExceptionMessage, 'You can get Ruby from rubyinstaller.org.');
    end;
  finally
    DownloadPage.Hide;
  end;
end;

procedure InstallRuby;
var
  Code: Integer;
  Later: String;
begin
  Later := 'You can get Ruby from rubyinstaller.org.';
  WizardForm.StatusLabel.Caption := 'Installing Ruby...';
  if not Exec(ExpandConstant('{tmp}\{#RubyFile}'),
      '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER /TASKS="modpath"',
      '', SW_SHOW, ewWaitUntilTerminated, Code) then
    Failed('Ruby', SysErrorMessage(Code), Later)
  else if Code <> 0 then
    Failed('Ruby', 'its installer ended with code ' + IntToStr(Code), Later);
end;

function PsQuote(const S: String): String;
begin
  Result := S;
  StringChangeEx(Result, '''', '''''', True);
  Result := '''' + Result + '''';
end;

procedure InstallSsh;
var
  Code: Integer;
  Later, ErrorFile, Script, Reason: String;
  Why: AnsiString;
begin
  Later := 'You can add "OpenSSH Client" under Optional features in Windows Settings.';
  WizardForm.StatusLabel.Caption := 'Windows is adding the OpenSSH Client. This can take 15 minutes...';
  ErrorFile := ExpandConstant('{tmp}\openssh-error.txt');
  Script := '$ErrorActionPreference = ''Stop''; try { ' +
    'Get-WindowsCapability -Online -Name ''OpenSSH.Client*'' | Add-WindowsCapability -Online ' +
    '} catch { $_.Exception.Message | Out-File -Encoding default -LiteralPath ' + PsQuote(ErrorFile) + '; exit 1 }';
  { Setup is a 32-bit program, so this may start the 32-bit PowerShell, which
    can't change Windows features: it then hands over to the 64-bit one, found
    under Sysnative (a folder only 32-bit programs see). }
  Script := '$s = ' + PsQuote(Script) + '; ' +
    '$ps = Join-Path $env:SystemRoot ''Sysnative\WindowsPowerShell\v1.0\powershell.exe''; ' +
    'if (Test-Path $ps) { & $ps -NoProfile -NonInteractive -Command $s; exit $LASTEXITCODE } ' +
    'else { Invoke-Expression $s }';
  WizardForm.ProgressGauge.Style := npbstMarquee;
  { Needs admin rights: Windows asks for them. }
  if not ShellExec('runas', ExpandConstant('{win}\System32\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -Command "' + Script + '"',
      ExpandConstant('{win}'), SW_HIDE, ewWaitUntilTerminated, Code) then
    Failed('The OpenSSH Client', SysErrorMessage(Code), Later)
  else if (Code <> 0) or not HasSsh then begin
    Reason := '';
    if LoadStringFromFile(ErrorFile, Why) then
      Reason := Trim(String(Why));
    if Reason = '' then
      Reason := 'Windows did not add the feature (code ' + IntToStr(Code) + ')';
    Failed('The OpenSSH Client', Reason, Later);
  end;
  WizardForm.ProgressGauge.Style := npbstNormal;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then
    Exit;
  if RubyDownloaded and Wanted(RubyItem) then
    InstallRuby;
  if Wanted(SshItem) then
    InstallSsh;
end;
