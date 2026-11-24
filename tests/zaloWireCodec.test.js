"use strict";
const test=require("node:test"),assert=require("node:assert/strict"),crypto=require("node:crypto"),zlib=require("node:zlib");
const native=require("../native"),{decodeEventData}=require("../vendor/zalo-client/dist/cjs/core/utils.cjs");
function encrypted(value,type){
 const key=Buffer.from(Array.from({length:32},(_,i)=>(i*7+19)&255)),iv=Buffer.from(Array.from({length:16},(_,i)=>(i*11+3)&255)),aad=Buffer.from(Array.from({length:16},(_,i)=>(i*13+5)&255));
 const raw=Buffer.from(value),body=type===2?zlib.deflateSync(raw):raw,cipher=crypto.createCipheriv("aes-256-gcm",key,iv,{authTagLength:16});cipher.setAAD(aad);
 const data=Buffer.concat([cipher.update(body),cipher.final(),cipher.getAuthTag()]);
 return {parsed:{encrypt:type,data:encodeURIComponent(Buffer.concat([iv,aad,data]).toString("base64"))},key:key.toString("base64")};
}
test("Rust Zalo wire addon is built in CI",t=>{if(typeof native.decodeZaloEventPayload!=="function"){if(process.env.CI==="true")assert.fail("Missing decodeZaloEventPayload");t.skip("addon not built");return;}assert.equal(native.getZaloWireDiagnostics().active,true);});
test("Rust WebSocket codec matches JS for compressed/plain frames and large IDs",async t=>{
 const decoder=native.decodeZaloEventPayload;if(typeof decoder!=="function"){if(process.env.CI==="true")assert.fail("wire addon missing");t.skip("addon not built");return;}
 const json='{"type":"group_message","messageId":9007199254740997,"body":"Xin chào JOHNTRAN 🚀"}';
 for(const type of [2,3]){const f=encrypted(json,type),a=await decodeEventData(f.parsed,f.key,decoder),b=await decodeEventData(f.parsed,f.key,null);assert.deepEqual(a,b);assert.equal(String(a.messageId),String(b.messageId));}
});
test("Rust decoder rejects altered AES-GCM tags",async t=>{
 const decoder=native.decodeZaloEventPayload;if(typeof decoder!=="function"){if(process.env.CI==="true")assert.fail("wire addon missing");t.skip("addon not built");return;}
 const f=encrypted('{"ok":true}',3),b=Buffer.from(decodeURIComponent(f.parsed.data),"base64");b[b.length-1]^=1;
 await assert.rejects(decodeEventData({...f.parsed,data:encodeURIComponent(b.toString("base64"))},f.key,decoder));
});
test("SDK falls back to JS and records Rust phase after native error",async()=>{
 const f=encrypted('{"ok":true}',3),samples=[],result=await decodeEventData(f.parsed,f.key,async()=>{throw Error("mock failure");},(phase,ms)=>samples.push({phase,ms}));
 assert.equal(result.ok,true);assert.ok(samples.some(v=>v.phase==="ws-decode-rust"));assert.ok(samples.every(v=>Number.isFinite(v.ms)&&v.ms>=0));
});
