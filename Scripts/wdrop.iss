; ISCC /DReleaseVersion=1.5.10 Scripts\wdrop.iss
[Setup]
AppId=com.yepyeel.wdrop
AppName=wdrop
AppVersion={#ReleaseVersion}
VersionInfoVersion={#ReleaseVersion}.0
AppMutex=Local\wdrop.Desktop
SetupMutex=Local\wdrop.Setup
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\wdrop
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\wdrop.exe
OutputDir=..\target\release
OutputBaseFilename=wdrop-{#ReleaseVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
RestartApplications=no

[Files]
Source: "..\target\release\wdrop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\wdrop-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\wdrop"; Filename: "{app}\wdrop.exe"

[Run]
Filename: "{app}\wdrop.exe"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,wdrop}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\wdrop.exe"; WorkingDir: "{app}"; Flags: nowait skipifnotsilent; Check: UpdatingWdrop

[Code]
function UpdatingWdrop: Boolean;
begin
  Result := GetEnv('WDROP_UPDATE_RESTART') = '1';
end;
