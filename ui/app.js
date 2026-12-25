'use strict';
const $ = id => document.getElementById(id);
const all = selector => [...document.querySelectorAll(selector)];
const post = message => window.ipc.postMessage(message);
const esc = value => String(value).replace(/[&<>"']/g, s => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[s]));
const paths = {
  export:'M12 3v12M7 10l5 5 5-5M4 15v5h16v-5',
  pulse:'M2 13h5l3-9 4 16 3-10 2 3h3',
  grid:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  bars:'M3 3v18h18M8 16v-4m5 4V6m5 10V9',
  shield:'M12 2 3.5 5.5v6C3.5 17 9 21 12 22c3-1 8.5-5 8.5-10.5v-6ZM8.5 12l2.5 2.5 5-5',
  gear:'M10 2h4l.8 2.8 2.1.9 2.6-1.2 2 3.5-2.1 2v4l2.1 2-2 3.5-2.6-1.2-2.1.9L14 22h-4l-.8-2.8-2.1-.9-2.6 1.2-2-3.5 2.1-2v-4L2.5 8l2-3.5 2.6 1.2 2.1-.9ZM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0',
  up:'M12 20V4M5 11l7-7 7 7',down:'M12 4v16M5 13l7 7 7-7',
  network:'M3 4h18v12H3zM8 20h8m-4-4v4M6 8h5',
  pause:'M8 5v14m8-14v14',play:'M7 4v16l13-8z',
  right:'M9 5l7 7-7 7',external:'M14 3h7v7m0-7L11 13M9 4H4v16h16v-5',
  search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0m-2 5 6 6',
  refresh:'M20 10a8 8 0 1 0-1 7M20 4v6h-6',close:'M6 6l12 12M18 6 6 18'
};
const icon = name => `<svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${name==='pause'?3:1.8}" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[name]}"/></svg>`;
all('[data-i]').forEach(el=>el.innerHTML=icon(el.dataset.i));

let data, frozen=null, page=0, range=900, mode='summary', view='live', bits=false;
let appIcons={}, samples=[], lastRead=0, toastTimer, lastFrame=0, pendingApp='';
let connection='starting', connected=false;
const perPage=14;
const stateLabel={missing:'服务待安装',stopped:'服务已停止',starting:'正在启动',unknown:'服务状态未知',running:'正在连接',reconnecting:'正在重连'};
const profileNames={Domain:'域网络',Private:'专用网络',Public:'公用网络'};
const dayAt=at=>ymd(new Date(at));
const stamp=at=>dayAt(at)+' '+clock(at);
const request=(key,value)=>post(key+':'+JSON.stringify(value));
const clock = (at, long=true) => new Date(at).toTimeString().slice(0,long?8:5);
const ymd = date => [date.getFullYear(),String(date.getMonth()+1).padStart(2,'0'),String(date.getDate()).padStart(2,'0')].join('-');
const total = value => value.rx+value.tx;
const sum = rows => rows.reduce((a,b)=>({rx:a.rx+b.rx,tx:a.tx+b.tx}),{rx:0,tx:0});
const empty = text => `<div class="empty">${esc(text)}</div>`;
function format(n, speed=false, html=false) {
  if (n==null || !Number.isFinite(n)) return '—';
  const bit=speed && bits, base=bit?1000:1024;
  if(bit) n*=8;
  const suffix=bit?['bps','Kbps','Mbps','Gbps','Tbps']:['B','KiB','MiB','GiB','TiB','PiB'];
  let i=0;
  while(n>=base && i<suffix.length-1) { n/=base; i++; }
  const unit=suffix[i]+(speed && !bit?'/s':'');
  const number=n.toFixed(!i||n>=100?0:n>=10?1:2);
  return html?`${number} <small>${unit}</small>`:number+' '+unit;
}
function toast(message) {
  $('toast').textContent=message; $('toast').hidden=false;
  clearTimeout(toastTimer); toastTimer=setTimeout(()=>$('toast').hidden=true,4600);
}
function warning(el,message) { el.textContent=message||''; el.hidden=!message; }
function duration(ms, compact=false){
  if(ms==null || ms<0)return '—';
  const s=Math.floor(ms/1000),m=Math.floor(s/60),h=Math.floor(m/60),d=Math.floor(h/24);
  if(compact){
    const [n,u]=d?[d,'天']:h?[h,'小时']:m?[m,'分钟']:[s,'秒'];
    const sub=d?h%24+' 小时':h?m%60+' 分钟':m?s%60+' 秒':'';
    return `${n} <small>${u} ${sub}</small>`;
  }
  if(d)return `${d} 天 ${h%24} 小时`;
  if(h)return `${h} 小时 ${m%60} 分钟`;
  return m?`${m} 分 ${s%60} 秒`:`${s} 秒`;
}
function pick(group,button){
  all('#'+group+' button').forEach(b=>b.setAttribute('aria-pressed',String(b===button)));
}
function ink(el,html){
  if(el._last===html)return;
  // Preserve the keyboard user's selected process when a new frame reorders rows.
  const focused=el.contains(document.activeElement)?document.activeElement.dataset.app:null;
  el.innerHTML=html;
  el._last=html;
  if(focused)[...el.querySelectorAll('[data-app]')].find(b=>b.dataset.app===focused)?.focus({preventScroll:true});
}
function go(next){
  if(!$(next))return;
  view=next;
  clearCursor();
  all('main>section').forEach(s=>s.hidden=s.id!==view);
  all('[data-view]').forEach(b=>{
    if(b.dataset.view===view)b.setAttribute('aria-current','page');
    else b.removeAttribute('aria-current');
  });
  post(view==='apps'?'details:on':'details:off');
  if(view==='guard'){
    post('refresh');
    loadEvents();
  }
  if(view==='usage')loadUsage();
  if(view==='prefs')post('startup:get');
  if(view==='live'){loadRank();loadHome();}
  window.scrollTo(0,0);
  render();
}

function appName(name){
  const colors=['#245cc3','#06775b','#ac5115','#714ac6','#1d7799'];
  const idx=[...name].reduce((n,ch)=>(n+ch.charCodeAt(0))%colors.length,0);
  const label=esc(Array.from(name)[0]?.toUpperCase()||'?');
  const key=name.toLowerCase(),map=appIcons;
  const image=map&&Object.hasOwn(map,key)?map[key]:null;
  // Only the desktop's bounded generated PNG is accepted, never URLs or SVG.
  const valid=typeof image==='string'&&image.length<=5500&&/^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/.test(image);
  const mark=valid?`<img class="app-icon" src="${image}" alt="" width="25" height="25">`:
    `<b class="mark" style="--color:${colors[idx]}">${label}</b>`;
  return `<span class="app" title="${esc(name)}">${mark}<strong>${esc(name)}</strong></span>`;
}
function hostName(ip,apps=[]){
  const sub=apps?.length?`<small class="host-apps" title="${esc(apps.join('、'))}">${esc(apps.join('、'))}</small>`:'';
  return `<span class="app" title="${esc(ip)}"><b class="mark host-mark">IP</b><span class="host-meta"><strong>${esc(ip)}</strong>${sub}</span></span>`;
}
function tableHeader(names,cls=''){
  return `<div class="row ${cls} labels">${names.map(n=>'<span>'+n+'</span>').join('')}</div>`;
}
function progress(ratio,text){
  return `<span class="progress"><span class="track"><b style="width:${100*ratio}%"></b></span>${text}</span>`;
}
function appRows(items,full=false){
  if(!items.length)return empty(data.tcp_error||'等待应用建立网络连接');
  const max=Math.max(1,...items.map(a=>a.count));
  const names=full?['应用','下载速度','上传速度','累计下载','累计上传','连接数']:['应用','下载速度','上传速度','连接数'];
  const cls=full?'full':'';
  return tableHeader(names,cls)+items.map(a=>{
    const values=full?[a.rate.rx,a.rate.tx,a.session.rx,a.session.tx]:[a.rate.rx,a.rate.tx];
    const cells=values.map((n,i)=>`<span class="${i===0?'rx':i===1?'tx':''}">${data.app_error?'—':format(n,i<2)}</span>`).join('');
    return `<button class="row ${cls} action" data-app="${esc(a.name)}">${appName(a.name)}${cells}
       ${full?'<span>'+a.count+'</span>':progress(a.count/max,a.count)}</button>`;
  }).join('');
}
function hostRows(items){
  if(!items.length)return empty(data.app_error||data.tcp_error||'等待远端 IP 网络活动');
  return tableHeader(['远端 IP','下载速度','上传速度','累计下载','累计上传','连接数'],'full')+items.map(h=>{
    const values=[h.rate.rx,h.rate.tx,h.session.rx,h.session.tx];
    const cells=values.map((n,i)=>`<span class="${i===0||i===2?'rx':'tx'}">${data.app_error?'—':format(n,i<2)}</span>`).join('');
    return `<button class="row full action" data-host="${esc(h.ip)}">${hostName(h.ip,h.apps)}${cells}<span>${h.count}</span></button>`;
  }).join('');
}
function totalsTable(items,brief=false,isHost=false){
  if(!items?.length)return empty(isHost?'该时段暂无远端 IP 流量记录':'该时段暂无可用应用数据');
  const allBytes=total(sum(items));
  const header=tableHeader([isHost?'远端 IP':'应用','下载','上传',brief?'用量占比':'合计']);
  return header+(brief?items.slice(0,4):items).map(item=>{
    const ratio=total(item)/(allBytes||1);
    const cell=brief?progress(ratio,(100*ratio).toFixed(1)+'%'):'<span>'+format(total(item))+'</span>';
    const label=isHost?hostName(item.name):appName(item.name);
    return `<div class="row">${label}<span class="rx">${format(item.rx)}</span><span class="tx">${format(item.tx)}</span>${cell}</div>`;
  }).join('');
}
function ordered(items,sort,field='name'){
  const weight=a=>sort==='count'?a.count:sort==='rx'?a.session.rx:sort==='tx'?a.session.tx:sort==='sum'?total(a.session):sort==='speed'?total(a.rate):0;
  return [...items].sort((a,b)=>weight(b)-weight(a)||(sort==='name'?0:b.count-a.count)||String(a[field]).localeCompare(String(b[field])));
}
function live(){
  if(homeDays){renderHome();renderTimeline();draw();return;}
  const frame=frozen?.frame||data;
  const menu=$('adapter'),old=menu.value;
  const physical=frame.links.some(l=>l.physical);
  const title=physical?'物理网卡汇总':frame.links.length?'虚拟网卡汇总':'自动汇总';
  ink(menu,`<option value="">${title}</option>`+frame.links.map(l=>`<option value="${esc(l.id)}">${esc(l.name)}${l.physical?'':' · 虚拟'}</option>`).join(''));
  menu.value=frame.links.some(l=>l.id===old)?old:'';
  const link=frame.links.find(a=>a.id===menu.value)||frame;
  const points=frozen?.samples||samples;
  const valid=frame.links.length && !frame.network_error && !points.at(-1)?.gap && (connected||frozen);
  $('down').innerHTML=format(valid?link.rate.rx:null,true,true);
  $('up').innerHTML=format(valid?link.rate.tx:null,true,true);
  $('updated').textContent=frozen?'图表已冻结 · '+clock(frame.at):data.saved?'已保存至 '+clock(data.saved):'等待首次保存';
  const first=frame.at-range*1000;
  const gapCount=points.filter((p,i)=>p.at>=first&&(p.gap&&p.seq!==1||i>0&&p.at-points[i-1].at>2400)).length;
  $('gapHint').hidden=!gapCount;
  $('gapHint').textContent='采集缺口';
  $('gapHint').title='斜线区域表示采样缺失或计数基线发生变化';
  const scope=menu.value?link.name:frame.links.filter(l=>l.physical===physical).map(l=>l.name).join('、');
  $('scope').title=scope;
  $('scope').textContent=(scope||'暂无在线网卡')+(physical||menu.value?'':' · 可能重复计量');
  $('session').textContent=`启动以来　↓ ${format(link.session.rx)}　↑ ${format(link.session.tx)}`;
  $('daily').innerHTML=format(total(data.today),false,true);
  $('daily').title=`下载 ${format(data.today.rx)}　上传 ${format(data.today.tx)}`;
  const away=data.away;
  $('awayLabel').textContent=away?(away.partial?'关窗期间 · 部分记录':'关窗期间 · 整机'):'服务启动以来 · 整机';
  $('awayUsage').innerHTML=format(total(away||data.session),false,true);
  const amount=away||data.session;
  $('awayUsage').title=(away?stamp(away.from)+' 至 '+stamp(away.to):stamp(data.started))+
    '　下载 '+format(amount.rx)+'　上传 '+format(amount.tx);
  $('rankBy').querySelector('[value=away]').hidden=!away;
  if(!away&&$('rankBy').value==='away')$('rankBy').value='current';
  $('rankBy').querySelector('[value=chart]').textContent='近 '+range/60+' 分钟';
  if($('rankBy').value==='chart'){
    displayRank();
  }else if(away&&$('rankBy').value==='away'){
    ink($('leaders'),totalsTable(away.apps,true));
    $('appNote').textContent=`关窗 ${duration(away.to-away.from)} · 按记录的应用用量排序${away.partial?'，部分时段缺失':''}`;
  }else{
    ink($('leaders'),appRows(ordered(data.apps,data.app_error?'count':'speed').slice(0,4)));
    $('appNote').textContent=data.app_error?'应用流量受限，已按连接数排序。请查看设置与诊断。':'按整机实时速度排序，点击应用查看详情及防火墙操作';
  }
  renderTimeline();
  draw();
}
function renderTimeline(){
  const away=data.away;
  const events=[...data.alerts];
  if(away){
    events.push({at:away.to,title:'界面重新连接',detail:`关窗 ${duration(away.to-away.from)}，记录 ${format(total(away))}`,warn:away.partial});
    events.push({at:away.from,title:'界面已关闭',detail:'后台服务独立采集'});
  }
  if(!events.some(e=>e.at===data.started))events.push({at:data.started,title:'采集已启动',detail:modeLabel(data.mode),ok:true});
  events.sort((a,b)=>b.at-a.at);
  ink($('timeline'),events.slice(0,3).map(e=>{
    const note=esc(profileNames[e.detail]||e.detail);
    return `<li class="${e.warn?'warn':e.ok?'safe':''}"><time title="${stamp(e.at)}">${clock(e.at)}</time>${esc(e.title)}<small title="${note}">${note}</small></li>`;
  }).join(''));
}
function setFrozen(on){
  frozen=on&&data?{frame:data,samples:samples.slice()}:null;
  $('pause').innerHTML=`<i>${icon(frozen?'play':'pause')}</i>`;
  $('pause').title=frozen?'恢复实时图表':'冻结图表，后台继续采集';
  $('pause').setAttribute('aria-label',$('pause').title);
  $('pause').setAttribute('aria-pressed',String(Boolean(frozen)));
  clearCursor();
  if(data&&view==='live')live();
}

function browse(){
  warning($('appWarning'),[data.tcp_error,data.app_error].filter(Boolean).join('。'));
  const term=$('search').value.trim().toLowerCase();
  const match=s=>String(s).toLowerCase().includes(term);
  const names=new Map(data.apps.flatMap(a=>a.pids.map(pid=>[pid,a.name])));
  const sockets=mode==='sockets',hosts=mode==='hosts';
  $('sort').hidden=sockets;
  let items;
  if(sockets){
    items=data.connections.map(c=>({...c,name:names.get(c.pid)||'PID '+c.pid}))
      .filter(c=>[c.local,c.remote,c.pid,c.name].some(match))
      .sort((a,b)=>a.name.localeCompare(b.name)||a.pid-b.pid||a.remote.localeCompare(b.remote));
  }else if(hosts){
    items=ordered((data.hosts||[]).filter(h=>match(h.ip)||(h.apps||[]).some(match)),
      data.app_error && ['speed','sum','rx','tx'].includes($('sort').value)?'count':$('sort').value,'ip');
  }else{
    const addresses=new Set(data.connections.filter(c=>match(c.local)||match(c.remote)).map(c=>c.pid));
    items=ordered(data.apps.filter(a=>match(a.name)||a.paths.some(match)||a.pids.some(p=>match(p)||addresses.has(p))),
      data.app_error && ['speed','sum','rx','tx'].includes($('sort').value)?'count':$('sort').value);
  }
  const pages=Math.max(1,Math.ceil(items.length/perPage));
  page=Math.max(0,Math.min(page,pages-1));
  const rows=items.slice(page*perPage,(page+1)*perPage);
  const cell=s=>`<span title="${esc(s)}">${esc(s)}</span>`;
  ink($('results'),!rows.length?empty(term?'请尝试其他搜索关键词':'等待新的网络活动'):sockets?
    tableHeader(['应用','PID','本地地址','远端地址'],'socket')+
    rows.map(r=>`<button class="row socket action" data-app="${esc(r.name)}">${appName(r.name)}${cell(r.pid)}${cell(r.local)}${cell(r.remote)}</button>`).join(''):
    hosts?hostRows(rows):appRows(rows,true));
  $('count').textContent=`共 ${items.length} ${sockets?'条连接':hosts?'个远端 IP':'个应用'}`;
  $('page').textContent=`${page+1} / ${pages}`;
  $('prev').disabled=page===0;
  $('next').disabled=page+1===pages;
}
function remoteHost(endpoint){
  if(!endpoint)return '';
  if(endpoint.startsWith('['))return endpoint.slice(1,endpoint.indexOf(']')).replace(/^::ffff:/i,'');
  return endpoint.slice(0,endpoint.lastIndexOf(':'));
}
function showHost(ip){
  const host=(data.hosts||[]).find(h=>h.ip===ip);
  $('detailName').textContent=ip;
  $('detail').showModal();
  if(!host){
    $('detailBody').innerHTML=empty('该远端 IP 暂无本次会话记录');
    return;
  }
  const names=new Map(data.apps.flatMap(a=>a.pids.map(pid=>[pid,a.name])));
  const conns=data.connections.filter(c=>remoteHost(c.remote)===ip);
  $('detailBody').innerHTML=`<p>最近活跃 ${stamp(host.last_at||data.at)} · 当前 TCP 连接 ${host.count} 条</p>
    <div class="line"><span>实时速度</span><span><b class="rx">↓ ${data.app_error?'—':format(host.rate.rx,true)}</b>　<b class="tx">↑ ${data.app_error?'—':format(host.rate.tx,true)}</b></span></div>
    <div class="line"><span>本次会话累计</span><span><b class="rx">↓ ${data.app_error?'—':format(host.session.rx)}</b>　<b class="tx">↑ ${data.app_error?'—':format(host.session.tx)}</b></span></div>
    <div class="line"><b>历史记录</b><button class="link" id="openHostHistory">查看近 30 天该 IP 流量</button></div>
    <div class="line"><b>关联应用（${host.apps.length}）</b><span>${host.apps.length?host.apps.map(a=>`<button class="link" data-app="${esc(a)}">${esc(a)}</button>`).join('　'):'暂无'}</span></div>
    <div class="line"><b>当前 TCP 连接（${conns.length}）</b><button class="link" id="openHostSockets">筛选该 IP 连接</button></div>
    ${conns.slice(0,12).map(c=>`<div class="line"><span class="path">${esc(names.get(c.pid)||'PID '+c.pid)} · ${esc(c.local)}</span><span class="muted">↔</span><span class="path">${esc(c.remote)}</span></div>`).join('')||'<p>当前无活跃 TCP 连接（UDP 或已结束的会话流量仍已累计）。</p>'}`;
  $('openHostSockets').onclick=()=>{
    $('detail').close();$('search').value=ip;setMode('sockets');go('apps');
  };
  $('openHostHistory').onclick=()=>{
    $('detail').close();
    $('source').value='current';
    $('histAdapter').value='';
    setUsageKind('hosts',false);
    $('appSearch').value=ip;
    setDays(document.querySelector('[data-days="30"]'));
    go('usage');
  };
}
function setMode(next){
  mode=next;page=0;
  pick('mode',document.querySelector(`[data-mode="${mode}"]`));
  if(data)browse();
}
function ruleButton(path,blocked){
  return `<button class="outline ${blocked?'':'danger'}" data-rule="${esc(path)}" data-block="${!blocked}">${blocked?'解除阻止':'阻止出站'}</button>`;
}
function showApp(name){
  $('detailName').textContent=name;
  $('detail').showModal();
  if(view==='apps')showSnapshot(name);
  else{
    pendingApp=name;
    $('detailBody').innerHTML=empty('正在读取进程和连接快照');
    post('details:on');
  }
}
function showSnapshot(name){
  pendingApp='';
  const app=data.apps.find(a=>a.name===name);
  if(!app){
    $('detailBody').innerHTML=empty('此应用已结束网络活动');
    return;
  }
  const remote=data.connections.filter(c=>app.pids.includes(c.pid));
  const rule=path=>ruleButton(path,data.blocked.some(p=>p.toLowerCase()===path.toLowerCase()));
  $('detailBody').innerHTML=`<p>${esc('PID '+app.pids.join('、'))} · ${clock(data.at)} 连接快照</p>
    <div class="line"><b>历史用量</b><button class="link" id="openHistory">查看近 30 天应用统计</button></div>
    ${app.paths.map(path=>`<div class="line"><span class="path">${esc(path)}</span>${rule(path)}</div>`).join('')||'<p>当前进程路径受限，暂无可用规则操作。</p>'}
    <p>防火墙操作需要管理员权限。阻止规则持续生效，可在事件与防护页解除。</p>
    <div class="line"><b>TCP 连接（${remote.length}）</b><button class="link" id="openSockets">筛选此应用的连接</button></div>
    ${remote.slice(0,12).map(c=>`<div class="line"><span class="path">${esc(c.local)}</span><span class="muted">↔</span><span class="path">${esc(c.remote)}</span></div>`).join('')}`;
  $('openSockets').onclick=()=>{
    $('detail').close();$('search').value=name;setMode('sockets');go('apps');
  };
  $('openHistory').onclick=()=>{
    $('detail').close();
    setUsageKind('usage',false);
    $('appSearch').value=name;
    $('source').value='current';
    $('histAdapter').value='';
    setDays(document.querySelector('[data-days="30"]'));
    go('usage');
  };
}
$('detail').onclose=()=>{
  pendingApp='';
  if(view!=='apps')post('details:off');
};
function firewall(){
  ink($('profiles'),data.profile_error?empty(data.profile_error):data.profiles.map(p=>
    `<div class="profile"><i>${icon('shield')}</i>${esc(profileNames[p.name]||p.name)}<span class="${p.enabled?'safe':'danger'}">${p.enabled?'已开启':'已关闭'}</span></div>`).join(''));
  ink($('rules'),data.rule_error?empty(data.rule_error):data.blocked.map(p=>
    `<div class="event"><span class="path">${esc(p)}</span>${ruleButton(p,true)}</div>`).join('')||empty('当前暂无 FlowLens 创建的出站阻止规则'));
}

function render(){
  if(view==='prefs')diagnostics();
  if(!data)return;
  warning($('errors'),[data.network_error,data.storage_error&&('保存失败 · '+data.storage_error),data.setting_error].filter(Boolean).join('　'));
  if(view==='live')live();
  if(view==='apps')browse();
  if(view==='guard')firewall();
  if(view==='usage')draw();
  $('badge').hidden=!data.alerts.some(a=>a.at>lastRead);
}
window.serviceStatus=(state,message)=>{
  connection=state;
  connected=false;
  $('status').textContent=stateLabel[state]||'正在连接';
  $('status').className='status idle';
  $('offline').hidden=false;
  $('offlineMessage').textContent=(message||$('status').textContent)+(data?' · 最后采样 '+stamp(data.at):'');
  if($('detail').open)$('detail').close();
  if(!data)$('updated').textContent='等待后台连接';
  $('pause').disabled=$('liveUnit').disabled=$('eventExport').disabled=$('export').disabled=true;
  render();
};
window.receive=frame=>{
  const first=!data,newInstance=first||data.instance!==frame.instance;
  const reconnect=!connected||newInstance;
  // A different desktop client may have cleared data. Drop cached reports and
  // frozen samples before incorporating the server's new retained snapshot.
  if(!newInstance&&frame.revision!==data.revision)window.resetHistory();
  if(newInstance){
    pending.delete('home'); home=null;
    samples=[];
    frozen=null;
    if($('detail').open)$('detail').close();
  }
  lastFrame=Date.now();
  connected=true;
  connection='running';
  const changed=!first&&frame.saved!==data.saved;
  data=frame;
  if(frame.icons&&typeof frame.icons==='object')appIcons=frame.icons;
  if(reconnect){
    $('pause').disabled=$('liveUnit').disabled=false;
    loadRank();
  }
  if(frame.notice)toast(frame.notice);
  $('offline').hidden=true;
  $('status').className='status on';
  $('status').textContent=frame.mode==='service'?'服务运行中':frame.mode==='smoke'?'隔离自检':'后台运行中';
  // Snapshots can overlap deltas when a client reconnects.
  for(const point of frame.samples){
    const last=samples.at(-1);
    if(last&&point.seq<=last.seq)continue;
    if(last&&point.at<=last.at)samples=[];
    const rates=new Map(point.links.map(link=>[link.id,link.rate]));
    if(!point.gap)rates.set('',point.rate);
    samples.push({at:point.at,seq:point.seq,gap:point.gap,rates});
  }
  while(samples.length>920||samples[0]?.at<frame.at-905000)samples.shift();
  syncSettings(first,reconnect);
  if(newInstance)setFrozen(false);
  if(reconnect&&view==='apps')post('details:on');
  if(pendingApp&&$('detail').open)showSnapshot(pendingApp);
  if(view==='usage'&&(reconnect||changed))loadUsage(true);
  if(view==='guard'&&(reconnect||changed))loadEvents(true);
  if(view==='live'&&(reconnect||changed)){loadRank();loadHome(true);}
  render();
};
setInterval(()=>{
  if(connected&&Date.now()-lastFrame>5500)window.serviceStatus('reconnecting','采样延迟，正在等待服务恢复');
},2000);

$('pause').onclick=()=>setFrozen(!frozen);
$('adapter').onchange=()=>{if(data){if(homeDays){home=null;loadHome();}live();}};
$('rankBy').onchange=()=>{if(data){loadRank();live();}};
$('firewall').onclick=()=>post('firewall');
$('monitor').onclick=()=>post('monitor');
$('refresh').onclick=()=>{post('refresh');loadEvents();toast('正在刷新防火墙状态');};
$('search').oninput=$('sort').onchange=()=>{page=0;if(data)browse();};
$('prev').onclick=()=>{if(data){page--;browse();}};
$('next').onclick=()=>{if(data){page++;browse();}};
all('[data-view],[data-go]').forEach(b=>b.onclick=()=>go(b.dataset.view||b.dataset.go));
all('[data-close]').forEach(b=>b.onclick=()=>b.closest('dialog').close());
all('[data-mode]').forEach(b=>b.onclick=()=>setMode(b.dataset.mode));
all('[data-span]').forEach(b=>b.onclick=()=>{
  range=Number(b.dataset.span);pick('span',b);clearCursor();loadRank();
  if(data)live();
});
document.addEventListener('click',event=>{
  const app=event.target.closest('[data-app]'),host=event.target.closest('[data-host]'),rule=event.target.closest('[data-rule]');
  if(!connected&&(app||host||rule))return toast('请先连接采集服务');
  if(app)showApp(app.dataset.app);
  if(host)showHost(host.dataset.host);
  if(rule){
    if($('detail').open)$('detail').close();
    request('rule',[rule.dataset.rule,rule.dataset.block==='true']);
  }
});
