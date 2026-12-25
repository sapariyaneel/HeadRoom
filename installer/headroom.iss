; Inno Setup script for Headroom.
; Build: cargo build --release, then
;   "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" installer\headroom.iss
; Output: installer\Output\Headroom-Setup-<version>.exe
;
; Installs to Program Files, registers in Settings > Apps (with uninstaller), adds a
; Start menu entry and turns on start at sign-in (the app's own scheduled task).

#define AppName "Headroom"
#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#define AppExe "Headroom.exe"
#define Publisher "Neel Sapariya"
#define Url "https://github.com/sapariyaneel"

[Setup]
AppId={{3B8E5C21-7A4D-4F6B-9E2C-1D5A8F7B3C90}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#Publisher}
AppPublisherURL={#Url}
AppSupportURL={#Url}
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
; The app itself requires administrator rights (memory optimization), so install for all users.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=Output
OutputBaseFilename={#AppName}-Setup-{#AppVersion}
Compression=lzma2/ultra
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\headroom.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
; The Start menu shortcut lives where the app's own "Create Start menu shortcut" setting expects it,
; so the two never make a duplicate entry.
UsedUserAreasWarning=no

[Tasks]
Name: "startup"; Description: "Start {#AppName} when I sign in"; GroupDescription: "Startup:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Comment: "Free up RAM"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
; The app reads these at launch: RunOnStartup makes it (re)create its scheduled task and keep it,
; CreateStartMenuShortcut keeps the shortcut above.
Root: HKLM; Subkey: "SOFTWARE\Headroom"; ValueType: dword; ValueName: "RunOnStartup"; ValueData: "1"; Tasks: startup
Root: HKLM; Subkey: "SOFTWARE\Headroom"; ValueType: dword; ValueName: "RunOnStartup"; ValueData: "0"; Tasks: not startup
Root: HKLM; Subkey: "SOFTWARE\Headroom"; ValueType: dword; ValueName: "CreateStartMenuShortcut"; ValueData: "1"

[Run]
; Basic logon task now, so startup works even if the app is not opened after setup; the app replaces it
; with its full task (no battery or time limits) the first time it runs.
Filename: "schtasks.exe"; Parameters: "/Create /F /SC ONLOGON /RL HIGHEST /TN ""{#AppName}"" /TR ""\""{app}\{#AppExe}\"""""; Flags: runhidden; Tasks: startup; StatusMsg: "Setting up start at sign-in..."
Filename: "schtasks.exe"; Parameters: "/Delete /F /TN ""{#AppName}"""; Flags: runhidden; Tasks: not startup
; shellexec: the exe requires administrator rights, and postinstall runs unelevated (as the signed-in user),
; so CreateProcess fails with error 740. ShellExecute shows the UAC prompt instead.
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent shellexec

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM {#AppExe}"; Flags: runhidden; RunOnceId: "StopApp"
Filename: "schtasks.exe"; Parameters: "/Delete /F /TN ""{#AppName}"""; Flags: runhidden; RunOnceId: "DeleteTask"

[Code]
// A running copy would lock files and hold the single-instance mutex.
// The app may cancel WM_CLOSE (close to tray), so Restart Manager cannot close it: end it directly.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec('taskkill.exe', '/F /IM {#AppExe}', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
