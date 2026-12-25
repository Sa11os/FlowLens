const {JSDOM}=require('jsdom');
const assert=require('node:assert/strict');
const fs=require('node:fs'), path=require('node:path');
const repo=process.argv[2]||path.resolve(__dirname,'../..');
const dir=path.join(repo,'ui');
const code=['i18n.js','world-map-data.js','app.js','charts.js','map.js','reports.js'].map(f=>fs.readFileSync(path.join(dir,f),'utf8')).join('\n');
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
  click('#settings');assert.ok(messages.includes('startup:get'));w.startupState({available:true,enabled:false,silent:false});assert.equal($('silentStart').disabled,true);
  $('autoStart').click();assert.equal($('silentStart').disabled,false);$('silentStart').click();$('saveStartup').click();assert.ok(messages.includes('startup:set:[true,true]'));
  w.startupState({available:true,enabled:true,silent:true});assert.equal($('saveStartup').disabled,false);$('autoStart').click();$('saveStartup').click();assert.ok(messages.includes('startup:set:[false,false]'));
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
    hosts:[
      {ip:'93.184.216.34',count:2,apps:['Example.exe'],rate:{rx:2048,tx:512},session:{rx:8192,tx:4096},last_at:now},
      {ip:'192.168.0.103',count:1,apps:['Example.exe'],rate:{rx:100,tx:50},session:{rx:500,tx:200},last_at:now}
    ],
    geo:{
      '93.184.216.34':{code:'US',zh:'美国',en:'United States',region:'California',city:'Los Angeles',isp:'Edgecast',lat:34.05,lon:-118.24},
      '192.168.0.103':{code:'LAN',zh:'内网',en:'LAN',region:'局域网私有地址',special:true}
    }
  });
  click('[data-mode="hosts"]');
  assert.match($('results').textContent,/美国.*93\.184\.216\.34/);
  assert.match($('results').textContent,/内网.*192\.168\.0\.103/);
  assert.match($('count').textContent,/2 个远端 IP/);
  click('[data-view="map"]');
  assert.equal($('map').hidden,false);
  assert.equal($('mapVitalCountries').textContent,'1');
  assert.equal($('mapVitalSpecial').textContent,'1');
  assert.match($('mapRankList').textContent,/美国/);
  click('[data-view="usage"]');click('[data-kind="hosts"]');
  const hostQ=query();assert.equal(hostQ.kind,'hosts');
  w.queryResult(hostQ.id,{buckets:[],apps:[],hosts:[{name:'93.184.216.34',rx:8192,tx:4096}],total:{rx:8192,tx:4096},granularity:'day',covered_ms:60000,app_ms:60000,lost:0,more:false,adapters:['nic-1'],legacy:false},null);
  assert.match($('historyApps').textContent,/美国.*93\.184\.216\.34/);
  assert.equal(errors.length,0,errors.map(e=>e.message).join(';'));
  console.log('PASS: homepage switch/range, out-of-order reply, historical adapter, detail transfer, return to live, startup opt-in/disable, icon cache/fallback/unsafe URI, GeoIP country badges & world map.');
}finally{w.close();}
