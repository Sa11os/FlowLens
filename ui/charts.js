// Both panels share one active time cursor. Coordinates are in logical pixels.
let cursor=null,drag=null,chart=null;
const cachedIntervals=new WeakMap();
function clearCursor(){ cursor=null;drag=null;chart=null; }
function localDay(date,offset=0){
  const d=new Date(date+'T00:00');
  d.setDate(d.getDate()+offset);
  return +d;
}
function historyIntervals(result,q){
  if(!result||!q)return [];
  const cache=cachedIntervals.get(result);
  if(cache?.q===q)return cache.slots;
  const monthly=result.granularity==='month';
  const daily=result.granularity==='day';
  const start=q.start_ms||localDay(q.from),end=q.end_ms||localDay(q.to,1);
  const step=result.granularity==='minute'?60000:3600000;
  const slots=[];
  const seen=new Map();
  const key=b=>(monthly||daily)?b.label:b.at;
  // Use saved local day/month labels for calendar-level totals. Hourly buckets use
  // their original UTC start, retaining both occurrences of repeated hours.
  for(const b of result.buckets)seen.set(key(b),b);
  if(monthly){
    const d0=new Date(start);
    let cur=new Date(d0.getFullYear(),d0.getMonth(),1);
    while(+cur<end && slots.length<=1600){
      const next=new Date(cur.getFullYear(),cur.getMonth()+1,1);
      const label=cur.getFullYear()+'-'+String(cur.getMonth()+1).padStart(2,'0');
      const b=seen.get(label);
      if(b)seen.delete(label);
      slots.push(b?{...b,present:true}:{at:+cur,end:+next,label,rx:0,tx:0,present:false});
      cur=next;
    }
    for(const b of seen.values())slots.push({...b,present:true});
    slots.sort((a,b)=>a.at-b.at);
    for(const b of slots){
      b.tick=b.label.replace('-','/');
      b.name=b.label;
    }
    cachedIntervals.set(result,{q,slots});
    return slots;
  }
  let at=daily?localDay(dayAt(start)):Math.floor(start/step)*step;
  if(!daily&&step===3600000)at=start-new Date(start).getMinutes()*60000;
  while(at<end && slots.length<=1600){
    const next=daily?localDay(dayAt(at),1):at+step;
    const label=daily?dayAt(at):clock(at,false);
    const b=seen.get(daily?label:at);
    if(b)seen.delete(key(b));
    if((at>=start&&next<=end)||b){
      slots.push(b?{...b,present:true}:{at,end:next,label,rx:0,tx:0,present:false});
    }
    at=next;
  }
  // Preserve actual samples even if Windows switched to a different time zone.
  for(const b of seen.values())slots.push({...b,present:true});
  slots.sort((a,b)=>a.at-b.at);
  for(const b of slots){
    const day=dayAt(b.at);
    b.tick=daily?b.label.slice(5).replace('-','/'):q.from===q.to?b.label:day.slice(5)+' '+b.label;
    b.name=daily?b.label:day+' '+b.label;
  }
  cachedIntervals.set(result,{q,slots});
  return slots;
}
function draw(){
  if(!data||!['live','usage'].includes(view))return;
  const onHome=view==='live',realtime=onHome&&!homeDays;
  const activeReport=onHome?home?.result:report,activeQuery=onHome?home?.query:displayedQuery;
  const host=$(onHome?'livePlot':'pastPlot');
  const canvas=host.querySelector('canvas'),tip=host.querySelector('.tip');
  const w=host.clientWidth,h=host.clientHeight,dpr=window.devicePixelRatio||1;
  if(!w||!h)return;
  if(canvas.width!==Math.round(w*dpr)||canvas.height!==Math.round(h*dpr)){
    canvas.width=Math.round(w*dpr);canvas.height=Math.round(h*dpr);
  }
  const ctx=canvas.getContext('2d');
  ctx.setTransform(dpr,0,0,dpr,0,0);
  ctx.clearRect(0,0,w,h);
  ctx.font='12px "Segoe UI", "Microsoft YaHei UI"';
  ctx.textBaseline='middle';
  const style=getComputedStyle(document.documentElement);
  const color=name=>style.getPropertyValue('--'+name).trim();
  const blue=color('chart'),orange=color('orange'),dim=color('dim');
  const left=88,right=w-9,top=23,bottom=h-30,width=right-left,height=bottom-top;
  const frame=frozen?.frame||data;
  const end=frame.at,start=end-range*1000;
  const x=t=>left+(t-start)/(end-start)*width;
  const points=[],ticks=[],gaps=[];
  let step;
  if(realtime){
    const id=$('adapter').value;
    let previous=null;
    for(const p of frozen?.samples||samples){
      if(p.at<start||p.at>end)continue;
      const value=p.rates.get(id);
      const missing=!value||p.gap;
      const skip=previous&&(missing||!previous.present||p.at-previous.at>2400||p.seq!==previous.seq+1);
      if(skip){
        const lastGap=gaps.at(-1);
        if(lastGap&&lastGap[1]===previous.x)lastGap[1]=x(p.at);
        else if(previous.seq!==1||missing)gaps.push([previous.x,x(p.at)]);
      }
      const point={...value,seq:p.seq,x:x(p.at),at:p.at,name:clock(p.at),present:!missing,skip};
      points.push(point);
      previous=point;
    }
    for(let i=0;i<=6;i++)ticks.push([left+width*i/6,clock(start+(end-start)*i/6,range<900)]);
  }else{
    const bins=historyIntervals(activeReport,activeQuery);
    step=width/Math.max(1,bins.length);
    const spacing=bins[0]?.tick.length>6?100:54;
    for(const [i,b] of bins.entries()){
      const point={...b,x:left+step*(i+.5)};
      points.push(point);
      if(i%Math.max(1,Math.ceil(spacing/step))===0)ticks.push([point.x,b.tick]);
    }
  }
  chart={host,points,left,right,step};
  const values=points.filter(b=>b.present);
  const peak=Math.max(0,...values.map(b=>realtime?Math.max(b.rx,b.tx):total(b)));
  const magnitude=10**Math.floor(Math.log10(peak||1));
  const max=peak?Math.max(4,Math.ceil(peak*1.06/(magnitude/2))*magnitude/2):1024;
  const y=n=>bottom-height*n/max;
  if(realtime&&frame.away){
    const a=Math.max(start,frame.away.from),b=Math.min(end,frame.away.to);
    if(b>a){
      ctx.fillStyle=color('pale');ctx.fillRect(x(a),1,x(b)-x(a),bottom-1);
      ctx.fillStyle=color('rx');ctx.textAlign='center';
      if(x(b)-x(a)>96)ctx.fillText('界面关闭期间',(x(a)+x(b))/2,10);
    }
  }
  for(const [a,b] of gaps){
    ctx.fillStyle=color('alert');ctx.fillRect(a,top,b-a,height);
    ctx.save();
    ctx.beginPath();ctx.rect(a,top,b-a,height);ctx.clip();
    ctx.lineWidth=1;ctx.strokeStyle=color('warn')+'44';ctx.beginPath();
    for(let px=a-height;px<=b;px+=8){
      ctx.moveTo(px,bottom);ctx.lineTo(px+height,top);
    }
    ctx.stroke();ctx.restore();
    if(b-a>66){
      ctx.fillStyle=color('warn');ctx.textAlign='center';ctx.fillText('采集缺口',(a+b)/2,top+17);
    }
  }
  ctx.lineWidth=1;ctx.fillStyle=dim;
  for(let i=0;i<=4;i++){
    const n=max*i/4,lineY=Math.round(y(n))+.5;
    ctx.setLineDash([]);ctx.strokeStyle=color('line');ctx.beginPath();
    ctx.moveTo(left,lineY);ctx.lineTo(right,lineY);ctx.stroke();
    ctx.textAlign='right';ctx.fillText(n?format(n,realtime):'0',left-10,lineY);
  }
  for(let i=1;i<6;i++){
    const gx=Math.round(left+width*i/6)+.5;
    ctx.strokeStyle=color('rule');ctx.beginPath();ctx.moveTo(gx,top);ctx.lineTo(gx,bottom);ctx.stroke();
  }
  ctx.setLineDash([]);
  for(const [px,name] of ticks){
    ctx.textAlign=px<left+24?'left':px>right-23?'right':'center';
    ctx.fillText(name,px,h-10);
  }
  if(realtime){
    const chunks=[];
    for(const p of values){
      if(!chunks.length||p.skip)chunks.push([]);
      chunks.at(-1).push(p);
    }
    for(const [key,stroke] of [['rx',blue],['tx',orange]]){
      const shade=ctx.createLinearGradient(0,top,0,bottom);
      shade.addColorStop(0,stroke+'34');shade.addColorStop(1,stroke+'04');
      for(const chunk of chunks){
        const line=new Path2D();
        for(const p of chunk)line.lineTo(p.x,y(p[key]));
        ctx.strokeStyle=stroke;ctx.lineWidth=1.75;ctx.lineJoin='round';ctx.stroke(line);
        line.lineTo(chunk.at(-1).x,bottom);line.lineTo(chunk[0].x,bottom);line.closePath();
        ctx.fillStyle=shade;ctx.fill(line);
      }
      const p=values.at(-1);
      if(p){
        ctx.fillStyle=stroke;ctx.beginPath();ctx.arc(p.x,y(p[key]),3,0,Math.PI*2);ctx.fill();
        ctx.strokeStyle=color('bg');ctx.lineWidth=1.4;ctx.stroke();
      }
    }
  }else{
    const bw=Math.max(1,Math.min(48,step*.68));
    for(const v of values){
      ctx.fillStyle=blue;ctx.fillRect(v.x-bw/2,y(v.rx),bw,bottom-y(v.rx));
      ctx.fillStyle=orange;ctx.fillRect(v.x-bw/2,y(total(v)),bw,y(v.rx)-y(total(v)));
      if(total(v)===0&&v.covered_ms>0){
        ctx.fillStyle=dim;ctx.fillRect(v.x-bw/2,bottom-2,bw,2);
      }
    }
    if(drag&&cursor){
      ctx.fillStyle=blue+'28';ctx.fillRect(drag.x,top,cursor.x-drag.x,height);
    }
  }
  if(!values.length||(realtime&&values.at(-1).x-values[0].x<width*.15)){
    ctx.fillStyle=dim;ctx.textAlign='center';
    const text=realtime?values.length?t('chart_samples',values.length):t('chart_wait'):activeReport?t('chart_empty'):t('chart_loading');
    ctx.fillText(text,left+width*.46,top+height*.38);
  }
  tip.hidden=true;
  if(!cursor||!points.length||cursor.host!==host||cursor.x<left-4)return;
  const near=nearest(cursor.x);
  const gap=realtime&&Math.abs(near.x-cursor.x)>Math.max(3,width/range*1.6);
  const pos=gap?cursor.x:near.x;
  ctx.lineWidth=1;ctx.strokeStyle=dim;ctx.setLineDash([3,3]);
  ctx.beginPath();ctx.moveTo(pos,top);ctx.lineTo(pos,bottom);ctx.stroke();
  tip.hidden=false;
  const label=gap?clock(start+(pos-left)/width*(end-start)):near.name;
  const coverage=!realtime&&!activeReport?.legacy?`<div>${t('u_cov')}　${duration(near.covered_ms)}</div>`:'';
  tip.innerHTML=`<time>${esc(label)}</time>`+(gap||!near.present?`<div>${t('no_record')}</div>`:
    `<div><b class="dot blue"></b>${t('col_rx')}<span>${format(near.rx,realtime)}</span></div>
     <div><b class="dot orange"></b>${t('col_tx')}<span>${format(near.tx,realtime)}</span></div>${coverage}`);
  tip.style.top=Math.max(2,Math.min(h-tip.offsetHeight-22,cursor.y-24))+'px';
  tip.style.left=(pos+tip.offsetWidth+18>w?pos-tip.offsetWidth-13:pos+13)+'px';
}

function nearest(px){
  return chart.points.reduce((a,b)=>Math.abs(a.x-px)<Math.abs(b.x-px)?a:b);
}
for(const host of all('.plot')){
  function track(e){
    const box=host.getBoundingClientRect();
    cursor={host,x:e.clientX-box.left,y:e.clientY-box.top};
    draw();
  }
  host.onpointermove=track;
  host.onpointerleave=()=>{if(!drag){cursor=null;draw();}};
  host.onpointerdown=e=>{
    if((view!=='usage'&&!(view==='live'&&homeDays))||!chart?.points.length||e.button!==0)return;
    track(e);
    if(cursor.x<chart.left||cursor.x>chart.right)return;
    host.setPointerCapture(e.pointerId);
    drag={x:cursor.x};
  };
  host.onpointerup=e=>{
    if(!drag||!chart?.points.length)return;
    track(e);
    const a=nearest(Math.min(drag.x,cursor.x)),b=nearest(Math.max(drag.x,cursor.x));
    drag=null;
    if(view==='live'&&homeDays)selectHomeInterval(a,b);else selectInterval(a,b);
  };
  host.onpointercancel=host.onblur=()=>{clearCursor();draw();};
  host.onkeydown=e=>{
    if(!chart?.points.length)return;
    if(e.key==='Escape'){
      clearCursor();
      if(view==='usage'&&!$('resetRange').hidden)$('resetRange').click();
      draw();
      return;
    }
    const list=chart.points;
    const point=cursor?nearest(cursor.x):list.at(-1);
    if(e.key==='Enter'&&view==='usage')return selectInterval(point,point);
    if(e.key==='Enter'&&view==='live'&&homeDays)return selectHomeInterval(point,point);
    if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;
    e.preventDefault();
    const offset=list.indexOf(point)+(e.key==='ArrowLeft'?-1:1);
    const index=e.key==='Home'?0:e.key==='End'?list.length-1:Math.max(0,Math.min(offset,list.length-1));
    cursor={host,x:list[index].x,y:35};
    draw();
  };
}
window.addEventListener('resize',draw);
