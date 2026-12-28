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

[Icons]
Name: "{autoprograms}\Relay Desktop ({#RelayChannel})"; Filename: "{app}\relay-desktop.exe"; WorkingDir: "{app}"

[UninstallDelete]
Type: files; Name: "{app}\relay-desktop.lock"
Type: files; Name: "{app}\.relay-update\relay-update.exe"
Type: files; Name: "{app}\.relay-update\relay-desktop.next"
Type: files; Name: "{app}\.relay-update\package.partial"
Type: files; Name: "{app}\.relay-update\manifest.json"
Type: files; Name: "{app}\.relay-update\manifest.partial"
Type: dirifempty; Name: "{app}\.relay-update"
