; AquaShell Compositor - a macOS-inspired shell layer for Windows 10 and 11.
; Copyright (C) 2026 Real3rr0r303YT
;
; This program is free software: you can redistribute it and/or modify
; it under the terms of the GNU General Public License as published by
; the Free Software Foundation, either version 3 of the License, or
; (at your option) any later version.
;
; This program is distributed in the hope that it will be useful,
; but WITHOUT ANY WARRANTY; without even the implied warranty of
; MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
; GNU General Public License for more details.
;
; You should have received a copy of the GNU General Public License
; along with this program.  If not, see <https://www.gnu.org/licenses/>.
;
; Inno Setup 6 script for aquashell-setup.exe.
;
; Per-user install, no administrator rights:
;   %LocalAppData%\Programs\AquaShell\  aquashell.exe, aquashellctl.exe,
;                                       config\aquashell.toml, LICENSE, README.md
;   User PATH                           + the install folder
;   Start menu (this user)              AquaShell, AquaShell Settings, Restore
;                                       Windows Explorer, AquaShell Setup
;                                       Wizard, Uninstall
; The uninstaller quits AquaShell, restores the taskbar and removes the
; per-user HKCU Winlogon Shell value before any file is deleted.
;
; Build (from the repository root, after `cargo build --release`):
;   ISCC.exe /DAppVersion=0.9.3 installer\aquashell.iss
; Output: dist\aquashell-setup.exe

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#define AppName "AquaShell"
#define Credit "Made by 3rr0r303YT on TikTok"
#define TikTok "https://www.tiktok.com/@3rr0r303YT"
#define Repo "https://github.com/Real3rr0r303YT/aquashell-compositor"

[Setup]
AppId={{5B0E3C1A-7A4F-4E36-9B57-3A1C2D9E8F41}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=3rr0r303YT
AppPublisherURL={#TikTok}
AppSupportURL={#Repo}/issues
AppUpdatesURL={#Repo}/releases
AppComments={#Credit}
AppCopyright=Copyright (C) 2026 Real3rr0r303YT - GPL-3.0-or-later
VersionInfoVersion={#AppVersion}
VersionInfoCompany=3rr0r303YT
VersionInfoDescription={#AppName} Setup - {#Credit}
VersionInfoProductName={#AppName}
DefaultDirName={localappdata}\Programs\AquaShell
DefaultGroupName=AquaShell
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.18362
ChangesEnvironment=yes
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=aquashell-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\aquashell.exe
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "german"; MessagesFile: "compiler:Languages\German.isl"

[Messages]
english.WelcomeLabel2=This will install [name/ver] for your Windows account.%n%nAquaShell is a calm, macOS-inspired desktop layer for Windows 10 and 11: top bar, dock, Applications Finder and Liquid Glass. No administrator rights are needed.%n%n{#Credit}
german.WelcomeLabel2=Dies installiert [name/ver] für dein Windows-Konto.%n%nAquaShell ist eine ruhige, an macOS angelehnte Desktop-Ebene für Windows 10 und 11: Top-Bar, Dock, Programme und Liquid Glass. Administratorrechte sind nicht nötig.%n%n{#Credit}

[CustomMessages]
english.RestoreExplorer=Restore Windows Explorer
german.RestoreExplorer=Windows Explorer wiederherstellen
english.SetupWizard=AquaShell Setup Wizard
german.SetupWizard=AquaShell Einrichtungsassistent
english.Settings=AquaShell Settings
german.Settings=AquaShell-Einstellungen
english.StartNow=Start AquaShell now
german.StartNow=AquaShell jetzt starten
english.DesktopIcon=Create a desktop shortcut
german.DesktopIcon=Desktop-Verknüpfung erstellen

[Tasks]
Name: "desktopicon"; Description: "{cm:DesktopIcon}"; Flags: unchecked

[Files]
Source: "..\target\release\aquashell.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\aquashellctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\config\aquashell.toml"; DestDir: "{app}\config"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; Start menu entries are what Windows Search finds when you type "AquaShell".
Name: "{userprograms}\AquaShell\AquaShell"; Filename: "{app}\aquashell.exe"; WorkingDir: "{app}"; Comment: "{#AppName} - {#Credit}"
Name: "{userprograms}\AquaShell\{cm:RestoreExplorer}"; Filename: "{app}\aquashell.exe"; Parameters: "--restore-explorer"; WorkingDir: "{app}"; Comment: "Make Explorer your shell again and restore the taskbar"
Name: "{userprograms}\AquaShell\{cm:Settings}"; Filename: "{app}\aquashell.exe"; Parameters: "--settings"; WorkingDir: "{app}"; Comment: "Appearance, dock, top bar, language and mode"
Name: "{userprograms}\AquaShell\{cm:SetupWizard}"; Filename: "{app}\aquashell.exe"; Parameters: "--setup"; WorkingDir: "{app}"; Comment: "Language and mode"
Name: "{userprograms}\AquaShell\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{userdesktop}\AquaShell"; Filename: "{app}\aquashell.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\aquashell.exe"; Description: "{cm:StartNow}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Runs before any file is removed: quit, then put taskbar and shell back.
Filename: "{app}\aquashellctl.exe"; Parameters: "quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitAquaShell"
Filename: "{app}\aquashell.exe"; Parameters: "--restore-explorer"; Flags: runhidden waituntilterminated; RunOnceId: "RestoreExplorer"

[Code]
const
  EnvKey = 'Environment';

function UserPath(): string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Result) then
    Result := '';
end;

function PathHas(Dir: string): Boolean;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(UserPath()) + ';') > 0;
end;

procedure AddToPath(Dir: string);
var
  Path: string;
begin
  if PathHas(Dir) then
    exit;
  Path := UserPath();
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path + Dir);
end;

procedure RemoveFromPath(Dir: string);
var
  Path: string;
  P: Integer;
begin
  Path := ';' + UserPath() + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Path));
  if P = 0 then
    exit;
  Delete(Path, P, Length(Dir) + 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
end;

// Quit a running AquaShell before files are replaced (updates).
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Ctl: string;
begin
  Result := '';
  Ctl := ExpandConstant('{app}\aquashellctl.exe');
  if FileExists(Ctl) then
  begin
    Exec(Ctl, 'quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(1500);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    AddToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
