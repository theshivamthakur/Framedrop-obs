; FramDrop installer (Inno Setup 6).
;
; Build the staged tree first:  scripts\package.ps1   (produces dist\FramDrop\)
; Then compile:                 ISCC installer\framdrop.iss   (or package.ps1 -Installer)
;
; Output: dist\FramDrop-Setup.exe  (UNSIGNED — see installer\README.md for the
; signtool step to Authenticode-sign it before distribution).

#define AppName "Framedrop Studio"
#define AppVersion "0.1.0"
#define AppPublisher "Framedrop Studio"
; The on-disk executable keeps its short technical name.
#define AppExeName "framdrop.exe"
; Path to the staged tree relative to this .iss file.
#define StageDir "..\dist\FramDrop"

[Setup]
AppId={{8F3B1C2A-7E4D-4A91-9B6E-FRAMDROP00001}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
UninstallDisplayIcon={app}\bin\64bit\{#AppExeName}
; FramDrop is x64-only (libobs D3D11).
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\dist
OutputBaseFilename=FramedropStudio-Setup
WizardStyle=modern
DisableProgramGroupPage=yes
; The setup .exe and Add/Remove Programs entry carry the FramDrop logo.
SetupIconFile=..\app\assets\icon.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Recursively bundle the entire staged portable tree.
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
; WorkingDir must be bin\64bit so libobs resolves ..\..\obs-plugins + ..\..\data.
Name: "{group}\{#AppName}";        Filename: "{app}\bin\64bit\{#AppExeName}"; WorkingDir: "{app}\bin\64bit"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}";  Filename: "{app}\bin\64bit\{#AppExeName}"; WorkingDir: "{app}\bin\64bit"; Tasks: desktopicon

[Run]
Filename: "{app}\bin\64bit\{#AppExeName}"; WorkingDir: "{app}\bin\64bit"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
