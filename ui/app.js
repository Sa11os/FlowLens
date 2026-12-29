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
  refresh:'M20 10a8 8 0 1 0-1 7M20 4v6h-6',close:'M6 6l12 12M18 6 6 18',
  theme:'M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z',
  globe:'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20ZM2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10Z',
  spark:'M12 2.5l2.1 6.4 6.4 2.1-6.4 2.1-2.1 6.4-2.1-6.4-6.4-2.1 6.4-2.1Z',
  power:'M12 2v10M18.4 6.6a9 9 0 1 1-12.8 0',
  pin:'M16 3l5 5-2 2-2-1-4 4 1 4-2 2-3-5-5 5-1-1 5-5-5-3 2-2 4 1 4-4-1-2 2-2Z',
  wmin:'M5 12h14',
  wmax:'M5 5h14v14H5Z',
  wrestore:'M8 5h11v11M5 8h11v11H5Z',
  wclose:'M6 6l12 12M18 6 6 18'
};
const icon = name => `<svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${name==='pause'?3:1.8}" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[name]}"/></svg>`;
all('[data-i]').forEach(el=>el.innerHTML=icon(el.dataset.i));

let data, frozen=null, page=0, range=900, mode='summary', view='live', bits=false;
const tableSort={
  summary:{key:'rate_rx',dir:'desc'},
  hosts:{key:'rate_rx',dir:'desc'},
  sockets:{key:'name',dir:'asc'},
  usage:{key:'total',dir:'desc'}
};
let appIcons={}, samples=[], lastRead=0, toastTimer, lastFrame=0, pendingApp='';
let connection='starting', connected=false;
const perPage=14;
const stateLabel=key=>t('st_'+key)||t('st_running');
const profileName=key=>({Domain:t('fw_domain'),Private:t('fw_private'),Public:t('fw_public')}[key]||key);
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
  // Preserve keyboard focus on the selected process, host, or sort header across live refreshes.
  const activeEl=el.contains(document.activeElement)?document.activeElement:null;
  const focusedApp=activeEl?.dataset.app||null;
  const focusedHost=activeEl?.dataset.host||null;
  const focusedSort=activeEl?.dataset.sortKey||null;
  el.innerHTML=html;
  el._last=html;
  if(focusedApp)[...el.querySelectorAll('[data-app]')].find(b=>b.dataset.app===focusedApp)?.focus({preventScroll:true});
  else if(focusedHost)[...el.querySelectorAll('[data-host]')].find(b=>b.dataset.host===focusedHost)?.focus({preventScroll:true});
  else if(focusedSort)[...el.querySelectorAll('[data-sort-key]')].find(b=>b.dataset.sortKey===focusedSort)?.focus({preventScroll:true});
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
  if(view==='ai'){
    post('ai:config');
    post('ai:state');
    if(typeof syncAiPage==='function')syncAiPage();
  }
  if(view==='map'){
    if(typeof loadMapHistory==='function'&&typeof mapPeriod!=='undefined'&&mapPeriod!=='live')loadMapHistory();
    if(typeof renderMap==='function')renderMap();
  }
  if(view==='prefs'){
    if(prefSec==='sec-update')$('updateNotice').hidden=true;
    post('startup:get');post('geoip:status');post('ai:config');
  }
  if(view==='live'){loadRank();loadHome();}
  document.querySelector('.workspace')?.scrollTo(0,0);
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
  const info=typeof geoLookup==='function'?geoLookup(ip):null;
  const mark=typeof geoFlagHtml==='function'?geoFlagHtml(info?.code,Boolean(info?.special)):'<b class="mark host-mark">IP</b>';
  const tag=typeof geoTagHtml==='function'?geoTagHtml(info):'';
  const loc=typeof geoLocationText==='function'?geoLocationText(info):'';
  const parts=[];
  if(loc&&!info?.special)parts.push(loc);
  if(info?.isp)parts.push(info.isp);
  if(apps?.length)parts.push(apps.join('、'));
  const subText=parts.join(' · ');
  const fullTitle=[info?geoCountryName(info):'',ip,subText].filter(Boolean).join(' · ');
  const sub=subText?`<small class="host-apps" title="${esc(subText)}">${esc(subText)}</small>`:'';
  return `<span class="app" title="${esc(fullTitle)}">${mark}<span class="host-meta"><span class="host-head">${tag}<strong>${esc(ip)}</strong></span>${sub}</span></span>`;
}
const sortTriSvg='<svg class="sort-tri" viewBox="0 0 10 14" aria-hidden="true"><path class="tri-up" d="M5 1.5L9 5.5H1Z"/><path class="tri-down" d="M5 12.5L1 8.5H9Z"/></svg>';
const compareText=(a,b)=>String(a||'').localeCompare(String(b||''),undefined,{numeric:true,sensitivity:'base'});
function ipv4Num(ip){
  const m=/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(String(ip||''));
  if(!m)return null;
  let n=0;
  for(let i=1;i<=4;i++){const v=Number(m[i]);if(v>255)return null;n=n*256+v;}
  return n;
}
function compareIp(a,b){
  const na=ipv4Num(a),nb=ipv4Num(b);
  if(na!==null&&nb!==null)return na-nb;
  if(na!==null)return -1;
  if(nb!==null)return 1;
  return compareText(a,b);
}
function endpointPort(ep){
  const idx=String(ep||'').lastIndexOf(':');
  return idx>=0?Number(ep.slice(idx+1))||0:0;
}
function compareEndpoint(a,b){
  return compareIp(remoteHost(a),remoteHost(b))||(endpointPort(a)-endpointPort(b))||compareText(a,b);
}
function effectiveSort(scope){
  const s=tableSort[scope]||{key:'name',dir:'asc'};
  if((scope==='summary'||scope==='hosts')&&data?.app_error&&['rate_rx','rate_tx','rx','tx'].includes(s.key)){
    return {key:'count',dir:s.dir};
  }
  return s;
}
function tableHeader(cols,cls='',sortScope='',sortState=null){
  return `<div class="row ${cls} labels">${cols.map(col=>{
    if(typeof col==='string'||!col.key||col.disabled)return `<span>${esc(typeof col==='string'?col:col.label)}</span>`;
    const active=Boolean(sortState&&sortState.key===col.key);
    const dir=active?sortState.dir:'';
    const def=col.defaultDir||'desc';
    const nextDir=active?(dir==='desc'?'asc':'desc'):def;
    const tip=active
      ?t('sort_tip_active',col.label,t(dir==='asc'?'sort_asc':'sort_desc'),t(nextDir==='asc'?'sort_asc':'sort_desc'))
      :t('sort_tip_idle',col.label,t(nextDir==='asc'?'sort_asc':'sort_desc'));
    return `<button type="button" class="col-sort${active?' active':''}" data-sort-table="${esc(sortScope)}" data-sort-key="${esc(col.key)}" data-sort-default="${def}" data-sort-dir="${dir}" aria-label="${esc(tip)}" title="${esc(tip)}"><span class="col-label">${esc(col.label)}</span>${sortTriSvg}</button>`;
  }).join('')}</div>`;
}
function progress(ratio,text){
  return `<span class="progress"><span class="track"><b style="width:${100*ratio}%"></b></span>${text}</span>`;
}
function heatStyle(rate){
  if(!rate||rate<16384)return '';
  const level=Math.min(1,Math.log10(rate/16384)/3);
  return ` style="background:rgb(var(--heat) / ${(0.08+level*0.24).toFixed(2)})"`;
}
function appRows(items,full=false){
  if(!items.length)return empty(data.tcp_error||t('chart_wait'));
  const max=Math.max(1,...items.map(a=>a.count));
  const noTraffic=Boolean(data.app_error);
  const cols=full?[
    {label:t('col_app'),key:'name',defaultDir:'asc'},
    {label:t('col_rx_rate'),key:'rate_rx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_tx_rate'),key:'rate_tx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_rx_sum'),key:'rx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_tx_sum'),key:'tx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_conns'),key:'count',defaultDir:'desc'}
  ]:[t('col_app'),t('col_rx_rate'),t('col_tx_rate'),t('col_conns')];
  const cls=full?'full':'';
  return tableHeader(cols,cls,full?'summary':'',full?effectiveSort('summary'):null)+items.map(a=>{
    const values=full?[a.rate.rx,a.rate.tx,a.session.rx,a.session.tx]:[a.rate.rx,a.rate.tx];
    const cells=values.map((n,i)=>`<span class="${i===0?'rx':i===1?'tx':''}${i<2&&!data.app_error&&n>=16384?' cell-heat':''}"${i<2&&!data.app_error?heatStyle(n):''}>${data.app_error?'—':format(n,i<2)}</span>`).join('');
    return `<button class="row ${cls} action" data-app="${esc(a.name)}">${appName(a.name)}${cells}
       ${full?'<span class="mono">'+a.count+'</span>':progress(a.count/max,a.count)}</button>`;
  }).join('');
}
function hostRows(items){
  if(!items.length)return empty(data.app_error||data.tcp_error||t('chart_wait'));
  const noTraffic=Boolean(data.app_error);
  const cols=[
    {label:t('col_host'),key:'ip',defaultDir:'asc'},
    {label:t('col_rx_rate'),key:'rate_rx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_tx_rate'),key:'rate_tx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_rx_sum'),key:'rx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_tx_sum'),key:'tx',defaultDir:'desc',disabled:noTraffic},
    {label:t('col_conns'),key:'count',defaultDir:'desc'}
  ];
  return tableHeader(cols,'full','hosts',effectiveSort('hosts'))+items.map(h=>{
    const values=[h.rate.rx,h.rate.tx,h.session.rx,h.session.tx];
    const cells=values.map((n,i)=>`<span class="${i===0||i===2?'rx':'tx'}${i<2&&!data.app_error&&n>=16384?' cell-heat':''}"${i<2&&!data.app_error?heatStyle(n):''}>${data.app_error?'—':format(n,i<2)}</span>`).join('');
    return `<button class="row full action" data-host="${esc(h.ip)}">${hostName(h.ip,h.apps)}${cells}<span class="mono">${h.count}</span></button>`;
  }).join('');
}
function sortUsageRows(items,isHost=false){
  const {key,dir}=tableSort.usage;
  const sign=dir==='asc'?1:-1;
  const cmpName=(a,b)=>isHost?compareIp(a.name,b.name):compareText(a.name,b.name);
  return [...items].sort((a,b)=>{
    if(key==='name')return sign*cmpName(a,b);
    const va=key==='rx'?a.rx:key==='tx'?a.tx:total(a);
    const vb=key==='rx'?b.rx:key==='tx'?b.tx:total(b);
    if(va!==vb)return sign*(va-vb);
    if(dir==='desc'){
      const tb=total(b)-total(a);
      if(tb)return tb;
    }
    return cmpName(a,b);
  });
}
function totalsTable(items,brief=false,isHost=false){
  if(!items?.length)return empty(t('chart_empty'));
  const allBytes=total(sum(items));
  const list=brief?items.slice(0,4):sortUsageRows(items,isHost);
  const cols=brief
    ?[isHost?t('col_host'):t('col_app'),t('col_rx'),t('col_tx'),t('col_share')]
    :[
      {label:isHost?t('col_host'):t('col_app'),key:'name',defaultDir:'asc'},
      {label:t('col_rx'),key:'rx',defaultDir:'desc'},
      {label:t('col_tx'),key:'tx',defaultDir:'desc'},
      {label:t('col_total'),key:'total',defaultDir:'desc'}
    ];
  const header=tableHeader(cols,'',brief?'':'usage',brief?null:tableSort.usage);
  return header+list.map(item=>{
    const ratio=total(item)/(allBytes||1);
    const cell=brief?progress(ratio,(100*ratio).toFixed(1)+'%'):'<span>'+format(total(item))+'</span>';
    const label=isHost?hostName(item.name):appName(item.name);
    return `<div class="row">${label}<span class="rx">${format(item.rx)}</span><span class="tx">${format(item.tx)}</span>${cell}</div>`;
  }).join('');
}
function ordered(items,sort,field='name'){
  const weight=a=>sort==='count'?a.count:sort==='rx'?a.session.rx:sort==='tx'?a.session.tx:sort==='sum'?total(a.session):sort==='speed'?total(a.rate):0;
  return [...items].sort((a,b)=>weight(b)-weight(a)||(sort==='name'?0:b.count-a.count)||compareText(a[field],b[field]));
}
function sortMetricRows(items,scope,field='name'){
  const {key,dir}=effectiveSort(scope);
  const sign=dir==='asc'?1:-1;
  const cmpLabel=(a,b)=>field==='ip'?compareIp(a[field],b[field]):compareText(a[field],b[field]);
  const val=(item,k)=>k==='rate_rx'?item.rate.rx:k==='rate_tx'?item.rate.tx:k==='rx'?item.session.rx:k==='tx'?item.session.tx:k==='count'?item.count:0;
  return [...items].sort((a,b)=>{
    if(key==='name'||key==='ip')return sign*cmpLabel(a,b);
    const diff=val(a,key)-val(b,key);
    if(diff)return sign*diff;
    if(dir==='desc'){
      if(key==='rate_rx'&&b.rate.tx!==a.rate.tx)return b.rate.tx-a.rate.tx;
      if(key==='rate_tx'&&b.rate.rx!==a.rate.rx)return b.rate.rx-a.rate.rx;
      if(key==='rx'&&b.session.tx!==a.session.tx)return b.session.tx-a.session.tx;
      if(key==='tx'&&b.session.rx!==a.session.rx)return b.session.rx-a.session.rx;
      if(key==='count'){
        const rt=total(b.rate)-total(a.rate);if(rt)return rt;
        const st=total(b.session)-total(a.session);if(st)return st;
      }
      if(b.count!==a.count)return b.count-a.count;
    }
    return cmpLabel(a,b);
  });
}
function sortSocketRows(items){
  const {key,dir}=tableSort.sockets;
  const sign=dir==='asc'?1:-1;
  return [...items].sort((a,b)=>{
    let diff=0;
    if(key==='pid')diff=a.pid-b.pid;
    else if(key==='local')diff=compareEndpoint(a.local,b.local);
    else if(key==='remote')diff=compareEndpoint(a.remote,b.remote);
    else diff=compareText(a.name,b.name);
    if(diff)return sign*diff;
    return compareText(a.name,b.name)||(a.pid-b.pid)||compareEndpoint(a.remote,b.remote);
  });
}
function sparkSvg(id){
  const list=(frozen?.samples||samples).slice(-32);
  const vals=list.map(p=>{const r=p.rates.get(id);return r?r.rx+r.tx:0;});
  const peak=Math.max(1024,...vals);
  const w=54,h=30;
  if(vals.length<2)return `<svg viewBox="0 0 ${w} ${h}" aria-hidden="true"><line x1="0" y1="${h-1}" x2="${w}" y2="${h-1}" stroke="var(--line)" stroke-width="1"/></svg>`;
  const pts=vals.map((v,i)=>`${(i/(vals.length-1)*w).toFixed(1)},${(h-2-(v/peak)*(h-5)).toFixed(1)}`).join(' ');
  return `<svg viewBox="0 0 ${w} ${h}" aria-hidden="true"><polygon points="0,${h} ${pts} ${w},${h}" fill="var(--chart)" fill-opacity="0.16"/><polyline points="${pts}" fill="none" stroke="var(--chart)" stroke-width="1.4" stroke-linejoin="round"/></svg>`;
}
function renderAdapterRail(frame,selected,title){
  const rail=$('adapterRail');
  if(!rail)return;
  const items=[{id:'',name:title,sub:`↓ ${format(frame.rate.rx,true)} · ↑ ${format(frame.rate.tx,true)}`},
    ...frame.links.map(l=>({id:l.id,name:l.name+(l.physical?'':' · 虚拟'),sub:`↓ ${format(l.rate.rx,true)} · ↑ ${format(l.rate.tx,true)}`}))];
  if($('railCount'))$('railCount').textContent=t('nic_count',frame.links.length);
  if($('activeAdapterName'))$('activeAdapterName').textContent=(items.find(x=>x.id===selected)||items[0]).name;
  ink(rail,items.map(it=>`<button class="rail-item" data-rail="${esc(it.id)}" aria-pressed="${String(it.id===selected)}">
    <span class="rail-meta"><span class="rail-name" title="${esc(it.name)}">${esc(it.name)}</span><span class="rail-sub">${esc(it.sub)}</span></span>
    <span class="rail-spark">${sparkSvg(it.id)}</span></button>`).join(''));
}
function live(){
  const frame=frozen?.frame||data;
  const physical=frame.links.some(l=>l.physical);
  const title=physical?t('phys_sum'):frame.links.length?t('virt_sum'):t('auto_sum');
  if(homeDays){renderHome();renderAdapterRail(frame,$('adapter').value,title);renderTimeline();draw();return;}
  const menu=$('adapter'),old=menu.value;
  ink(menu,`<option value="">${title}</option>`+frame.links.map(l=>`<option value="${esc(l.id)}">${esc(l.name)}${l.physical?'':' · Virtual'}</option>`).join(''));
  menu.value=frame.links.some(l=>l.id===old)?old:'';
  renderAdapterRail(frame,menu.value,title);
  const link=frame.links.find(a=>a.id===menu.value)||frame;
  const points=frozen?.samples||samples;
  const valid=frame.links.length && !frame.network_error && !points.at(-1)?.gap && (connected||frozen);
  $('down').innerHTML=format(valid?link.rate.rx:null,true,true);
  $('up').innerHTML=format(valid?link.rate.tx:null,true,true);
  $('updated').textContent=frozen?t('sb_frozen')+' · '+clock(frame.at):data.saved?t('sb_saved',clock(data.saved)):t('sb_wait_save');
  const first=frame.at-range*1000;
  const gapCount=points.filter((p,i)=>p.at>=first&&(p.gap&&p.seq!==1||i>0&&p.at-points[i-1].at>2400)).length;
  $('gapHint').hidden=!gapCount;
  $('gapHint').textContent=t('gap_hint');
  $('gapHint').title='斜线区域表示采样缺失或计数基线发生变化';
  const scope=menu.value?link.name:frame.links.filter(l=>l.physical===physical).map(l=>l.name).join('、');
  $('scope').title=scope;
  $('scope').textContent=scope||'—';
  $('session').textContent=`${t('m_since_start')}　↓ ${format(link.session.rx)}　↑ ${format(link.session.tx)}`;
  $('daily').innerHTML=format(total(data.today),false,true);
  $('daily').title=`${t('col_rx')} ${format(data.today.rx)}　${t('col_tx')} ${format(data.today.tx)}`;
  const away=data.away;
  $('awayLabel').textContent=away?t('m_away'):t('m_since_start');
  $('awayUsage').innerHTML=format(total(away||data.session),false,true);
  const amount=away||data.session;
  $('awayUsage').title=(away?stamp(away.from)+' - '+stamp(away.to):stamp(data.started))+
    `　${t('col_rx')} ${format(amount.rx)}　${t('col_tx')} ${format(amount.tx)}`;
  $('rankBy').querySelector('[value=away]').hidden=!away;
  if(!away&&$('rankBy').value==='away')$('rankBy').value='current';
  $('rankBy').querySelector('[value=chart]').textContent=t('rank_chart',range/60);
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
    const note=esc(profileName(e.detail));
    return `<li class="${e.warn?'warn':e.ok?'safe':''}"><time title="${stamp(e.at)}">${clock(e.at)}</time>${esc(e.title)}<small title="${note}">${note}</small></li>`;
  }).join(''));
}
function setFrozen(on){
  frozen=on&&data?{frame:data,samples:samples.slice()}:null;
  const glyph=`<i>${icon(frozen?'play':'pause')}</i>`;
  $('pause').innerHTML=glyph;
  if($('sbPause'))$('sbPause').innerHTML=glyph;
  $('pause').title=frozen?'恢复实时图表':'冻结图表，后台继续采集';
  $('pause').setAttribute('aria-label',$('pause').title);
  $('pause').setAttribute('aria-pressed',String(Boolean(frozen)));
  clearCursor();
  if(data){renderStatusBar();if(view==='live')live();}
}
function renderVitals(){
  if(!$('vitalRx'))return;
  $('vitalRx').textContent=format(data.rate.rx,true);
  $('vitalTx').textContent=format(data.rate.tx,true);
  $('vitalApps').textContent=String(data.apps.length);
  $('vitalHosts').textContent=String((data.hosts||[]).length);
  $('vitalTcpSub').textContent=t('v_tcp_sub',data.connections.length);
}
function renderStatusBar(){
  if(!$('sbVersion'))return;
  $('sbApps').textContent=t('sb_apps',data?.apps?.length||0);
  $('sbHosts').textContent=t('sb_hosts',data?.hosts?.length||0);
  $('sbConns').textContent=t('sb_conns',data?.connections?.length||0);
  $('sbSaved').textContent=data?.saved?t('sb_saved',clock(data.saved)):t('sb_wait_save');
  const liveEl=$('sbLive');
  liveEl.className='sb-dot'+(frozen||!connected?' paused':'');
  liveEl.textContent=frozen?t('sb_frozen'):connected?t('sb_live'):'● '+stateLabel(connection);
  $('sbMode').textContent=connected?modeLabel(data.mode):t('sb_offline');
}

function browse(){
  warning($('appWarning'),[data.tcp_error,data.app_error].filter(Boolean).join('。'));
  const term=$('search').value.trim().toLowerCase();
  const match=s=>String(s).toLowerCase().includes(term);
  const names=new Map(data.apps.flatMap(a=>a.pids.map(pid=>[pid,a.name])));
  const sockets=mode==='sockets',hosts=mode==='hosts';
  let items;
  if(sockets){
    items=sortSocketRows(data.connections.map(c=>({...c,name:names.get(c.pid)||'PID '+c.pid}))
      .filter(c=>[c.local,c.remote,c.pid,c.name].some(match)||(typeof geoMatchesTerm==='function'&&geoMatchesTerm(remoteHost(c.remote),term))));
  }else if(hosts){
    items=sortMetricRows((data.hosts||[]).filter(h=>match(h.ip)||(h.apps||[]).some(match)||(typeof geoMatchesTerm==='function'&&geoMatchesTerm(h.ip,term))),'hosts','ip');
  }else{
    const addresses=new Set(data.connections.filter(c=>match(c.local)||match(c.remote)).map(c=>c.pid));
    items=sortMetricRows(data.apps.filter(a=>match(a.name)||a.paths.some(match)||a.pids.some(p=>match(p)||addresses.has(p))),'summary');
  }
  renderVitals();
  const pages=Math.max(1,Math.ceil(items.length/perPage));
  page=Math.max(0,Math.min(page,pages-1));
  const rows=items.slice(page*perPage,(page+1)*perPage);
  const cell=(s,cls='')=>`<span class="${cls}" title="${esc(s)}">${esc(s)}</span>`;
  const remoteCell=r=>{
    const rip=remoteHost(r.remote);
    const info=typeof geoLookup==='function'?geoLookup(rip):null;
    const tag=info&&typeof geoTagHtml==='function'?geoTagHtml(info,true):'';
    const full=[info?geoCountryName(info):'',info&&!info.special?geoLocationText(info):'',r.remote].filter(Boolean).join(' · ');
    return `<span class="remote-cell mono" title="${esc(full)}">${tag}<span>${esc(r.remote)}</span></span>`;
  };
  const socketCols=[
    {label:t('col_app'),key:'name',defaultDir:'asc'},
    {label:t('col_pid'),key:'pid',defaultDir:'asc'},
    {label:t('col_local'),key:'local',defaultDir:'asc'},
    {label:t('col_remote'),key:'remote',defaultDir:'asc'},
    t('col_state')
  ];
  ink($('results'),!rows.length?empty(term?t('chart_empty'):t('chart_wait')):sockets?
    tableHeader(socketCols,'socket','sockets',tableSort.sockets)+
    rows.map(r=>`<button class="row socket action" data-app="${esc(r.name)}">${appName(r.name)}${cell(r.pid,'mono')}${cell(r.local,'mono')}${remoteCell(r)}<span class="conn-state"><b class="dot green"></b>${t('state_estab')}</span></button>`).join(''):
    hosts?hostRows(rows):appRows(rows,true));
  $('count').textContent=sockets?t('cnt_conns',items.length):hosts?t('cnt_hosts',items.length):t('cnt_apps',items.length);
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
  if(typeof activeHostDetailIp!=='undefined')activeHostDetailIp=ip;
  $('detailName').textContent=ip;
  if(!$('detail').open)$('detail').showModal();
  if(!host){
    $('detailBody').innerHTML=empty('该远端 IP 暂无本次会话记录');
    return;
  }
  const info=typeof geoLookup==='function'?geoLookup(ip):null;
  const loc=info&&typeof geoLocationText==='function'?geoLocationText(info):'';
  const geoRows=info?`<div class="line"><span>${esc(t('geo_country_lbl'))}</span><span class="geo-detail-val">${geoFlagHtml(info.code,Boolean(info.special))}<strong>${esc(geoCountryName(info))}</strong><small class="muted mono">${esc(info.code)}</small></span></div>`
    +(loc?`<div class="line"><span>${esc(t('geo_region_lbl'))}</span><span>${esc(loc)}</span></div>`:'')
    +(info.isp?`<div class="line"><span>${esc(t('geo_isp_lbl'))}</span><span>${esc(info.isp)}</span></div>`:'')
    +(Number.isFinite(info.lat)&&Number.isFinite(info.lon)?`<div class="line"><span>${esc(t('geo_coord_lbl'))}</span><span class="mono">${info.lat.toFixed(3)}, ${info.lon.toFixed(3)}</span></div>`:'')
    +(!info.special?`<div class="line"><b>${esc(t('nav_map'))}</b><button class="link" id="openHostMap">${esc(t('geo_open_map'))}</button></div>`:''):'';
  const names=new Map(data.apps.flatMap(a=>a.pids.map(pid=>[pid,a.name])));
  const conns=data.connections.filter(c=>remoteHost(c.remote)===ip);
  $('detailBody').innerHTML=`<p>最近活跃 ${stamp(host.last_at||data.at)} · 当前 TCP 连接 ${host.count} 条</p>
    ${geoRows}
    <div class="line"><span>实时速度</span><span><b class="rx">↓ ${data.app_error?'—':format(host.rate.rx,true)}</b>　<b class="tx">↑ ${data.app_error?'—':format(host.rate.tx,true)}</b></span></div>
    <div class="line"><span>本次会话累计</span><span><b class="rx">↓ ${data.app_error?'—':format(host.session.rx)}</b>　<b class="tx">↑ ${data.app_error?'—':format(host.session.tx)}</b></span></div>
    <div class="line"><b>历史记录</b><button class="link" id="openHostHistory">查看近 30 天该 IP 流量</button></div>
    <div class="line"><b>关联应用（${host.apps.length}）</b><span>${host.apps.length?host.apps.map(a=>`<button class="link" data-app="${esc(a)}">${esc(a)}</button>`).join('　'):'暂无'}</span></div>
    <div class="line"><b>当前 TCP 连接（${conns.length}）</b><button class="link" id="openHostSockets">筛选该 IP 连接</button></div>
    ${conns.slice(0,12).map(c=>`<div class="line"><span class="path">${esc(names.get(c.pid)||'PID '+c.pid)} · ${esc(c.local)}</span><span class="muted">↔</span><span class="path">${esc(c.remote)}</span></div>`).join('')||'<p>当前无活跃 TCP 连接（UDP 或已结束的会话流量仍已累计）。</p>'}`;
  if($('openHostMap'))$('openHostMap').onclick=()=>{
    $('detail').close();
    if(typeof focusCountryOnMap==='function')focusCountryOnMap(info.code);
  };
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
  if(typeof activeHostDetailIp!=='undefined')activeHostDetailIp='';
  if(view!=='apps')post('details:off');
};
function firewall(){
  ink($('profiles'),data.profile_error?empty(data.profile_error):data.profiles.map(p=>
    `<div class="profile"><i>${icon('shield')}</i>${esc(profileName(p.name))}<span class="${p.enabled?'safe':'danger'}">${p.enabled?t('fw_on'):t('fw_off')}</span></div>`).join(''));
  ink($('rules'),data.rule_error?empty(data.rule_error):data.blocked.map(p=>
    `<div class="event"><span class="path">${esc(p)}</span>${ruleButton(p,true)}</div>`).join('')||empty(t('chart_empty')));
}

function render(){
  renderStatusBar();
  if(view==='prefs')diagnostics();
  if(!data)return;
  warning($('errors'),[data.network_error,data.storage_error&&('保存失败 · '+data.storage_error),data.setting_error].filter(Boolean).join('　'));
  if(view==='live')live();
  if(view==='apps')browse();
  if(view==='map'&&typeof renderMap==='function')renderMap();
  if(view==='guard')firewall();
  if(view==='usage')draw();
  $('badge').hidden=!data.alerts.some(a=>a.at>lastRead);
}
window.serviceStatus=(state,message)=>{
  connection=state;
  connected=false;
  $('status').textContent=stateLabel(state);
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
  if(frame.geo&&typeof mergeGeo==='function')mergeGeo(frame.geo);
  if(reconnect){
    $('pause').disabled=$('liveUnit').disabled=false;
    loadRank();
  }
  if(frame.notice)toast(frame.notice);
  $('offline').hidden=true;
  $('status').className='status on';
  $('status').textContent=frame.mode==='service'?t('st_connected'):frame.mode==='smoke'?t('mode_smoke'):t('mode_portable');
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
  syncSettings(reconnect);
  if(newInstance)setFrozen(false);
  if(reconnect&&view==='apps')post('details:on');
  if(pendingApp&&$('detail').open)showSnapshot(pendingApp);
  if(view==='usage'&&(reconnect||changed))loadUsage(true);
  if(view==='map'&&(reconnect||changed)&&typeof loadMapHistory==='function'&&typeof mapPeriod!=='undefined'&&mapPeriod!=='live')loadMapHistory(true);
  if(view==='guard'&&(reconnect||changed))loadEvents(true);
  if(view==='live'&&(reconnect||changed)){loadRank();loadHome(true);}
  render();
};
setInterval(()=>{
  if(connected&&Date.now()-lastFrame>5500)window.serviceStatus('reconnecting','采样延迟，正在等待服务恢复');
},2000);

$('pause').onclick=()=>setFrozen(!frozen);
if($('sbPause'))$('sbPause').onclick=()=>setFrozen(!frozen);
if($('winPin'))$('winPin').onclick=()=>post('win:pin');
if($('winMin'))$('winMin').onclick=()=>post('win:min');
if($('winMax'))$('winMax').onclick=()=>post('win:max');
if($('winClose'))$('winClose').onclick=()=>post('win:close');
if($('titlebar')){
  $('titlebar').onmousedown=e=>{
    if(e.button!==0||e.target.closest('button,input,label,select,a'))return;
    if(e.detail===2)post('win:max');
    else post('win:drag');
  };
}
window.windowState=state=>{
  if($('winMax')){
    $('winMax').innerHTML=`<i>${icon(state.maximized?'wrestore':'wmax')}</i>`;
    $('winMax').title=state.maximized?t('win_restore'):t('win_max');
  }
  if($('winPin')){
    $('winPin').setAttribute('aria-pressed',String(Boolean(state.pinned)));
    $('winPin').title=state.pinned?t('win_unpin'):t('win_pin');
  }
};
if($('quickSearch')){
  $('quickSearch').oninput=()=>{
    const q=$('quickSearch').value;
    $('search').value=q;page=0;
    if(q.trim()&&view!=='apps')go('apps');
    else if(data&&view==='apps')browse();
  };
}
if($('themeToggle')){
  $('themeToggle').onclick=()=>{
    const dark=document.documentElement.classList.contains('dark');
    $('theme').value=dark?'light':'dark';
    applyTheme();savePrefs();
  };
}
let prefSec='sec-display';
function setPrefSection(id){
  if(!$(id))return;
  prefSec=id;
  if(view==='prefs'&&id==='sec-update')$('updateNotice').hidden=true;
  all('[data-pref-sec]').forEach(b=>b.setAttribute('aria-current',String(b.dataset.prefSec===prefSec)));
  all('#prefs .pref-group').forEach(g=>g.hidden=g.id!==prefSec);
  document.querySelector('.workspace')?.scrollTo(0,0);
}
all('[data-pref-sec]').forEach(btn=>btn.onclick=()=>setPrefSection(btn.dataset.prefSec));
setPrefSection(prefSec);
function bindScrollReveal(el){
  if(!el)return;
  let timer;
  el.addEventListener('scroll',()=>{
    el.classList.add('is-scrolling');
    clearTimeout(timer);
    timer=setTimeout(()=>el.classList.remove('is-scrolling'),850);
  },{passive:true});
}
bindScrollReveal(document.querySelector('.workspace'));
all('.dialog-body,.update-notes,.map-rank-list').forEach(bindScrollReveal);
function showUpdates(){
  setPrefSection('sec-update');
  go('prefs');
  $('updateTitle').focus({preventScroll:true});
}
$('sbVersion').onclick=()=>{
  showUpdates();
  if(updateInfo.status==='idle'&&data?.mode!=='smoke')post('update:check');
};
$('viewUpdate').onclick=showUpdates;
$('dismissUpdate').onclick=()=>{
  $('updateNotice').hidden=true;
  $('sbVersion').focus({preventScroll:true});
};
document.addEventListener('keydown',e=>{
  if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='f'){
    e.preventDefault();
    const target=view==='apps'?$('search'):view==='usage'?$('appSearch'):view==='guard'?$('eventSearch'):view==='ai'?$('aiQuestion'):$('quickSearch');
    target?.focus();target?.select?.();
  }
});
$('adapter').onchange=()=>{if(data){if(homeDays){home=null;loadHome();}live();}};
$('rankBy').onchange=()=>{if(data){loadRank();live();}};
$('firewall').onclick=()=>post('firewall');
$('monitor').onclick=()=>post('monitor');
$('refresh').onclick=()=>{post('refresh');loadEvents();toast('正在刷新防火墙状态');};
$('search').oninput=()=>{page=0;if(data)browse();};
$('prev').onclick=()=>{if(data){page--;browse();}};
$('next').onclick=()=>{if(data){page++;browse();}};
all('[data-view],[data-go]').forEach(b=>b.onclick=()=>{
  if(b.dataset.prefTarget)setPrefSection(b.dataset.prefTarget);
  go(b.dataset.view||b.dataset.go);
});
all('[data-close]').forEach(b=>b.onclick=()=>b.closest('dialog').close());
all('[data-mode]').forEach(b=>b.onclick=()=>setMode(b.dataset.mode));
all('[data-span]').forEach(b=>b.onclick=()=>{
  range=Number(b.dataset.span);pick('span',b);clearCursor();loadRank();
  if(data)live();
});
document.addEventListener('click',event=>{
  const sortBtn=event.target.closest('[data-sort-key]');
  if(sortBtn){
    const scope=sortBtn.dataset.sortTable;
    const key=sortBtn.dataset.sortKey;
    const def=sortBtn.dataset.sortDefault||'desc';
    if(scope&&tableSort[scope]){
      const cur=effectiveSort(scope);
      tableSort[scope]=cur.key===key?{key,dir:cur.dir==='desc'?'asc':'desc'}:{key,dir:def};
      if(scope==='usage'){
        if(typeof renderUsageTable==='function')renderUsageTable();
      }else{
        page=0;
        if(data)browse();
      }
    }
    return;
  }
  const rail=event.target.closest('[data-rail]');
  if(rail){
    $('adapter').value=rail.dataset.rail;
    $('adapter').onchange();
    return;
  }
  const app=event.target.closest('[data-app]'),host=event.target.closest('[data-host]'),rule=event.target.closest('[data-rule]');
  if(!connected&&(app||host||rule))return toast('请先连接采集服务');
  if(app)showApp(app.dataset.app);
  if(host)showHost(host.dataset.host);
  if(rule){
    if($('detail').open)$('detail').close();
    request('rule',[rule.dataset.rule,rule.dataset.block==='true']);
  }
});
