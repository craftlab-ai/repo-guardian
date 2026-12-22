#ifndef AppVersion
  #define AppVersion "0.5.0"
#endif

[Setup]
AppId={{8D62A1F4-9B3C-4E12-A7C8-5F2B9D3A0E41}
AppName=RepoGuardian
AppVersion={#AppVersion}
AppPublisher=CraftLab AI
AppPublisherURL=https://github.com/craftlab-ai/repo-guardian
AppSupportURL=https://github.com/craftlab-ai/repo-guardian/issues
DefaultDirName={localappdata}\Programs\RepoGuardian
DefaultGroupName=RepoGuardian
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
OutputDir=..\target\release\dist
OutputBaseFilename=repoguardian-v{#AppVersion}-windows-x64-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na Área de Trabalho"; GroupDescription: "Atalhos:"; Flags: unchecked
Name: "autostart"; Description: "Iniciar o RepoGuardian automaticamente com o Windows"; GroupDescription: "Inicialização:"; Flags: unchecked

[Files]
Source: "..\target\release\guardian-ui.exe"; DestDir: "{app}"; DestName: "RepoGuardian.exe"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RepoGuardian"; Filename: "{app}\RepoGuardian.exe"
Name: "{autodesktop}\RepoGuardian"; Filename: "{app}\RepoGuardian.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "RepoGuardian"; ValueData: """{app}\RepoGuardian.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\RepoGuardian.exe"; Description: "Abrir RepoGuardian agora"; Flags: nowait postinstall skipifsilent
