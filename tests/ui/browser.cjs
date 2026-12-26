const {chromium}=require('playwright');const fs=require('node:fs'),assert=require('node:assert/strict');
const path=require('node:path');const src=path.resolve(__dirname,'../../ui')+'/';
const html=fs.readFileSync(src+'index.html','utf8').replace('/*STYLE*/',fs.readFileSync(src+'style.css','utf8')).replace('/*SCRIPT*/',['i18n.js','world-map-data.js','app.js','charts.js','map.js','ai.js','reports.js'].map(x=>fs.readFileSync(src+x,'utf8')).join('\n')).replace('<title>FlowLens</title>','<title>FlowLens</title><script>window.messages=[];window.ipc={postMessage:s=>messages.push(s)};<\/script>');
(async()=>{
 const browser=await chromium.launch({executablePath:process.env.FLOWLENS_CHROMIUM||undefined,headless:true,args:['--disable-dev-shm-usage']});
 try{
 const page=await browser.newPage({viewport:{width:1190,height:790}});const errors=[];page.on('pageerror',e=>errors.push(e.message));
 await page.setContent(html);
 await page.evaluate(()=>{
   const zero={rx:0,tx:0},now=Date.now(), frame={instance:'fixture',revision:0,seq:1,at:now,started:now-3600000,saved:now,mode:'smoke',links:[{id:'nic-1',name:'网卡一',physical:true,rate:zero,session:zero}],rate:zero,session:zero,today:zero,prefs:{theme:'auto',read:0},settings:{bits:false,limit:5},retention:{minutes:30,hours:365,days:1095,events:90},alerts:[],apps:[],connections:[],profiles:[],blocked:[],samples:[],legacy:false};
   window.receive(frame);
   window.answerYear=()=>{
     const q=JSON.parse(messages.filter(s=>s.startsWith('query:')).at(-1).slice(6)),bins=[];
     for(let i=0;i<365;i++){const at=localDay(q.from,i);if(i%13!==0)bins.push({at,end:localDay(q.from,i+1),label:dayAt(at),rx:1e9*(1+Math.sin(i/9))*1.5,tx:1e8*(i%8+1),covered_ms:86400000});}
     window.queryResult(q.id,{buckets:bins,apps:[{name:'Example.exe',rx:1234567890,tx:1000000}],total:sum(bins),granularity:'day',covered_ms:bins.length*86400000,app_ms:0,lost:0,more:false,adapters:['nic-1'],legacy:false},null);
   };
 });
 await page.locator('[data-home="365"]').click();await page.evaluate(()=>answerYear());
 for(const size of [{width:1190,height:790},{width:830,height:600}]){
   await page.setViewportSize(size);await page.waitForTimeout(120);
   const layout=await page.evaluate(()=>({scroll:document.documentElement.scrollWidth,width:innerWidth,canvas:$('livePlot').querySelector('canvas').width,slots:historyIntervals(home.result,home.query).length,visible:!$('homeMetrics').hidden}));
   assert.ok(layout.scroll<=layout.width,JSON.stringify(layout));assert.ok(layout.canvas>320&&layout.slots===365&&layout.visible);
   if(process.env.FLOWLENS_BROWSER_ARTIFACTS){fs.mkdirSync(process.env.FLOWLENS_BROWSER_ARTIFACTS,{recursive:true});await page.screenshot({path:path.join(process.env.FLOWLENS_BROWSER_ARTIFACTS,'home-'+size.width+'.png'),fullPage:true});}
 }
 const box=await page.locator('#livePlot').boundingBox();await page.mouse.move(box.x+box.width*.35,box.y+50);await page.mouse.down();await page.mouse.move(box.x+box.width*.55,box.y+60);await page.mouse.up();
 assert.equal(await page.locator('#usage').isVisible(),true);const q=await page.evaluate(()=>JSON.parse(messages.filter(s=>s.startsWith('query:')).at(-1).slice(6)));
 assert.ok((Date.parse(q.to)-Date.parse(q.from))/86400000<364);
 assert.deepEqual(errors,[]);console.log('PASS: Chromium 1190x790 / 830x600 layout, 365 slots, drag drill-down and canvas rendering.');
 }finally{await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1});
