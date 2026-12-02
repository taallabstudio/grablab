; Inno Setup script for Grab Lab (by Taal Lab). Build with:  ISCC.exe installer.iss   (or open it in Inno Setup and press Compile)
#define AppName "Grab Lab"
#define AppVersion "0.2.0"
#define AppExe "GrabLab.exe"

[Setup]
AppId={{7B1F6E52-3C0A-4D5E-9A44-5C2D8A1E9F10}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Taal Lab
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=installer-output
OutputBaseFilename=GrabLab-Setup-{#AppVersion}
SetupIconFile=assets\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent

; Your library and settings (in %LOCALAPPDATA%\keybpm) are kept on uninstall; only the downloaded tools are removed.
[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\keybpm\tools"
