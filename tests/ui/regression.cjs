const {JSDOM}=require('jsdom');
const assert=require('node:assert/strict');
const fs=require('node:fs'), path=require('node:path');
const repo=process.argv[2]||path.resolve(__dirname,'../..');
const dir=path.join(repo,'ui');
const code=['i18n.js','world-map-data.js','app.js','charts.js','map.js','ai.js','reports.js'].map(f=>fs.readFileSync(path.join(dir,f),'utf8')).join('\n');
const html=fs.readFileSync(path.join(dir,'index.html'),'utf8').replace('/*STYLE*/','').replace('/*SCRIPT*/',code);
const messages=[],errors=[];
const {VirtualConsole}=require('jsdom');
const vc=new VirtualConsole();vc.on('jsdomError',e=>errors.push(e));
const dom=new JSDOM(html,{runScripts:'dangerously',virtualConsole:vc,pretendToBeVisual:true,beforeParse(w){
  w.ipc={postMessage:s=>messages.push(s)};
  w.scrollTo=()=>{};
  w.matchMedia=()=>({matches:false,addEventListener:()=>{}});
  w.Path2D=class{lineTo(){}closePath(){}};
  Object.defineProperties(w.HTMLElement.prototype,{clientWidth:{get(){return 900}},clientHeight:{get(){return 300}}});
  const noop=()=>{};
  w.HTMLCanvasElement.prototype.getContext=()=>new Proxy({createLinearGradient:()=>({addColorStop:noop})},{get:(o,k)=>o[k]||noop});
}});
const w=dom.window,d=w.document,$=id=>d.getElementById(id), click=s=>d.querySelector(s).click();
const zero={rx:0,tx:0}, now=Date.now(),frame={instance:'fixture',revision:0,seq:1,at:now,started:now-3600000,saved:now,mode:'smoke',
 links:[{id:'nic-1',name:'网卡一',physical:true,rate:zero,session:zero}],rate:zero,session:zero,today:zero,
 prefs:{theme:'auto',read:0},settings:{bits:false,limit:5},retention:{minutes:30,hours:365,days:1095,events:90},alerts:[],apps:[],connections:[],profiles:[],blocked:[],samples:[],legacy:false};
w.receive(frame);
const query=()=>JSON.parse(messages.filter(s=>s.startsWith('query:')).at(-1).slice(6));
const answer=(q,n=1024)=>{const at=+new Date(q.from+'T00:00'); w.queryResult(q.id,{buckets:[{at,end:at+86400000,label:q.from,rx:n,tx:0,covered_ms:60000}],apps:[],total:{rx:n,tx:0},granularity:'day',covered_ms:60000,app_ms:0,lost:0,more:false,adapters:['nic-1','historic'],legacy:false},null)};
try{
  assert.equal(errors.length,0,errors.map(e=>e.message).join(';'));
  click('[data-home="365"]');const year=query();assert.equal((Date.parse(year.to)-Date.parse(year.from))/86400000,364);
  answer(year,1024);assert.equal(w.eval('historyIntervals(home.result,home.query).length'),365);assert.equal(w.eval('historyIntervals(home.result,home.query).filter(b=>!b.present).length'),364);
  click('[data-home="7"]');const week=query();assert.equal((Date.parse(week.to)-Date.parse(week.from))/86400000,6);
  answer(year,4096);assert.equal($('homeRx').textContent,'—','old response ignored');
  answer(week,1024);assert.match($('homeRx').textContent,/1\.00 KiB/);assert.equal($('homeMetrics').hidden,false);
  assert.equal($('liveMetrics').hidden,true);assert.equal($('pause').hidden,true);assert.equal($('adapter').options.length,3);
  $('adapter').value='historic';$('adapter').onchange();const adapter=query();assert.equal(adapter.adapter,'historic');answer(adapter,2048);assert.match($('homeRx').textContent,/2\.00 KiB/);assert.match($('leaders').textContent,/单网卡/);
  click('#homeDetails');const details=query();assert.equal(details.adapter,'historic');assert.equal(details.from,week.from);assert.equal($('usage').hidden,false);
  click('[data-view="live"]');const restored=query();answer(restored);click('[data-home="0"]');assert.equal($('liveMetrics').hidden,false);assert.equal($('homeMetrics').hidden,true);
  click('[data-home="-60"]');const hour=query();assert.equal(hour.end_ms-hour.start_ms,3600000);
  click('[data-home="-1440"]');const day=query();assert.equal(day.end_ms-day.start_ms,86400000);
  click('#homeDetails');const rolling=query();assert.equal(rolling.start_ms,day.start_ms);assert.equal(rolling.end_ms,day.end_ms);
  click('#settings');assert.ok(messages.includes('startup:get'));
  assert.equal($('sec-display').hidden,false);assert.equal($('sec-startup').hidden,true);
  click('[data-pref-sec="sec-startup"]');
  assert.equal($('sec-startup').hidden,false);assert.equal($('sec-display').hidden,true);
  w.startupState({available:true,enabled:false,silent:false});assert.equal($('silentStart').disabled,true);
  $('autoStart').click();assert.equal($('silentStart').disabled,false);$('silentStart').click();$('saveStartup').click();assert.ok(messages.includes('startup:set:[true,true]'));
  w.startupState({available:true,enabled:true,silent:true});assert.equal($('saveStartup').disabled,false);$('autoStart').click();$('saveStartup').click();assert.ok(messages.includes('startup:set:[false,false]'));
  click('#status');assert.equal($('sec-service').hidden,false);assert.equal($('sec-startup').hidden,true);
  click('#sbVersion');assert.equal($('sec-update').hidden,false);assert.equal($('sec-service').hidden,true);
  click('[data-pref-sec="sec-display"]');assert.equal($('sec-display').hidden,false);
  $('closeAction').value='tray';$('closeAction').onchange();assert.ok(messages.some(m=>m.startsWith('prefs:')&&m.includes('"close_to_tray":true')));
  // The actual icon rendering must use only a bounded PNG URI. A missing,
  // unsafe, inherited or oversized value must keep the first letter.
  const iconApp={name:'Example.exe',rate:{rx:1,tx:2},session:{rx:1,tx:2},pids:[1],paths:[],count:1};
  const png='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aC9sAAAAASUVORK5CYII=';
  const next={...frame,seq:2,apps:[iconApp],icons:{'example.exe':png}};
  w.receive(next);click('[data-view="apps"]');
  assert.equal($('results').querySelector('img.app-icon').getAttribute('src'),png);
  const noRepeat={...next,seq:3};delete noRepeat.icons;w.receive(noRepeat);
  assert.ok($('results').querySelector('img.app-icon'),'unchanged cache survives frame without icon field');
  w.receive({...next,seq:4,icons:{'example.exe':'https://example.invalid/icon.png'}});
  assert.equal($('results').querySelector('img.app-icon'),null);
  assert.ok($('results').querySelector('.mark'));
  w.receive({...next,seq:5,icons:{'example.exe':'data:image/png;base64,'+'A'.repeat(6000)}});
  assert.equal($('results').querySelector('img.app-icon'),null);
  // Remote IP (hosts) live view, GeoIP country badge before IP, World Map, and historical query switching.
  w.receive({...next,seq:6,
    apps:[
      {name:'Alpha.exe',rate:{rx:100,tx:900},session:{rx:5000,tx:200},pids:[30],paths:[],count:2},
      {name:'Beta.exe',rate:{rx:800,tx:100},session:{rx:1000,tx:4000},pids:[10],paths:[],count:9},
      {name:'Gamma.exe',rate:{rx:400,tx:500},session:{rx:9000,tx:1000},pids:[20],paths:[],count:5}
    ],
    connections:[
      {pid:30,local:'192.168.1.2:5000',remote:'93.184.216.34:443'},
      {pid:10,local:'192.168.1.2:5001',remote:'10.0.0.5:80'},
      {pid:20,local:'192.168.1.2:4999',remote:'192.168.0.103:22'}
    ],
    hosts:[
      {ip:'93.184.216.34',count:2,apps:['Alpha.exe'],rate:{rx:2048,tx:512},session:{rx:8192,tx:4096},last_at:now},
      {ip:'192.168.0.103',count:1,apps:['Gamma.exe'],rate:{rx:100,tx:9000},session:{rx:500,tx:20000},last_at:now},
      {ip:'10.0.0.5',count:5,apps:['Beta.exe'],rate:{rx:500,tx:50},session:{rx:9000,tx:100},last_at:now}
    ],
    geo:{
      '93.184.216.34':{code:'US',zh:'美国',en:'United States',region:'California',city:'Los Angeles',isp:'Edgecast',lat:34.05,lon:-118.24},
      '192.168.0.103':{code:'LAN',zh:'内网',en:'LAN',region:'局域网私有地址',special:true},
      '10.0.0.5':{code:'LAN',zh:'内网',en:'LAN',region:'局域网私有地址',special:true}
    }
  });
  // Sortable column headers on Apps (summary), Remote IPs (hosts), TCP Connections (sockets), and Usage tables.
  assert.equal($('sort'),null,'legacy sort dropdown removed');
  const appOrder=()=>[...$('results').querySelectorAll('button.action[data-app]')].map(el=>el.dataset.app);
  const hostOrder=()=>[...$('results').querySelectorAll('button.action[data-host]')].map(el=>el.dataset.host);
  assert.deepEqual(appOrder(),['Beta.exe','Gamma.exe','Alpha.exe'],'default sort by rate_rx desc');
  assert.equal($('results').querySelector('[data-sort-key="rate_rx"]').dataset.sortDir,'desc');
  click('#results [data-sort-key="rate_rx"]');
  assert.deepEqual(appOrder(),['Alpha.exe','Gamma.exe','Beta.exe'],'toggle rate_rx to asc');
  assert.equal($('results').querySelector('[data-sort-key="rate_rx"]').dataset.sortDir,'asc');
  click('#results [data-sort-key="rate_tx"]');
  assert.deepEqual(appOrder(),['Alpha.exe','Gamma.exe','Beta.exe'],'sort by rate_tx desc');
  click('#results [data-sort-key="rx"]');
  assert.deepEqual(appOrder(),['Gamma.exe','Alpha.exe','Beta.exe'],'sort by session rx desc');
  click('#results [data-sort-key="tx"]');
  assert.deepEqual(appOrder(),['Beta.exe','Gamma.exe','Alpha.exe'],'sort by session tx desc');
  click('#results [data-sort-key="count"]');
  assert.deepEqual(appOrder(),['Beta.exe','Gamma.exe','Alpha.exe'],'sort by count desc');
  click('#results [data-sort-key="name"]');
  assert.deepEqual(appOrder(),['Alpha.exe','Beta.exe','Gamma.exe'],'sort by name asc');
  click('#results [data-sort-key="name"]');
  assert.deepEqual(appOrder(),['Gamma.exe','Beta.exe','Alpha.exe'],'toggle name to desc');

  click('[data-mode="hosts"]');
  assert.match($('results').textContent,/美国.*93\.184\.216\.34/);
  assert.match($('results').textContent,/内网.*192\.168\.0\.103/);
  assert.match($('count').textContent,/3 个远端 IP/);
  assert.deepEqual(hostOrder(),['93.184.216.34','10.0.0.5','192.168.0.103'],'hosts default rate_rx desc');
  click('#results [data-sort-key="ip"]');
  assert.deepEqual(hostOrder(),['10.0.0.5','93.184.216.34','192.168.0.103'],'hosts ip numeric asc');
  click('#results [data-sort-key="ip"]');
  assert.deepEqual(hostOrder(),['192.168.0.103','93.184.216.34','10.0.0.5'],'hosts ip numeric desc');
  click('#results [data-sort-key="rate_tx"]');
  assert.deepEqual(hostOrder(),['192.168.0.103','93.184.216.34','10.0.0.5'],'hosts rate_tx desc');

  click('[data-mode="sockets"]');
  assert.deepEqual(appOrder(),['Alpha.exe','Beta.exe','Gamma.exe'],'sockets default name asc');
  click('#results [data-sort-key="pid"]');
  assert.deepEqual(appOrder(),['Beta.exe','Gamma.exe','Alpha.exe'],'sockets pid asc');
  click('#results [data-sort-key="pid"]');
  assert.deepEqual(appOrder(),['Alpha.exe','Gamma.exe','Beta.exe'],'sockets pid desc');
  click('#results [data-sort-key="remote"]');
  assert.deepEqual(appOrder(),['Beta.exe','Alpha.exe','Gamma.exe'],'sockets remote ip asc');

  click('[data-view="map"]');
  assert.equal($('map').hidden,false);
  assert.equal($('mapVitalCountries').textContent,'1');
  assert.equal($('mapVitalSpecial').textContent,'2');
  assert.match($('mapRankList').textContent,/美国/);
  click('[data-view="usage"]');click('[data-kind="hosts"]');
  const hostQ=query();assert.equal(hostQ.kind,'hosts');
  w.queryResult(hostQ.id,{buckets:[],apps:[],hosts:[{name:'93.184.216.34',rx:8192,tx:4096},{name:'10.0.0.5',rx:100,tx:9000}],total:{rx:8292,tx:13096},granularity:'day',covered_ms:60000,app_ms:60000,lost:0,more:false,adapters:['nic-1'],legacy:false},null);
  assert.match($('historyApps').textContent,/美国.*93\.184\.216\.34/);
  const usageOrder=()=>[...$('historyApps').querySelectorAll('.row:not(.labels) strong')].map(el=>el.textContent);
  assert.deepEqual(usageOrder(),['93.184.216.34','10.0.0.5'],'usage default total desc');
  click('#historyApps [data-sort-key="tx"]');
  assert.deepEqual(usageOrder(),['10.0.0.5','93.184.216.34'],'usage sort tx desc');
  click('#historyApps [data-sort-key="tx"]');
  assert.deepEqual(usageOrder(),['93.184.216.34','10.0.0.5'],'usage sort tx asc');

  // AI settings (OpenAI-compatible URL, model, key) and AI analysis quick/custom ranges.
  click('#settings');click('[data-pref-sec="sec-ai"]');
  assert.equal($('sec-ai').hidden,false);
  click('.ai-preset[data-model="deepseek-chat"]');
  assert.equal($('aiUrl').value,'https://api.deepseek.com/v1');
  assert.equal($('aiModel').value,'deepseek-chat');
  $('aiKey').value='sk-demo-1234567890';$('aiKey').oninput();
  click('#aiSave');
  const savedAi=JSON.parse(messages.filter(s=>s.startsWith('ai:save:')).at(-1).slice('ai:save:'.length));
  assert.equal(savedAi.url,'https://api.deepseek.com/v1');
  assert.equal(savedAi.model,'deepseek-chat');
  assert.equal(savedAi.key,'sk-demo-1234567890');
  w.aiConfig({url:'https://api.deepseek.com/v1',model:'deepseek-chat',temperature:null,has_key:true,key_hint:'sk-••••7890',key_error:null,configured:true});
  assert.equal($('aiKey').value,'','sealed key never echoed into input value');
  assert.match($('aiKey').placeholder,/sk-••••7890/);
  assert.equal($('aiClearKey').hidden,false);

  click('[data-view="ai"]');
  assert.equal($('ai').hidden,false);
  assert.equal($('aiSetupWarn').hidden,true);
  for(const mins of [30,60,1440,10080,43200]){
    click(`#aiPeriod [data-ai-min="${mins}"]`);
    $('aiQuestion').value='检查后台上传';
    click('#aiRun');
    const runReq=JSON.parse(messages.filter(s=>s.startsWith('ai:run:')).at(-1).slice('ai:run:'.length));
    assert.equal(runReq.end_ms-runReq.start_ms,mins*60000,`ai quick range ${mins}m`);
    assert.equal(runReq.question,'检查后台上传');
  }
  click('#aiPeriod [data-ai-min="0"]');
  assert.equal($('aiRange').hidden,false);
  $('aiFrom').value='2026-12-20T08:00';
  $('aiTo').value='2026-12-20T20:30';
  click('#aiRun');
  const customRun=JSON.parse(messages.filter(s=>s.startsWith('ai:run:')).at(-1).slice('ai:run:'.length));
  assert.equal(customRun.end_ms-customRun.start_ms,12.5*3600*1000,'ai custom datetime range');
  w.aiState({
    status:'done',
    text:'## 总体概况\n- **chrome.exe** 下载 `1.2 GiB`\n<script>window.__xss=1</script>',
    error:'',
    start_ms:customRun.start_ms,
    end_ms:customRun.end_ms,
    model:'deepseek-chat',
    started:1000,
    finished:2500,
    usage:{total_tokens:321}
  });
  assert.equal(Boolean(w.__xss),false,'markdown escapes raw HTML');
  assert.match($('aiOutput').innerHTML,/<h3>总体概况<\/h3>/);
  assert.match($('aiOutput').innerHTML,/<strong>chrome\.exe<\/strong>/);
  assert.match($('aiMeta').textContent,/321 tokens/);

  assert.equal(errors.length,0,errors.map(e=>e.message).join(';'));
  console.log('PASS: homepage switch/range, out-of-order reply, historical adapter, detail transfer, return to live, startup opt-in/disable, icon cache/fallback/unsafe URI, column-header sorting, GeoIP country badges, world map & AI traffic analysis.');
}finally{w.close();}
