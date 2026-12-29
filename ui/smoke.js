// Hidden WebView2 with the isolated --smoke collector. No management commands.
(async()=>{
  const check=(ok,label)=>{if(!ok)throw new Error(label);};
  const click=selector=>document.querySelector(selector).click();
  const until=async(test,name)=>{
    const deadline=performance.now()+6500;
    while(!test()){
      if(performance.now()>deadline)throw new Error('timeout: '+name);
      await new Promise(resolve=>setTimeout(resolve,80));
    }
  };
  const fits=()=>{
    check(document.documentElement.scrollWidth<=innerWidth,view+' horizontal clipping');
    const ws=document.querySelector('.workspace');
    check(ws&&ws.scrollWidth<=ws.clientWidth+1,view+' workspace horizontal clipping');
  };
  try{
    await until(()=>data&&samples.length>=3&&data.saved>0,'sampler and initial SQLite commit');
    check(!data.storage_error,'SQLite writer');
    check(samples.every((p,i)=>i===0||p.seq>samples[i-1].seq),'sample deduplication');
    if(window.expectReopen){
      check(data.away&&data.away.to-data.away.from>=5000,'away duration');
      check(samples.some(p=>p.at===data.away.from)&&samples.some(p=>p.at===data.away.to),'ring boundaries');
      check(samples.filter(p=>p.at>data.away.from&&p.at<=data.away.to).length>=5,'background samples');
      check(data.saved>data.away.from,'commit during absence');
    }
    check($('livePlot').querySelector('canvas').width>320,'chart layout');
    click('[data-span="300"]');check(range===300,'time selector');
    click('#pause');check(frozen,'freeze');
    click('#pause');check(!frozen,'resume');
    if(data.links.length){
      $('adapter').selectedIndex=1;$('adapter').onchange();
      check($('adapter').value===data.links[0].id,'interface filter');
    }
    fits();
    $('adapter').value='';$('adapter').onchange();
    click('[data-home="365"]');
    await until(()=>home?.result&&home.query.from!==home.query.to,'home year report');
    check(historyIntervals(home.result,home.query).length===365,'year range intervals');
    check(!$('homeMetrics').hidden&&$('liveMetrics').hidden&&$('homeRx').textContent!=='—','historic metric separation');
    click('[data-home="7"]');
    await until(()=>home?.result&&historyIntervals(home.result,home.query).length===7,'home week report');
    click('[data-home="0"]');check(!homeDays&&!$('liveMetrics').hidden,'return to real-time');
    click('[data-view="apps"]');
    fits();
    const nameSort=$('results').querySelector('[data-sort-key="name"]');
    if(nameSort){
      nameSort.click();
      check($('results').querySelector('[data-sort-key="name"]').dataset.sortDir==='asc','header sort name asc');
      $('results').querySelector('[data-sort-key="name"]').click();
      check($('results').querySelector('[data-sort-key="name"]').dataset.sortDir==='desc','header sort name desc');
      $('results').querySelector('[data-sort-key="count"]').click();
      check($('results').querySelector('[data-sort-key="count"]').dataset.sortDir==='desc','header sort count desc');
      $('results').querySelector('[data-sort-key="count"]').click();
      check($('results').querySelector('[data-sort-key="count"]').dataset.sortDir==='asc','header sort count asc');
    }
    click('[data-mode="hosts"]');
    fits();
    click('[data-mode="summary"]');
    if(data.apps.some(app=>app.count>0))await until(()=>data.connections.length||data.tcp_error||data.apps.every(a=>!a.count),'local TCP detail');
    const tcpCount=data.connections.length;
    if(data.apps.length){
      click('#results [data-app]');check($('detail').open,'app details');
      click('#openSockets');check(mode==='sockets','filter by app');
    }else click('[data-mode="sockets"]');
    $('search').value='no-match-sentinel-55331';$('search').oninput();
    check(!$('results').querySelector('.action'),'search');
    click('[data-view="map"]');
    check(!$('map').hidden&&$('worldMapWrap').querySelector('canvas').width>320,'world map view');
    fits();
    click('[data-view="usage"]');
    await until(()=>report?.buckets?.length&&displayedQuery.from===displayedQuery.to,'today report');
    check($('pastPlot').clientWidth>320&&report.total.rx>=0,'history');
    fits();
    click('[data-days="30"]');
    await until(()=>displayedQuery&&displayedQuery.from!==displayedQuery.to&&report.granularity==='day','30 day report');
    check(historyIntervals(report,displayedQuery).length===30,'calendar intervals');
    click('[data-view="ai"]');
    check(!$('ai').hidden&&$('aiRange').hidden,'ai analysis view');
    for(const m of [30,60,1440,10080,43200]){
      click(`#aiPeriod [data-ai-min="${m}"]`);
      check($('aiRange').hidden&&$('aiRangeText').textContent.includes('~'),'ai quick period '+m);
    }
    click('#aiPeriod [data-ai-min="0"]');
    check(!$('aiRange').hidden&&$('aiFrom').value&&$('aiTo').value,'ai custom range');
    fits();
    click('[data-view="guard"]');
    await until(()=>!pending.has('events')&&$('events').children.length,'event query');
    check(!$('guard').hidden,'protection');
    fits();
    click('#settings');
    check(!$('prefs').hidden&&!$('sec-display').hidden&&$('sec-geoip').hidden,'prefs tabbed default');
    for(const sec of ['sec-geoip','sec-startup','sec-data','sec-service','sec-ai','sec-update','sec-display']){
      click(`[data-pref-sec="${sec}"]`);
      check(!$(sec).hidden&&all('#prefs .pref-group').filter(g=>!g.hidden).length===1,'prefs tab '+sec);
      fits();
    }
    check($('health').children.length&&$('keep-hours').valueAsNumber===data.retention.hours,'diagnostics');
    check($('updateCard')&&$('checkUpdate')&&$('sbVersion'),'update section');
    check($('geoCard')&&$('geoDlCity')&&$('geoOnline'),'geoip section');
    check($('aiCard')&&$('aiUrl')&&$('aiModel')&&$('aiKey')&&$('aiSave'),'ai settings section');
    check($('archiveCard')&&$('archiveEnabled')&&$('saveArchive'),'archive section');
    click('[data-view="live"]');
    // Exercise release notifications without contacting GitHub or handling an installer.
    const initialUpdate=updateInfo;
    check(initialUpdate.status==='idle'&&$('updateNotice').hidden,'isolated update defaults');
    check($('autoUpdate').checked===!window.expectReopen,'automatic update preference persisted');
    if(window.expectReopen)click('#autoUpdate');
    check($('sbVersionText').textContent==='v'+initialUpdate.current_version,'desktop version');
    const available={...initialUpdate,status:'available',release:{version:'99.1.0',notes:'Test <b>notes</b>',asset_url:'test'}};
    window.updateState(available,true);
    check(!$('updateNotice').hidden&&$('updateNoticeText').textContent.includes('99.1.0')&&!$('sbUpdateDot').hidden,'update notice');
    fits();
    click('#dismissUpdate');
    window.updateState(available,false);
    check($('updateNotice').hidden&&!$('updateNavBadge').hidden,'dismissed notice retains update badge');
    click('#sbVersion');
    check(view==='prefs'&&!$('sec-update').hidden&&!$('downloadUpdate').hidden,'status bar update access');
    check($('updateNotes').textContent===available.release.notes&&!$('updateNotes').children.length,'release notes as plain text');
    click('[data-view="live"]');
    window.updateState({...available,release:{version:'99.2.0'}},true);
    check(!$('updateNotice').hidden&&$('updateNoticeText').textContent.includes('99.2.0'),'next release notice');
    click('#viewUpdate');
    check(view==='prefs'&&!$('sec-update').hidden&&$('updateNotice').hidden&&$('downloadUpdate').hidden,'view release without installer');
    click('[data-view="live"]');
    window.updateState({...initialUpdate,status:'up_to_date'},false);
    check($('updateNotice').hidden&&$('updateNavBadge').hidden&&$('sbUpdateDot').hidden,'no update');
    window.updateState(initialUpdate);
    click('#autoUpdate');
    window.updateState(available,true);
    check($('updateNotice').hidden,'disabled update notification');
    window.updateState(initialUpdate);
    post('check:ok '+JSON.stringify({links:data.links.length,physical:data.links.filter(l=>l.physical).length,
      traffic:total(data.session)>0,etw:!data.app_error,apps:data.apps.length,activeTcp:tcpCount,awayMs:data.away?data.away.to-data.away.from:0,
      profiles:data.profiles.length,firewall:data.profile_error,ruleRead:data.rule_error,tcp:data.tcp_error,
      samples:samples.length,saved:data.saved,viewport:[innerWidth,innerHeight],height:document.documentElement.scrollHeight}));
  }catch(e){window.ipc.postMessage('check:error '+String(e)+' '+e.stack);}
})();
