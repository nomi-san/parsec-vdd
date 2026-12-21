; ParsecDisplay's setup, for Inno Setup 7. From the repository's root, after
; the release build and the driver package:
;
;   cargo build --release -p parsec-display -p vdd
;   bash scripts/package-idd.sh
;   "C:\Program Files\Inno Setup 7\ISCC.exe" setup\install.iss
;
; It writes target\setup\ParsecDisplay-v<version>-setup.exe, the version being
; ParsecDisplay.exe's. /DBin=FOLDER and /DDriver=FOLDER take the exes and the
; driver package from other folders, such as their signed copies. For signing,
; trim-version-strings.py then ends the setup's version strings at their text:
; Inno leaves spaces after them, and SignPath compares them as they are.
;
; The setup:
; - refuses Windows before 10 1703, where neither driver runs;
; - installs to C:\Program Files\ParsecDisplay, always, with Program Files' own
;   permissions on it: the service runs vdd.exe from there;
; - asks for one display driver: the Open Parsec Display driver, from
;   Windows 10 1809; Parsec VDD by Parsec, 0.41 below Windows 10 22H2 and 0.45
;   from it, downloaded from Parsec and checked, with the service that keeps
;   its displays; or none. For a silent install: /DRIVER=idd, parsec or none;
; - on an upgrade from v0.45.1 (ParsecVDisplay), removes its app, folder,
;   shortcuts and startup entry once the service keeps its displays;
; - uninstalls what it put on the machine, Parsec VDD only where it installed
;   it, and keeps each person's own settings.

#define AppName "ParsecDisplay"
#define AppExe "ParsecDisplay.exe"
; v0.45.1's and v1's AppId, so the setup takes over their Apps entry.
#define AppGuid "D2005B5A-A8C4-4B77-807F-155132973D5D"
#define UninstallSubkey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{" + AppGuid + "}_is1"

#ifndef Bin
  #define Bin SourcePath + "..\target\release"
#endif
#ifndef Driver
  #define Driver SourcePath + "..\target\idd-package"
#endif
#if !FileExists(Bin + "\" + AppExe) || !FileExists(Bin + "\vdd.exe")
  #error No release build: cargo build --release -p parsec-display -p vdd
#endif
#if !FileExists(Driver + "\parsec-idd.inf")
  #error No driver package: bash scripts/package-idd.sh
#endif

#define AppVersion GetFileProductVersionString(Bin + "\" + AppExe)
#define NumericVersion GetVersionNumbersString(Bin + "\" + AppExe)

; Parsec VDD's installers at Parsec's own links, pinned as vdd pins them.
#define ParsecLinks "https://builds.parsec.app/vdd/"
#define Parsec041Hash "317977c5abd58f1c3f7b27ef7f96947efd07e6d35b27e415cea5daa6007629b1"
#define Parsec045Hash "e23332448fdaf5aa017cb308db5ef6855fac526a7ded05d80c039404126d5362"

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Nguyen Duy
AppPublisherURL=https://github.com/nomi-san/parsec-vdd
AppSupportURL=https://github.com/nomi-san/parsec-vdd/issues
AppUpdatesURL=https://github.com/nomi-san/parsec-vdd/releases
AppCopyright=Copyright (c) 2023 Nguyen Duy
VersionInfoVersion={#NumericVersion}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoDescription={#AppName} setup
; Our drivers are x64 only, and so is the setup.
SetupArchitecture=x64
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.15063
PrivilegesRequired=admin
DefaultDirName={commonpf64}\{#AppName}
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExe}
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\target\setup
OutputBaseFilename={#AppName}-v{#AppVersion}-setup
ChangesEnvironment=yes
; The code ends the app itself; anything else still using our files is closed
; without asking it first, as the app never answers Windows' request to.
CloseApplications=force
RestartApplications=no
SetupLogging=yes
UninstallLogging=yes
; The startup entry goes to the account the setup runs as, as v1's did.
UsedUserAreasWarning=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WinVersionTooLowError=ParsecDisplay needs Windows 10 version 1703 (build 15063) or later.

[CustomMessages]
TaskStartup=Start ParsecDisplay with Windows
TaskPath=Add vdd, ParsecDisplay's command line, to PATH
DriverCaption=Display driver
DriverDescription=Which driver should ParsecDisplay's virtual displays use?
DriverSubCaption=Virtual displays need a driver. ParsecDisplay can switch between installed drivers later, in its settings.
DriverOurs=Open Parsec Display driver
DriverParsec=Parsec VDD %1 (by Parsec)
DriverNone=No driver for now
DriverInstalled=installed
NoteOurs=If Windows asks whether to install the Open Parsec Display driver from "SignPath Foundation", which signs it, untick "Always trust" there, then choose Install. Left ticked, Windows would install any driver SignPath Foundation signs without asking.
NoteParsecDownload=Downloaded from Parsec's website. It comes with the ParsecDisplay service, which keeps its displays.
NoteParsecKept=It stays as it is, and gets the ParsecDisplay service, which keeps its displays.
NoteNoneLater=ParsecDisplay can install the Open Parsec Display driver later.
NoteNoneAgain=Run this setup again to install Parsec VDD later.
DriverParameter=/DRIVER= takes idd, parsec or none; idd needs Windows 10 version 1809 or later.
DownloadFailed=Parsec VDD could not be downloaded: %1
DownloadAdvice=Check the connection and try again, or pick another driver.
OursFailed=The Open Parsec Display driver could not be installed: %1
OursAdvice=ParsecDisplay can install it later: Install driver.
ParsecFailed=Parsec VDD could not be installed: %1
ParsecAdvice=Run this setup again to try again.
ServiceFailed=The ParsecDisplay service could not be installed: %1
ServiceAdvice=ParsecDisplay can install it later: Install service.
ServiceNotRemoved=The ParsecDisplay service could not be stopped to update it: %1
RemoveFailed=%1 could not be removed: %2

[Tasks]
Name: startup; Description: "{cm:TaskStartup}"
Name: path; Description: "{cm:TaskPath}"
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[InstallDelete]
; What a build of v1 left in this same folder.
Type: files; Name: "{app}\cli\vdd.cmd"
Type: dirifempty; Name: "{app}\cli"
Type: files; Name: "{app}\drivers\parsec-vdd-0.41.0.0.exe"
Type: files; Name: "{app}\drivers\parsec-vdd-0.45.0.0.exe"
Type: dirifempty; Name: "{app}\drivers"
Type: files; Name: "{app}\version"
Type: files; Name: "{app}\{#AppExe}.config"

[Files]
; vdd.exe first: the setup runs it before installing, to look at the drivers.
Source: "{#Bin}\vdd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
; Our driver's package, which the app installs from too.
Source: "{#Driver}\parsec-idd.inf"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#Driver}\parsec-idd.cat"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#Driver}\parsec_idd.dll"; DestDir: "{app}\driver"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; As the app's own startup setting writes it; the uninstall removes it in code.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\{#AppExe}"" -silent"; Tasks: startup

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
const
  // vdd's answers: `version` exits with the driver's state, `driver install`
  // with 3010 when Windows must restart to finish.
  DriverWorking = 0;
  DriverMissing = 8;
  RestartCode = 3010;
  // The first builds each driver runs on: ours on 1809, as Windows before it
  // starts only Microsoft's indirect drivers; Parsec VDD 0.45 on 22H2 and
  // Windows 11, where no failure of it is reported, 0.41 below.
  OursBuild = 17763;
  Parsec045Build = 19045;
  EnvironmentKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  ServiceKey = 'SYSTEM\CurrentControlSet\Services\{#AppName}';

var
  WinVer: TWindowsVersion;
  // This setup's vdd.exe, to look at the drivers before installing.
  SetupVdd: String;
  // How each driver stood when the setup started: `vdd version`'s answer,
  // -1 when vdd couldn't say.
  OursBefore, ParsecBefore: Integer;
  ParsecVersionBefore: String;
  ServiceBefore: Boolean;
  // Our setup installed Parsec VDD, this time or an earlier one: only then
  // does the uninstall remove it.
  ParsecOurs: Boolean;
  // An install in the 32-bit registry view under our AppId, which Inno doesn't
  // look at: v0.45.1, or a build of v1. Its folder and uninstaller.
  OldDir, OldUninstaller: String;
  DriverPage: TInputOptionWizardPage;
  DriverNote: TNewStaticText;
  DownloadPage: TDownloadWizardPage;
  OursItem, ParsecItem, NoneItem: Integer;
  ParsecPresent, ServiceRemoved, ServiceUp, Finished, RestartNeeded: Boolean;
  // What vdd printed last.
  VddOutput: String;

// ---- Running vdd ----

procedure KeepOutput(const S: String; const Error, FirstLine: Boolean);
begin
  if not Error then
    VddOutput := VddOutput + S + #13#10;
  Log('  ' + S);
end;

// Run vdd.exe with Params, without a window, its output in the log: its exit
// code, or -1 when it didn't start.
function Vdd(const Exe, Params: String): Integer;
var
  Code: Integer;
begin
  Log('Running vdd ' + Params);
  VddOutput := '';
  try
    // SW_SHOWNORMAL: Windows' own prompts in it show, its console doesn't.
    if ExecAndLogOutput(Exe, Params, '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code, @KeepOutput) then begin
      Log(Format('vdd exited with %d', [Code]));
      Result := Code;
    end else begin
      Log('vdd did not start: ' + SysErrorMessage(Code));
      Result := -1;
    end;
  except
    Log('vdd did not start: ' + GetExceptionMessage);
    Result := -1;
  end;
end;

// What went wrong, as vdd said it on its "Error:" line, or else Windows'
// words for its exit code.
function Failure(const Code: Integer): String;
var
  Lines: TArrayOfString;
  I: Integer;
begin
  Result := '';
  Lines := StringSplit(VddOutput, [#13#10], stExcludeEmpty);
  for I := 0 to GetArrayLength(Lines) - 1 do
    if Pos('Error: ', Lines[I]) = 1 then
      Result := Trim(Copy(Lines[I], 8, Length(Lines[I])));
  if Result = '' then
    Result := SysErrorMessage(Code);
  Result := Format('%s (0x%.8x)', [Result, Code]);
end;

// The version `vdd version` printed, such as 0.45 for 0.45.0.0.
function PrintedVersion: String;
var
  Lines, Parts: TArrayOfString;
  I: Integer;
begin
  Result := '';
  Lines := StringSplit(VddOutput, [#13#10], stExcludeEmpty);
  for I := 0 to GetArrayLength(Lines) - 1 do
    if Pos('- Version: ', Lines[I]) = 1 then begin
      Parts := StringSplit(Trim(Copy(Lines[I], 12, Length(Lines[I]))), ['.'], stAll);
      if GetArrayLength(Parts) >= 2 then
        Result := Parts[0] + '.' + Parts[1];
    end;
end;

function Installed(const State: Integer): Boolean;
begin
  Result := (State >= 0) and (State <> DriverMissing);
end;

// Tell what went wrong and what to do, unless silent.
procedure Warn(const What, Advice: String);
begin
  Log(What);
  SuppressibleMsgBox(What + #13#10#13#10 + Advice, mbError, MB_OK, IDOK);
end;

// ---- Programs, folders, PATH ----

// The programs named Name that run from Folder, in any session, ending them
// when Stop is set: how many there were.
function Running(const Name, Folder: String; const Stop: Boolean): Integer;
var
  Locator, Service, Found, Item: Variant;
  I, Count, Id: Integer;
  Path: String;
begin
  Result := 0;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Locator.ConnectServer('.', 'root\CIMV2');
    Found := Service.ExecQuery('SELECT ProcessId, ExecutablePath FROM Win32_Process WHERE Name = ''' + Name + '''');
    Count := Found.Count;
    for I := 0 to Count - 1 do begin
      Item := Found.ItemIndex(I);
      if VarIsNull(Item.ExecutablePath) then
        Continue;
      Path := Item.ExecutablePath;
      if not SameText(ExtractFileDir(Path), RemoveBackslash(Folder)) then
        Continue;
      Result := Result + 1;
      if Stop then begin
        Id := Item.ProcessId;
        Log(Format('Ending %s, process %d', [Path, Id]));
        Item.Terminate(0);
      end;
    end;
  except
    Log('Could not look at the running programs: ' + GetExceptionMessage);
  end;
end;

// End the programs named Name that run from Folder, and wait for them to go.
procedure StopPrograms(const Name, Folder: String);
var
  Tries: Integer;
begin
  if Running(Name, Folder, True) = 0 then
    Exit;
  for Tries := 1 to 20 do begin
    Sleep(250);
    if Running(Name, Folder, False) = 0 then
      Exit;
  end;
  Log(Name + ' is still running');
end;

// Dir on the system PATH, or off it, every other entry as it was.
procedure SetPath(const Dir: String; const Present: Boolean);
var
  Path, Changed: String;
  Entries, Kept: TArrayOfString;
  I, N: Integer;
  Found: Boolean;
begin
  if not RegQueryStringValue(HKLM, EnvironmentKey, 'Path', Path) then
    Path := '';
  Entries := StringSplit(Path, [';'], stAll);
  Found := False;
  for I := 0 to GetArrayLength(Entries) - 1 do
    if SameText(RemoveBackslash(Trim(Entries[I])), RemoveBackslash(Dir)) then
      Found := True
    else begin
      N := GetArrayLength(Kept);
      SetArrayLength(Kept, N + 1);
      Kept[N] := Entries[I];
    end;
  if Present = Found then
    Exit;
  if not Present then
    Changed := StringJoin(';', Kept)
  else if (Path = '') or (Copy(Path, Length(Path), 1) = ';') then
    Changed := Path + Dir
  else
    Changed := Path + ';' + Dir;
  // A REG_EXPAND_SZ value stays one.
  if RegWriteStringValue(HKLM, EnvironmentKey, 'Path', Changed) then
    Log('PATH is now: ' + Changed)
  else
    Log('Could not change PATH');
end;

// The startup entry of the person uninstalling, where it starts this copy: a
// portable one elsewhere keeps its own.
procedure RemoveStartup;
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, RunKey, '{#AppName}', Command)
    and (Pos(LowerCase(AddBackslash(ExpandConstant('{app}'))), LowerCase(Command)) > 0) then
    RegDeleteValue(HKCU, RunKey, '{#AppName}');
end;

// ---- The earlier install ----

procedure FindOldInstall;
var
  Path: String;
begin
  if RegQueryStringValue(HKLM32, '{#UninstallSubkey}', 'Inno Setup: App Path', Path) then begin
    OldDir := RemoveBackslashUnlessRoot(Path);
    if RegQueryStringValue(HKLM32, '{#UninstallSubkey}', 'UninstallString', Path) then
      OldUninstaller := RemoveQuotes(Path);
    Log('An earlier 32-bit install is in ' + OldDir);
  end else if FileExists(ExpandConstant('{commonpf64}\ParsecVDisplay\ParsecVDisplay.exe')) then begin
    // v0.45.1 without its entry, as an earlier run of this setup left it.
    OldDir := ExpandConstant('{commonpf64}\ParsecVDisplay');
    Log('v0.45 is in ' + OldDir);
  end;
end;

// v0.45.1's folder. Whole only where it has v0.45.1's own name under Program
// Files: one the person picked could hold anything.
procedure RemoveOldFolder;
var
  Tries: Integer;
begin
  if SameText(OldDir, ExpandConstant('{commonpf64}\ParsecVDisplay'))
    or SameText(OldDir, ExpandConstant('{commonpf32}\ParsecVDisplay')) then begin
    // Its app may hold its files a moment longer.
    for Tries := 1 to 10 do begin
      DelTree(OldDir, True, True, True);
      if not DirExists(OldDir) then
        Break;
      Sleep(500);
    end;
  end else begin
    DeleteFile(OldDir + '\ParsecVDisplay.exe');
    DeleteFile(OldDir + '\driver\parsec-vdd-setup.exe');
    RemoveDir(OldDir + '\driver');
    RemoveDir(OldDir + '\driver-setup');
    if OldUninstaller <> '' then begin
      DeleteFile(OldUninstaller);
      DeleteFile(ChangeFileExt(OldUninstaller, '.dat'));
      DeleteFile(ChangeFileExt(OldUninstaller, '.msg'));
    end;
    RemoveDir(OldDir);
  end;
  if DirExists(OldDir) then
    Log('Could not remove all of ' + OldDir)
  else
    Log('Removed ' + OldDir);
end;

procedure DeleteShortcuts(const Name: String);
begin
  DeleteFile(ExpandConstant('{commonprograms}\') + Name + '.lnk');
  DeleteFile(ExpandConstant('{commondesktop}\') + Name + '.lnk');
  DeleteFile(ExpandConstant('{userprograms}\') + Name + '.lnk');
  DeleteFile(ExpandConstant('{userdesktop}\') + Name + '.lnk');
end;

procedure RemoveOldInstall;
var
  App: String;
begin
  App := ExpandConstant('{app}');
  // v1 put vdd.cmd on PATH from its cli folder.
  SetPath(OldDir + '\cli', False);
  if SameText(OldDir, App) then begin
    // A build of v1 here: the uninstaller of its own, which Inno can't reuse
    // from a 64-bit setup.
    if (OldUninstaller <> '') and not SameText(OldUninstaller, ExpandConstant('{uninstallexe}')) then begin
      DeleteFile(OldUninstaller);
      DeleteFile(ChangeFileExt(OldUninstaller, '.dat'));
      DeleteFile(ChangeFileExt(OldUninstaller, '.msg'));
    end;
    Exit;
  end;
  // v0.45.1's app pings Parsec VDD and unplugs nothing as it exits: with the
  // service pinging too, its displays stay.
  if ServiceUp then
    Sleep(2000);
  StopPrograms('ParsecVDisplay.exe', OldDir);
  RemoveOldFolder;
  DeleteShortcuts('ParsecVDisplay');
  RegDeleteValue(HKCU, RunKey, 'ParsecVDisplay');
end;

// ---- The driver page ----

function OursRunsHere: Boolean;
begin
  Result := WinVer.Build >= OursBuild;
end;

// The Parsec VDD this Windows gets.
function ParsecRelease: String;
begin
  if WinVer.Build >= Parsec045Build then
    Result := '0.45'
  else
    Result := '0.41';
end;

function ParsecFile: String;
begin
  Result := 'parsec-vdd-' + ParsecRelease + '.0.0.exe';
end;

function ParsecHash: String;
begin
  if ParsecRelease = '0.45' then
    Result := '{#Parsec045Hash}'
  else
    Result := '{#Parsec041Hash}';
end;

// Parsec VDD stays as it is where it works: someone else installed it.
function ParsecDownloads: Boolean;
begin
  Result := ParsecBefore <> DriverWorking;
end;

function Choice: String;
begin
  if DriverPage.SelectedValueIndex = OursItem then
    Result := 'idd'
  else if DriverPage.SelectedValueIndex = ParsecItem then
    Result := 'parsec'
  else
    Result := 'none';
end;

// /DRIVER= when given, else the choice of the install before, else ours where
// it runs, unless Parsec VDD alone is installed.
function FirstChoice: String;
begin
  Result := LowerCase(ExpandConstant('{param:DRIVER|}'));
  if Result <> '' then
    Exit;
  Result := GetPreviousData('Driver', '');
  if ((Result = 'idd') and OursRunsHere) or (Result = 'parsec') or (Result = 'none') then
    Exit;
  if OursRunsHere and (Installed(OursBefore) or not Installed(ParsecBefore)) then
    Result := 'idd'
  else
    Result := 'parsec';
end;

procedure ShowDriverNote;
begin
  if Choice = 'idd' then
    DriverNote.Caption := CustomMessage('NoteOurs')
  else if (Choice = 'parsec') and ParsecDownloads then
    DriverNote.Caption := CustomMessage('NoteParsecDownload')
  else if Choice = 'parsec' then
    DriverNote.Caption := CustomMessage('NoteParsecKept')
  else if OursRunsHere then
    DriverNote.Caption := CustomMessage('NoteNoneLater')
  else
    DriverNote.Caption := CustomMessage('NoteNoneAgain');
end;

procedure DriverClicked(Sender: TObject);
begin
  ShowDriverNote;
end;

procedure CreateDriverPage;
var
  First: String;
begin
  DriverPage := CreateInputOptionPage(wpLicense, CustomMessage('DriverCaption'),
    CustomMessage('DriverDescription'), CustomMessage('DriverSubCaption'), True, False);
  OursItem := -1;
  if OursRunsHere then begin
    OursItem := DriverPage.Add(CustomMessage('DriverOurs'));
    if Installed(OursBefore) then
      DriverPage.CheckListBox.ItemSubItem[OursItem] := CustomMessage('DriverInstalled');
  end;
  // The version to download, or the one kept.
  if ParsecDownloads or (ParsecVersionBefore = '') or (ParsecVersionBefore = '0.0') then
    ParsecItem := DriverPage.Add(FmtMessage(CustomMessage('DriverParsec'), [ParsecRelease]))
  else
    ParsecItem := DriverPage.Add(FmtMessage(CustomMessage('DriverParsec'), [ParsecVersionBefore]));
  if Installed(ParsecBefore) then
    DriverPage.CheckListBox.ItemSubItem[ParsecItem] := CustomMessage('DriverInstalled');
  NoneItem := DriverPage.Add(CustomMessage('DriverNone'));

  First := FirstChoice;
  if First = 'idd' then
    DriverPage.SelectedValueIndex := OursItem
  else if First = 'parsec' then
    DriverPage.SelectedValueIndex := ParsecItem
  else
    DriverPage.SelectedValueIndex := NoneItem;

  // What the choice means, at the page's foot.
  DriverNote := TNewStaticText.Create(DriverPage);
  DriverNote.Parent := DriverPage.Surface;
  DriverNote.AutoSize := False;
  DriverNote.WordWrap := True;
  DriverNote.Left := 0;
  DriverNote.Width := DriverPage.SurfaceWidth;
  // Room for four lines: the note for ours runs to three.
  DriverNote.Height := ScaleY(64);
  DriverNote.Top := DriverPage.SurfaceHeight - DriverNote.Height;
  DriverPage.CheckListBox.Height := DriverNote.Top - DriverPage.CheckListBox.Top - ScaleY(8);
  DriverPage.CheckListBox.OnClickCheck := @DriverClicked;
  ShowDriverNote;
end;

// ---- Setup ----

function InitializeSetup: Boolean;
var
  Given: String;
begin
  Result := True;
  GetWindowsVersionEx(WinVer);
  ExtractTemporaryFile('vdd.exe');
  SetupVdd := ExpandConstant('{tmp}\vdd.exe');
  OursBefore := Vdd(SetupVdd, '--driver idd version');
  ParsecBefore := Vdd(SetupVdd, '--driver parsec version');
  ParsecVersionBefore := PrintedVersion;
  ServiceBefore := RegKeyExists(HKLM, ServiceKey);
  ParsecOurs := GetPreviousData('ParsecVdd', '') = 'yes';
  FindOldInstall;

  Given := LowerCase(ExpandConstant('{param:DRIVER|}'));
  if not ((Given = '') or (Given = 'parsec') or (Given = 'none') or ((Given = 'idd') and OursRunsHere)) then begin
    SuppressibleMsgBox(CustomMessage('DriverParameter'), mbCriticalError, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure InitializeWizard;
begin
  // This folder whatever /DIR= says: the service and the app's elevated
  // vdd.exe run from it, so only administrators may change it. Inno has taken
  // /DIR= by now.
  WizardForm.DirEdit.Text := ExpandConstant('{commonpf64}\{#AppName}');
  CreateDriverPage;
  DownloadPage := CreateDownloadPage(SetupMessage(msgWizardPreparing), SetupMessage(msgPreparingDesc), nil);
  DownloadPage.ShowBaseNameInsteadOfUrl := True;
end;

// Parsec's installer, checked against its pinned SHA-256 (vdd checks its
// files again): False when it didn't come.
function DownloadParsec: Boolean;
begin
  DownloadPage.Clear;
  DownloadPage.Add('{#ParsecLinks}' + ParsecFile, ParsecFile, ParsecHash);
  DownloadPage.Show;
  try
    try
      DownloadPage.Download;
      Result := True;
    except
      if DownloadPage.AbortedByUser then
        Log('The download was stopped.')
      else
        Warn(FmtMessage(CustomMessage('DownloadFailed'), [GetExceptionMessage]), CustomMessage('DownloadAdvice'));
      Result := False;
    end;
  finally
    DownloadPage.Hide;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  // Before anything changes, so a failed download leaves the machine as it was.
  if (CurPageID = wpReady) and (Choice = 'parsec') and ParsecDownloads then
    Result := DownloadParsec;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  // Without the folder page Inno gives no folder line: the folder is fixed.
  Result := SetupMessage(msgReadyMemoDir) + NewLine + Space + WizardDirValue + NewLine + NewLine
    + CustomMessage('DriverCaption') + ':' + NewLine
    + Space + DriverPage.CheckListBox.ItemCaption[DriverPage.SelectedValueIndex] + NewLine;
  if MemoTasksInfo <> '' then
    Result := Result + NewLine + MemoTasksInfo;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  StopPrograms('{#AppExe}', ExpandConstant('{app}'));
  // The service runs vdd.exe from the folder. Removing it unplugs Parsec
  // VDD's displays; installing it again brings them back.
  if ServiceBefore then begin
    Code := Vdd(SetupVdd, 'service remove');
    if Code = 0 then
      ServiceRemoved := True
    else
      Result := FmtMessage(CustomMessage('ServiceNotRemoved'), [Failure(Code)]);
  end;
end;

// Program Files' own permissions on the folder and all in it: a build of v1
// gave everyone full control there.
procedure ResetPermissions;
var
  Code: Integer;
begin
  if not DirExists(ExpandConstant('{app}')) then
    Exit;
  try
    ExecAndLogOutput(ExpandConstant('{sys}\icacls.exe'), AddQuotes(ExpandConstant('{app}')) + ' /reset /t /c /q',
      '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code, nil);
    Log(Format('icacls exited with %d', [Code]));
  except
    Log('icacls did not start: ' + GetExceptionMessage);
  end;
end;

function Worked(const Code: Integer): Boolean;
begin
  Result := (Code = 0) or (Code = RestartCode);
  if Code = RestartCode then
    RestartNeeded := True;
end;

procedure InstallDrivers;
var
  AppVdd: String;
  Code: Integer;
begin
  AppVdd := ExpandConstant('{app}\vdd.exe');
  // Ours as picked, and kept current wherever it's installed: its version
  // changes only with the driver, so an unchanged one stays.
  if (Choice = 'idd') or Installed(OursBefore) then begin
    Code := Vdd(AppVdd, 'driver install --if-newer');
    if not Worked(Code) then
      Warn(FmtMessage(CustomMessage('OursFailed'), [Failure(Code)]), CustomMessage('OursAdvice'));
  end;
  ParsecPresent := Installed(ParsecBefore);
  if (Choice = 'parsec') and ParsecDownloads then begin
    Code := Vdd(AppVdd, '--driver parsec driver install ' + AddQuotes(ExpandConstant('{tmp}\') + ParsecFile) + ' --if-newer');
    if Worked(Code) then begin
      ParsecPresent := True;
      if not Installed(ParsecBefore) and not ParsecOurs then begin
        ParsecOurs := True;
        // Where the uninstaller's GetPreviousData reads it: the entry is
        // written before this step.
        RegWriteStringValue(HKLM, '{#UninstallSubkey}', 'Inno Setup CodeFile: ParsecVdd', 'yes');
      end;
    end else
      Warn(FmtMessage(CustomMessage('ParsecFailed'), [Failure(Code)]), CustomMessage('ParsecAdvice'));
  end;
end;

// The service only with Parsec VDD, which it serves alone, and back wherever
// it was.
procedure InstallService;
var
  Code: Integer;
begin
  if not (ServiceBefore or ((Choice = 'parsec') and ParsecPresent)) then
    Exit;
  Code := Vdd(ExpandConstant('{app}\vdd.exe'), 'service install');
  ServiceUp := Code = 0;
  if not ServiceUp then
    Warn(FmtMessage(CustomMessage('ServiceFailed'), [Failure(Code)]), CustomMessage('ServiceAdvice'));
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then begin
    ResetPermissions;
    // Before Inno writes our entry, or it would name ours "(64-bit)" beside it.
    if RegKeyExists(HKLM32, '{#UninstallSubkey}') then
      RegDeleteKeyIncludingSubkeys(HKLM32, '{#UninstallSubkey}');
  end else if CurStep = ssPostInstall then begin
    InstallDrivers;
    InstallService;
    if OldDir <> '' then
      RemoveOldInstall;
    SetPath(ExpandConstant('{app}'), WizardIsTaskSelected('path'));
    Finished := True;
  end;
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'Driver', Choice);
  if ParsecOurs then
    SetPreviousData(PreviousDataKey, 'ParsecVdd', 'yes');
end;

function NeedRestart: Boolean;
begin
  Result := RestartNeeded;
end;

procedure DeinitializeSetup;
begin
  // Stopped midway after the service was removed for the new files: put it
  // back on whichever vdd.exe is there.
  if ServiceRemoved and not Finished and FileExists(ExpandConstant('{app}\vdd.exe')) then
    Vdd(ExpandConstant('{app}\vdd.exe'), 'service install');
end;

// ---- Uninstall ----

procedure RemovePart(const What, Params: String);
var
  Code: Integer;
  Words: String;
begin
  Code := Vdd(ExpandConstant('{app}\vdd.exe'), Params);
  if Code = RestartCode then
    RestartNeeded := True
  else if Code <> 0 then begin
    Words := FmtMessage(CustomMessage('RemoveFailed'), [What, Failure(Code)]);
    Log(Words);
    SuppressibleMsgBox(Words, mbError, MB_OK, IDOK);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    StopPrograms('{#AppExe}', ExpandConstant('{app}'));
    // The service first: ending its vdd.exe would only have Windows start it
    // again. Then any other vdd.exe from here, which would hold the files.
    RemovePart('The ParsecDisplay service', 'service remove');
    StopPrograms('vdd.exe', ExpandConstant('{app}'));
    RemovePart('The ' + CustomMessage('DriverOurs'), 'driver remove');
    if GetPreviousData('ParsecVdd', '') = 'yes' then
      RemovePart('Parsec VDD', '--driver parsec driver remove');
    SetPath(ExpandConstant('{app}'), False);
    RemoveStartup;
  end else if CurUninstallStep = usPostUninstall then
    // Shared settings, the service's log and record, our driver's displays
    // Each person's own settings stay.
    DelTree(ExpandConstant('{commonappdata}\{#AppName}'), True, True, True);
end;

function UninstallNeedRestart: Boolean;
begin
  Result := RestartNeeded;
end;
