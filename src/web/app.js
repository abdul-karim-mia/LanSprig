/* Generic Android VIEW intent. No app-specific packages or custom schemes. */
function externalIntent(platform,kind,mime,raw){
 if(platform!=="Android"||kind==="folder")return null;
 let u;try{u=new URL(raw)}catch{return null}
 if(!["http:","https:"].includes(u.protocol)||u.username||u.password||u.hash)return null;
 // Decode only unreserved characters so file extensions are visible to Android.
 u.pathname=u.pathname.replace(/%([0-9a-f]{2})/gi,(m,h)=>{const c=String.fromCharCode(parseInt(h,16));return /[A-Za-z0-9._~-]/.test(c)?c:m});
 const type=kind==="video"?"video/*":kind==="audio"?"audio/*":kind==="image"?"image/*":/^[a-z0-9][a-z0-9!#$&^_.+-]*\/[a-z0-9][a-z0-9!#$&^_.+-]*$/i.test(mime)?mime:"application/octet-stream";
 return "intent://"+u.href.slice(u.protocol.length+2)+"#Intent;scheme="+u.protocol.slice(0,-1)+";action=android.intent.action.VIEW;type="+type+";S.browser_fallback_url="+encodeURIComponent(u.href)+";end";
}

// Thumbnail work stays on the receiver. Only visible grid cards are queued.
function setupThumbnails(rows){
 if(!("IntersectionObserver" in window))return;
 const browser=document.querySelector(".browser"),queue=[],visible=new Set(),states=new Map();
 let running=0,stopped=false;
 const MAX_ACTIVE=2,MAX_EDGE=320,TIMEOUT=12000;
 const eligible=rows.filter(r=>r.dataset.kind==="video"||r.dataset.kind==="image"&&r.dataset.mime!=="image/svg+xml");
 function draw(row,source,w,h){
  if(!w||!h||stopped)return false;
  const scale=Math.min(1,MAX_EDGE/Math.max(w,h)),canvas=document.createElement("canvas");
  canvas.width=Math.max(1,Math.round(w*scale));canvas.height=Math.max(1,Math.round(h*scale));
  canvas.className="file-thumbnail";canvas.setAttribute("aria-hidden","true");
  const ctx=canvas.getContext("2d");if(!ctx)return false;
  ctx.drawImage(source,0,0,canvas.width,canvas.height);
  const slot=row.querySelector(".file-icon");slot.append(canvas);slot.classList.add("has-thumbnail");
  return true;
 }
 function load(row){
  return new Promise(resolve=>{
   const href=row.querySelector(".file-main").href,video=row.dataset.kind==="video";
   const source=document.createElement(video?"video":"img");
   let finished=false,seekRequested=false,timer;
   function done(success){
    if(finished)return;finished=true;clearTimeout(timer);
    source.onload=source.onerror=source.onloadedmetadata=source.onloadeddata=source.onseeked=null;
    if(video){source.pause();source.removeAttribute("src");source.load()}else source.removeAttribute("src");
    states.set(row,success?"done":"failed");resolve();
   }
   function capture(){try{done(draw(row,source,video?source.videoWidth:source.naturalWidth,video?source.videoHeight:source.naturalHeight))}catch{done(false)}}
   timer=setTimeout(()=>done(false),TIMEOUT);
   source.onerror=()=>done(false);
   if(video){
    source.muted=true;source.playsInline=true;source.preload="metadata";
    source.onloadedmetadata=()=>{
     if(!source.videoWidth||!source.videoHeight){done(false);return}
     // Seek once, avoiding a whole-file download and avoiding autoplay.
     const d=source.duration,target=Number.isFinite(d)&&d>0?Math.min(1,d*.1):0;
     if(target>.05){seekRequested=true;try{source.currentTime=target}catch{done(false)}}
     else if(source.readyState>=2)capture();
    };
    source.onloadeddata=()=>{if(!seekRequested&&!source.seeking)capture()};
    source.onseeked=()=>{if(source.readyState>=2)capture()};
   }else{
    source.decoding="async";source.onload=capture;
   }
   source.src=href;
  });
 }
 function pump(){
  if(stopped||document.hidden||!browser.classList.contains("grid-mode"))return;
  while(running<MAX_ACTIVE&&queue.length){
   const row=queue.shift();
   if(states.get(row)!=="queued")continue;
   if(!visible.has(row)||row.hidden){states.delete(row);continue}
   states.set(row,"loading");running++;
   load(row).finally(()=>{running--;pump()});
  }
 }
 function enqueue(row){
  if(!states.has(row)&&visible.has(row)&&!row.hidden){
   states.set(row,"queued");queue.push(row);
  }
 }
 const observer=new IntersectionObserver(changes=>{
  for(const change of changes){
   const row=change.target;
   if(change.isIntersecting){visible.add(row);if(browser.classList.contains("grid-mode"))enqueue(row)}
   else{visible.delete(row);if(states.get(row)==="queued"){states.delete(row);const i=queue.indexOf(row);if(i>=0)queue.splice(i,1)}}
  }
  pump();
 },{rootMargin:"80px 0px"});
 for(const row of eligible)observer.observe(row);
 const viewObserver=new MutationObserver(()=>{if(browser.classList.contains("grid-mode")){for(const row of visible)enqueue(row);pump()}else{queue.length=0;for(const [row,state] of states)if(state==="queued")states.delete(row)}});
 viewObserver.observe(browser,{attributes:true,attributeFilter:["class"]});
 document.addEventListener("visibilitychange",()=>{if(!document.hidden)pump()});
 window.addEventListener("pagehide",()=>{stopped=true;observer.disconnect();viewObserver.disconnect();queue.length=0});
}


function setupMediaViewer(rows){
 const dialog=document.getElementById("media-viewer"),stage=document.getElementById("media-stage"),title=document.getElementById("media-title"),status=document.getElementById("media-status"),close=document.getElementById("media-close"),download=document.getElementById("media-download");
 if(typeof dialog.showModal!=="function")return;
 let media=null,opener=null;
 function release(){
  if(media){media.onerror=null;media.onload=null;media.onloadeddata=null;media.oncanplay=null;if(media instanceof HTMLMediaElement){media.pause();media.removeAttribute("src");media.load()}else media.removeAttribute("src");media=null}
  stage.replaceChildren();
 }
 function dismiss(){if(dialog.open)dialog.close()}
 function open(row,trigger){
  release();opener=trigger;
  const url=row.querySelector(".file-main").href,kind=row.dataset.kind,name=row.dataset.name,isVideo=kind==="video";
  title.textContent=name;download.href=url+"?download=1";status.textContent=isVideo?"Loading video…":"Loading image…";status.hidden=false;
  media=document.createElement(isVideo?"video":"img");
  const current=media;
  current.className="viewer-media";
  current.onerror=()=>{if(media===current){status.textContent="This file cannot be previewed in your browser. You can download it instead.";status.hidden=false}};
  if(isVideo){
   current.controls=true;current.playsInline=true;current.preload="metadata";
   current.onloadeddata=()=>{if(media===current)status.hidden=true};
  }else{
   current.alt=name;current.onload=()=>{if(media===current)status.hidden=true};
  }
  stage.append(current);
  dialog.showModal();close.focus();
  current.src=url;
  if(isVideo)current.play().catch(()=>{});
 }
 for(const row of rows){
  if(!["video","image"].includes(row.dataset.kind)||row.dataset.mime==="image/svg+xml")continue;
  const link=row.querySelector(".file-main"),action=row.querySelector(".browser-open");
  for(const trigger of [link,action])trigger.addEventListener("click",event=>{
   if(event.button!==0||event.ctrlKey||event.metaKey||event.shiftKey||event.altKey)return;
   event.preventDefault();open(row,trigger);
  });
 }
 close.addEventListener("click",dismiss);
 dialog.addEventListener("click",event=>{if(event.target===dialog)dismiss()});
 dialog.addEventListener("close",()=>{release();status.hidden=true;if(opener?.isConnected)opener.focus();opener=null});
 window.addEventListener("pagehide",release);
}


function setupWriteActions(rows,notify){
 const panel=document.getElementById("write-actions");if(!panel)return;
 const mode=document.body.dataset.permission,canEdit=mode==="edit";
 const base=new URL(location.pathname.replace(/\/?$/,"/"),location.href);
 const dest=name=>new URL(encodeURIComponent(name),base);
 const input=document.getElementById("upload-files"),progress=document.getElementById("write-progress"),status=document.getElementById("write-status");
 let busy=false;
 function valid(name){return name&&name!== "."&&name!==".."&&!/[\\/:*?"<>|\x00-\x1f]/.test(name)&&!/[. ]$/.test(name)}
 async function request(method,url,headers={}){
  const r=await fetch(url,{method,headers,cache:"no-store"});if(!r.ok)throw Error(await r.text()||("HTTP "+r.status));
 }
 async function doAction(fn){
  if(busy)return;busy=true;panel.classList.add("working");status.textContent="Working…";
  try{await fn();location.reload()}catch(e){status.textContent=e.message;notify(e.message)}finally{busy=false;panel.classList.remove("working");progress.hidden=true}
 }
 function upload(file,url,overwrite){
  return new Promise((resolve,reject)=>{
   const xhr=new XMLHttpRequest();xhr.open("PUT",url.href);if(!overwrite)xhr.setRequestHeader("If-None-Match","*");
   xhr.upload.onprogress=e=>{progress.hidden=false;if(e.lengthComputable)progress.value=e.loaded/e.total;else progress.removeAttribute("value");};
   xhr.onload=()=>xhr.status>=200&&xhr.status<300?resolve():reject(Error(xhr.responseText||("Upload failed: HTTP "+xhr.status)));
   xhr.onerror=()=>reject(Error("Network error during upload"));xhr.onabort=()=>reject(Error("Upload cancelled"));xhr.send(file);
  })
 }
 function uploadAll(files){if(!files.length)return;doAction(async()=>{
   let done=0;for(const file of files){
    if(!valid(file.name))throw Error("Invalid filename");
    const existing=rows.some(r=>r.dataset.name.toLocaleLowerCase()===file.name.toLocaleLowerCase());
    let overwrite=false;
    if(existing){if(!canEdit)throw Error(file.name+" already exists");if(!confirm("Replace "+file.name+"?"))continue;overwrite=true}
    status.textContent="Uploading "+(++done)+" / "+files.length+": "+file.name;
    progress.hidden=false;progress.value=0;
    await upload(file,dest(file.name),overwrite)
   }
  })}
 input.addEventListener("change",()=>{uploadAll([...input.files]);input.value=""});
 document.getElementById("new-folder").onclick=()=>{const name=prompt("New folder name");if(name===null)return;if(!valid(name)){notify("Invalid folder name");return}doAction(()=>request("MKCOL",dest(name)))};
 const area=document.querySelector(".browser");
 area.addEventListener("dragover",e=>{if(e.dataTransfer.types.includes("Files")){e.preventDefault();area.classList.add("drop-ready")}});
 area.addEventListener("dragleave",e=>{if(!area.contains(e.relatedTarget))area.classList.remove("drop-ready")});
 area.addEventListener("drop",e=>{if(e.dataTransfer.types.includes("Files")){e.preventDefault();area.classList.remove("drop-ready");uploadAll([...e.dataTransfer.files])}});
 if(canEdit)for(const row of rows){
  const url=new URL(row.querySelector(".file-main").href),actions=row.querySelector(".row-actions");
  const button=(label,svg,fn)=>{const b=document.createElement("button");b.type="button";b.className="icon-btn edit-action";b.title=label;b.setAttribute("aria-label",label+" "+row.dataset.name);b.innerHTML=svg;b.onclick=fn;actions.append(b)};
  button("Rename",'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m14 5 5 5M4 20l4-1 12-12-5-5L3 14z"/></svg>',()=>{
   const name=prompt("Rename",row.dataset.name);if(name===null||name===row.dataset.name)return;if(!valid(name)){notify("Invalid name");return}
   doAction(()=>request("MOVE",url,{Destination:dest(name).href,Overwrite:"F"}))
  });
  button("Delete",'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 10v7M14 10v7"/></svg>',()=>{
   if(confirm("Delete "+row.dataset.name+" from the host computer?"+(row.dataset.kind==="folder"?" Only empty folders can be deleted.":"")))doAction(()=>request("DELETE",url))
  })
 }
}

(()=>{"use strict";
const $=id=>document.getElementById(id),entries=$("entries"),rows=[...entries.querySelectorAll(".entry")];let toastTimer;
function notify(msg){$("toast").textContent=msg;$("toast").classList.add("visible");clearTimeout(toastTimer);toastTimer=setTimeout(()=>$("toast").classList.remove("visible"),3000)}
function os(){const u=navigator.userAgent,p=navigator.userAgentData?.platform||navigator.platform||"";if(/iPad|iPhone|iPod/i.test(u)||(/Mac/i.test(p)&&navigator.maxTouchPoints>1))return"iOS";if(/Android/i.test(u+" "+p))return"Android";if(/Windows/i.test(u+" "+p))return"Windows";if(/Mac/i.test(u+" "+p))return"macOS";if(/CrOS/i.test(u))return"ChromeOS";if(/Linux/i.test(u+" "+p))return"Linux";return"Other"}
const platform=os(),info={Windows:["Windows","Copy Explorer address","Paste into File Explorer; WebClient must be available."],macOS:["macOS","Copy Finder address","In Finder, press Command + K and paste the address."],Linux:["Linux","Copy WebDAV address","Use a WebDAV-capable file manager."],iOS:["iPhone / iPad","Copy WebDAV address","Use a WebDAV-compatible app."],Android:["Android","Copy WebDAV address","Open files in compatible apps using the external action."],ChromeOS:["ChromeOS","Copy WebDAV address","Use a compatible WebDAV client."],Other:["Your device","Copy WebDAV address","Use a compatible WebDAV client."]}[platform];
$("os").textContent=info[0];$("dav-label").textContent=info[1];$("os-help").textContent=info[2];
function addr(url){const u=new URL(url,location.href);if(platform==="Windows")return "\\\\"+u.hostname+(u.protocol==="https:"?"@SSL":"")+(u.port?"@"+u.port:"")+"\\DavWWWRoot\\"+u.pathname.split("/").filter(Boolean).map(decodeURIComponent).join("\\");if(platform==="Linux")return u.href.replace(/^https:/,"davs:").replace(/^http:/,"dav:");return u.href}
async function copy(value){
 try{if(navigator.clipboard&&window.isSecureContext){await navigator.clipboard.writeText(value);notify("Copied to clipboard");return}}catch{}
 const t=document.createElement("textarea");t.className="copy-field";t.value=value;t.readOnly=true;t.setAttribute("aria-label","Copy this address");$("copy-fallback").replaceChildren(t);$("copy-fallback").hidden=false;t.focus();t.select();
 let ok=false;try{ok=document.execCommand("copy")}catch{}
 if(ok){$("copy-fallback").hidden=true;$("copy-fallback").replaceChildren();notify("Copied to clipboard")}else{notify("Select and copy the address manually")}
}
$("dav").addEventListener("click",()=>copy(addr(location.origin+location.pathname)));
for(const row of rows){
 const href=row.querySelector(".file-main").getAttribute("href"),url=new URL(href,location.href).href;
 row.querySelector(".copy-url").addEventListener("click",()=>copy(url));
 const a=row.querySelector(".external-intent");
 if(a){
  const intent=externalIntent(platform,row.dataset.kind,row.dataset.mime,url);
  if(intent){a.href=intent;a.removeAttribute("aria-disabled");a.title="Open in compatible installed app";a.setAttribute("aria-label","Open "+row.dataset.name+" in external app");}
  else{a.removeAttribute("href");a.setAttribute("aria-disabled","true");a.title="External intents are supported on Android; copy the URL to open in another app.";a.setAttribute("aria-label",a.title);a.addEventListener("click",e=>{e.preventDefault();notify("External intents require Android. Copy the file URL instead.")});}
 }
}
function filter(){let q=$("search").value.toLocaleLowerCase().trim(),n=0;for(const r of rows){r.hidden=!r.dataset.name.toLocaleLowerCase().includes(q);if(!r.hidden)n++}$("empty").hidden=n!==0||rows.length===0}
$("search").addEventListener("input",filter);
$("sort").addEventListener("change",()=>{let s=$("sort").value;let list=[...rows];list.sort((a,b)=>{let ad=a.dataset.kind==="folder",bd=b.dataset.kind==="folder";if(ad!==bd)return ad?-1:1;if(s==="size"||s==="size-desc"){let d=Number(a.dataset.size)-Number(b.dataset.size);if(d)return s==="size"?d:-d}if(s==="type"){let d=a.dataset.kind.localeCompare(b.dataset.kind);if(d)return d}let d=a.dataset.name.localeCompare(b.dataset.name,undefined,{numeric:true,sensitivity:"base"});return s==="name-desc"?-d:d});for(let r of list)entries.append(r)});
function pref(k,v){try{if(v!==undefined)localStorage.setItem("lansprig."+k,v);return localStorage.getItem("lansprig."+k)}catch{return null}}
function layout(mode){let grid=mode==="grid";document.querySelector(".browser").classList.toggle("grid-mode",grid);$("grid").classList.toggle("active",grid);$("list").classList.toggle("active",!grid);$("grid").setAttribute("aria-pressed",String(grid));$("list").setAttribute("aria-pressed",String(!grid));pref("layout",mode)}
$("grid").onclick=()=>layout("grid");$("list").onclick=()=>layout("list");layout(pref("layout")==="grid"?"grid":"list");
let t=pref("theme");if(t==="dark"||t==="light")document.documentElement.dataset.theme=t;$("theme").onclick=()=>{let dark=document.documentElement.dataset.theme==="dark"||(!document.documentElement.dataset.theme&&matchMedia("(prefers-color-scheme:dark)").matches);let next=dark?"light":"dark";document.documentElement.dataset.theme=next;pref("theme",next)};
let until=Date.now()+Number($("expiry").dataset.seconds)*1000;let lastCheck=0,checking=false,unavailable=false;
function tick(){let n=Math.max(0,Math.ceil((until-Date.now())/1000));$("expiry").textContent=n>=3600?Math.floor(n/3600)+"h "+Math.floor(n%3600/60)+"m left":n>=60?Math.floor(n/60)+"m "+n%60+"s left":n+"s left";$("expiry").parentElement.classList.toggle("warn",n<60);$("expired").hidden=n>0&&!unavailable;if((Date.now()-lastCheck>15000||n===0&&Date.now()-lastCheck>5000)&&!checking){lastCheck=Date.now();checking=true;fetch(location.pathname+"?status=1",{cache:"no-store"}).then(r=>{if(!r.ok){if(r.status===404){unavailable=true;$("expired").hidden=false}throw Error("unavailable")}return r.json()}).then(j=>{if(j.permission&&j.permission!==document.body.dataset.sharePermission){location.reload();return}until=Date.now()+j.seconds*1000;unavailable=false;$("expired").hidden=true}).catch(()=>{}).finally(()=>checking=false)}}tick();setInterval(tick,1000);
document.documentElement.classList.add("enhanced");
setupThumbnails(rows);
setupMediaViewer(rows);
setupWriteActions(rows,notify);
})();