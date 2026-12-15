; The wizard people install KB.Setup with: KB.Setup-Setup.exe. tools\release.ps1 makes it with Inno Setup (jrsoftware.org).
; It asks its questions, then hands the files and the answers to setup.ps1, which does the installing, as it does for updates.
#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Stage
  #define Stage "..\release\KB.Setup\app"
#endif

[Setup]
AppName=KB.Setup
AppVersion={#Version}
AppPublisher=KB.Setup
AppVerName=KB.Setup {#Version}
VersionInfoVersion={#Version}
CreateAppDir=no
Uninstallable=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern dynamic
WizardSmallImageFile=wizard-small.png
DisableReadyPage=yes
SetupIconFile=..\logo\kblys.ico
OutputDir=..\release
OutputBaseFilename=KB.Setup-Setup
Compression=lzma2/max
SolidCompression=yes

[Messages]
WelcomeLabel2=This installs KB.Setup {#Version}: lights, sound, game modes, storage and the air in your room, in one small program.%n%nIt is installed for you only, and needs no administrator rights. Settings from an earlier version are kept.
SelectTasksDesc=What do you want to use?
SelectTasksLabel2=KB.Setup only shows what it finds, and every page can be turned on or off later, under Setup.
FinishedLabel=KB.Setup is installed. Remove it under Settings > Apps.

[Tasks]
Name: lights; Description: "Lights: keyboard, mouse, lamps and strips"; GroupDescription: "Pages"
Name: sound; Description: "Sound: the volume of each program"; GroupDescription: "Pages"
Name: games; Description: "Games: lights and volumes change when a game starts"; GroupDescription: "Pages"
Name: storage; Description: "Storage: find what takes space"; GroupDescription: "Pages"
Name: air; Description: "Air: air conditioners, fans and smart plugs"; GroupDescription: "Pages"
Name: mouse; Description: "Mouse: DPI"; GroupDescription: "Pages"
Name: openrgb; Description: "Get OpenRGB too, for the lights of Corsair, ASUS, MSI, SteelSeries and other brands (a 21 MB download from openrgb.org)"; GroupDescription: "More"; Flags: unchecked
Name: startup; Description: "Start with Windows"; GroupDescription: "More"
Name: desktop; Description: "Shortcut on the desktop"; GroupDescription: "More"; Flags: unchecked

[Files]
Source: "{#Stage}\*"; DestDir: "{tmp}\app"; Flags: recursesubdirs ignoreversion

[Run]
Filename: "{localappdata}\KB.Setup\KB.Setup.exe"; Description: "Open KB.Setup"; Flags: postinstall nowait skipifsilent; Check: Installed

[Code]
var Done: Boolean;

function Installed: Boolean; begin Result := Done; end;

function Away: String;
var Pages: array[0..5] of String; I: Integer;
begin
  Pages[0] := 'lights'; Pages[1] := 'sound'; Pages[2] := 'games'; Pages[3] := 'storage'; Pages[4] := 'air'; Pages[5] := 'mouse';
  Result := '';
  for I := 0 to 5 do
    if not WizardIsTaskSelected(Pages[I]) then begin
      if Result <> '' then Result := Result + ',';
      Result := Result + Pages[I];
    end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var Args, Error: String; Problem: AnsiString; Code: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  Error := ExpandConstant('{tmp}\error.txt');
  Args := '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + ExpandConstant('{tmp}\app\setup.ps1') + '" -Quiet -ErrorFile "' + Error + '"';
  if WizardIsTaskSelected('openrgb') then Args := Args + ' -OpenRgb yes' else Args := Args + ' -OpenRgb no';
  if not WizardIsTaskSelected('startup') then Args := Args + ' -NoStartup';
  if WizardIsTaskSelected('desktop') then Args := Args + ' -Desktop';
  if Away <> '' then Args := Args + ' -Away "' + Away + '"';
  WizardForm.StatusLabel.Caption := 'Installing KB.Setup...';
  if Exec(ExpandConstant('{sysnative}\WindowsPowerShell\v1.0\powershell.exe'), Args, ExpandConstant('{tmp}\app'), SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    Done := True
  else begin
    Problem := 'Something went wrong.';
    if FileExists(Error) then LoadStringFromFile(Error, Problem);
    SuppressibleMsgBox('KB.Setup was not installed: ' + Trim(String(Problem)), mbError, MB_OK, IDOK);
  end;
end;
