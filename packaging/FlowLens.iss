#ifndef AppVersion
  #define AppVersion "0.1.0"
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
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
WizardStyle=modern
SetupIconFile=FlowLens.ico
UninstallDisplayIcon={app}\FlowLens.ico
UninstallDisplayName=FlowLens
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\target
OutputBaseFilename=FlowLens-Setup-{#AppVersion}-x64

[Languages]
Name: "zhcn"; MessagesFile: "compiler:Default.isl"

[Messages]
SetupAppTitle=FlowLens 安装程序
SetupWindowTitle=FlowLens {#AppVersion} 安装程序
UninstallAppTitle=卸载 FlowLens
UninstallAppFullTitle=卸载 FlowLens {#AppVersion}
ButtonNext=下一步(&N) >
ButtonBack=< 上一步(&B)
ButtonInstall=立即安装(&I)
ButtonFinish=完成(&F)
ButtonCancel=取消
ButtonYes=是(&Y)
ButtonNo=否(&N)
WelcomeLabel1=欢迎使用 FlowLens 安装向导
WelcomeLabel2=本程序将在您的计算机上安装 [name/ver]（包含后台流量采集服务与桌面界面）。%n%n安装目录固定为 Program Files\FlowLens 以保障系统服务权限隔离。升级安装会保留现有历史记录与设置。%n%n建议先关闭正在运行的 FlowLens 窗口后再继续。
ReadyLabel1=安装程序已准备好在您的计算机上安装 [name]。
ReadyLabel2a=点击“立即安装”开始安装，或点击“上一步”返回。
ReadyLabel2b=点击“立即安装”开始安装。
InstallingLabel=正在安装 FlowLens 并启动后台采集服务，请稍候...
FinishedHeadingLabel=FlowLens 安装完成
FinishedLabelNoIcons=FlowLens 已成功安装并启动后台采集服务。
FinishedLabel=FlowLens 已成功安装并启动后台采集服务。您可以通过桌面快捷方式或开始菜单打开界面。
ClickFinish=点击“完成”退出安装向导。
ConfirmUninstall=确定要卸载 %1 吗？%n%n卸载将移除后台采集服务与程序文件，但会保留 ProgramData\FlowLens 中的历史记录、备份以及现有的 Windows 防火墙规则。
UninstalledAll=%1 已成功从您的计算机卸载。

[Files]
; 仅解压到临时目录，由 PrepareToInstall 中的 Install.ps1 统一建立受保护 ACL 与服务
Source: "..\target\release\flowlens.exe"; Flags: dontcopy
Source: "Common.ps1"; Flags: dontcopy
Source: "Install.ps1"; Flags: dontcopy
; 以下文件在受保护目录创建后写入 {app}，供控制面板卸载与查阅使用
Source: "Common.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "Uninstall.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "Usage.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "FlowLens.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FlowLens"; Filename: "{app}\FlowLens.exe"; IconFilename: "{app}\FlowLens.ico"; Comment: "FlowLens 本地网络流量监控"
Name: "{autoprograms}\卸载 FlowLens"; Filename: "{uninstallexe}"

[Run]
; postinstall 在管理员安装完成后会自动以原始普通用户身份启动桌面界面
Filename: "{app}\FlowLens.exe"; Description: "立即启动 FlowLens"; Flags: nowait postinstall skipifsilent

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
    Result := '无法创建临时安装脚本，请检查临时目录权限。';
    Exit;
  end;

  PsExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Params := '-NoProfile -ExecutionPolicy Bypass -File "' + WrapperPath + '"';
  if (not Exec(PsExe, Params, TmpDir, SW_HIDE, ewWaitUntilTerminated, ResultCode)) or (ResultCode <> 0) then
  begin
    if FileExists(ErrPath) and LoadStringsFromFile(ErrPath, ErrLines) and (GetArrayLength(ErrLines) > 0) and (Length(Trim(ErrLines[0])) > 0) then
      Result := 'FlowLens 安装失败：' + Trim(ErrLines[0])
    else
      Result := 'FlowLens 服务与核心程序安装失败（退出码 ' + IntToStr(ResultCode) + '）。请先关闭正在运行的 FlowLens 窗口后重试。';
  end;
end;
