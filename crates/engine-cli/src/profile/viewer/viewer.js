"use strict";
(() => {
const $ = id=>document.getElementById(id);
const el=(tag,cls,text)=>{const node=document.createElement(tag);if(cls)node.className=cls;if(text!=null)node.textContent=text;return node};
const raw=$("recording").textContent;
const [p,summary,memory,frame]=JSON.parse(raw);
const rows=p.samples.map((s,i)=>({...s,...p.details[i],i})), n=rows.length, metrics=summary.metrics;
const clamp=(x,a,b)=>Math.min(b,Math.max(a,x));
const number=(x,places=0)=>Number(x||0).toLocaleString("en-US",{minimumFractionDigits:places,maximumFractionDigits:places});
const ms=x=>x>0&&x<1000?"<0.001":number((x||0)/1e6,3);
const timing=x=>x>0&&x<1000?number(x)+" ns":x>=1000&&x<100000?number(x/1000,2)+" μs":ms(x)+" ms";
const mib=x=>number(x/1048576,2);
const bytes=x=>x>=1048576?mib(x)+" MiB":x>=1024?number(x/1024,1)+" KiB":number(x)+" B";
const budget=summary.budget_ns, hasGPU=metrics.gpu_ns.max>0;
const color={cpu:"#5de2bc",gpu:"#ae9bfc",wait:"#f0b96c",interval:"#78b7ff",red:"#ff827e",pink:"#ec92b5"};
const dot=c=>{let d=el("i","dot");d.style.setProperty("--c",c);return d};
const line=(name,value,c,cls)=>{let e=el("div","line");if(c)e.append(dot(c));e.append(el("span",null,name),el("b",cls,value));return e};
function tiles(id,pairs){$(id).replaceChildren(...pairs.map(([k,v])=>{const t=el("div");t.append(el("span",null,k),el("b",null,v));return t}))}
function table(id,columns,items){
  const head=el("thead"),tr=el("tr"),body=el("tbody");
  function add(parent,tag,v){const x=el(tag);if(v instanceof Node)x.append(v);else x.textContent=v;parent.append(x)}
  columns.forEach(k=>add(tr,"th",k));head.append(tr);
  for(const row of items){const q=el("tr");row.forEach(v=>add(q,"td",v));if(row.focus)q.className="focus";body.append(q)}
  $(id).replaceChildren(head,body)
}
function save(name,text,type){const url=URL.createObjectURL(new Blob([text],{type})),a=el("a");a.download=name;a.href=url;a.click();setTimeout(()=>URL.revokeObjectURL(url),2000)}
$("json").onclick=()=>save("profile.json",JSON.stringify(p),"application/json");
$("csv").onclick=()=>{const keys=Object.keys(rows[0]);save("frames.csv",[keys.join(","),...rows.map(row=>keys.map(k=>row[k]??0).join(","))].join("\n"),"text/csv")};
$("title").textContent=p.title;
document.title=p.title+" · Relay Profiler";
for(const t of [p.backend,p.platform,p.build,p.mode,p.audio,p.view,p.output&&p.output!=="virtual"&&p.output,p.output_headroom>1&&"×"+number(p.output_headroom,2),p.exposure_ev&&"EV "+p.exposure_ev].filter(Boolean))$("tags").append(el("span",null,t));
$("range").append(el("b",null,number(n)+" 프레임"),el("br"),p.frame_hz+" Hz 기준 · "+number(budget/1e6,2)+" ms"+(summary.truncated?" · 앞부분만 기록":""));
$("measured").textContent=number(summary.measured)+"개 집계 · 워밍업 "+p.warmup+"개 제외";
$("foot").textContent=(p.backend==="virtual"?"가상 시계 · GPU 실행 제외":p.backend==="metal-offscreen"?"오프스크린 · 실제 디스플레이 주기 측정 제외":"장치 시계")+" · 입력 누락 "+number(p.input_drops);
const spark=(key,c)=>{
  const ns="http://www.w3.org/2000/svg",svg=document.createElementNS(ns,"svg"),path=document.createElementNS(ns,"polyline");
  svg.setAttribute("viewBox","0 0 100 36");svg.setAttribute("preserveAspectRatio","none");svg.setAttribute("aria-hidden","true");
  const count=Math.min(n,70),values=[];
  for(let i=0;i<count;i++){
    let max=0;
    for(let j=Math.floor(i*n/count);j<Math.floor((i+1)*n/count);j++)max=Math.max(max,rows[j][key]||0);
    values.push(max)
  }
  const low=Math.min(...values),span=Math.max(1,Math.max(...values)-low);
  path.setAttribute("points",values.map((v,i)=>[i*99/Math.max(1,count-1),33-30*(v-low)/span].join(",")).join(" "));
  path.setAttribute("fill","none");path.setAttribute("stroke",c);path.setAttribute("stroke-width","1.7");path.setAttribute("stroke-linejoin","round");path.setAttribute("opacity",".85");svg.append(path);return svg
};
function kpi(name,value,unit,note,c,key){
  const box=el("section","kpi"),lab=el("div","lab"),big=el("div","big",value);
  lab.append(dot(c),name);big.append(el("small",null,unit));box.append(lab,big,el("div","hint",note));
  if(key)box.append(spark(key,c));$("kpis").append(box)
}
kpi("CPU p95",number(metrics.cpu_ns.p95/1e6,2),"ms","p50  "+ms(metrics.cpu_ns.p50)+" ms",color.cpu,"cpu_ns");
kpi("GPU p95",hasGPU?number(metrics.gpu_ns.p95/1e6,2):"—",hasGPU?"ms":"",hasGPU?"p50  "+ms(metrics.gpu_ns.p50)+" ms":"기록된 GPU 시간 없음",color.gpu,hasGPU?"gpu_ns":null);
const footprint=metrics.process_bytes.max_all>0?"process_bytes":"heap_bytes";
kpi(footprint==="process_bytes"?"프로세스 최대":"힙 최대",metrics[footprint].max_all?number(metrics[footprint].max_all/1048576,1):"—","MiB",metrics.gpu_bytes.max_all?"GPU 최대 "+mib(metrics.gpu_bytes.max_all)+" MiB":"장치 메모리 기준",color.interval,footprint);
kpi("작업 시간 초과",number(summary.over_budget),"/ "+number(summary.measured),"CPU "+summary.cpu_over_budget+"개 · GPU "+summary.gpu_over_budget+"개",summary.over_budget?color.red:color.cpu);
const cpu=[["simulation_ns","게임 로직 · 입력","#4fd4b1"],["stream_ns","오디오 데이터 공급","#6caaf3"],["resources_ns","자원 관리","#e3b469"],["scene_ns","장면 준비","#9d8af2"],["ui_ns","2D · UI","#57c1df"],["snapshot_ns","진단 캡처","#f08fa1"],["upload_ns","GPU 업로드","#6fa889"],["encode_ns","명령 인코딩","#e9a1d7"],["present_ns","화면 제출","#d28165"]];
const gpu=[["shadow_ns","그림자","#967df1"],["world_ns","3D 월드","#5bacff"],["overlay_ns","UI 합성","#76ddb5"]];
const timeSeries=[["cpu_ns","CPU",color.cpu],["gpu_ns","GPU",color.gpu],["wait_ns","대기",color.wait],["interval_ns","프레임 간격",color.interval],["audio_ns","오디오",color.pink]];
const memSeries=[["process_bytes","프로세스",color.interval],["heap_bytes","힙",color.wait],["gpu_bytes","GPU",color.gpu],["view_bytes","화면 자원",color.cpu],["cache_bytes","캐시",color.pink]];
let selected=clamp(frame?.index??summary.worst_frame,0,n-1),baseline=p.warmup,tab="overview",lo=0,hi=n-1;
function distribution(){
  const names=[["cpu_ns","CPU 합계"],["update_ns","업데이트"],...cpu,["substep_ns","프레임 사이 업데이트"],["wait_ns","호스트 대기"],["gpu_ns","GPU 합계"],...gpu,["audio_ns","오디오 콜백 합계"],["audio_max_ns","최장 콜백"],["interval_ns","시작 간격"]];
  table("costs",["구간","평균","p50","p95","p99","최대","활성 프레임"],names.filter(([key])=>metrics[key]?.nonzero).map(([key,label])=>{
    const v=metrics[key];return [label,...["mean","p50","p95","p99","max"].map(k=>ms(v[k])),number(v.nonzero)]
  }))
}
function breakdown(id,total,series,r){
  const box=$(id),list=series.filter(([k])=>metrics[k]?.nonzero).map(([k,name,c])=>[name,r[k]||0,c]);
  if(!list.length){box.replaceChildren(el("p","note","세부 항목이 없습니다."));return}
  const sum=list.reduce((s,x)=>s+x[1],0);
  if(total-sum>1)list.push(["기타",total-sum,"#677589"]);
  const track=el("div","track");box.replaceChildren(track);
  for(const [label,value,c] of list){
    const ratio=100*value/Math.max(total,sum,1);
    const bar=el("i");bar.style.width=ratio+"%";bar.style.setProperty("--c",c);track.append(bar);
    const e=el("div","work");e.append(dot(c),el("span",null,label),el("b",null,timing(value)),el("small",null,number(ratio,1)+"%"));box.append(e)
  }
}
function detail(){
  const r=rows[selected];
  $("slider").value=selected;$("prev").disabled=selected===0;$("next").disabled=selected===n-1;
  $("cursor").textContent="#"+number(selected)+" / "+number(n-1);
  $("cpuTime").textContent=ms(r.cpu_ns)+" ms";$("gpuTime").textContent=hasGPU?ms(r.gpu_ns)+" ms":"—";
  breakdown("cpuWork",r.cpu_ns,cpu,r);
  $("cpuNote").textContent="호스트 대기 "+ms(r.wait_ns)+" ms · 프레임 사이 업데이트 "+ms(r.substep_ns)+" ms. 두 값은 CPU 합계에서 제외됩니다.";
  if(hasGPU)breakdown("gpuWork",r.gpu_ns,gpu,r);
  $("gpuNote").textContent=hasGPU?(p.gpu_split?"패스별 측정에는 추가 비용이 있습니다. CPU와 GPU는 병렬로 실행될 수 있습니다.":"합쳐진 GPU 명령 버퍼에서 측정했습니다."):"이 기록에는 GPU 시간 측정값이 없습니다.";
  tiles("geometry",[["월드 정점",number(r.vertices)],["드로우 호출",hasGPU?number(r.draws):"—"],["업로드",bytes(r.upload_bytes)],["렌더 크기",r.render_width?r.render_width+" × "+r.render_height:"—"]]);
  $("audioMode").textContent=p.audio||"audio";
  tiles("sound",[["콜백 합계",timing(r.audio_ns)],["최장 콜백",timing(r.audio_max_ns)],["호출 · 오디오 프레임",number(r.audio_calls)+" · "+number(r.audio_frames)],["전체 언더런",number(p.audio_underruns)]]);
  const zones=p.markers.filter(m=>m.frame===selected);
  $("zones").hidden=!zones.length;
  $("zoneList").replaceChildren(...zones.map(m=>line(m.name,timing(m.duration_ns),color.cpu)));
}
function memoryView(){
  const a=rows[baseline],b=rows[selected];
  $("anchors").textContent="#"+baseline+" → #"+selected;
  $("memoryNote").textContent="최댓값에는 워밍업이 포함됩니다. 프로세스, 힙, GPU와 화면 자원은 서로 겹칠 수 있습니다. "+(p.budget_mib?"프로젝트 예산 "+number(p.budget_mib)+" MiB. ":"")+"그래프를 클릭해 비교 프레임을 바꾸세요.";
  const fields=[...memSeries,["scene_bytes","3D 스테이지"],["vertex_bytes","제출한 정점"],["map_bytes","재질 맵"],["environment_bytes","환경 맵"],["model_bytes","모델 · 포즈"],["audio_bytes","오디오 자원"],["rust_live_bytes","Rust 할당 잔량"]];
  table("memoryStats",["측정 범위","기준","선택","변화량","최대"],fields.filter(([k])=>metrics[k]?.max_all).map(([k,label])=>{
    const delta=b[k]-a[k];return [label,bytes(a[k]),bytes(b[k]),el("span",delta>0?"slow":delta<0?"positive":null,(delta>0?"+":delta<0?"−":"")+bytes(Math.abs(delta))),bytes(metrics[k].max_all)]
  }));
  tiles("allocation",[["할당 · 재할당",number(b.allocations)+"회"],["할당량",bytes(b.allocated_bytes)],["해제량",bytes(b.freed_bytes)],["캐시 한도",bytes(b.cache_limit)]]);
  const dump=memory.dump;
  $("regions").hidden=!dump;
  $("dumpMeta").textContent=dump?"#"+dump.header.frame+" · "+bytes(dump.bytes):"파일 없음";
  if(dump)table("regions",["버퍼","오프셋","크기","해상도","내용 지문"],dump.regions.map(e=>[e.name,"0x"+e.offset.toString(16),bytes(e.bytes),e.width?e.width+" × "+e.height:"—",e.fingerprint]));
  $("dumpNote").textContent=dump?"frame.ram에는 선택한 장면의 초기화된 버퍼만 들어 있습니다. 오프셋은 파일 시작 위치에서 측정한 바이트 값입니다.":"--ram-dump 옵션을 지정하면 선택한 프레임의 버퍼를 내보냅니다.";
}
let budgetLine=true;
function plot(prefix,series,scale,unit,showBudget){
  const canvas=$(prefix+"Plot"),legend=$(prefix+"Legend");
  const off=new Set(showBudget?["interval_ns","audio_ns"]:[]);
  let hot=-1;
  const entries=series.filter(([k])=>metrics[k]?.max||k==="cpu_ns");
  const buttons=entries.map(([k,label,c])=>{
    const b=el("button"),v=el("span","selected-value");
    b.append(dot(c),label,v);b.onclick=()=>{
      if(off.has(k))off.delete(k);
      else if(entries.some(([other])=>other!==k&&!off.has(other)))off.add(k);
      draw()
    };legend.append(b);return [b,v]
  });
  const box=()=>({x:43,y:18,w:canvas.clientWidth-58,h:canvas.clientHeight-46});
  const index=e=>{const b=box();return clamp(Math.round(lo+(e.clientX-canvas.getBoundingClientRect().left-b.x)/b.w*(hi-lo)),lo,hi)};
  function draw(){
    if(!canvas.clientWidth)return;
    const b=box(),dpr=Math.min(window.devicePixelRatio||1,2);
    canvas.width=canvas.clientWidth*dpr;canvas.height=canvas.clientHeight*dpr;
    const g=canvas.getContext("2d");g.scale(dpr,dpr);
    const show=entries.filter(([k])=>!off.has(k));
    let max=showBudget&&budgetLine?budget/scale:0;
    for(let i=lo;i<=hi;i++)for(const [k] of show)max=Math.max(max,(rows[i][k]||0)/scale);
    const unitStep=Math.pow(10,Math.floor(Math.log10(Math.max(0.001,max/4))));
    const step=Math.max(.001,Math.ceil(max/4/unitStep)*unitStep),top=step*4;
    const X=i=>b.x+(hi===lo?b.w/2:(i-lo)*b.w/(hi-lo)),Y=v=>b.y+b.h*(1-v/top);
    const path=(x1,y1,x2,y2,c)=>{g.beginPath();g.moveTo(x1,y1);g.lineTo(x2,y2);g.strokeStyle=c;g.lineWidth=1;g.stroke()};
    g.font="11px ui-monospace, monospace";g.textAlign="right";g.textBaseline="middle";
    for(let j=0;j<=4;j++){
      const y=Y(j*step);
      path(b.x,y,b.x+b.w,y,"#273141");
      g.fillStyle="#8999af";g.fillText(number(j*step,step<.1?3:step<1?2:step%1!==0?1:0),b.x-8,y)
    }
    if(lo<p.warmup){g.fillStyle="#e4eaff09";g.fillRect(b.x,b.y,Math.max(0,X(Math.min(p.warmup,hi))-b.x),b.h)}
    if(showBudget&&budgetLine){
      g.setLineDash([4,4]);path(b.x,Y(budget/scale),b.x+b.w,Y(budget/scale),"#d58e79");g.setLineDash([]);
      g.fillStyle="#d8a496";g.fillText(p.frame_hz+" Hz",b.x+b.w-4,Y(budget/scale)-9)
    }else if(!showBudget&&baseline>=lo&&baseline<=hi){
      g.setLineDash([4,4]);path(X(baseline),b.y,X(baseline),b.y+b.h,"#f7c177");g.setLineDash([])
    }
    const ticks=Math.max(1,Math.min(hi-lo,Math.floor(b.w/82)));
    g.fillStyle="#8999af";
    for(let j=0;j<=ticks;j++){
      if(j&&hi===lo)break;
      const id=Math.round(lo+(hi-lo)*j/ticks);
      g.textAlign=j===0?"left":j===ticks?"right":"center";
      g.fillText("#"+number(id),X(id),Y(0)+18)
    }
    for(const [key,,c] of show){
      g.beginPath();
      const bucket=Math.max(1,Math.floor((hi-lo+1)/b.w/2));
      for(let j=lo;j<=hi;j+=bucket){
        let peak=j;
        for(let z=j+1;z<j+bucket&&z<=hi;z++)if(rows[z][key]>rows[peak][key])peak=z;
        g.lineTo(X(peak),Y((rows[peak][key]||0)/scale))
      }
      g.strokeStyle=c;g.lineWidth=1.8;g.lineJoin="round";g.stroke();
      const gradient=g.createLinearGradient(0,b.y,0,Y(0));gradient.addColorStop(0,c+"30");gradient.addColorStop(1,c+"00");
      g.lineTo(X(hi),Y(0));g.lineTo(X(lo),Y(0));g.closePath();g.fillStyle=gradient;g.fill()
    }
    if(hot>=lo&&hot<=hi&&hot!==selected)path(X(hot),b.y,X(hot),Y(0),"#6d7a88");
    const x=X(selected);
    path(x,b.y,x,Y(0),"#9fb0c8");
    show.forEach(([key,,c])=>{
      const cy=Y((rows[selected][key]||0)/scale);g.beginPath();g.arc(x,cy,4,0,Math.PI*2);g.fillStyle=c;g.fill();g.lineWidth=1.5;g.strokeStyle="#131921";g.stroke()
    });
    entries.forEach(([k],i)=>{
      const [b,v]=buttons[i];
      b.classList.toggle("off",off.has(k));b.setAttribute("aria-pressed",String(!off.has(k)));
      v.textContent=showBudget?ms(rows[selected][k]):number(rows[selected][k]/scale,2)
    });
  }
  canvas.addEventListener("pointermove",e=>{
    hot=index(e);draw();const tip=$("tooltip");tip.hidden=false;
    tip.replaceChildren(el("strong",null,"프레임 #"+number(hot)),
      ...entries.filter(([k])=>!off.has(k)).map(([k,label,c])=>line(label,showBudget?timing(rows[hot][k]):number(rows[hot][k]/scale,3)+" "+unit,c)));
    tip.style.left=clamp(e.clientX+15,6,innerWidth-tip.offsetWidth-10)+"px";
    tip.style.top=clamp(e.clientY+14,5,innerHeight-tip.offsetHeight-8)+"px"
  });
  canvas.addEventListener("pointerleave",()=>{hot=-1;$("tooltip").hidden=true;draw()});
  canvas.addEventListener("click",e=>{select(index(e));$("tooltip").hidden=true});
  canvas.onkeydown=e=>{if(["ArrowLeft","ArrowRight"].includes(e.key)){e.preventDefault();select(selected+(e.key==="ArrowLeft"?-1:1))}};
  return draw
}
const timePlot=plot("time",timeSeries,1e6,"ms",true),memPlot=plot("mem",memSeries,1048576,"MiB",false);
function updatePlots(){timePlot();memPlot()}
function select(i){
  selected=clamp(i,0,n-1);
  if(selected<lo||selected>hi){lo=0;hi=n-1}
  detail();memoryView();updatePlots()
}
$("slider").max=n-1;$("slider").oninput=e=>select(Number(e.target.value));
$("prev").onclick=()=>select(selected-1);$("next").onclick=()=>select(selected+1);
$("worst").onclick=()=>select(summary.worst_frame);
$("base").onclick=()=>{baseline=selected;memoryView();memPlot()};
$("scale").onclick=()=>{budgetLine=!budgetLine;$("scale").setAttribute("aria-pressed",String(budgetLine));timePlot()};
$("zoom").onclick=()=>{let size=Math.max(4,Math.floor((hi-lo)/2));lo=Math.max(0,Math.min(n-1-size,selected-Math.floor(size/2)));hi=Math.min(n-1,lo+size);updatePlots()};
$("reset").onclick=()=>{lo=0;hi=n-1;updatePlots()};
window.addEventListener("resize",updatePlots);
let sortBy="i",direction=1,page=0,perPage=25;
function grid(){
  const columns=[["i","번호",number],["cpu_ns","CPU ms",ms],["gpu_ns","GPU ms",ms],["interval_ns","간격 ms",ms],
    ["wait_ns","대기 ms",ms],["audio_max_ns","최장 콜백 ms",ms],["process_bytes","프로세스 MiB",mib],["vertices","정점",number],["draws","호출",number],["allocations","할당",number]];
  const filtered=rows.filter(r=>(!$("onlySlow").checked||Math.max(r.cpu_ns,r.gpu_ns)>budget)&&(!$("find").value||r.i===Number($("find").value)));
  filtered.sort((a,b)=>direction*((a[sortBy]||0)-(b[sortBy]||0))||a.i-b.i);
  const cols=columns.map(([k,label])=>{
    const button=el("button",null,label+(sortBy===k?(direction>0?" ↑":" ↓"):""));
    button.onclick=()=>{direction=sortBy===k?-direction:-1;sortBy=k;page=0;grid()};return button
  });
  const start=page*perPage;
  const body=filtered.slice(start,start+perPage).map(r=>{
    const cells=columns.map(([k,,fmt])=>{
      if(k==="i"){const btn=el("button",null,"#"+r.i);btn.onclick=()=>{select(r.i);show("overview")};return btn}
      if(r[k]==null||k==="gpu_ns"&&!hasGPU)return "—";
      const text=fmt(r[k]);return ["gpu_ns","cpu_ns"].includes(k)&&r[k]>budget?el("span","slow",text):text
    });
    cells.focus=r.i===selected;return cells
  });
  table("grid",cols,body);
  $("count").textContent=filtered.length?number(start+1)+"–"+number(Math.min(filtered.length,start+perPage))+" / "+number(filtered.length):"조건에 맞는 프레임이 없습니다";
  $("forward").disabled=start+perPage>=filtered.length;$("back").disabled=page===0
}
$("back").onclick=()=>{page--;grid()};$("forward").onclick=()=>{page++;grid()};
$("find").oninput=$("onlySlow").onchange=()=>{page=0;grid()};
function graphics(){
  if(!frame||!Object.keys(frame.layers).length){$("inspector").hidden=true;$("noGraphics").hidden=false;return}
  const w=frame.width,h=frame.height,view=$("image"),ctx=view.getContext("2d",{willReadFrequently:true});
  view.width=w;view.height=h;
  const names={"lit":"조명","albedo":"기본색","normal":"노멀","roughness":"거칠기","metallic":"금속성","uv":"UV","depth":"깊이","shadow":"그림자","reflection":"반사","emission":"발광","occlusion":"주변광 가시도","wireframe":"와이어","overdraw":"오버드로","triangle-id":"삼각형 ID","overlay":"UI"};
  const layers={},data={},buttons={};
  let mode=frame.world&&Object.hasOwn(frame.layers,p.view)?p.view:frame.world?"lit":"overlay",pinned=false,x=Math.floor(w/2),y=Math.floor(h/2);
  $("inspectTime").onclick=()=>{select(frame.index);show("overview")};
  $("frameTitle").textContent="캡처 #"+frame.index+" · "+number(frame.sample/48000,3)+" s";
  $("size").textContent=w+" × "+h+(frame.world?" · CPU 기준 렌더":" · 2D 버퍼");
  $("showUi").checked=mode==="lit";
  $("overlayToggle").hidden=!frame.world||!frame.layers.overlay;
  $("pixelNote").textContent=frame.world?"깊이와 삼각형은 UI 아래의 3D 장면 기준입니다. 재질과 노멀은 8비트 진단 화면에서 읽은 근삿값입니다.":"캡처한 RGBA8 버퍼를 원본 해상도로 읽습니다.";
  $("geometryStats").hidden=!frame.world;
  tiles("sceneStats",[["보이는 삼각형",number(frame.visible)+" / "+number(frame.triangles)],["평균 겹침",number(frame.overdraw,2)+"×"],["최대 겹침",number(frame.peakOverdraw)+"×"],["톤 매핑 전 최고값",number(frame.peakRadiance,3)]]);
  const textures={"shadow-map":"그림자 깊이","base-color":"기본색 아틀라스","normal-map":"노멀 아틀라스","emission-map":"발광 아틀라스","environment":"반사 환경"};
  $("resources").hidden=!Object.keys(frame.textures).length;
  for(const [key,t]of Object.entries(frame.textures)){
    const a=el("a");a.href=t.src;a.download=key+".png";
    const image=new Image();image.alt=textures[key];image.src=t.src;a.append(image,textures[key],el("div",null,t.width+" × "+t.height));$("textures").append(a)
  }
  const linear=v=>v<=10?v/3294.6:Math.pow((v/255+.055)/1.055,2.4);
  function pixel(){
    if(!layers[mode])return;
    const lens=$("lens").getContext("2d");lens.imageSmoothingEnabled=false;lens.fillStyle="#0d1117";lens.fillRect(0,0,132,100);
    lens.drawImage(view,60-x*12,44-y*12,w*12,h*12);
    lens.strokeStyle="#fff";lens.lineWidth=1.5;lens.strokeRect(60,44,12,12);
    const rgba=[...ctx.getImageData(x,y,1,1).data],hex="#"+rgba.slice(0,3).map(c=>c.toString(16).padStart(2,"0")).join("").toUpperCase();
    $("xy").textContent=x+" , "+y;$("hex").textContent=hex;$("swatch").style.background=hex;
    $("cross").hidden=false;$("cross").style.left=(x+.5)/w*100+"%";$("cross").style.top=(y+.5)/h*100+"%";
    $("pin").textContent=pinned?"고정":"탐색";
    const v=$("pixelValues");v.replaceChildren(line("RGBA",rgba.join("  ")));
    if(!frame.world)return;
    const i=(y*w+x)*4,unpack=t=>data[t][i]+256*data[t][i+1]+65536*data[t][i+2],id=unpack("idMap");
    v.append(line("삼각형",id?"#"+number(id):"배경"),line("깊이",number(unpack("depthMap")/16777215,6)),line("겹친 조각",number(unpack("coverageMap"))));
    if(id){
      const normal=[0,1,2].map(k=>(2*linear(data.normal[i+k])-1).toFixed(2));
      v.append(line("거칠기",number(linear(data.roughness[i]),3)),line("금속성",number(linear(data.metallic[i]),3)),
        line("주변광 가시도",number(linear(data.occlusion[i]),3)),line("노멀",normal.join(" ")),line("UV",number(linear(data.uv[i]),2)+"  "+number(linear(data.uv[i+1]),2)))
    }
  }
  function paint(){
    if(!layers[mode])return;
    ctx.clearRect(0,0,w,h);ctx.drawImage(layers[mode],0,0,w,h);
    const overlay=$("showUi");overlay.disabled=mode==="overlay";
    if(!overlay.disabled&&overlay.checked&&layers.overlay)ctx.drawImage(layers.overlay,0,0,w,h);
    for(const [key,b]of Object.entries(buttons)){b.classList.toggle("active",key===mode);b.setAttribute("aria-pressed",String(mode===key))}
    pixel()
  }
  $("showUi").onchange=paint;
  const read=e=>{
    const b=view.getBoundingClientRect();x=clamp(Math.floor((e.clientX-b.left)*w/b.width),0,w-1);y=clamp(Math.floor((e.clientY-b.top)*h/b.height),0,h-1);pixel()
  };
  view.onpointermove=e=>{if(!pinned)read(e)};
  view.onclick=e=>{pinned=!pinned;read(e)};
  view.onkeydown=e=>{
    if(e.key==="Escape")pinned=false;
    else if(e.key.startsWith("Arrow")){
      e.preventDefault();pinned=true;
      x=clamp(x+Number(e.key==="ArrowRight")-Number(e.key==="ArrowLeft"),0,w-1);
      y=clamp(y+Number(e.key==="ArrowDown")-Number(e.key==="ArrowUp"),0,h-1)
    }pixel()
  };
  $("saveImage").onclick=()=>{const a=el("a");a.href=view.toDataURL();a.download="relay-"+frame.index+"-"+mode+".png";a.click()};
  const sources={...frame.layers};
  if(frame.world)Object.assign(sources,{idMap:frame.idMap,coverageMap:frame.coverageMap,depthMap:frame.depthMap});
  const load=async([key,src])=>{
    const img=new Image();img.src=src;await img.decode();
    if(["idMap","depthMap","coverageMap","normal","roughness","metallic","occlusion","uv"].includes(key)){
      const c=el("canvas");c.width=w;c.height=h;
      const g=c.getContext("2d");g.drawImage(img,0,0);data[key]=g.getImageData(0,0,w,h).data
    }
    return [key,img]
  };
  Promise.all(Object.entries(sources).map(load)).then(items=>{
    for(const [key,img] of items)layers[key]=img;
    for(const [key,label]of Object.entries(names)){
      if(!layers[key])continue;
      const b=el("button",null,label);b.dataset.view=key;
      b.onclick=()=>{mode=key;if(key!=="lit")$("showUi").checked=false;paint()};
      $("modes").append(b);buttons[key]=b
    }
    paint()
  }).catch(()=>{$("instruction").textContent="내장 PNG를 열 수 없습니다."})
}
function show(next){
  tab=next;
  document.querySelectorAll(".tab").forEach(panel=>panel.hidden=panel.id!==tab);
  document.querySelectorAll("[data-tab]").forEach(b=>{b.classList.toggle("active",b.dataset.tab===tab);b.setAttribute("aria-pressed",String(b.dataset.tab===tab))});
  if(tab==="data")grid();
  if(tab==="memory"){lo=0;hi=n-1}
  updatePlots()
}
document.querySelectorAll("[data-tab]").forEach(b=>b.onclick=()=>show(b.dataset.tab));
distribution();select(selected);graphics();
const hash=location.hash.slice(1);
show(["overview","graphics","memory","data"].includes(hash)?hash:"overview")
})();
