// AI Traffic Analysis view & OpenAI-compatible model settings.
let aiCfg={url:'',model:'',temperature:null,has_key:false,key_hint:'',key_error:null,configured:false};
let aiSt={status:'idle',text:'',error:'',start_ms:0,end_ms:0,model:'',question:'',started:0,finished:0,reasoning:0,usage:null,finish:''};
let aiMinutes=60,aiClearKeyFlag=false,aiTesting=false,aiFetchingModels=false,aiCfgDirty=false;

function aiDtValue(ms){
  const d=new Date(ms);
  return ymd(d)+'T'+String(d.getHours()).padStart(2,'0')+':'+String(d.getMinutes()).padStart(2,'0');
}
function aiNowMs(){
  return data?.at||Date.now();
}
function resolveAiRange(){
  const now=aiNowMs();
  if(aiMinutes>0){
    return {start_ms:now-aiMinutes*60000,end_ms:now};
  }
  const s=Date.parse($('aiFrom')?.value||'');
  const e=Date.parse($('aiTo')?.value||'');
  if(!Number.isFinite(s)||!Number.isFinite(e)||s<=0)return null;
  const end_ms=e===s?e+60000:e;
  if(end_ms<=s)return null;
  return {start_ms:s,end_ms};
}
function updateAiRangeHint(){
  const el=$('aiRangeText');
  if(!el)return;
  const r=resolveAiRange();
  el.textContent=r?`${stamp(r.start_ms).slice(0,16)} ~ ${stamp(r.end_ms).slice(0,16)}`:'';
}
function setAiPeriod(min,customRange=null){
  aiMinutes=min;
  const btn=document.querySelector(`#aiPeriod [data-ai-min="${min}"]`);
  if(btn)pick('aiPeriod',btn);
  if($('aiRange'))$('aiRange').hidden=min!==0;
  if(min===0){
    const now=aiNowMs();
    const start=customRange?.start_ms??(now-3600000);
    const end=customRange?.end_ms??now;
    if($('aiFrom')&&(customRange||!$('aiFrom').value))$('aiFrom').value=aiDtValue(start);
    if($('aiTo')&&(customRange||!$('aiTo').value))$('aiTo').value=aiDtValue(end);
  }
  updateAiRangeHint();
}
function openAiForRange(startMs,endMs){
  if(!Number.isFinite(startMs)||!Number.isFinite(endMs)||endMs<=startMs)return;
  setAiPeriod(0,{start_ms:startMs,end_ms:endMs});
  go('ai');
}

function aiInlineMd(raw){
  const parts=String(raw).split(/(`[^`]+`)/g);
  return parts.map(seg=>{
    if(seg.length>=2&&seg.startsWith('`')&&seg.endsWith('`')){
      return `<code>${esc(seg.slice(1,-1))}</code>`;
    }
    return esc(seg)
      .replace(/\*\*([^*]+)\*\*/g,'<strong>$1</strong>')
      .replace(/__([^_]+)__/g,'<strong>$1</strong>');
  }).join('');
}
function renderMarkdownSafe(md){
  const lines=String(md||'').replace(/\r\n/g,'\n').split('\n');
  const out=[];
  let i=0;
  while(i<lines.length){
    const line=lines[i];
    const trimmed=line.trim();
    if(!trimmed){i++;continue;}
    if(trimmed.startsWith('```')){
      const code=[];i++;
      while(i<lines.length&&!lines[i].trim().startsWith('```')){
        code.push(lines[i]);i++;
      }
      if(i<lines.length)i++;
      out.push(`<pre class="ai-code"><code>${esc(code.join('\n'))}</code></pre>`);
      continue;
    }
    const h=/^(#{1,4})\s+(.+)$/.exec(trimmed);
    if(h){
      const tag=h[1].length<=2?'h3':'h4';
      out.push(`<${tag}>${aiInlineMd(h[2])}</${tag}>`);
      i++;continue;
    }
    if(/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)){
      out.push('<hr>');i++;continue;
    }
    if(trimmed.includes('|')&&i+1<lines.length&&/^\s*\|?[\s:-]+\|[\s|:-]*$/.test(lines[i+1])){
      const splitRow=r=>{
        let s=r.trim();
        if(s.startsWith('|'))s=s.slice(1);
        if(s.endsWith('|'))s=s.slice(0,-1);
        return s.split('|').map(c=>c.trim());
      };
      const head=splitRow(trimmed);
      i+=2;
      const body=[];
      while(i<lines.length&&lines[i].trim()&&lines[i].includes('|')){
        body.push(splitRow(lines[i]));i++;
      }
      out.push(`<div class="ai-table-wrap"><table class="ai-table"><thead><tr>${head.map(c=>`<th>${aiInlineMd(c)}</th>`).join('')}</tr></thead><tbody>${body.map(r=>`<tr>${head.map((_,idx)=>`<td>${aiInlineMd(r[idx]||'')}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`);
      continue;
    }
    if(/^\s*[-*+]\s+/.test(line)){
      const items=[];
      while(i<lines.length&&/^\s*[-*+]\s+/.test(lines[i])){
        items.push(lines[i].replace(/^\s*[-*+]\s+/,''));i++;
      }
      out.push(`<ul>${items.map(it=>`<li>${aiInlineMd(it)}</li>`).join('')}</ul>`);
      continue;
    }
    if(/^\s*\d+[.)]\s+/.test(line)){
      const items=[];
      while(i<lines.length&&/^\s*\d+[.)]\s+/.test(lines[i])){
        items.push(lines[i].replace(/^\s*\d+[.)]\s+/,''));i++;
      }
      out.push(`<ol>${items.map(it=>`<li>${aiInlineMd(it)}</li>`).join('')}</ol>`);
      continue;
    }
    if(trimmed.startsWith('>')){
      const q=[];
      while(i<lines.length&&lines[i].trim().startsWith('>')){
        q.push(lines[i].trim().replace(/^>\s?/,''));i++;
      }
      out.push(`<blockquote>${q.map(aiInlineMd).join('<br>')}</blockquote>`);
      continue;
    }
    const para=[trimmed];i++;
    while(i<lines.length){
      const nxt=lines[i],nt=nxt.trim();
      if(!nt||nt.startsWith('```')||/^(#{1,4})\s+/.test(nt)||nt.startsWith('>')||/^\s*([-*+]|\d+[.)])\s+/.test(nxt)||/^(-{3,}|\*{3,}|_{3,})$/.test(nt))break;
      if(nt.includes('|')&&i+1<lines.length&&/^\s*\|?[\s:-]+\|[\s|:-]*$/.test(lines[i+1]))break;
      para.push(nt);i++;
    }
    out.push(`<p>${para.map(aiInlineMd).join('<br>')}</p>`);
  }
  return `<div class="ai-md">${out.join('')}</div>`;
}

function collectAiForm(){
  const tempRaw=$('aiTemp')?.value.trim()||'';
  const tempNum=tempRaw===''?null:Number(tempRaw);
  return {
    url:($('aiUrl')?.value||'').trim(),
    model:($('aiModel')?.value||'').trim(),
    key:$('aiKey')?.value||'',
    clear_key:aiClearKeyFlag&&!($('aiKey')?.value||'').trim(),
    temperature:tempNum!==null&&Number.isFinite(tempNum)?tempNum:null
  };
}
function renderAiKeyState(){
  if(!$('aiKey'))return;
  if(aiClearKeyFlag){
    $('aiKey').placeholder=t('ai_key_clear_ph');
    if($('aiClearKey'))$('aiClearKey').hidden=true;
  }else if(aiCfg.has_key){
    $('aiKey').placeholder=t('ai_key_saved_ph',aiCfg.key_hint||'••••');
    if($('aiClearKey'))$('aiClearKey').hidden=false;
  }else{
    $('aiKey').placeholder='sk-...';
    if($('aiClearKey'))$('aiClearKey').hidden=true;
  }
}
function renderAiConfig(){
  if(!$('aiUrl'))return;
  if(!aiCfgDirty){
    $('aiUrl').value=aiCfg.url||'';
    $('aiModel').value=aiCfg.model||'';
    $('aiTemp').value=aiCfg.temperature!=null?String(aiCfg.temperature):'';
    $('aiKey').value='';
    aiClearKeyFlag=false;
  }
  renderAiKeyState();
  const badge=$('aiCfgBadge');
  if(badge){
    badge.hidden=false;
    badge.className=aiCfg.configured?'pill good-pill':'pill warn-pill';
    badge.textContent=aiCfg.configured?t('ai_badge_ready'):t('ai_badge_unconfigured');
  }
  if(aiCfg.key_error&&$('aiCfgMsg')){
    $('aiCfgMsg').textContent=aiCfg.key_error;
    $('aiCfgMsg').className='pref-note danger';
  }
  if($('aiSetupWarn'))$('aiSetupWarn').hidden=Boolean(aiCfg.configured);
  if($('aiModelPill')){
    $('aiModelPill').hidden=!aiCfg.model;
    $('aiModelPill').textContent=aiCfg.model||'';
  }
  if($('aiTest')){
    $('aiTest').disabled=aiTesting;
    $('aiTest').textContent=aiTesting?t('ai_testing'):t('ai_test');
  }
  if($('aiFetchModels')){
    $('aiFetchModels').disabled=aiFetchingModels;
    $('aiFetchModels').textContent=aiFetchingModels?t('ai_fetching_models'):t('ai_fetch_models');
  }
}
function renderAiState(){
  const out=$('aiOutput');
  if(!out)return;
  const st=aiSt.status||'idle';
  const busy=st==='collecting'||st==='thinking'||st==='streaming';
  if($('aiRun')){
    $('aiRun').disabled=busy;
    $('aiRun').textContent=busy?t('ai_running'):t('ai_run');
  }
  if($('aiCancel'))$('aiCancel').hidden=!busy;
  if($('aiCopy'))$('aiCopy').hidden=!aiSt.text;

  const badge=$('aiBadge');
  if(badge){
    if(st==='idle'){
      badge.hidden=true;
    }else{
      badge.hidden=false;
      badge.className='pill '+(st==='done'?'good-pill':st==='error'||st==='cancelled'?'warn-pill':'accent-pill');
      badge.textContent=t('ai_st_'+st);
    }
  }
  const meta=[];
  if(aiSt.start_ms&&aiSt.end_ms){
    meta.push(`${stamp(aiSt.start_ms).slice(0,16)} ~ ${stamp(aiSt.end_ms).slice(0,16)}`);
  }
  if(aiSt.model)meta.push(aiSt.model);
  if(aiSt.started&&aiSt.finished&&aiSt.finished>=aiSt.started){
    meta.push(t('ai_meta_sec',((aiSt.finished-aiSt.started)/1000).toFixed(1)));
  }
  if(aiSt.usage?.total_tokens){
    meta.push(t('ai_meta_tokens',aiSt.usage.total_tokens));
  }
  if($('aiMeta'))$('aiMeta').textContent=meta.join(' · ');

  if(st==='collecting'){
    ink(out,empty(t('ai_msg_collecting')));
  }else if(st==='thinking'&&!aiSt.text){
    ink(out,empty(aiSt.reasoning>0?t('ai_msg_thinking_n',aiSt.reasoning):t('ai_msg_thinking')));
  }else if(st==='error'){
    const body=aiSt.text?renderMarkdownSafe(aiSt.text):'';
    ink(out,`<div class="warning">${esc(aiSt.error||t('ai_st_error'))}</div>${body}`);
  }else if(aiSt.text){
    ink(out,renderMarkdownSafe(aiSt.text));
  }else{
    ink(out,empty(t('ai_empty')));
  }
}
function syncAiPage(){
  updateAiRangeHint();
  renderAiConfig();
  renderAiState();
}

window.aiConfig=cfg=>{
  aiCfg=cfg||aiCfg;
  aiCfgDirty=false;
  renderAiConfig();
};
window.aiState=state=>{
  aiSt=state||aiSt;
  renderAiState();
};
window.aiTestResult=res=>{
  aiTesting=false;
  renderAiConfig();
  if(!$('aiCfgMsg'))return;
  if(res?.ok){
    $('aiCfgMsg').className='pref-note safe';
    $('aiCfgMsg').textContent=t('ai_test_ok',res.ms??0,res.reply||'OK');
  }else{
    $('aiCfgMsg').className='pref-note danger';
    $('aiCfgMsg').textContent=t('ai_test_fail',res?.error||'Unknown');
  }
};
window.aiModels=res=>{
  aiFetchingModels=false;
  renderAiConfig();
  if(!$('aiCfgMsg'))return;
  if(res?.ok){
    const list=Array.isArray(res.models)?res.models:[];
    if($('aiModelList')){
      $('aiModelList').innerHTML=list.map(m=>`<option value="${esc(m)}"></option>`).join('');
    }
    if(list.length&&!$('aiModel').value.trim()){
      $('aiModel').value=list[0];
      aiCfgDirty=true;
    }
    $('aiCfgMsg').className='pref-note safe';
    $('aiCfgMsg').textContent=list.length?t('ai_models_ok',list.length):t('ai_models_empty');
  }else{
    $('aiCfgMsg').className='pref-note danger';
    $('aiCfgMsg').textContent=t('ai_models_fail',res?.error||'Unknown');
  }
};

all('#aiPeriod [data-ai-min]').forEach(btn=>{
  btn.onclick=()=>setAiPeriod(Number(btn.dataset.aiMin));
});
for(const id of ['aiFrom','aiTo']){
  if($(id))$(id).onchange=updateAiRangeHint;
}
for(const id of ['aiUrl','aiModel','aiKey','aiTemp']){
  if($(id))$(id).oninput=()=>{
    aiCfgDirty=true;
    if(id==='aiKey'&&$('aiKey').value.trim()){
      aiClearKeyFlag=false;
      renderAiKeyState();
    }
  };
}
all('.ai-preset').forEach(btn=>{
  btn.onclick=()=>{
    aiCfgDirty=true;
    if($('aiUrl'))$('aiUrl').value=btn.dataset.url||'';
    if($('aiModel')&&(!($('aiModel').value||'').trim()||all('.ai-preset').some(b=>b.dataset.model===$('aiModel').value.trim()))){
      $('aiModel').value=btn.dataset.model||'';
    }
  };
});
if($('aiClearKey'))$('aiClearKey').onclick=()=>{
  aiCfgDirty=true;
  aiClearKeyFlag=true;
  if($('aiKey'))$('aiKey').value='';
  renderAiKeyState();
};
if($('aiSave'))$('aiSave').onclick=()=>{
  if($('aiCfgMsg'))$('aiCfgMsg').textContent='';
  request('ai:save',collectAiForm());
};
if($('aiTest'))$('aiTest').onclick=()=>{
  aiTesting=true;
  if($('aiCfgMsg')){$('aiCfgMsg').className='pref-note';$('aiCfgMsg').textContent=t('ai_testing');}
  renderAiConfig();
  request('ai:test',collectAiForm());
};
if($('aiFetchModels'))$('aiFetchModels').onclick=()=>{
  aiFetchingModels=true;
  if($('aiCfgMsg')){$('aiCfgMsg').className='pref-note';$('aiCfgMsg').textContent=t('ai_fetching_models');}
  renderAiConfig();
  request('ai:models',collectAiForm());
};
if($('aiRun'))$('aiRun').onclick=()=>{
  if(!connected)return toast(t('toast_connect_first'));
  if(!aiCfg.configured){
    setPrefSection('sec-ai');
    go('prefs');
    return toast(t('ai_need_cfg'));
  }
  const r=resolveAiRange();
  if(!r)return toast(t('ai_bad_range'));
  updateAiRangeHint();
  request('ai:run',{
    start_ms:r.start_ms,
    end_ms:r.end_ms,
    question:($('aiQuestion')?.value||'').trim(),
    lang:activeLang,
    hosts:Boolean($('aiHosts')?.checked),
    events:Boolean($('aiEvents')?.checked)
  });
};
if($('aiCancel'))$('aiCancel').onclick=()=>post('ai:cancel');
if($('aiCopy'))$('aiCopy').onclick=async()=>{
  if(!aiSt.text)return;
  try{
    if(navigator.clipboard?.writeText){
      await navigator.clipboard.writeText(aiSt.text);
    }else{
      const ta=document.createElement('textarea');
      ta.value=aiSt.text;ta.style.position='fixed';ta.style.opacity='0';
      document.body.append(ta);ta.select();document.execCommand('copy');ta.remove();
    }
    toast(t('ai_copied'));
  }catch(_){}
};
if($('usageAi'))$('usageAi').onclick=()=>{
  const q=displayedQuery||zoom||custom||(typeof calendar==='function'?calendar(days||1):null);
  if(!q){go('ai');return;}
  const parseLocalDay=(s,addDays=0)=>{
    const [y,m,d]=String(s).split('-').map(Number);
    return +new Date(y,(m||1)-1,(d||1)+addDays,0,0,0,0);
  };
  const start=q.start_ms||parseLocalDay(q.from,0);
  const end=q.end_ms||Math.min(aiNowMs(),parseLocalDay(q.to,1));
  openAiForRange(start,Math.max(start+60000,end));
};
renderAiConfig();
renderAiState();
