#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif
#ifndef SourceDir
  #define SourceDir "pkg"
#endif
#ifndef OutputDir
  #define OutputDir "release-artifacts"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "PPPixel-Setup-v0.2.0-x86_64"
#endif

[Setup]
AppId={{7E8B5F21-4D2B-4F31-9B18-4D9E9E8B3010}
AppName=PPPixel Studio
AppVersion={#AppVersion}
AppPublisher=DamianD1cky
AppPublisherURL=https://github.com/DamianD1cky/pppixel
AppSupportURL=https://github.com/DamianD1cky/pppixel/issues
DefaultDirName={localappdata}\Programs\PPPixel
DefaultGroupName=PPPixel Studio
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut for PPPixel Studio"; GroupDescription: "Additional shortcuts:"
Name: "addtopath"; Description: "Add PPPixel CLI (pppixel, pppixeld, pppixel-player) to user PATH"; GroupDescription: "Environment:"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\PPPixel Studio"; Filename: "{app}\pppixel-studio.exe"; WorkingDir: "{app}"
Name: "{group}\Uninstall PPPixel Studio"; Filename: "{uninstallexe}"
Name: "{autodesktop}\PPPixel Studio"; Filename: "{app}\pppixel-studio.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\pppixel-studio.exe"; WorkingDir: "{app}"; Description: "Launch PPPixel Studio"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

procedure AddDirToUserPath(DirPath: string);
var
  Paths: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths) then
    Paths := '';
  if Pos(';' + UpperCase(DirPath) + ';', ';' + UpperCase(Paths) + ';') > 0 then
    Exit;
  if (Length(Paths) > 0) and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  Paths := Paths + DirPath;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths);
end;

procedure RemoveDirFromUserPath(DirPath: string);
var
  Paths: string;
  P: Integer;
  Needle: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths) then
    Exit;
  Needle := UpperCase(DirPath);
  Paths := ';' + Paths + ';';
  P := Pos(';' + Needle + ';', UpperCase(Paths));
  while P > 0 do
  begin
    Delete(Paths, P, Length(DirPath) + 1);
    P := Pos(';' + Needle + ';', UpperCase(Paths));
  end;
  if (Length(Paths) > 0) and (Paths[1] = ';') then
    Delete(Paths, 1, 1);
  if (Length(Paths) > 0) and (Paths[Length(Paths)] = ';') then
    Delete(Paths, Length(Paths), 1);
  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', Paths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddDirToUserPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveDirFromUserPath(ExpandConstant('{app}'));
end;
