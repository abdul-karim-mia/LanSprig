#ifndef AppVersion
#define AppVersion "0.1.0"
#endif
#ifndef Arch
#define Arch "x64"
#endif
#ifndef Binary
#error Binary path required
#endif
#ifndef OutputPath
#error OutputPath required
#endif
[Setup]
AppId=LanSprig
AppName=LanSprig
AppVersion={#AppVersion}
AppPublisher=Abdul Karim Mia
AppPublisherURL=https://github.com/abdul-karim-mia/LanSprig
AppSupportURL=https://github.com/abdul-karim-mia/LanSprig/issues
AppUpdatesURL=https://github.com/abdul-karim-mia/LanSprig/releases
DefaultDirName={localappdata}\LanSprig
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
UninstallDisplayIcon={app}\lansprig.exe
SetupIconFile=..\..\assets\lansprig.ico
LicenseFile=..\..\LICENSE
OutputDir={#OutputPath}
OutputBaseFilename=lansprig-windows-{#Arch}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "lansprig.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
[Icons]
Name: "{userprograms}\LanSprig"; Filename: "{app}\lansprig.exe"; Parameters: "--about"
[Run]
Filename: "{app}\lansprig.exe"; Parameters: "--about"; Description: "About LanSprig"; Flags: postinstall nowait skipifsilent unchecked
[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var Code: Integer;
begin
  if CurStep = ssPostInstall then begin
    if not Exec(ExpandConstant('{app}\lansprig.exe'), '--install', '', SW_HIDE, ewWaitUntilTerminated, Code) then
      RaiseException('Could not register LanSprig shell integration.');
    if Code <> 0 then RaiseException('LanSprig shell registration failed.');
  end;
end;
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Code: Integer;
begin
  if CurUninstallStep = usUninstall then begin
    if FileExists(ExpandConstant('{app}\lansprig.exe')) then begin
      if not Exec(ExpandConstant('{app}\lansprig.exe'), '--uninstall', '', SW_HIDE, ewWaitUntilTerminated, Code) then
        RaiseException('Could not remove LanSprig shell integration.');
      if Code <> 0 then RaiseException('LanSprig shell cleanup failed.');
    end;
  end;
end;
