// Optional Playwright verification of exported, fully offline file:// reports.
// node tests/report.cjs path/to/report.html [more/report.html ...]
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {execFileSync} = require("node:child_process");
const {pathToFileURL} = require("node:url");
const {chromium} = require("playwright");
const engine = process.env.RELAY_ENGINE || path.join(__dirname,"../target/release/engine");
const tabs = ["overview","graphics","memory","data"];
async function check(browser,file) {
  const page = await browser.newPage({viewport:{width:1320,height:940},acceptDownloads:true});
  const errors = [];
  page.on("pageerror",e=>errors.push(e.message));
  page.on("request",r=>{if (/^https?:/.test(r.url())) errors.push(r.url())});
  page.setDefaultTimeout(4500);
  const tab = name => page.click('[data-tab="'+name+'"]');
  const click = id=>page.click("#"+id);
  const text = id=>page.locator("#"+id).innerText();
  const download = async id=>{
    const [d]=await Promise.all([page.waitForEvent("download"),click(id)]);
    return fs.readFileSync(await d.path())
  };
  await page.goto(pathToFileURL(path.resolve(file)).href);
  await page.waitForSelector("#kpis .big");
  const meta = await page.evaluate(()=>{
    const [p,s,m,f]=JSON.parse(document.getElementById("recording").textContent);
    return {n:p.samples.length,worst:s.worst_frame,over:s.over_budget,mode:p.mode,
      largest:Math.max(...p.samples.map(x=>x.cpu_ns)),hasDump:!!m.dump,
      frame:f&&Object.keys(f.layers).length?{index:f.index,width:f.width,height:f.height,
        views:Object.keys(f.layers),world:f.world}:null};
  });
  assert.ok(meta.n>0);
  assert.equal((await download("csv")).toString().trim().split("\n").length,meta.n+1);
  const json = JSON.parse(await download("json"));
  assert.equal(json.samples.length,meta.n);
  await click("worst");
  assert.equal(+await page.inputValue("#slider"),meta.worst);
  await click("scale");
  assert.equal(await page.getAttribute("#scale","aria-pressed"),"false");
  await click("zoom");
  await click("reset");
  if(meta.n>1){
    const dir=meta.worst===0?1:-1;
    await click(dir>0?"next":"prev");
    assert.equal(+await page.inputValue("#slider"),meta.worst+dir);
    await page.locator("#timePlot").press(dir>0?"ArrowLeft":"ArrowRight");
    assert.equal(+await page.inputValue("#slider"),meta.worst)
  }
  await tab("memory");await click("base");
  assert.equal(await text("anchors"),"#"+meta.worst+" → #"+meta.worst);
  assert.equal(await page.isVisible("#regions"),meta.hasDump);
  await tab("graphics");
  if(meta.frame){
    await page.waitForSelector("#modes button");
    const f=meta.frame;
    const views = await page.locator("#modes button").evaluateAll(nodes=>nodes.map(n=>n.dataset.view));
    assert.deepEqual(views.sort(),f.views.sort());
    if(f.world)assert.ok(views.length>=14);
    for (const view of views) {
      const button=page.locator('[data-view="'+view+'"]');await button.click();
      assert.equal(await button.getAttribute("aria-pressed"),"true");
    }
    const x=Math.floor(f.width/2),y=Math.floor(f.height/2);
    await page.locator("#image").press("ArrowRight");
    assert.equal(await text("pin"),"고정");
    assert.equal(await text("xy"),(x+1)+" , "+y);
    await page.locator("#image").press("ArrowLeft");
    if(f.world&&meta.hasDump&&fs.existsSync(path.join(path.dirname(file),"frame.ram"))){
      const hit=JSON.parse(execFileSync(engine,["dump","pixel",path.join(path.dirname(file),"frame.ram"),String(x),String(y),"--json"]));
      const props=await page.locator("#pixelValues .line b").allTextContents();
      assert.equal(props[1],hit.triangle?"#"+hit.triangle.toLocaleString("en-US"):"배경");
      assert.ok(Math.abs(Number(props[2])-hit.depth)<0.000002);
      assert.equal(Number(props[3].replaceAll(",","")),hit.overdraw);
      if(hit.triangle){
        // The report decodes the sRGB8 layers while the CLI probes full precision.
        for (const [index, name] of [[4,"roughness"],[5,"metallic"],[6,"ambient_visibility"]]){
          assert.ok(Math.abs(Number(props[index])-hit.surface[name])<.006, name);
        }
      }
    }
    assert.equal((await download("saveImage")).subarray(1,4).toString(),"PNG");
    await click("inspectTime");
    assert.equal(+await page.inputValue("#slider"),f.index);
  }else assert.ok(await page.isVisible("#noGraphics"));
  await tab("data");
  if(meta.n>25){await click("forward");await click("back")}
  await page.locator("#grid th button").nth(1).click();
  const first=Number((await page.locator("#grid tbody tr:first-child td:nth-child(2)").innerText()).replace(",","").replace("<",""));
  assert.ok(Math.abs(first-meta.largest/1e6)<=.001);
  await page.check("#onlySlow");
  const over=json.samples.filter(x=>Math.max(x.cpu_ns,x.gpu_ns)>Math.floor(1e9/json.frame_hz)).length;
  assert.equal(await page.locator("#grid tbody tr").count(),Math.min(25,over));
  await page.uncheck("#onlySlow");await page.fill("#find","0");
  assert.equal(await page.locator("#grid tbody tr").count(),1);
  await page.click("#grid tbody button");
  assert.equal(+await page.inputValue("#slider"),0);
  for (const width of [1320,768,390,320]){
    await page.setViewportSize({width,height:920});
    for(const name of tabs) {
      await tab(name);
      const overflow=await page.evaluate(()=>document.documentElement.scrollWidth-innerWidth);
      assert.equal(overflow,0,name+" layout overflow at "+width);
      if(process.env.RELAY_SCREENSHOTS&&[1320,390].includes(width)){
        const dir=process.env.RELAY_SCREENSHOTS;
        fs.mkdirSync(dir,{recursive:true});
        await page.screenshot({path:path.join(dir,name+"-"+width+".png")});
      }
    }
  }
  await page.close();
  assert.deepEqual(errors,[]);
  console.log(file,meta.n,"frames",meta.frame?.views.length||0,"layers • offline report interactions passed");
}
(async()=>{
  const files=process.argv.slice(2);assert.ok(files.length,"provide at least one report");
  const browser=await chromium.launch({headless:true});
  try{for(const file of files)await check(browser,file)}finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
