'use strict';
const I18N = {
  zh: {
    nav_live:'流量总览',nav_apps:'应用与连接',nav_usage:'用量分析',nav_guard:'事件与防护',nav_prefs:'设置与诊断',
    quick_search:'搜索应用、PID 或远端 IP',search_apps:'搜索应用、PID 或 IP 地址',
    win_pin:'窗口置顶',win_unpin:'取消置顶',win_min:'最小化',win_max:'最大化',win_restore:'还原',win_close:'关闭',
    theme_toggle:'切换浅色 / 深色主题',
    retry:'重新连接',service_diag:'服务诊断',
    nic_list:'网络接口',nic_count:'{0} 个',auto_sum:'自动汇总',phys_sum:'物理网卡汇总',virt_sum:'虚拟网卡汇总',
    unit_bytes:'字节 / 秒',unit_bits:'比特 / 秒',unit_bytes_full:'字节 / 秒（MiB/s）',unit_bits_full:'比特 / 秒（Mbps）',
    span_1m:'1 分钟',span_5m:'5 分钟',span_15m:'15 分钟',
    home_live:'实时',home_1h:'1 小时',home_24h:'24 小时',home_today:'今天',home_7d:'7 天',home_30d:'30 天',home_90d:'90 天',home_1y:'1 年',
    home_details:'查看详细用量',
    legend_rx:'下载',legend_tx:'上传',
    m_down:'下载速度',m_up:'上传速度',m_today:'今日累计 · 整机',m_since_start:'服务启动以来',m_away:'关窗期间 · 整机',
    m_p_rx:'期间下载',m_p_tx:'期间上传',m_p_total:'期间合计',m_p_cov:'采集时长',
    rank_title:'应用排行',rank_live:'实时速度',rank_chart:'近 {0} 分钟',rank_away:'关窗期间',all_apps:'全部应用',
    recent_events:'最近采集事件',all_events:'全部事件',
    v_rx:'实时下载',v_rx_sub:'整机下载速度',v_tx:'实时上传',v_tx_sub:'整机上传速度',
    v_apps:'活跃应用',v_apps_sub:'按程序名聚合',v_hosts:'远端 IP · 连接',v_tcp_sub:'TCP 已建立 {0} 条',
    tab_apps:'活跃应用',tab_hosts:'远端 IP',tab_sockets:'TCP 连接',
    sort_speed:'当前速度',sort_sum:'累计总量',sort_rx:'累计下载',sort_tx:'累计上传',sort_count:'连接数',sort_name:'名称 / IP',
    resmon:'资源监视器',prev:'上一页',next:'下一页',
    apps_info:'显示已建立的 IPv4 / IPv6 TCP 连接及按远端 IP 聚合的下载/上传流量，已过滤本机回环。应用与远端 IP 累计值均从服务启动时算起，含 TCP 与 UDP 收发量。',
    usage_title:'用量分析',src_current:'整机记录',src_legacy:'旧版记录',
    p_today:'今天',p_7d:'近 7 天',p_30d:'近 30 天',p_1y:'近一年',p_custom:'自定义',
    export_csv:'导出 CSV',to:'至',query:'查询',
    u_total:'总用量',u_rx:'下载',u_tx:'上传',u_cov:'采集时长',
    zoom_hint:'点击或拖选图表查看对应时段',reset_range:'返回原范围',
    kind_apps:'应用排行',kind_hosts:'远端 IP',filter_apps:'筛选应用',filter_hosts:'筛选远端 IP',
    sort_by_total:'按总用量排序',
    guard_title:'事件与防护',adv_fw:'高级防火墙',win_fw:'Windows 防火墙',refresh_fw:'刷新状态',
    fw_note:'本地配置每 30 秒刷新，实际防护受组策略影响。',
    blocked_apps:'已阻止的应用',pick_apps:'选择联网应用',
    mon_events:'监测事件',search_events:'搜索事件或应用',
    ev_1d:'今天',ev_7d:'近 7 天',ev_30d:'近 30 天',ev_90d:'近 90 天',ev_3y:'近三年',ev_custom:'自定义',
    ev_all:'全部事件',ev_warn:'仅提醒',ev_info:'仅信息',ev_hint:'选择事件查看相应时段的流量',
    pref_display:'外观与显示',pref_startup:'启动与后台',pref_data:'数据与历史',pref_service:'服务与诊断',pref_update:'软件更新',
    lbl_auto_update:'启动时自动检查更新',desc_auto_update:'仅在启用后查询 GitHub Releases 最新版本号，不会自动下载或安装',
    upd_title:'GitHub 版本检查与下载',upd_github:'GitHub 发布页',upd_check:'检查更新',upd_checking:'正在检查...',
    upd_download:'下载最新安装包',upd_redownload:'重新下载安装包',upd_cancel:'取消下载',upd_folder:'打开所在文件夹',upd_install:'立即运行安装程序',
    upd_sb_title:'查看版本与检查更新',upd_sb_new:'发现新版本 v{0}，点击前往更新',
    upd_idle:'点击「检查更新」获取 GitHub 最新正式版与 Windows x64 安装包。',
    upd_checking_msg:'正在从 GitHub 获取最新发布信息...',
    upd_latest_badge:'已是最新',upd_new_badge:'发现新版本 v{0}',upd_ready_badge:'已下载就绪',upd_verified:'SHA-256 已校验',
    upd_up_to_date:'当前 v{0} 已是 GitHub 最新版本。',
    upd_available_msg:'检测到新版本 v{0}，可直接下载官方安装包并自动覆盖升级（保留历史数据与设置）。',
    upd_no_asset:'检测到新版本 v{0}，但该版本尚未附带 EXE 安装包，请前往 GitHub 发布页查看。',
    upd_downloading_msg:'正在从 GitHub 下载安装包 {0}...',
    upd_downloaded_msg:'安装包已下载完成，点击「立即运行安装程序」将启动升级向导并自动替换旧版本。',
    upd_checked_at:'上次检查 {0}',upd_toast_new:'发现新版本 FlowLens v{0}',upd_toast_done:'安装包已下载完成，可随时运行安装',
    lbl_lang:'界面语言',desc_lang:'支持简体中文与 English，切换后立即生效并同步托盘菜单',
    lang_auto:'跟随系统',lang_zh:'简体中文',lang_en:'English',
    lbl_theme:'主题外观',desc_theme:'跟随 Windows 系统主题，或固定浅色 / 深色模式',
    theme_auto:'跟随系统',theme_light:'浅色',theme_dark:'深色',
    lbl_unit:'速率单位',desc_unit:'影响流量总览与应用列表中的实时速率显示',
    lbl_limit:'持续上传提醒',desc_limit:'整机上传连续 10 秒达到阈值时提醒，间隔 5 分钟再次提醒；设为 0 关闭',
    save_settings:'保存设置',
    lbl_autostart:'登录 Windows 时自动打开界面',desc_autostart:'仅影响当前 Windows 账户，独立后台采集服务不受此项影响',
    lbl_silent:'静默启动',desc_silent:'登录后最小化至任务栏或系统托盘，不抢占前台焦点；手动打开始终显示窗口',
    save_startup:'保存启动选项',
    lbl_close:'点击关闭按钮时',desc_close:'选择关闭主窗口时直接退出桌面端，或隐藏到右下角系统托盘后台运行',
    close_exit:'直接退出桌面程序',close_tray:'隐藏窗口并在系统托盘后台运行',
    ret_title:'历史保留期',ret_unit:'单位为天 · 缩短保留期将清理超期记录',save_ret:'保存保留期',
    storage_title:'本机存储与维护',storage_note:'整机记录只保存计数、应用名、远端 IP、网卡标识与事件。清理仅允许已结束的自然日。',
    btn_backup:'立即备份',btn_restore:'恢复备份',btn_purge:'清理记录',
    svc_title:'采集服务状态',btn_start_svc:'启动服务',btn_stop_svc:'停止服务',
    cancel:'取消',proceed:'继续',
    st_missing:'服务待安装',st_stopped:'服务已停止',st_starting:'正在启动',st_unknown:'服务状态未知',st_running:'正在连接',st_reconnecting:'正在重连',st_connected:'服务运行中',
    mode_service:'Windows 系统服务',mode_portable:'开发后台进程',mode_smoke:'隔离自检',mode_wait:'等待连接',
    sb_apps:'应用 {0}',sb_hosts:'远端 IP {0}',sb_conns:'TCP 连接 {0}',sb_saved:'已保存至 {0}',sb_wait_save:'等待保存',
    sb_live:'● 每 1 秒刷新',sb_frozen:'● 图表已冻结',sb_offline:'离线',
    col_app:'应用',col_host:'远端 IP',col_rx_rate:'下载速度',col_tx_rate:'上传速度',col_rx_sum:'累计下载',col_tx_sum:'累计上传',col_conns:'连接数',
    col_rx:'下载',col_tx:'上传',col_share:'用量占比',col_total:'合计',col_pid:'PID',col_local:'本地地址',col_remote:'远端地址',col_state:'状态',
    state_estab:'已连接',
    cnt_apps:'共 {0} 个应用',cnt_hosts:'共 {0} 个远端 IP',cnt_conns:'共 {0} 条连接',
    page_n:'第 {0} 页',
    d_ver:'软件版本',d_state:'运行状态',d_started:'采集启动',d_last:'最后采样',d_etw:'应用采集',d_etw_ok:'ETW 正常',d_lost:'丢失事件',
    d_db:'数据库占用',d_log:'诊断日志',d_saved:'最后保存',d_backlog:'待写入样本',d_maint:'上次维护',d_no_maint:'暂无维护记录',d_dir:'数据目录',d_export:'CSV 导出',d_wait_conn:'连接后显示',
    keep_minutes:'分钟汇总',keep_hours:'小时汇总',keep_days:'每日汇总',keep_events:'监测事件',
    fw_on:'已开启',fw_off:'已关闭',fw_domain:'域网络',fw_private:'专用网络',fw_public:'公用网络',
    toast_close_tray:'关闭窗口时将隐藏到右下角系统托盘后台运行',toast_close_exit:'关闭窗口时将直接退出桌面程序',
    toast_connect_first:'请先连接采集服务',toast_refresh_fw:'正在刷新防火墙状态',
    startup_default:'仅当前 Windows 账户；系统启动应用设置可覆盖此注册项。后台采集服务独立运行，手动打开始终显示主窗口。',
    all_nics:'整机自动汇总',gap_hint:'采集缺口',no_record:'暂无记录',
    chart_wait:'等待有效样本',chart_samples:'已采集 {0} 个样本',chart_empty:'该时段暂无采样记录',chart_loading:'正在读取用量',
    unit_minute:'分钟',unit_hour:'小时',unit_day:'日'
  },
  en: {
    nav_live:'Overview',nav_apps:'Apps & IPs',nav_usage:'Usage',nav_guard:'Events & Firewall',nav_prefs:'Settings',
    quick_search:'Search app, PID, or remote IP',search_apps:'Search app, PID, or IP address',
    win_pin:'Always on top',win_unpin:'Unpin window',win_min:'Minimize',win_max:'Maximize',win_restore:'Restore',win_close:'Close',
    theme_toggle:'Toggle Light / Dark theme',
    retry:'Reconnect',service_diag:'Diagnostics',
    nic_list:'Interfaces',nic_count:'{0}',auto_sum:'Auto Total',phys_sum:'Physical NICs',virt_sum:'Virtual NICs',
    unit_bytes:'Bytes / s',unit_bits:'Bits / s',unit_bytes_full:'Bytes / s (MiB/s)',unit_bits_full:'Bits / s (Mbps)',
    span_1m:'1m',span_5m:'5m',span_15m:'15m',
    home_live:'Live',home_1h:'1h',home_24h:'24h',home_today:'Today',home_7d:'7d',home_30d:'30d',home_90d:'90d',home_1y:'1y',
    home_details:'Detailed Usage',
    legend_rx:'Download',legend_tx:'Upload',
    m_down:'Download',m_up:'Upload',m_today:'Today · Machine',m_since_start:'Since Start',m_away:'While Closed',
    m_p_rx:'Period Download',m_p_tx:'Period Upload',m_p_total:'Period Total',m_p_cov:'Captured',
    rank_title:'Top Apps',rank_live:'Live Rate',rank_chart:'Last {0}m',rank_away:'While Closed',all_apps:'All Apps',
    recent_events:'Recent Events',all_events:'All Events',
    v_rx:'Download',v_rx_sub:'Machine download rate',v_tx:'Upload',v_tx_sub:'Machine upload rate',
    v_apps:'Active Apps',v_apps_sub:'Grouped by executable',v_hosts:'Remote IPs',v_tcp_sub:'{0} established TCP',
    tab_apps:'Apps',tab_hosts:'Remote IPs',tab_sockets:'TCP Connections',
    sort_speed:'Live Speed',sort_sum:'Total Traffic',sort_rx:'Downloaded',sort_tx:'Uploaded',sort_count:'Connections',sort_name:'Name / IP',
    resmon:'Resource Monitor',prev:'Prev',next:'Next',
    apps_info:'Shows established IPv4/IPv6 TCP connections and per-remote-IP download/upload traffic (loopback excluded). Session totals include TCP and UDP since collector startup.',
    usage_title:'Usage Analysis',src_current:'Machine DB',src_legacy:'Legacy DB',
    p_today:'Today',p_7d:'7 Days',p_30d:'30 Days',p_1y:'1 Year',p_custom:'Custom',
    export_csv:'Export CSV',to:'to',query:'Query',
    u_total:'Total',u_rx:'Download',u_tx:'Upload',u_cov:'Captured',
    zoom_hint:'Click or drag chart to zoom into an interval',reset_range:'Reset Zoom',
    kind_apps:'Apps',kind_hosts:'Remote IPs',filter_apps:'Filter apps',filter_hosts:'Filter remote IP',
    sort_by_total:'Sorted by total bytes',
    guard_title:'Events & Firewall',adv_fw:'Windows Firewall',win_fw:'Firewall Profiles',refresh_fw:'Refresh',
    fw_note:'Local profiles refresh every 30s; Group Policy may override.',
    blocked_apps:'Blocked Apps',pick_apps:'Browse Apps',
    mon_events:'Monitor Events',search_events:'Search events or apps',
    ev_1d:'Today',ev_7d:'7 Days',ev_30d:'30 Days',ev_90d:'90 Days',ev_3y:'3 Years',ev_custom:'Custom',
    ev_all:'All Events',ev_warn:'Warnings',ev_info:'Info',ev_hint:'Click an event to inspect traffic around that time',
    pref_display:'Appearance',pref_startup:'Startup & Tray',pref_data:'Data & Retention',pref_service:'Service & Diagnostics',pref_update:'Updates',
    lbl_auto_update:'Check for updates on startup',desc_auto_update:'Queries GitHub Releases for the latest version on launch; never downloads or installs automatically',
    upd_title:'GitHub Releases Update',upd_github:'GitHub Releases',upd_check:'Check for Updates',upd_checking:'Checking...',
    upd_download:'Download Installer',upd_redownload:'Re-download Installer',upd_cancel:'Cancel Download',upd_folder:'Show in Folder',upd_install:'Run Installer Now',
    upd_sb_title:'View version & check for updates',upd_sb_new:'New version v{0} available — click to update',
    upd_idle:'Click "Check for Updates" to query the latest GitHub Release and Windows x64 installer.',
    upd_checking_msg:'Checking GitHub Releases for updates...',
    upd_latest_badge:'Up to date',upd_new_badge:'v{0} available',upd_ready_badge:'Ready to install',upd_verified:'SHA-256 verified',
    upd_up_to_date:'FlowLens v{0} is already the latest version on GitHub.',
    upd_available_msg:'New version v{0} is available. Download the official installer to upgrade in place while keeping your history and settings.',
    upd_no_asset:'Version v{0} is available, but no Windows EXE installer asset was found. Open the GitHub Release page to inspect.',
    upd_downloading_msg:'Downloading {0} from GitHub...',
    upd_downloaded_msg:'Installer downloaded. Click "Run Installer Now" to launch the upgrade wizard.',
    upd_checked_at:'Last checked {0}',upd_toast_new:'FlowLens v{0} is available',upd_toast_done:'Installer downloaded and ready to run',
    lbl_lang:'Language',desc_lang:'Switch between Simplified Chinese and English (syncs tray menu immediately)',
    lang_auto:'System Default',lang_zh:'简体中文',lang_en:'English',
    lbl_theme:'Theme',desc_theme:'Follow Windows theme or force Light / Dark mode',
    theme_auto:'System',theme_light:'Light',theme_dark:'Dark',
    lbl_unit:'Rate Unit',desc_unit:'Applies to live speed readings in Overview and Apps',
    lbl_limit:'High Upload Alert',desc_limit:'Alert after 10s sustained upload above threshold (5m cooldown; 0 disables)',
    save_settings:'Save',
    lbl_autostart:'Launch UI at Windows sign-in',desc_autostart:'Current Windows user only; background collector service runs independently',
    lbl_silent:'Silent startup',desc_silent:'Start minimized to taskbar or tray without stealing focus; manual launch always shows window',
    save_startup:'Save Startup',
    lbl_close:'When clicking Close',desc_close:'Exit desktop app immediately, or hide window and keep running in the system tray',
    close_exit:'Exit desktop app',close_tray:'Minimize to system tray (background)',
    ret_title:'History Retention',ret_unit:'Days · shortening retention prunes older records',save_ret:'Save Retention',
    storage_title:'Local Storage & Maintenance',storage_note:'Stores counters, app names, remote IPs, adapter IDs, and events. Purging only applies to completed local days.',
    btn_backup:'Backup Now',btn_restore:'Restore Backup',btn_purge:'Purge History',
    svc_title:'Collector Service',btn_start_svc:'Start Service',btn_stop_svc:'Stop Service',
    cancel:'Cancel',proceed:'Continue',
    st_missing:'Not Installed',st_stopped:'Stopped',st_starting:'Starting',st_unknown:'Unknown',st_running:'Connecting',st_reconnecting:'Reconnecting',st_connected:'Running',
    mode_service:'Windows Service',mode_portable:'Portable Worker',mode_smoke:'Smoke Test',mode_wait:'Connecting',
    sb_apps:'Apps {0}',sb_hosts:'IPs {0}',sb_conns:'TCP {0}',sb_saved:'Saved {0}',sb_wait_save:'Unsaved',
    sb_live:'● 1s refresh',sb_frozen:'● Paused',sb_offline:'Offline',
    col_app:'App',col_host:'Remote IP',col_rx_rate:'Down Speed',col_tx_rate:'Up Speed',col_rx_sum:'Downloaded',col_tx_sum:'Uploaded',col_conns:'Conns',
    col_rx:'Download',col_tx:'Upload',col_share:'Share',col_total:'Total',col_pid:'PID',col_local:'Local',col_remote:'Remote',col_state:'State',
    state_estab:'Connected',
    cnt_apps:'{0} apps',cnt_hosts:'{0} remote IPs',cnt_conns:'{0} connections',
    page_n:'Page {0}',
    d_ver:'Version',d_state:'Status',d_started:'Started',d_last:'Last Sample',d_etw:'App Capture',d_etw_ok:'ETW Active',d_lost:'Lost Events',
    d_db:'Database Size',d_log:'Log Size',d_saved:'Last Saved',d_backlog:'Pending Samples',d_maint:'Last Maintenance',d_no_maint:'None',d_dir:'Data Directory',d_export:'CSV Exports',d_wait_conn:'Available when connected',
    keep_minutes:'Minute Rollups',keep_hours:'Hour Rollups',keep_days:'Daily Rollups',keep_events:'Events',
    fw_on:'Enabled',fw_off:'Disabled',fw_domain:'Domain',fw_private:'Private',fw_public:'Public',
    toast_close_tray:'Closing window will hide FlowLens to the system tray',toast_close_exit:'Closing window will exit the desktop app',
    toast_connect_first:'Connect to collector service first',toast_refresh_fw:'Refreshing firewall profiles',
    startup_default:'Current Windows account only; Windows Startup Apps may override. Background collector service runs independently.',
    all_nics:'All Interfaces (Auto)',gap_hint:'Gap',no_record:'No data',
    chart_wait:'Waiting for samples',chart_samples:'{0} samples collected',chart_empty:'No data in this range',chart_loading:'Loading usage',
    unit_minute:'minute',unit_hour:'hour',unit_day:'day'
  }
};
let activeLang = 'zh';
function resolveLang(pref){
  if(pref==='zh'||pref==='en')return pref;
  const nav=String(navigator.language||'zh-CN').toLowerCase();
  return nav.startsWith('zh')?'zh':'en';
}
function t(key,...args){
  let s=(I18N[activeLang]&&I18N[activeLang][key])||I18N.zh[key]||key;
  args.forEach((v,i)=>{s=s.replace('{'+i+'}',String(v));});
  return s;
}
function applyLang(){
  const sel=document.getElementById('lang');
  activeLang=resolveLang(sel?sel.value:'auto');
  document.documentElement.lang=activeLang==='en'?'en':'zh-CN';
  document.querySelectorAll('[data-i18n]').forEach(el=>{
    const key=el.dataset.i18n;
    const badge=el.querySelector('#badge,.nav-dot');
    const iconEl=el.querySelector('i[data-i]');
    if(badge){
      el.childNodes[0].nodeValue=t(key);
    }else if(iconEl){
      const after=el.dataset.i18nAfter==='1';
      el.textContent='';
      if(after){el.append(t(key),iconEl);}
      else{el.append(iconEl,t(key));}
    }else{
      el.textContent=t(key);
    }
  });
  document.querySelectorAll('[data-i18n-ph]').forEach(el=>{el.placeholder=t(el.dataset.i18nPh);});
  document.querySelectorAll('[data-i18n-title]').forEach(el=>{el.title=t(el.dataset.i18nTitle);});
  if(typeof post==='function'&&window.ipc)post('lang:'+activeLang);
  if(typeof buildRetentionInputs==='function')buildRetentionInputs();
  if(typeof diagnostics==='function')diagnostics();
  if(typeof renderUpdate==='function')renderUpdate();
  if(typeof renderStatusBar==='function')renderStatusBar();
  if(typeof render==='function'&&typeof data!=='undefined'&&data)render();
}
