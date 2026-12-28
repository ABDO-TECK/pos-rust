#ifndef MyAppVersion
  #define MyAppVersion "0.1.0-beta.3"
#endif
#ifndef StagingDir
  #define StagingDir "..\installer-staging"
#endif
#ifndef OutputDir
  #define OutputDir "..\release-artifacts"
#endif

[Setup]
AppId={{B7D2A5E4-9F1C-4B83-A1E6-5C8D3E4F2A10}
AppName=POS Desktop
AppVersion={#MyAppVersion}
AppVerName=POS Desktop {#MyAppVersion}
AppPublisher=ABDO-TECK
AppPublisherURL=https://github.com/ABDO-TECK/pos-rust
AppSupportURL=https://github.com/ABDO-TECK/pos-rust/issues
DefaultDirName={autopf}\POS Desktop
DefaultGroupName=POS Desktop
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
SetupIconFile=..\src-tauri\icons\icon.ico
UninstallDisplayIcon={app}\pos-desktop.exe
UninstallDisplayName=POS Desktop ({#MyAppVersion})
OutputDir={#OutputDir}
OutputBaseFilename=POS-Desktop-Setup-{#MyAppVersion}-x64
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
LZMADictionarySize=65536
LZMANumFastBytes=273
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=pos-desktop.exe,pos-cli.exe,postgres.exe
RestartApplications=no

[Languages]
#ifdef ArabicIslPath
Name: "arabic"; MessagesFile: "{#ArabicIslPath}"
#endif
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
english.InstallingVCRedist=Installing Microsoft Visual C++ 2015-2022 Redistributable (x64)...
english.InstallingWebView2=Installing Microsoft Edge WebView2 Runtime...
#ifdef ArabicIslPath
arabic.InstallingVCRedist=جاري تثبيت حزمة Microsoft Visual C++ 2015-2022 (x64)...
arabic.InstallingWebView2=جاري تثبيت بيئة تشغيل Microsoft Edge WebView2...
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
Name: "{commonappdata}\POS System"; Permissions: users-modify; Flags: uninsneveruninstall
Name: "{commonappdata}\POS System\pgdata"; Permissions: users-modify; Flags: uninsneveruninstall
Name: "{commonappdata}\POS System\backups"; Permissions: users-modify; Flags: uninsneveruninstall
Name: "{commonappdata}\POS System\logs"; Permissions: users-modify; Flags: uninsneveruninstall
Name: "{commonappdata}\POS System\temp"; Permissions: users-modify; Flags: uninsneveruninstall

[Files]
Source: "{#StagingDir}\pos-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StagingDir}\bin\*"; DestDir: "{app}\bin"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StagingDir}\runtime\*"; DestDir: "{app}\runtime"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StagingDir}\frontend\*"; DestDir: "{app}\frontend"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StagingDir}\migrations\*"; DestDir: "{app}\migrations"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StagingDir}\docs\*"; DestDir: "{app}\docs"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StagingDir}\prerequisites\vc_redist.x64.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Check: IsVCRedistNeeded
Source: "{#StagingDir}\prerequisites\MicrosoftEdgeWebview2Setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Check: IsWebView2Needed

[Icons]
Name: "{group}\POS Desktop"; Filename: "{app}\pos-desktop.exe"
Name: "{group}\{cm:UninstallProgram,POS Desktop}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\POS Desktop"; Filename: "{app}\pos-desktop.exe"; Tasks: desktopicon

[Run]
Filename: "{tmp}\vc_redist.x64.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "{cm:InstallingVCRedist}"; Flags: waituntilterminated; Check: IsVCRedistNeeded
Filename: "{tmp}\MicrosoftEdgeWebview2Setup.exe"; Parameters: "/silent /install"; StatusMsg: "{cm:InstallingWebView2}"; Flags: waituntilterminated; Check: IsWebView2Needed
Filename: "{app}\pos-desktop.exe"; Description: "{cm:LaunchProgram,POS Desktop}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
function IsVCRedistNeeded(): Boolean;
var
  Installed: Cardinal;
  Minor: Cardinal;
  Bld: Cardinal;
begin
  Result := True;
  if RegQueryDWordValue(HKLM, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', Installed) then
  begin
    if Installed = 1 then
    begin
      if (RegQueryDWordValue(HKLM, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Minor', Minor) and (Minor >= 30)) or
         (RegQueryDWordValue(HKLM, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Bld', Bld) and (Bld >= 32532)) then
      begin
        Result := False;
      end;
    end;
  end;
end;

function IsWebView2Needed(): Boolean;
var
  Version: String;
begin
  Result := True;
  if RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) and
     (Version <> '') and (Version <> '0.0.0.0') then
  begin
    Result := False;
    Exit;
  end;
  if RegQueryStringValue(HKLM, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) and
     (Version <> '') and (Version <> '0.0.0.0') then
  begin
    Result := False;
    Exit;
  end;
  if RegQueryStringValue(HKCU, 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) and
     (Version <> '') and (Version <> '0.0.0.0') then
  begin
    Result := False;
    Exit;
  end;
end;

function IsNumericString(const S: String): Boolean;
var
  I: Integer;
begin
  Result := (Length(S) > 0);
  for I := 1 to Length(S) do
  begin
    if (S[I] < '0') or (S[I] > '9') then
    begin
      Result := False;
      Exit;
    end;
  end;
end;

procedure StopRunningPosServices(const AppDir: String);
var
  ResultCode: Integer;
  PgCtlPath: String;
  PgDataDir: String;
  PidFile: String;
  TaskKillPath: String;
  Lines: TArrayOfString;
  PidStr: String;
begin
  TaskKillPath := ExpandConstant('{sys}\taskkill.exe');
  PgDataDir := ExpandConstant('{commonappdata}\POS System\pgdata');
  PidFile := PgDataDir + '\postmaster.pid';
  PgCtlPath := AppDir + '\runtime\postgres\bin\pg_ctl.exe';

  { 1. Stop tray-hidden POS Desktop and CLI processes first }
  Exec(TaskKillPath, '/F /T /IM pos-desktop.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec(TaskKillPath, '/F /T /IM pos-cli.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(500);

  { 2. Gracefully stop ONLY POS Desktop embedded PostgreSQL }
  if FileExists(PgCtlPath) and FileExists(PidFile) then
  begin
    Exec(PgCtlPath, '-D "' + PgDataDir + '" -m fast -t 10 -w stop', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(500);
  end;

  { 3. Surgical fallback: if postmaster.pid still remains, stop strictly that PID }
  if FileExists(PidFile) then
  begin
    if LoadStringsFromFile(PidFile, Lines) and (GetArrayLength(Lines) > 0) then
    begin
      PidStr := Trim(Lines[0]);
      if IsNumericString(PidStr) then
      begin
        Exec(TaskKillPath, '/F /T /PID ' + PidStr, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
        Sleep(500);
      end;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningPosServices(ExpandConstant('{app}'));
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningPosServices(ExpandConstant('{app}'));
  Result := True;
end;
