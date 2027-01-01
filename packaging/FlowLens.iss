#ifndef AppVersion
  #define AppVersion "0.10.3"
#endif

[Setup]
AppId={{9F5D8C12-4A7B-4E91-B32E-7C6F1A4B8D21}
AppName=FlowLens
AppVersion={#AppVersion}
AppVerName=FlowLens {#AppVersion}
AppPublisher=FlowLens
DefaultDirName={autopf64}\FlowLens
DefaultGroupName=FlowLens
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=no
#if VER >= 0x06030000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
#endif
PrivilegesRequired=admin
; Old FlowLens desktop instances (including tray-minimized ones) are closed
; cleanly by Stop-FlowLensDesktop inside Install.ps1 during PrepareToInstall.
CloseApplications=no
RestartApplications=no
ShowLanguageDialog=auto
LanguageDetectionMethod=uilanguage
WizardStyle=modern
SetupIconFile=FlowLens.ico
UninstallDisplayIcon={app}\FlowLens.ico
UninstallDisplayName=FlowLens
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\dist\releases\v{#AppVersion}
OutputBaseFilename=FlowLens-Setup-{#AppVersion}-x64

[Languages]
Name: "zhcn"; MessagesFile: "ChineseSimplified.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Messages]
en.WelcomeLabel2=This will install [name/ver] on your computer (including the background traffic collector service and desktop interface).%n%nThe install location is fixed to Program Files\FlowLens to preserve service ACL isolation. Upgrades automatically close running FlowLens windows and keep existing history and settings.
en.InstallingLabel=Installing [name] and starting the background collector service, please wait...
en.FinishedLabel=[name] has been installed and the background collector service is running. Open FlowLens from the desktop shortcut or Start Menu.
en.ConfirmUninstall=Uninstall %1 and its background collector service?%n%nRunning FlowLens windows will be closed automatically. Local history, backups in ProgramData\FlowLens, and existing Windows firewall rules are retained.

[CustomMessages]
zhcn.LaunchApp=立即启动 FlowLens
en.LaunchApp=Launch FlowLens now
zhcn.UninstallLink=卸载 FlowLens
en.UninstallLink=Uninstall FlowLens
zhcn.AppComment=FlowLens 本地网络流量监控
en.AppComment=FlowLens Local Network Traffic Monitor
zhcn.ErrTempScript=无法创建临时安装脚本，请检查临时目录权限。
en.ErrTempScript=Could not create temporary setup script. Check permissions on your Temp folder.
zhcn.ErrInstallDetail=FlowLens 安装失败：
en.ErrInstallDetail=FlowLens installation failed:
zhcn.ErrInstallCode=FlowLens 服务与核心程序安装失败（退出码 %1）。请重试或检查权限设置。
en.ErrInstallCode=FlowLens service installation failed (exit code %1). Please try again.

[Files]
; Staged into {tmp} and installed by Install.ps1 with protected ACLs & service setup
Source: "..\target\release\flowlens.exe"; Flags: dontcopy
Source: "Common.ps1"; Flags: dontcopy
Source: "Install.ps1"; Flags: dontcopy
; Copied into {app} after protected directory creation
Source: "Common.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "Uninstall.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "Usage.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "FlowLens.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FlowLens"; Filename: "{app}\FlowLens.exe"; IconFilename: "{app}\FlowLens.ico"; Comment: "{cm:AppComment}"
Name: "{autoprograms}\{cm:UninstallLink}"; Filename: "{uninstallexe}"

[Run]
; postinstall automatically launches FlowLens as the original non-elevated user
Filename: "{app}\FlowLens.exe"; Description: "{cm:LaunchApp}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\Uninstall.ps1"""; Flags: runhidden waituntilterminated; RunOnceId: "FlowLensServiceUninstall"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  TmpDir, PsExe, WrapperPath, ErrPath, Params: String;
  WrapperLines, ErrLines: TArrayOfString;
  ResultCode: Integer;
begin
  Result := '';
  ExtractTemporaryFile('flowlens.exe');
  ExtractTemporaryFile('Common.ps1');
  ExtractTemporaryFile('Install.ps1');

  TmpDir := ExpandConstant('{tmp}');
  WrapperPath := TmpDir + '\run-install.ps1';
  ErrPath := TmpDir + '\install-error.txt';

  SetArrayLength(WrapperLines, 8);
  WrapperLines[0] := '$ErrorActionPreference = ''Stop''';
  WrapperLines[1] := 'try {';
  WrapperLines[2] := '  & ''' + TmpDir + '\Install.ps1''';
  WrapperLines[3] := '} catch {';
  WrapperLines[4] := '  $msg = $_.Exception.Message';
  WrapperLines[5] := '  [IO.File]::WriteAllText(''' + ErrPath + ''', $msg, [Text.Encoding]::UTF8)';
  WrapperLines[6] := '  exit 1';
  WrapperLines[7] := '}';

  if not SaveStringsToUTF8File(WrapperPath, WrapperLines, False) then
  begin
    Result := CustomMessage('ErrTempScript');
    Exit;
  end;

  PsExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Params := '-NoProfile -ExecutionPolicy Bypass -File "' + WrapperPath + '"';
  if (not Exec(PsExe, Params, TmpDir, SW_HIDE, ewWaitUntilTerminated, ResultCode)) or (ResultCode <> 0) then
  begin
    if FileExists(ErrPath) and LoadStringsFromFile(ErrPath, ErrLines) and (GetArrayLength(ErrLines) > 0) and (Length(Trim(ErrLines[0])) > 0) then
      Result := CustomMessage('ErrInstallDetail') + ' ' + Trim(ErrLines[0])
    else
      Result := FmtMessage(CustomMessage('ErrInstallCode'), [IntToStr(ResultCode)]);
  end;
end;
