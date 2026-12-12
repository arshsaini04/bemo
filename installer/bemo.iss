; Inno Setup script: one BemoSetup.exe that installs bemo.exe + bemo-settings.exe per user (no admin prompt).
; Build: cargo build --release, then  iscc /DAppVersion=0.1.0 installer\bemo.iss  -> dist\BemoSetup-0.1.0.exe

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{6F1C2A7E-3B9D-4E51-9A8C-2D7B5E0F4C13}
AppName=Bemo
AppVersion={#AppVersion}
AppPublisher=Arshpreet Singh
AppPublisherURL=https://github.com/arshsaini04/bemo
DefaultDirName={localappdata}\Programs\Bemo
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 21H2
MinVersion=10.0.19044
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=BemoSetup-{#AppVersion}
UninstallDisplayIcon={app}\bemo.exe
SetupIconFile=..\assets\bemo.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: autostart; Description: "Start Bemo when I sign in to Windows"

[Files]
Source: "..\target\release\bemo.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\bemo-settings.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; One entry: opening Bemo while it's running shows Settings (main.rs).
Name: "{userprograms}\Bemo"; Filename: "{app}\bemo.exe"

[InstallDelete]
; Separate Settings shortcut from 0.1.0
Type: files; Name: "{userprograms}\Bemo Settings.lnk"

[Registry]
; Same key, name and quoted value the app's own "Start with Windows" toggle writes (autostart.rs),
; so the tray menu and settings show it as enabled.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Bemo"; ValueData: """{app}\bemo.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\bemo.exe"; Description: "Launch Bemo"; Flags: nowait postinstall

[Code]
procedure StopBemo();
var
  Code: Integer;
begin
  // A running Bemo locks its exe, so close it before upgrading or uninstalling.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM bemo.exe /IM bemo-settings.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopBemo();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopBemo();
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  // The app's own toggle can add the Run value even if the installer task wasn't ticked.
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Bemo');
end;
