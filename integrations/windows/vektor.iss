#ifndef AppVersion
  #define AppVersion "0.2.9-dev"
#endif

[Setup]
AppId={{8D6E7B90-4A3F-4E91-9A0E-2F4C1F8B21D4}
AppName=Vektor
AppVersion={#AppVersion}
AppPublisher=Vektor
AppPublisherURL=https://github.com/Quorx0028/vektor
DefaultDirName={autopf}\Vektor
DefaultGroupName=Vektor
AllowNoIcons=yes
OutputDir=..\..\dist
OutputBaseFilename=vektor-v{#AppVersion}-windows-x86_64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
SetupIconFile=..\..\assets\vektor.ico
UninstallDisplayIcon={app}\vektor.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "contextmenu"; Description: "Add 'Open in Vektor' to folder context menu"; GroupDescription: "Explorer integration"; Flags: unchecked

[Files]
Source: "..\..\target\x86_64-pc-windows-msvc\release\vektor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Vektor"; Filename: "{app}\vektor.exe"
Name: "{autodesktop}\Vektor"; Filename: "{app}\vektor.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\Directory\shell\Vektor"; ValueType: string; ValueData: "Open in Vektor"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\Vektor\command"; ValueType: string; ValueData: """{app}\vektor.exe"" ""%1"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\Vektor"; ValueType: string; ValueData: "Open in Vektor"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\Vektor\command"; ValueType: string; ValueData: """{app}\vektor.exe"" ""%V"""; Tasks: contextmenu

[Run]
Filename: "{app}\vektor.exe"; Description: "{cm:LaunchProgram,Vektor}"; Flags: nowait postinstall skipifsilent
