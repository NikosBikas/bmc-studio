; The Windows installer (BMC-Studio-<version>-Windows-x64-Setup.exe), built by
; .github/workflows/release.yml with Inno Setup 6:
;   iscc /DAppVersion=0.1.0 /DBinDir=target\release /DOutDir=dist packaging\windows\bmc-studio.iss
;
; It installs for the current user without asking for administrator rights
; (or for everyone, if chosen), adds BMC Studio to the Start menu, and can
; put the `bmcstudio` command on the PATH. Uninstalling keeps the saved
; systems and settings.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\..\target\release"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
; Never change the AppId: Windows uses it to recognise BMC Studio when it is
; updated or uninstalled.
AppId={{61ABD83F-67DA-4BDD-A739-368DAFF0EBD5}
AppName=BMC Studio
AppVersion={#AppVersion}
AppVerName=BMC Studio {#AppVersion}
AppPublisher=The Creators Digital Agency
AppPublisherURL=https://thecreators.gr
AppSupportURL=https://github.com/NikosBikas/bmc-studio/issues
AppUpdatesURL=https://github.com/NikosBikas/bmc-studio/releases
AppCopyright=© 2026 Nikolaos Bikas · MIT License
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\BMC Studio
DefaultGroupName=BMC Studio
DisableProgramGroupPage=yes
; Per-user by default (no administrator needed); the dialog offers all users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\assets\AppIcon.ico
UninstallDisplayIcon={app}\BMC Studio.exe
UninstallDisplayName=BMC Studio
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ChangesEnvironment=yes
CloseApplications=yes
OutputDir={#OutDir}
OutputBaseFilename=BMC-Studio-{#AppVersion}-Windows-x64-Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "addtopath"; Description: "Add the bmcstudio command-line tool to PATH"; GroupDescription: "Command line:"; Flags: unchecked

[Files]
Source: "{#BinDir}\bmc-studio.exe"; DestDir: "{app}"; DestName: "BMC Studio.exe"; Flags: ignoreversion
Source: "{#BinDir}\bmcstudio.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
; AppUserModelID: notifications show as BMC Studio (update.rs WINDOWS_APP_ID).
Name: "{autoprograms}\BMC Studio"; Filename: "{app}\BMC Studio.exe"; AppUserModelID: "TheCreators.BMCStudio"
Name: "{autodesktop}\BMC Studio"; Filename: "{app}\BMC Studio.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "{code:EnvKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; \
  Check: NotOnPath(ExpandConstant('{app}')); Tasks: addtopath

[Run]
Filename: "{app}\BMC Studio.exe"; Description: "Open BMC Studio"; Flags: nowait postinstall skipifsilent
; An update from inside the app (/SILENT /RELAUNCH=yes) reopens it afterwards.
Filename: "{app}\BMC Studio.exe"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch(): Boolean;
begin
  Result := WizardSilent and (CompareText(ExpandConstant('{param:RELAUNCH|no}'), 'yes') = 0);
end;

// The PATH of this user, or of everyone for an all-users install.
function EnvKey(Param: string): string;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function NotOnPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKA, EnvKey(''), 'Path', Path) then
    Result := True
  else
    Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

// Takes the folder back off PATH when BMC Studio is uninstalled.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Dir: string;
  P: Integer;
begin
  if CurUninstallStep <> usPostUninstall then
    exit;
  if not RegQueryStringValue(HKA, EnvKey(''), 'Path', Path) then
    exit;
  Dir := ExpandConstant('{app}');
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
  if P = 0 then
    exit;
  // P counts from the ';' added in front, so it points at the folder itself.
  Delete(Path, P, Length(Dir) + 1);
  if (Length(Path) > 0) and (Path[Length(Path)] = ';') then
    Delete(Path, Length(Path), 1);
  RegWriteExpandStringValue(HKA, EnvKey(''), 'Path', Path);
end;
