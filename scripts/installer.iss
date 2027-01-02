; Makes dist\walrust-setup.exe: iscc /DVersion=1.2.3 scripts\installer.iss
; It holds both programs: the usual one, and the 32-bit one for Windows 7 to 8.1 and for
; 32-bit computers. The one that fits is installed; /OLDER=1 asks for the second.
; For one user, so that no administrator is needed and Walrust can update itself.
#ifndef Version
  #error Give the version: /DVersion=1.2.3
#endif
[Setup]
AppId={{6C0B5A0E-52C5-4B0B-9F0E-57A1B2C5D6E1}
AppName=Walrust
AppVersion={#Version}
AppPublisher=Walrust (open source)
AppPublisherURL=https://bahyra26.github.io/walrust/
AppSupportURL=https://github.com/bahyra26/walrust/issues
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\Walrust
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=6.1sp1
SourceDir=..
OutputDir=dist
OutputBaseFilename=walrust-setup
SetupIconFile=assets\app.ico
UninstallDisplayIcon={app}\walrust.exe
LicenseFile=LICENSE
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Asking is not enough for a Walrust that waits in the tray.
CloseApplications=force
RestartApplications=no
ShowLanguageDialog=auto

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
en.RunNew=Run the latest Walrust
es.RunNew=Ejecutar el Walrust más reciente
en.Data=Also delete your chats, media and login from this PC? They stay on your phone.
es.Data=¿Borrar también tus chats, archivos y sesión de este PC? Siguen en tu teléfono.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "dist\walrust-{#Version}-windows-x64\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs; Check: IsNew
Source: "dist\walrust-{#Version}-windows7-x86\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs; Check: not IsNew

[Icons]
Name: "{userprograms}\Walrust"; Filename: "{app}\walrust.exe"
Name: "{userdesktop}\Walrust"; Filename: "{app}\walrust.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\walrust.exe"; Description: "{cm:RunNew}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What an update leaves behind.
Type: files; Name: "{app}\walrust.old.exe"
Type: files; Name: "{app}\walrust.new.exe"

[Registry]
; Written by Walrust itself, if starting with Windows is turned on.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "Walrust"; ValueType: none; Flags: uninsdeletevalue
; Written by Walrust itself, so that it opens whatsapp: links.
Root: HKCU; Subkey: "Software\Classes\Walrust.Link"; ValueType: none; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Walrust"; ValueType: none; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueName: "Walrust"; ValueType: none; Flags: uninsdeletevalue

[Code]
// Videos and the camera need what Windows has since version 10.0.15063.
function IsNew: Boolean;
var
  Version: TWindowsVersion;
begin
  GetWindowsVersionEx(Version);
  Result := IsX64Compatible and (Version.Major >= 10) and (Version.Build >= 15063)
    and (ExpandConstant('{param:older|0}') <> '1');
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Command: String;
begin
  // Only if it is this installation's: another program may have the links.
  if (Step = usPostUninstall)
    and RegQueryStringValue(HKCU, 'Software\Classes\whatsapp\shell\open\command', '', Command)
    and (Pos(Lowercase(ExpandConstant('{app}\')), Lowercase(Command)) > 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\whatsapp');
  if (Step = usPostUninstall) and DirExists(ExpandConstant('{localappdata}\Walrust')) then
    if SuppressibleMsgBox(CustomMessage('Data'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(ExpandConstant('{localappdata}\Walrust'), True, True, True);
end;
