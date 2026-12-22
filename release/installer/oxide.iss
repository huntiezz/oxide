; Inputs come only from the verified portable release, never the build tree.
[Setup]
AppId={{BA32C622-6ADB-40A9-84E4-0FC7B6003169}
AppName=Oxide
AppVersion={#OxideVersion}
AppPublisher=Oxide contributors
AppPublisherURL=https://oxide-editor.vercel.app
AppSupportURL=https://github.com/huntiezz/oxide/issues
AppUpdatesURL=https://github.com/huntiezz/oxide/releases
VersionInfoVersion={#OxideVersion}.0
VersionInfoDescription=Oxide editor setup
VersionInfoProductName=Oxide
DefaultDirName={localappdata}\Programs\Oxide
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableDirPage=no
DisableProgramGroupPage=yes
DisableFinishedPage=yes
WizardStyle=modern dynamic
WizardSmallImageFile=logo.png
WizardSmallImageFileDynamicDark=logo.png
SetupIconFile=Oxide\oxide.ico
UninstallDisplayIcon={app}\oxide.exe
UninstallDisplayName=Oxide
CloseApplications=no
RestartApplications=no
Compression=lzma2/fast
SolidCompression=yes
OutputBaseFilename=Oxide-Setup

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "shellmenu"; Description: "Add ""Open with Oxide"" to the File Explorer menu"; GroupDescription: "File Explorer"; Flags: unchecked

[Files]
Source: "Oxide\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Oxide"; Filename: "{app}\oxide.exe"
Name: "{autodesktop}\Oxide"; Filename: "{app}\oxide.exe"; Tasks: desktopicon

[Registry]
; Opt-in verbs only. Never change extension associations, PATH or the default action.
Root: HKCU; Subkey: "Software\Classes\*\shell\OxideEditor"; ValueType: string; ValueData: "Open with Oxide"; Flags: uninsdeletekey; Tasks: shellmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\OxideEditor"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\oxide.exe"""; Tasks: shellmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\OxideEditor\command"; ValueType: string; ValueData: """{app}\oxide.exe"" ""%1"""; Tasks: shellmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\OxideEditor"; ValueType: string; ValueData: "Open with Oxide"; Flags: uninsdeletekey; Tasks: shellmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\OxideEditor"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\oxide.exe"""; Tasks: shellmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\OxideEditor\command"; ValueType: string; ValueData: """{app}\oxide.exe"" ""%1"""; Tasks: shellmenu
