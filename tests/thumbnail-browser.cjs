// Optional real-browser smoke test. Uses an isolated Chrome profile and a disposable LAN share.
const fs=require("node:fs"),os=require("node:os"),path=require("node:path"),{spawn}=require("node:child_process"),assert=require("node:assert/strict");
const [chrome,url]=process.argv.slice(2),profile=fs.mkdtempSync(path.join(os.tmpdir(),"lansprig-chrome-"));
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const proc=spawn(chrome,["--headless=new","--remote-debugging-port=0","--remote-debugging-address=127.0.0.1","--user-data-dir="+profile,"--no-first-run","--no-default-browser-check","--window-size=1280,900","about:blank"],{stdio:"ignore",windowsHide:true});
let ws,seq=0;const pending=new Map();
async function call(method,params={}){const id=++seq;return new Promise((resolve,reject)=>{const timer=setTimeout(()=>{pending.delete(id);reject(new Error("CDP timeout: "+method))},10000);pending.set(id,{resolve,reject,timer});ws.send(JSON.stringify({id,method,params}))})}
async function evaluate(expression){const r=await call("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true,userGesture:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value}
(async()=>{
 try{
  const file=path.join(profile,"DevToolsActivePort");for(let i=0;i<100&&!fs.existsSync(file);i++)await sleep(100);
  const port=fs.readFileSync(file,"utf8").split(/\r?\n/)[0];
  const targets=await(await fetch("http://127.0.0.1:"+port+"/json/list")).json(),page=targets.find(t=>t.type==="page");
  ws=new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve,reject)=>{ws.addEventListener("open",resolve,{once:true});ws.addEventListener("error",reject,{once:true})});
  ws.addEventListener("message",e=>{const m=JSON.parse(e.data);if(m.id&&pending.has(m.id)){const p=pending.get(m.id);pending.delete(m.id);clearTimeout(p.timer);m.error?p.reject(Error(JSON.stringify(m.error))):p.resolve(m.result)}});
  await call("Page.navigate",{url});
  for(let i=0;i<100;i++){if(await evaluate("!!document.querySelector('#grid') && document.documentElement.classList.contains('enhanced')"))break;await sleep(100)}
  assert.equal(await evaluate("document.querySelectorAll('.file-thumbnail').length"),0,"List view should not generate thumbnails");
  await evaluate("document.getElementById('grid').click()");
  const check=()=>evaluate("Array.from(document.querySelectorAll('.entry')).map(r=>({name:r.dataset.name,kind:r.dataset.kind,thumb:!!r.querySelector('.has-thumbnail canvas'),width:r.querySelector('canvas')?.width||0}))");
  let result;for(let i=0;i<100;i++){result=await check();if(result.some(x=>x.kind==="image"&&x.thumb)&&result.some(x=>x.kind==="video"&&x.thumb))break;await sleep(200)}
  console.log(JSON.stringify(result));
  assert.ok(result.some(x=>x.name==="sample.png"&&x.thumb&&x.width>0),"Image thumbnail not generated");
  assert.ok(result.some(x=>x.name==="sample.mp4"&&x.thumb&&x.width>0),"Video thumbnail not generated");
  assert.ok(result.some(x=>x.name==="broken.mp4"&&!x.thumb),"Invalid video must keep its icon");
  assert.ok(result.every(x=>x.width<=320),"Thumbnail width exceeded");
  assert.ok(await evaluate("getComputedStyle(document.querySelector('[data-name=\"sample.mp4\"] .media-overlay')).display==='grid'"));
  await evaluate("document.querySelector('[data-name=\"sample.mp4\"] .file-main').click()");
  for(let i=0;i<50;i++){if(await evaluate("!!document.querySelector('#media-viewer[open] video') && document.querySelector('#media-viewer video').readyState>=2"))break;await sleep(200)}
  assert.ok(await evaluate("document.querySelector('#media-viewer[open] video')?.readyState>=2"),"Video popup did not load");
  assert.ok(await evaluate("document.querySelector('#media-viewer video').controls"));
  await evaluate("document.getElementById('media-close').click()");
  await sleep(150);
  assert.ok(await evaluate("!document.getElementById('media-viewer').open && !document.querySelector('#media-stage video')"),"Video popup did not release media");
  await evaluate("document.querySelector('[data-name=\"sample.png\"] .file-main').click()");
  for(let i=0;i<50;i++){if(await evaluate("document.querySelector('#media-viewer[open] img')?.naturalWidth>0"))break;await sleep(200)}
  assert.ok(await evaluate("document.querySelector('#media-viewer[open] img')?.naturalWidth>0"),"Image popup did not load");
  await call("Input.dispatchKeyEvent",{type:"keyDown",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
  await call("Input.dispatchKeyEvent",{type:"keyUp",key:"Escape",code:"Escape",windowsVirtualKeyCode:27});
  await sleep(150);
  assert.ok(await evaluate("!document.getElementById('media-viewer').open && !document.querySelector('#media-stage img')"),"Escape did not close image popup");
  console.log("Video and image popup tests passed");

  await evaluate("document.getElementById('list').click()");
  assert.ok(await evaluate("Array.from(document.querySelectorAll('canvas.file-thumbnail')).every(c=>getComputedStyle(c).display==='none')"));
  console.log("Real Chrome thumbnail tests passed");
 }finally{
  if(ws?.readyState===WebSocket.OPEN){try{await call("Browser.close")}catch{}ws.close()}
  if(proc.exitCode===null)proc.kill();
  await sleep(400);try{fs.rmSync(profile,{recursive:true,force:true,maxRetries:3,retryDelay:300})}catch{}
 }
})().catch(e=>{console.error(e);process.exitCode=1});