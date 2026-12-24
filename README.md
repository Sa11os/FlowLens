# FlowLens

Windows 10 / 11 x64 本地流量监控工具。Rust 负责采集和入库，桌面界面使用 Tao、Wry 和 WebView2。程序内嵌 SQLite，安装时无需 Docker、外置数据库、Node.js 或本地 HTTP 服务。

## 启动和安装

| 需要 | 入口 | 运行方式 |
| --- | --- | --- |
| 从源码运行 | 双击 [start.bat](start.bat) | 优先连接已安装服务。服务缺席时，自动启动当前用户的独立开发后台。关窗后继续统计，注销或重启后需手动打开。 |
| 制作发布包 | 在项目目录执行 `.\packaging\Build.ps1` | 生成 target\FlowLens-win-x64.zip 与同名展开目录，校验 ZIP 内所有文件。 |
| 安装、升级 | 在展开目录双击 Install.bat | 从日常账户发起并确认 UAC，注册自动启动的 Windows 服务，建立桌面快捷方式。 |
| 暂停采集 | 设置与诊断 → 停止服务 | 开发后台还可使用 start.bat --stop-background。安装版可在设置页恢复并启动。 |
| 卸载 | 在展开目录双击 Uninstall.bat | 卸载服务、程序和快捷方式，保留历史、配置、备份和现有防火墙规则。 |

从开发版切换到安装版时，先停止开发后台并关闭旧窗口。安装版采集登录前和各用户会话的整机用量，查看权限默认授予发起安装的账户和提升后的管理员。程序启动使用普通权限，涉及整机设置、服务管理和防火墙写入时才通过独立助手确认。详见[使用说明](packaging/Usage.md)及[设计与验收](docs/architecture.md)。

## 桌面启动选项

安装版设置支持当前 Windows 账户登录后自动打开界面，默认关闭。可同时选择静默启动，登录后主窗口以最小化方式显示在任务栏，不抢占焦点；手动启动不受影响。这两个选项不改变 Windows 采集服务的开机自启策略。卸载会清除发起卸载账户的自启项；其他账户可在 Windows 启动应用中关闭自己的选项。

应用图标由普通权限的桌面进程从当前可访问的本地程序读取并内存缓存，不保存路径或图像，不联网。无法读取、程序已退出或同名不同路径时，显示首字母替代图标。历史排行只有当前可识别的应用能显示真实图标。

## 读懂数据

- **流量总览**　每秒读取在线网卡计数，按 GUID 做差，再除以实际经过时间。自动汇总优先物理网卡，仅虚拟网卡在线时计入虚拟网卡。多层转发可能造成重复计量。总量含局域网和协议开销。
- **关窗期间**　服务保留最近 15 分钟的秒级曲线。重开时按上次窗口退出记录计算期间整机增量和应用排行。跨服务重启时只展示已提交的完整时间桶并标明部分记录。断网、休眠和异常时段显示缺口。图表可以冻结。
- **应用与连接**　ETW 会话 FlowLens.NetworkTraffic 统计 TCP / UDP 收发，过滤回环，按程序文件名合并。应用统计可能受缓冲、丢失事件和进程退出影响。权限受限时应用流量显示「—」，网卡总量继续更新。当前已建立的 TCP 连接按需在桌面端读取，瞬时短连接可能略过。
- **用量分析**　可查今天、近 7 天、30 天、近一年和自定义范围。选择时间段联动应用用量。单网卡只提供网卡数据。CSV 文件在 %LOCALAPPDATA%\FlowLens\Exports。
- **事件与防护**　可检索新应用联网、持续高上传、采集缺口和防火墙事件。默认上传连续 10 秒达到 5 MiB/s 时提醒，冷却 5 分钟，阈值 0 为关闭。阻止出站时核实指定应用及绝对路径，规则适用于所有网络配置，跨重启保留。解除操作只适用于经核验的自有规则。

## 存储和恢复

整机数据库在 %ProgramData%\FlowLens\usage-v2.sqlite3，开发数据库在 %LOCALAPPDATA%\FlowLens\portable\usage-v2.sqlite3。两套独立统计。旧版 %LOCALAPPDATA%\FlowLens\usage.sqlite3 作为只读来源保留，首次打开尝试生成 legacy-backup.sqlite3，按日核对行数及收发合计。

| 项目 | 默认策略 |
| --- | --- |
| 历史 | 分钟 30 天、小时 365 天、每日 1095 天，按当地自然日保留 |
| 事件 | 90 天，最多 10 万条，同一分钟内相同提醒合并 |
| 日志 | 5 份，每份最多 10 MiB，最长 14 天 |
| 写入 | WAL + FULL，通常约 5 秒提交一次，正常停机排空。异常退出可能丢失最近一次提交后的增量 |
| 存储故障 | 最多积压 600 个样本或 32 MiB，超限标记缺口。可查看最近落盘时间与积压量 |

历史只保存汇总、时间、覆盖指标、网卡内部标识、应用名和筛选过的事件。连接地址、PID 和程序路径限于实时处理，Windows 防火墙另存已确认的程序路径。设置页可备份、恢复和清除指定已结束自然日的记录。恢复前先停止服务，健康原库另存为 before-restore.sqlite3，损坏原库另存至 recovery-*。手工备份存放在同一数据目录。

## 开发与验证

开发环境使用 Rust stable MSVC、Visual Studio C++ 构建工具、Windows SDK 和 WebView2 Runtime。命名管道往返测试需要常规 Windows 用户令牌。自检用 target\smoke-* 隔离目录，采集真实网卡和本地 TCP 快照，跳过真实 ETW 注册、系统服务安装与防火墙写入。

~~~powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored
.\packaging\Test-Setup.ps1
.\start.bat --smoke
.\start.bat --probe
.\start.bat --cycle
.\start.bat --soak
~~~

- --include-ignored 会额外读取本机防火墙状态，在已安装服务时还会用正式客户端协议只读检查 8 秒断连期间的采集及落盘。请以有查看权限的普通用户运行。
- Test-Setup.ps1 检查启动脚本编码、权限条目及临时文件的权限回读。请在普通用户 PowerShell 下运行。
- --smoke 用隐藏 WebView2 检查五个页面，--probe 验证采集、断连、查询、CSV、备份和停止。
- --cycle 让两个独立桌面客户端先后启动、完全退出，验证关窗期间统计和曲线回填。--soak 断开所有客户端 600 秒后检查后台落盘及采样序号。
- 发布前另在可重启的 Windows 环境验证实际安装、登录前采集、ETW 归因、停复服务、注销、升级与卸载、真实出站规则和 72 小时资源趋势。

## 代码入口

服务生命周期在 [host.rs](src/host.rs)，命名管道和权限核验在 [pipe.rs](src/pipe.rs)。[monitor.rs](src/monitor.rs) 管理采样，[writer.rs](src/writer.rs) 负责写入和维护，[history](src/history/) 管理数据结构与查询。[client.rs](src/client.rs) 桥接界面与后台，[admin.rs](src/admin.rs) 处理管理操作，[reports.rs](src/reports.rs) 负责查询及导出。界面源文件在 [ui](ui/)。
