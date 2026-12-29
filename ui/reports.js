// Only the latest response for each page may change its visible query.
let report=null,displayedQuery=null,eventQuery=null,querySerial=0;
let days=1,usagePage=0,eventPage=0,custom=null,zoom=null,eventCustom=null,usageKind='usage';
let rank=null,homeDays=0,home=null;
const pending=new Map();
window.resetHistory=()=>{
  pending.clear();
  samples=[];
  rank=eventQuery=report=displayedQuery=home=null;
  zoom=null;
  usagePage=eventPage=0;
  $('eventExport').disabled=$('export').disabled=true;
  for(const id of ['total','received','sent','covered','reportDates','histRange'])$(id).textContent='—';
  for(const id of ['timeline','events','historyApps','leaders'])ink($(id),'');
  if(data){
    data.away=null;
    data.alerts=[];
    data.samples=[];
  }
  setFrozen(false);
  if(view==='usage')loadUsage();
  if(view==='live')loadHome();
  if(view==='guard')loadEvents();
};
function sendQuery(q,quiet,channel=q.kind){
  if(!connected||!data)return;
  const prior=pending.get(channel);
  if(prior&&quiet&&Date.now()-prior.at<6000)return;
  const id='q'+(++querySerial);
  const entry={q,id,at:Date.now()};
  pending.set(channel,entry);
  request('query',{...q,id});
  return entry;
}
window.queryResult=(id,result,error)=>{
  for(const [kind,entry] of pending){
    if(entry.id!==id)continue;
    pending.delete(kind);
    if(kind==='home'){
      home={query:entry.q,result,error,key:entry.key,minute:entry.minute};
      if(view==='live'&&homeDays){renderHome();draw();}
    }else if(kind==='rank'){
      rank={query:entry.q,result,error};
      if(view==='live'&&!homeDays&&$('rankBy').value==='chart')displayRank();
    }else if(kind==='map'){
      if(result?.geo&&typeof mergeGeo==='function')mergeGeo(result.geo);
      if(typeof mapHistory!=='undefined')mapHistory={period:mapPeriod,result,error};
      if(result?.hosts?.length&&typeof requestMissingGeo==='function'){
        requestMissingGeo(result.hosts.map(r=>r.name));
      }
      if(view==='map'&&typeof renderMap==='function')renderMap();
    }else if(kind==='events'){
      if(error||!result)ink($('events'),empty(error||'读取事件失败'));
      else renderEvents(result,entry.q);
    }else{
      if(error||!result){
        warning($('reportWarning'),error||'读取历史失败');
        $('export').disabled=true;
        $('historyScope').textContent='历史查询失败';
      }else renderUsage(result,entry.q);
    }
    return;
  }
};

function homeRange(){
  if(homeDays>0)return calendar(homeDays);
  const end=Math.floor((data?.saved||data?.at||Date.now())/60000)*60000;
  return timed(end+homeDays*60000,end);
}
function loadHome(quiet=false){
  if(!homeDays||!connected||view!=='live'||!data)return;
  const q={...homeRange(),kind:'usage',adapter:$('adapter').value};
  const prior=pending.get('home');
  // One request per saved minute, not per real-time frame. Ignore stale replies.
  const key=JSON.stringify(q), minute=Math.floor((data.saved||0)/60000);
  if(quiet&&home?.key===key&&home?.minute===minute&&!home.error)return;
  if(quiet&&prior&&JSON.stringify(prior.q)===key&&Date.now()-prior.at<6000)return;
  const entry=sendQuery(q,quiet&&(!prior||JSON.stringify(prior.q)===key),'home');
  if(entry){entry.key=key;entry.minute=minute;}
}
function renderHome(){
  const q=home?.query,result=home?.result;
  const menu=$('adapter'),old=menu.value;
  const names=new Map(data.links.map(l=>[l.id,l.name]));
  const ids=new Set([...names.keys(),...(result?.adapters||[])]);
  if(old)ids.add(old);
  ink(menu,'<option value="">整机自动汇总</option>'+[...ids].map(id=>
    `<option value="${esc(id)}">${esc(names.get(id)||id)}</option>`).join(''));
  menu.value=old;
  $('updated').textContent=data.saved?'已保存至 '+clock(data.saved):'等待首次保存';
  $('gapHint').hidden=true;
  $('homeInfo').textContent=home?.error||(!result?'正在读取历史':dates(q)+' · '+({minute:t('unit_minute'),hour:t('unit_hour'),day:t('unit_day'),month:t('unit_month')}[result.granularity]||t('unit_day'))+'汇总'+(result.cold?' · '+t('arc_cold_tag',result.cold_shards):''));
  for(const [id,value] of [['homeRx',result?.total.rx],['homeTx',result?.total.tx],['homeTotal',result?total(result.total):null]])
    $(id).innerHTML=format(value,false,true);
  $('homeCovered').innerHTML=result?duration(result.covered_ms,true):'—';
  $('scope').title='已保存历史，未采集时段不会估算';
  $('scope').textContent=result?'已保存的流量用量（字节，非实时速率）':'等待历史结果';
  $('session').textContent=result?'空白区间表示无记录；完整覆盖时长见上方':'';
  ink($('leaders'),!result?empty(home?.error||'正在读取历史'):q.adapter?empty('单网卡不提供应用归因，请切回整机汇总'):totalsTable(result.apps,true));
  $('appNote').textContent=result?.more?'应用占比以排名前 100 项计算':'按所选时段的已保存用量排序';
}
function setHome(button){
  homeDays=Number(button.dataset.home);
  pick('homePeriod',button);
  home=null;pending.delete('home');clearCursor();
  $('liveMetrics').hidden=Boolean(homeDays);
  $('homeMetrics').hidden=!homeDays;
  $('span').hidden=$('liveUnit').hidden=$('pause').hidden=$('rankBy').hidden=Boolean(homeDays);
  $('homeDetails').hidden=!homeDays;
  $('homeInfo').textContent='';
  $('livePlot').setAttribute('aria-label',homeDays?'历史流量趋势，使用左右方向键查看，按回车查看对应时段':'实时速率图，使用左右方向键逐点查看');
  $('livePlot').querySelector('canvas').setAttribute('aria-label',homeDays?'历史上下行用量堆叠图':'实时上下行速度趋势');
  if(homeDays){if(frozen)setFrozen(false);loadHome();}
  else loadRank();
  if(data)live();
}
all('[data-home]').forEach(b=>b.onclick=()=>setHome(b));
function openHomeDetails(selection=null){
  if(!homeDays)return;
  const q=selection||home?.query||homeRange();
  setUsageKind('usage',false);
  $('source').value='current';$('appSearch').value='';
  // Transfer historical scope even when the dedicated report has never loaded.
  const menu=$('histAdapter'),id=$('adapter').value;
  if(id&&![...menu.options].some(o=>o.value===id)){const option=document.createElement('option');option.value=id;option.textContent=$('adapter').selectedOptions[0]?.textContent||id;menu.append(option);}
  menu.value=id;
  days=selection||homeDays<0?0:homeDays;custom=null;zoom=null;usagePage=0;
  const b=days?document.querySelector('[data-days="'+days+'"]'):null;
  if(b)pick('period',b);
  else {days=0;custom=q;pick('period',document.querySelector('[data-days="0"]'));}
  $('dateRange').hidden=Boolean(days);
  if(!days){const dt=at=>dayAt(at)+'T'+clock(at,false);$('from').value=dt(q.start_ms||localDay(q.from));$('to').value=dt(q.end_ms||localDay(q.to,1));}
  go('usage');
}
$('homeDetails').onclick=()=>openHomeDetails();
function selectHomeInterval(a,b){
  if(!home?.result||pending.has('home'))return;
  openHomeDetails(home.result.granularity==='day'?{from:a.label,to:b.label}:timed(a.at,b.end));
}

function loadRank(){
  if(homeDays||!connected||view!=='live'||$('rankBy').value!=='chart'||!data.saved)return;
  const end=Math.floor(data.saved/60000)*60000;
  const q={...timed(end-range*1000,end),kind:'usage'};
  if(!rank?.error&&rank?.query.start_ms===q.start_ms&&rank.query.end_ms===q.end_ms)return;
  rank=null;
  sendQuery(q,false,'rank');
}
function displayRank(){
  if(!rank?.result){
    ink($('leaders'),empty(rank?.error||'正在读取完整分钟的应用用量'));
    $('appNote').textContent='应用排名按已保存的整机流量计算';
    return;
  }
  ink($('leaders'),totalsTable(rank.result.apps,true));
  const q=rank.query;
  $('appNote').textContent=clock(q.start_ms,false)+' 至 '+clock(q.end_ms,false)+' · 按已保存的完整分钟汇总'+(rank.result.more?' · 占比以排名前 100 项计算':'');
}
function calendar(span){
  const end=new Date(data?.at||Date.now());
  const start=new Date(end);
  start.setDate(start.getDate()-span+1);
  return {from:ymd(start),to:ymd(end)};
}
function timed(start,end){
  return {from:dayAt(start),to:dayAt(end-1),start_ms:start,end_ms:end};
}
function dates(q){
  if(q.start_ms)return stamp(q.start_ms).slice(0,16)+' 至 '+stamp(q.end_ms).slice(0,16);
  return q.from===q.to?q.from:q.from+' 至 '+q.to;
}
function setUsageKind(next,reload=true){
  usageKind=next==='hosts'?'hosts':'usage';
  const btn=document.querySelector(`[data-kind="${usageKind}"]`);
  if(btn)pick('usageKind',btn);
  $('appSearch').placeholder=usageKind==='hosts'?t('filter_hosts'):t('filter_apps');
  usagePage=0;
  if(reload&&view==='usage')loadUsage();
}
all('[data-kind]').forEach(b=>b.onclick=()=>{
  if(b.dataset.kind===usageKind)return;
  $('appSearch').value='';
  setUsageKind(b.dataset.kind,true);
});
function loadUsage(quiet=false){
  if(!connected)return;
  const when=zoom||custom||calendar(days||1);
  const legacy=$('source').value==='legacy';
  const adapter=legacy?'':$('histAdapter').value;
  const q={...when,legacy,adapter,kind:legacy?'usage':usageKind,offset:usagePage*100,filter:adapter?'':$('appSearch').value.trim()};
  if(!quiet){
    clearCursor();
    $('historyScope').textContent=data?.archive?.enabled?t('arc_loading_cold'):'正在读取用量';
    $('export').disabled=true;
    warning($('reportWarning'),'');
  }
  sendQuery(q,quiet,'usage');
}
function renderUsageTable(){
  if(!report||!displayedQuery)return;
  const q=displayedQuery,result=report,adapter=q.adapter,old=q.legacy;
  const isHost=q.kind==='hosts';
  const rows=isHost?(result.hosts||[]):result.apps;
  const note=adapter?(isHost?'远端 IP 归因基于整机事件，请切回整机自动汇总。':'应用归因基于整机事件，请切回整机自动汇总。'):
    old&&isHost?'旧版独立记录不包含远端 IP 统计。':
    old&&q.start_ms?'旧版应用用量按日保存，请选择完整自然日。':
    q.filter&&!rows.length?(isHost?'该时段暂无匹配远端 IP':'该时段暂无匹配应用'):'';
  ink($('historyApps'),note?empty(note):totalsTable(rows,false,isHost));
}
function renderUsage(result,q){
  if(displayedQuery&&dates(displayedQuery)!==dates(q))clearCursor();
  report=result;displayedQuery=q;
  warning($('reportWarning'),'');
  const adapter=q.adapter,old=q.legacy;
  const menu=$('histAdapter');
  const names=new Map(data.links.map(l=>[l.id,l.name]));
  const ids=new Set(result.adapters);
  if(adapter)ids.add(adapter);
  ink(menu,'<option value="">整机自动汇总</option>'+[...ids].map(id=>
    `<option value="${esc(id)}">${esc(names.get(id)||id)}</option>`).join(''));
  menu.value=adapter;
  menu.disabled=old;
  $('reportDates').textContent=dates(q);
  $('total').innerHTML=format(total(result.total),false,true);
  $('received').innerHTML=format(result.total.rx,false,true);
  $('sent').innerHTML=format(result.total.tx,false,true);
  $('covered').innerHTML=old?'—':duration(result.covered_ms,true);
  $('covered').title=old?'旧版记录缺少采集时长':duration(result.covered_ms);
  const unit={minute:t('unit_minute'),hour:t('unit_hour'),day:t('unit_day'),month:t('unit_month')}[result.granularity]||t('unit_day');
  $('historyScope').textContent=(old?'旧版独立记录':'已保存记录')+' · 按'+unit+'汇总'+(q.start_ms?' · 按可用精度取整':'')+(result.cold?' · '+t('arc_cold_tag',result.cold_shards):'');
  $('export').disabled=!result.buckets.length;
  $('zoomHint').hidden=Boolean(zoom);
  $('resetRange').hidden=!zoom;
  $('histRange').textContent=old?'应用按日记录':adapter?'':(q.kind==='hosts'?'按远端 IP 统计 · ':'')+'采集 '+duration(result.app_ms)+(result.lost?' · 事件丢失 '+result.lost:'');
  $('appSearch').disabled=Boolean(adapter);
  const isHost=q.kind==='hosts';
  if(isHost&&result.geo&&typeof mergeGeo==='function')mergeGeo(result.geo);
  const rows=isHost?(result.hosts||[]):result.apps;
  if(isHost&&rows.length&&typeof requestMissingGeo==='function')requestMissingGeo(rows.map(r=>r.name));
  renderUsageTable();
  updatePager('hist',usagePage,result.more);
  $('histPager').hidden=!result.more&&!usagePage;
  if(view==='usage')draw();
}
function setDays(button){
  days=Number(button.dataset.days);
  pick('period',button);
  $('dateRange').hidden=days!==0;
  zoom=null;usagePage=0;
  if(days){
    custom=null;
    if(view==='usage')loadUsage();
  }else{
    // Prefill the last effective interval rather than losing a prior selection.
    const q=displayedQuery||calendar(1);
    const dt=at=>dayAt(at)+'T'+clock(at,false);
    $('from').value=dt(q.start_ms||localDay(q.from));
    $('to').value=dt(q.end_ms||localDay(q.to,1));
    custom={from:q.from,to:q.to,start_ms:q.start_ms||0,end_ms:q.end_ms||0};
    $('from').focus();
  }
}
function monthEndDay(ym){
  const [y,m]=ym.split('-').map(Number);
  return ymd(new Date(y,m,0));
}
function selectInterval(a,b){
  if(!displayedQuery||pending.has('usage'))return;
  if(report.granularity==='month'){
    zoom={from:a.label+'-01',to:monthEndDay(b.label)};
  }else if(report.granularity==='day'){
    zoom={from:a.label,to:b.label};
  }else{
    zoom=timed(a.at,b.end);
  }
  usagePage=0;
  loadUsage();
}
function updatePager(key,n,more){
  $(key+'Prev').disabled=n===0;
  $(key+'Next').disabled=!more;
  $(key+'Page').textContent=t('page_n',n+1);
}
$('resetRange').onclick=()=>{zoom=null;usagePage=0;loadUsage();};
$('query').onclick=()=>{
  if(!$('from').reportValidity()||!$('to').reportValidity())return;
  const from=+new Date($('from').value),to=+new Date($('to').value);
  if(!(from>0&&to>from))return toast('结束时间应晚于起始时间');
  if(to-from>36501*86400000)return toast('请选择 36500 天（100 年）以内的时间段');
  zoom=null;usagePage=0;
  custom=timed(from,to);
  loadUsage();
};
$('export').onclick=()=>{
  if(!displayedQuery||!connected)return toast('请先连接服务并查询记录');
  request('export',{...displayedQuery,offset:0,id:'csv'+(++querySerial)});
};
all('[data-days]').forEach(button=>button.onclick=()=>setDays(button));
$('source').onchange=()=>{usagePage=0;$('histAdapter').value='';loadUsage();};
$('histAdapter').onchange=()=>{usagePage=0;loadUsage();};
$('histPrev').onclick=()=>{usagePage=Math.max(0,usagePage-1);loadUsage();};
$('histNext').onclick=()=>{usagePage++;loadUsage();};

function loadEvents(quiet=false){
  if(!connected)return;
  const span=Number($('eventPeriod').value);
  const q={...(span?calendar(span):eventCustom),kind:'events',
    level:$('eventFilter').value,offset:eventPage*100,filter:$('eventSearch').value.trim()};
  if(!quiet)$('eventExport').disabled=true;
  sendQuery(q,quiet);
}
function renderEvents(result,q){
  eventQuery=q;
  $('eventExport').disabled=!connected||!result.events.length;
  const items=result.events.map(e=>{
    const note=esc(profileName(e.detail));
    const count=e.count>1?' × '+e.count:'';
    return `<button class="event" data-at="${e.at}"><time title="${stamp(e.at)}">${stamp(e.at).slice(5)}</time>
      <span class="${e.warn?'warn':''}">${esc(e.title)}${count}</span>
      <span class="path">${note}</span><i>${icon('right')}</i></button>`;
  }).join('');
  ink($('events'),items||empty(q.filter?'该时段暂无匹配事件':'该时段暂无事件记录'));
  updatePager('event',eventPage,result.more);
  if(view==='guard'&&result.events.length){
    const read=Math.max(lastRead,result.events[0].at);
    if(read>lastRead){
      lastRead=read;
      savePrefs();
      $('badge').hidden=!data.alerts.some(a=>a.at>lastRead);
    }
  }
}
$('events').onclick=e=>{
  const at=Number(e.target.closest('[data-at]')?.dataset.at);
  if(!at)return;
  $('source').value='current';
  $('histAdapter').value='';
  $('appSearch').value='';
  // Older records still support minute-level zoom when cold archiving is enabled.
  const age=Math.round((Date.parse(dayAt(data.at))-Date.parse(dayAt(at)))/86400000);
  const center=Math.floor(at/60000)*60000;
  const when=(age<data.retention.minutes||data?.archive?.enabled)?timed(center-15*60000,center+16*60000):{from:dayAt(at),to:dayAt(at)};
  days=0;custom=when;zoom=null;usagePage=0;
  pick('period',document.querySelector('[data-days="0"]'));
  $('dateRange').hidden=false;
  $('from').value=stamp(when.start_ms||localDay(when.from)).slice(0,16).replace(' ','T');
  $('to').value=stamp(when.end_ms||localDay(when.to,1)).slice(0,16).replace(' ','T');
  go('usage');
};
$('eventPrev').onclick=()=>{eventPage=Math.max(0,eventPage-1);loadEvents();};
$('eventNext').onclick=()=>{eventPage++;loadEvents();};
$('eventFilter').onchange=()=>{eventPage=0;loadEvents();};
$('eventPeriod').onchange=()=>{
  const customDates=$('eventPeriod').value==='0';
  $('eventDates').hidden=!customDates;
  if(customDates){
    eventCustom={from:eventQuery?.from||calendar(30).from,to:eventQuery?.to||calendar(30).to};
    $('eventFrom').value=eventCustom.from;
    $('eventTo').value=eventCustom.to;
    $('eventFrom').focus();
  }else{eventPage=0;loadEvents();}
};
$('eventQuery').onclick=()=>{
  if(!$('eventFrom').reportValidity()||!$('eventTo').reportValidity())return;
  const from=$('eventFrom').value,to=$('eventTo').value;
  if(from>to||Date.parse(to)-Date.parse(from)>=36500*86400000)return toast('请选择 1 至 36500 天的事件范围');
  eventCustom={from,to};
  eventPage=0;loadEvents();
};
$('eventExport').onclick=()=>{
  if(connected&&eventQuery)request('export',{...eventQuery,offset:0,id:'csv'+(++querySerial)});
};
function delayed(fn){
  let timer;
  return ()=>{clearTimeout(timer);timer=setTimeout(fn,250);};
}
$('eventSearch').oninput=delayed(()=>{eventPage=0;loadEvents();});
$('appSearch').oninput=delayed(()=>{usagePage=0;loadUsage();});

// Display options belong to the user. Collection settings apply to the machine.
const scheme=matchMedia('(prefers-color-scheme: dark)');
const keepKeys=['minutes','hours','days','events'];
function buildRetentionInputs(){
  const saved={};
  for(const k of keepKeys){const el=$('keep-'+k);if(el)saved[k]=el.value;}
  $('retention').innerHTML=keepKeys.map(key=>`<div class="line">
    <label for="keep-${key}">${esc(t('keep_'+key))}</label>
    <input type="number" min="1" max="36500" step="1" id="keep-${key}" required>
  </div>`).join('');
  for(const k of keepKeys){if(saved[k])$('keep-'+k).value=saved[k];}
}
buildRetentionInputs();
function applyTheme(){
  const theme=$('theme').value;
  const isDark=theme==='dark'||theme==='auto'&&scheme.matches;
  document.documentElement.classList.toggle('dark',isDark);
  post('theme:'+(isDark?'dark':'light'));
  draw();
  if(view==='map'&&typeof drawWorldMap==='function')drawWorldMap();
}
function savePrefs(){request('prefs',{theme:$('theme').value,lang:$('lang')?$('lang').value:'auto',read:lastRead,close_to_tray:$('closeAction').value==='tray',auto_update:Boolean($('autoUpdate')?.checked)});}
$('theme').onchange=()=>{applyTheme();savePrefs();};
if($('lang'))$('lang').onchange=()=>{applyLang();savePrefs();};
$('autoUpdate').onchange=()=>{
  if(!$('autoUpdate').checked)$('updateNotice').hidden=true;
  savePrefs();
};
$('closeAction').onchange=()=>{
  savePrefs();
  toast($('closeAction').value==='tray'?t('toast_close_tray'):t('toast_close_exit'));
};
scheme.addEventListener('change',applyTheme);
function modeLabel(mode){
  return {service:t('mode_service'),portable:t('mode_portable'),smoke:t('mode_smoke')}[mode]||t('mode_wait');
}
function recordList(id,rows){
  ink($(id),rows.map(([k,v,cls=''])=>`<div class="line"><dt>${esc(k)}</dt><dd class="${cls}">${esc(v)}</dd></div>`).join(''));
}
function diagnostics(){
  const state=connected?modeLabel(data.mode):stateLabel(connection);
  const maintenance=data?.maintenance;
  const paths={
    service:'%ProgramData%\\FlowLens',
    portable:'%LOCALAPPDATA%\\FlowLens\\portable',
    smoke:'smoke'
  };
  recordList('health',[
    [t('d_ver'),data?.version?'v'+data.version:'—'],
    [t('d_state'),state,connected?'safe':'warn'],
    [t('d_started'),data?.started?stamp(data.started):'—'],
    [t('d_last'),data?.at?stamp(data.at):'—'],
    [t('d_etw'),connected?data.app_error||t('d_etw_ok'):'—',connected&&data.app_error?'warn':''],
    [t('d_lost'),data?.lost??'—'],
  ]);
  recordList('storage',[
    [t('d_db'),format(data?.db_bytes)],
    [t('d_log'),format(data?.log_bytes)],
    [t('d_saved'),data?.saved?stamp(data.saved):t('sb_wait_save')],
    [t('d_backlog'),data?.backlog??'—'],
    [t('d_maint'),maintenance?stamp(maintenance.at)+' · '+maintenance.message:t('d_no_maint')],
    [t('d_dir'),paths[data?.mode]||t('d_wait_conn')],
    [t('d_export'),'%LOCALAPPDATA%\\FlowLens\\Exports'],
  ]);
  $('startService').disabled=connected||connection==='starting';
  $('stopService').disabled=!connected;
  $('restore').disabled=connection!=='stopped';
  $('restore').title=$('restore').disabled?'停止采集后可恢复最近一次手工备份':'恢复最近一次手工备份';
  $('serviceNote').textContent=connection==='stopped'?'流量统计已暂停。启动服务可继续采集，也可以先恢复最近一次手工备份。':
    data?.mode==='portable'?'开发后台在关窗后继续采集，重启后需手动打开。安装系统服务可随 Windows 自动启动。':
    connected?'关窗或注销后继续统计整机流量。停止采集会产生历史缺口。':'界面将自动重试连接。请核对服务及本机查看权限。';
  for(const id of ['backup','purge','save','saveRetention','saveArchive','archiveSync','archiveVerify']){
    if($(id))$(id).disabled=!connected;
  }
  renderArchive();
  if(typeof renderGeoSettings==='function')renderGeoSettings();
}
let archiveDraft={enabled:false,targets:[],keep_daily_hot:true,require_all_mirrors:true,archive_logs:true};
let archiveDirty=false;
function normalizeArchivePath(raw){
  let s=String(raw||'').trim().replace(/\//g,'\\');
  while(s.length>3&&s.endsWith('\\'))s=s.slice(0,-1);
  return s;
}
function renderArchive(){
  if(!$('archiveCard'))return;
  const st=data?.archive_status||{};
  const cfg=archiveDirty?archiveDraft:(data?.archive||archiveDraft);
  if($('archiveEnabled'))$('archiveEnabled').checked=Boolean(cfg.enabled);
  if($('archiveKeepDailyHot'))$('archiveKeepDailyHot').checked=cfg.keep_daily_hot!==false;
  if($('archiveRequireAll'))$('archiveRequireAll').checked=cfg.require_all_mirrors!==false;
  if($('archiveLogs'))$('archiveLogs').checked=cfg.archive_logs!==false;

  const badge=$('archiveBadge');
  badge.hidden=false;
  if(st.syncing){
    badge.className='pill accent-pill';badge.textContent=t('arc_badge_syncing');
  }else if(st.prune_paused){
    badge.className='pill warn-pill';badge.textContent=t('arc_badge_paused');
  }else if(cfg.enabled){
    badge.className='pill good-pill';badge.textContent=t('arc_badge_on');
  }else{
    badge.className='pill';badge.textContent=t('arc_badge_off');
  }

  $('archiveMetaSummary').textContent=st.shard_count||st.log_count
    ?t('arc_shards_meta',st.shard_count||0,st.log_count||0,format(st.total_bytes||0))
    :'';

  const statusMap=new Map((st.targets||[]).map(x=>[normalizeArchivePath(x.path).toLowerCase(),x]));
  const targets=cfg.targets||[];
  const listEl=$('archiveTargets');
  if(!targets.length){
    ink(listEl,empty(t('arc_empty')));
  }else{
    ink(listEl,targets.map((p,i)=>{
      const info=statusMap.get(normalizeArchivePath(p).toLowerCase());
      let pill=`<span class="pill">${esc(t('arc_pending_save'))}</span>`;
      let extra='';
      if(info){
        pill=info.online
          ?`<span class="pill good-pill">${esc(t('arc_online'))}</span>`
          :`<span class="pill warn-pill">${esc(t('arc_offline'))}</span>`;
        const parts=[`${info.shard_count||0} 分片`,format(info.total_bytes||0)];
        if(info.missing_shards>0)parts.push(t('arc_missing',info.missing_shards));
        if(info.error)parts.push(info.error);
        extra=`<span>${esc(parts.join(' · '))}</span>`;
      }
      return `<div class="archive-target">
        <div class="archive-target-info">
          <span class="archive-target-path">${esc(p)}</span>
          <div class="archive-target-meta">${pill}${extra}</div>
        </div>
        <button class="outline" type="button" data-arc-remove="${i}">${esc(t('arc_remove'))}</button>
      </div>`;
    }).join(''));
  }

  warning($('archiveWarning'),st.prune_pause_reason||st.error||'');
  const notes=[];
  if(st.oldest_month&&st.newest_month)notes.push(`已归档区间 ${st.oldest_month} 至 ${st.newest_month}`);
  if(st.last_sync_at)notes.push(`上次同步 ${stamp(st.last_sync_at)}`);
  if(st.last_verify_at)notes.push(`上次校验 ${stamp(st.last_verify_at)}`);
  if(st.last_message)notes.push(st.last_message);
  $('archiveStatusLine').textContent=notes.join(' · ');

  const hasSavedTargets=Boolean(data?.archive?.enabled&&(data?.archive?.targets||[]).length);
  if($('archiveSync'))$('archiveSync').disabled=!connected||!hasSavedTargets||Boolean(st.syncing);
  if($('archiveVerify'))$('archiveVerify').disabled=!connected||!hasSavedTargets||Boolean(st.syncing);
}
function addArchivePath(raw){
  const clean=normalizeArchivePath(raw);
  if(!clean)return toast('请输入归档目录路径');
  if(!/^[A-Za-z]:\\.+/.test(clean))return toast('请使用带盘符的本机子目录路径（例如 D:\\FlowLensArchive）');
  if(archiveDraft.targets.some(p=>normalizeArchivePath(p).toLowerCase()===clean.toLowerCase()))return toast('该归档路径已存在');
  if(archiveDraft.targets.length>=8)return toast('最多支持配置 8 个归档镜像路径');
  archiveDraft.targets=[...archiveDraft.targets,clean];
  archiveDirty=true;
  if($('archivePathInput'))$('archivePathInput').value='';
  renderArchive();
  if(typeof renderGeoSettings==='function')renderGeoSettings();
}
window.archiveFolderPicked=path=>{
  if(path)addArchivePath(path);
};
if($('archivePick'))$('archivePick').onclick=()=>post('archive:pick');
if($('archiveAdd'))$('archiveAdd').onclick=()=>addArchivePath($('archivePathInput')?.value);
if($('archivePathInput'))$('archivePathInput').onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();addArchivePath($('archivePathInput').value);}};
if($('archiveTargets'))$('archiveTargets').onclick=e=>{
  const btn=e.target.closest('[data-arc-remove]');
  if(!btn)return;
  const idx=Number(btn.dataset.arcRemove);
  archiveDraft.targets=archiveDraft.targets.filter((_,i)=>i!==idx);
  archiveDirty=true;
  renderArchive();
  if(typeof renderGeoSettings==='function')renderGeoSettings();
};
for(const [id,key] of [['archiveEnabled','enabled'],['archiveKeepDailyHot','keep_daily_hot'],['archiveRequireAll','require_all_mirrors'],['archiveLogs','archive_logs']]){
  if($(id))$(id).onchange=()=>{
    archiveDraft[key]=$(id).checked;
    archiveDirty=true;
    renderArchive();
  };
}
// User preferences are available before the first collector snapshot, even offline.
window.loadPreferences=prefs=>{
  lastRead=prefs.read||0;
  $('theme').value=prefs.theme||'auto';
  $('lang').value=prefs.lang||'auto';
  $('closeAction').value=prefs.close_to_tray?'tray':'exit';
  $('autoUpdate').checked=prefs.auto_update;
  applyLang();
  applyTheme();
};
function syncSettings(reconnect){
  if(reconnect||view!=='prefs'){
    bits=Boolean(data.settings.bits);
    $('unit').value=$('liveUnit').value=bits?'bits':'bytes';
    $('limit').value=data.settings.limit;
    for(const k of keepKeys)$('keep-'+k).value=data.retention[k];
  }
  if((reconnect||!archiveDirty)&&data.archive){
    archiveDraft={
      enabled:Boolean(data.archive.enabled),
      targets:[...(data.archive.targets||[])],
      keep_daily_hot:data.archive.keep_daily_hot!==false,
      require_all_mirrors:data.archive.require_all_mirrors!==false,
      archive_logs:data.archive.archive_logs!==false
    };
    archiveDirty=false;
  }
  $('source').querySelector('[value=legacy]').disabled=!data.legacy;
  if(!data.legacy)$('source').value='current';
}
function confirmAction(title,text,action,dates=false){
  $('confirmTitle').textContent=title;
  $('confirmText').textContent=text;
  $('purgeRange').hidden=!dates;
  $('confirmAction').textContent=title;
  $('confirmAction').onclick=()=>{
    if(action()!==false)$('confirm').close();
  };
  $('confirm').showModal();
}
function saveSettings(limit,bits,retention,archive=data?.archive){
  if(!connected)return toast('请先连接采集服务');
  request('settings',{limit,bits,retention,archive});
}
if($('saveArchive'))$('saveArchive').onclick=()=>{
  if(archiveDraft.enabled&&!archiveDraft.targets.length)return toast('启用冷归档前请至少添加 1 个本机机械盘目录');
  archiveDirty=false;
  saveSettings(data.settings.limit,bits,data.retention,archiveDraft);
};
if($('archiveSync'))$('archiveSync').onclick=()=>post('archive:sync');
if($('archiveVerify'))$('archiveVerify').onclick=()=>post('archive:verify');
$('liveUnit').onchange=()=>{
  if(!connected)return;
  bits=$('liveUnit').value==='bits';
  $('unit').value=$('liveUnit').value;
  saveSettings(data.settings.limit,bits,data.retention);
  render();
};
$('save').onclick=()=>{
  if(!$('limit').reportValidity())return;
  bits=$('unit').value==='bits';
  $('liveUnit').value=$('unit').value;
  saveSettings($('limit').valueAsNumber,bits,data.retention);
};
$('saveRetention').onclick=()=>{
  const retention={};
  for(const key of keepKeys){
    const field=$('keep-'+key);
    if(!field.reportValidity())return;
    retention[key]=field.valueAsNumber;
  }
  if(retention.minutes>retention.hours||retention.hours>retention.days)return toast('保留天数需满足分钟汇总 ≤ 小时汇总 ≤ 每日汇总');
  saveSettings(data.settings.limit,bits,retention);
};
$('retry').onclick=$('reconnect').onclick=()=>post('refresh');
$('startService').onclick=()=>post('service:start');
$('stopService').onclick=()=>post('service:stop');
$('backup').onclick=()=>post('backup');
$('restore').onclick=()=>post('restore');
$('purge').onclick=()=>{
  const yesterday=dayAt(localDay(dayAt(data.at),-1));
  $('purgeTo').setCustomValidity('');
  for(const el of [$('purgeFrom'),$('purgeTo')]){el.max=yesterday;el.value='';}
  confirmAction('清理记录','将清理所选日期内的整机历史和事件，包含起止两天。请选择已结束的日期。',()=>{
    if(!$('purgeFrom').reportValidity()||!$('purgeTo').reportValidity())return false;
    const from=$('purgeFrom').value,to=$('purgeTo').value;
    if(from>to){$('purgeTo').setCustomValidity('结束日期应等于或晚于起始日期');$('purgeTo').reportValidity();return false;}
    request('clear',{from,to});
  },true);
};
$('purgeFrom').oninput=$('purgeTo').oninput=()=>$('purgeTo').setCustomValidity('');

// OS state is authoritative. The developer/smoke build does not write Run.
window.startupState=state=>{
  $('autoStart').checked=Boolean(state.enabled);
  $('silentStart').checked=Boolean(state.silent);
  $('autoStart').disabled=$('saveStartup').disabled=!state.available;
  $('silentStart').disabled=!state.available||!state.enabled;
  $('startupNote').textContent=state.error||t('startup_default');
};
$('autoStart').onchange=()=>{
  $('silentStart').disabled=!$('autoStart').checked;
  if(!$('autoStart').checked)$('silentStart').checked=false;
};
$('saveStartup').onclick=()=>{
  $('saveStartup').disabled=true;
  post('startup:set:'+JSON.stringify([$('autoStart').checked,$('silentStart').checked]));
};

// GitHub Releases update checker & installer download UI
let updateInfo={status:'idle',current_version:data?.version||'',release:null,downloaded:0,total:0,speed_bps:0,file_path:null,sha256:null,verified:false,error:null,checked_at:null};
function renderUpdate(){
  if(!$('updateCard'))return;
  const u=updateInfo;
  const rel=u.release;
  const ver=u.current_version||data?.version||'';
  if(ver)$('sbVersionText').textContent=$('updateCurrentVer').textContent='v'+ver;
  if(!$('updateNotice').hidden&&rel){
    $('updateNoticeText').textContent=t('upd_notice',rel.version);
    $('updateNoticeCurrent').textContent=t('upd_current',ver);
  }
  const hasUpdate=Boolean(rel);
  if($('updateNavBadge'))$('updateNavBadge').hidden=!hasUpdate;
  if($('sbUpdateDot'))$('sbUpdateDot').hidden=!hasUpdate;
  if($('sbVersion')){
    $('sbVersion').classList.toggle('has-update',hasUpdate);
    $('sbVersion').title=hasUpdate?t('upd_sb_new',rel.version):t('upd_sb_title');
  }
  const checkBtn=$('checkUpdate');
  checkBtn.disabled=u.status==='checking'||u.status==='downloading';
  checkBtn.innerHTML=`<i>${icon('refresh')}</i>${esc(u.status==='checking'?t('upd_checking'):t('upd_check'))}`;

  const badge=$('updateBadge');
  badge.hidden=true;
  badge.className='pill';
  if(u.status==='up_to_date'){
    badge.hidden=false;badge.className='pill good-pill';badge.textContent=t('upd_latest_badge');
  }else if(u.status==='available'||u.status==='downloading'){
    badge.hidden=false;badge.className='pill accent-pill';badge.textContent=t('upd_new_badge',rel?.version||'');
  }else if(u.status==='downloaded'){
    badge.hidden=false;badge.className='pill good-pill';badge.textContent=t('upd_ready_badge');
  }else if(u.status==='error'){
    badge.hidden=false;badge.className='pill warn-pill';badge.textContent='Error';
  }

  let summary=t('upd_idle');
  if(u.status==='checking')summary=t('upd_checking_msg');
  else if(u.status==='up_to_date')summary=t('upd_up_to_date',ver);
  else if(u.status==='available')summary=rel?.asset_url?t('upd_available_msg',rel.version):t('upd_no_asset',rel?.version||'');
  else if(u.status==='downloading')summary=t('upd_downloading_msg',rel?.asset_name||'installer');
  else if(u.status==='downloaded')summary=t('upd_downloaded_msg');
  else if(u.status==='error')summary=u.error||t('upd_idle');
  if(u.error&&u.status!=='error')summary+='  ·  '+u.error;
  if(u.checked_at&&u.status!=='checking'&&u.status!=='downloading'){
    summary+='  ·  '+t('upd_checked_at',stamp(u.checked_at));
  }
  $('updateSummary').textContent=summary;
  $('updateSummary').className=u.status==='error'?'danger':'muted';

  const meta=$('updateMeta');
  if(rel){
    const parts=[`<span class="mono">v${esc(ver)} → v${esc(rel.version)}</span>`];
    if(rel.published_at)parts.push(`<span>${esc(rel.published_at.slice(0,10))}</span>`);
    if(rel.asset_name)parts.push(`<span class="mono">${esc(rel.asset_name)}</span>`);
    if(rel.asset_size)parts.push(`<span class="mono">${esc(format(rel.asset_size))}</span>`);
    if(u.status==='downloaded'&&u.verified)parts.push(`<span class="pill good-pill">${esc(t('upd_verified'))}</span>`);
    meta.innerHTML=parts.join('<span>·</span>');
    meta.hidden=false;
  }else{
    meta.hidden=true;
  }

  const notes=$('updateNotes');
  if(rel?.notes){
    notes.textContent=rel.notes;
    notes.hidden=false;
  }else{
    notes.hidden=true;
  }

  const prog=$('updateProgress');
  if(u.status==='downloading'){
    prog.hidden=false;
    const known=u.total>0;
    const pct=known?Math.min(100,Math.round(u.downloaded*100/u.total)):0;
    $('updateBar').classList.toggle('indeterminate',!known);
    $('updateBarFill').style.width=known?pct+'%':'';
    $('updateProgressBytes').textContent=known?`${format(u.downloaded)} / ${format(u.total)} (${pct}%)`:format(u.downloaded);
    $('updateProgressRate').textContent=u.speed_bps?format(u.speed_bps,true):'';
  }else{
    prog.hidden=true;
  }

  const canDownload=Boolean(rel?.asset_url)&&(u.status==='available'||u.status==='error');
  const downloading=u.status==='downloading';
  const downloaded=u.status==='downloaded';
  $('cancelUpdate').hidden=!downloading;
  $('downloadUpdate').hidden=!canDownload;
  if(canDownload){
    $('downloadUpdate').innerHTML=`<i>${icon('export')}</i>${esc(u.status==='error'?t('upd_redownload'):t('upd_download'))}`;
  }
  $('openUpdateFolder').hidden=!downloaded;
  $('installUpdate').hidden=!downloaded;
  $('updateActions').hidden=!(canDownload||downloading||downloaded);
}
window.updateState=(state,announce=false)=>{
  const prevStatus=updateInfo.status;
  updateInfo=state;
  if(announce&&state.status==='available'&&state.release?.version&&$('autoUpdate').checked){
    $('updateNotice').hidden=view==='prefs'&&prefSec==='sec-update';
  }else if(!state.release||!['available','checking'].includes(state.status)){
    $('updateNotice').hidden=true;
  }
  renderUpdate();
  if(prevStatus==='downloading'&&state.status==='downloaded'){
    toast(t('upd_toast_done'));
  }
};
if($('checkUpdate'))$('checkUpdate').onclick=()=>post('update:check');
if($('downloadUpdate'))$('downloadUpdate').onclick=()=>post('update:download');
if($('cancelUpdate'))$('cancelUpdate').onclick=()=>post('update:cancel');
if($('installUpdate'))$('installUpdate').onclick=()=>post('update:install');
if($('openUpdateFolder'))$('openUpdateFolder').onclick=()=>post('update:folder');
if($('openReleasePage'))$('openReleasePage').onclick=()=>post('update:page');
applyLang();
applyTheme();
diagnostics();
renderUpdate();
post('ready');
