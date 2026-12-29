[Setup]
AppId=RelayDesktop-{#RelayChannel}
AppName=Relay Desktop ({#RelayChannel})
AppVersion={#RelayVersion}
AppPublisher=Relay
DefaultDirName={localappdata}\RelayDesktop\{#RelayChannel}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=no
RestartApplications=no
OutputBaseFilename=RelayDesktopSetup
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "{#RelayPackage}"; DestDir: "{app}"; Flags: ignoreversion
Source: "relay-installation"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\LICENSE-lucide.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\ffmpeg\NOTICE.txt"; DestDir: "{app}\licenses\ffmpeg"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\ffmpeg\COPYING.LGPLv2.1"; DestDir: "{app}\licenses\ffmpeg"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\ffmpeg\CREDITS"; DestDir: "{app}\licenses\ffmpeg"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\ffmpeg\LICENSE.md"; DestDir: "{app}\licenses\ffmpeg"; Flags: ignoreversion
Source: "..\..\apps\desktop\assets\ffmpeg\rebuild.sh"; DestDir: "{app}\licenses\ffmpeg"; Flags: ignoreversion
#ifdef RelayServerUrlFile
Source: "{#RelayServerUrlFile}"; DestDir: "{app}"; DestName: "relay-server-url.txt"; Flags: onlyifdoesntexist
#endif

[Icons]
Name: "{autoprograms}\Relay Desktop ({#RelayChannel})"; Filename: "{app}\relay-desktop.exe"; WorkingDir: "{app}"

[UninstallDelete]
Type: files; Name: "{app}\relay-server-url.txt"
Type: files; Name: "{app}\relay-desktop.lock"
Type: files; Name: "{app}\.relay-update\relay-update.exe"
Type: files; Name: "{app}\.relay-update\relay-desktop.next"
Type: files; Name: "{app}\.relay-update\package.partial"
Type: files; Name: "{app}\.relay-update\manifest.json"
Type: files; Name: "{app}\.relay-update\manifest.partial"
Type: dirifempty; Name: "{app}\.relay-update"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var
  ServerUrl: String;
begin
  if CurStep <> ssPostInstall then
    Exit;

  ServerUrl := Trim(ExpandConstant('{param:SERVERURL|}'));
  if ServerUrl = '' then
    Exit;

  if (Length(Utf8Encode(ServerUrl)) > 1024) or
     (Pos(#13, ServerUrl) > 0) or (Pos(#10, ServerUrl) > 0) then
    RaiseException('Provide one server origin with /SERVERURL.');

  if not SaveStringToFile(ExpandConstant('{app}\relay-server-url.txt'), Utf8Encode(ServerUrl), False) then
    RaiseException('Could not save the Relay server address.');
end;
