const fs=require("node:fs"),path=require("node:path"),assert=require("node:assert/strict");
const root=path.resolve("website");
for(const file of ["index.html","guide.html","privacy.html","404.html"]){
 const html=fs.readFileSync(path.join(root,file),"utf8");
 assert.match(html,/<html lang="en"/);assert.match(html,/<title>/);assert.match(html,/<meta name="viewport"/);
 for(const [,url] of html.matchAll(/(?:src|href)="(\/[^"#?]+)"/g)){
   const p=path.join(root,url);
   assert(fs.existsSync(p),file+": missing "+url);
 }
}
JSON.parse(fs.readFileSync(path.join(root,"vercel.json"),"utf8"));
console.log("Static website references verified.");
