import assert from "node:assert/strict";
import {existsSync, mkdirSync, writeFileSync} from "node:fs";
import {join, resolve} from "node:path";
import {DatabaseSync} from "node:sqlite";
import {createFixture} from "../../scripts/bench/fixture.mjs";

// Clear between literals so the test GIF has a constant three-bit LZW code size.
function indexedFrame(width,height,index,left,disposal,delay) {
  const bytes=[];let word=0,bits=0;
  function emit(code){word|=code<<bits;bits+=3;while(bits>=8){bytes.push(word&255);word>>=8;bits-=8;}}
  for(let n=0;n<width*height;n++){emit(4);emit(index);}
  emit(5);if(bits)bytes.push(word&255);
  const blocks=[];for(let i=0;i<bytes.length;i+=255){const chunk=bytes.slice(i,i+255);blocks.push(chunk.length,...chunk);}
  return [33,249,4,disposal<<2|1,delay,0,0,0,44,left,0,0,0,width,0,height,0,0,2,...blocks,0];
}
function animatedGif(width,height){
  return Buffer.from([...Buffer.from("GIF89a"),width,0,height,0,0x81,0,0,0,0,0,199,65,49,47,142,99,48,91,177,
    33,255,11,...Buffer.from("NETSCAPE2.0"),3,1,0,0,0,
    ...indexedFrame(width,height,1,0,1,25),...indexedFrame(width/2,height,2,0,3,25),
    ...indexedFrame(width/2,height,3,width/2,2,25),59]);
}
const root=resolve(process.argv[2]??".orchestra/cpui-fixture");
assert(!existsSync(root),"Choose a fresh fixture directory");
mkdirSync(root,{recursive:true});
const fixture=createFixture(root);
const image=animatedGif(96,48);
writeFileSync(join(root,"workspace","history.gif"),image);
const db=new DatabaseSync(join(fixture.native,"thread_history_1.sqlite"));
const id=fixture.ids.text.slice("codex:".length);
const replace=db.prepare("update thread_items set item_json=? where thread_id=? and rollout_ordinal=?");
const table="## Fixture review\n\nMixed text · 中文 · العربية\n\n| File | Result |\n| --- | --- |\n| sample.txt | OK |\n\n$$\\frac{1}{2}$$\n\n```rust\nlet n = 2;\n```";
replace.run(JSON.stringify({id:"row-2997",type:"userMessage",content:[{type:"text",text:"Inspect the attachment."},{type:"image",url:"data:image/gif;base64,"+image.toString("base64")}]}),id,2997);
replace.run(JSON.stringify({id:"row-2998",type:"agentMessage",text:table}),id,2998);
db.close();
