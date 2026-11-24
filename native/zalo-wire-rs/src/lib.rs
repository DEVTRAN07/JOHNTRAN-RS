use aes::{Aes128, Aes192, Aes256};
use aes_gcm::{aead::{consts::U16, generic_array::GenericArray, Aead, KeyInit, Payload}, AesGcm};
use base64::{engine::general_purpose, Engine as _};
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use napi::bindgen_prelude::AsyncTask;
use napi::{Env, Task};
use napi_derive::napi;
use std::io::Read;
const MAX_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
type Aes128Gcm16 = AesGcm<Aes128, U16>;
type Aes192Gcm16 = AesGcm<Aes192, U16>;
type Aes256Gcm16 = AesGcm<Aes256, U16>;
fn b64(value: &str) -> Result<Vec<u8>, String> {
    general_purpose::STANDARD.decode(value).or_else(|_| general_purpose::STANDARD_NO_PAD.decode(value))
      .or_else(|_| general_purpose::URL_SAFE.decode(value)).or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(value))
      .map_err(|e| format!("invalid base64: {e}"))
}
fn decrypt(key: &[u8], iv: &[u8], aad: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let nonce = GenericArray::<u8, U16>::from_slice(iv);
    match key.len() {
        16 => Aes128Gcm16::new_from_slice(key).map_err(|_| "bad AES-128 key".to_string())?.decrypt(nonce,Payload{msg:data,aad}).map_err(|_|"AES-GCM authentication failed".into()),
        24 => Aes192Gcm16::new_from_slice(key).map_err(|_| "bad AES-192 key".to_string())?.decrypt(nonce,Payload{msg:data,aad}).map_err(|_|"AES-GCM authentication failed".into()),
        32 => Aes256Gcm16::new_from_slice(key).map_err(|_| "bad AES-256 key".to_string())?.decrypt(nonce,Payload{msg:data,aad}).map_err(|_|"AES-GCM authentication failed".into()),
        _ => Err(format!("unsupported AES-GCM key size: {}",key.len())),
    }
}
fn bounded(input: impl Read) -> Result<Vec<u8>,String> {
    let mut reader=input.take(MAX_DECOMPRESSED_BYTES+1); let mut out=Vec::new();
    reader.read_to_end(&mut out).map_err(|e|format!("inflate failed: {e}"))?;
    if out.len() as u64>MAX_DECOMPRESSED_BYTES{return Err("inflate exceeds 64 MiB".into());} Ok(out)
}
fn inflate(input:&[u8])->Result<Vec<u8>,String>{
    if input.starts_with(&[0x1f,0x8b]){return bounded(GzDecoder::new(input));}
    match bounded(ZlibDecoder::new(input)){Ok(out)=>Ok(out),Err(zerr)=>bounded(DeflateDecoder::new(input)).map_err(|derr|format!("{zerr}; raw deflate: {derr}"))}
}
fn decode(input:&str,key_b64:&str,compressed:bool)->Result<String,String>{
    let wire=b64(input)?;if wire.len()<48{return Err("invalid AES-GCM frame length".into());}
    let key=b64(key_b64)?;let plain=decrypt(&key,&wire[..16],&wire[16..32],&wire[32..])?;
    let body=if compressed{inflate(&plain)?}else{plain};String::from_utf8(body).map_err(|e|format!("invalid UTF-8: {e}"))
}
struct DecodeTask{data:String,key:String,compressed:bool}
impl Task for DecodeTask{type Output=String;type JsValue=String;
    fn compute(&mut self)->napi::Result<String>{decode(&self.data,&self.key,self.compressed).map_err(napi::Error::from_reason)}
    fn resolve(&mut self,_env:Env,value:String)->napi::Result<String>{Ok(value)}
}
#[napi(js_name="decodeZaloEventPayload")]
pub fn decode_zalo_event_payload(data:String,key:String,compressed:bool)->AsyncTask<DecodeTask>{
    AsyncTask::new(DecodeTask{data,key,compressed})
}
#[cfg(test)]
mod tests{
    use super::*;use aes_gcm::aead::{Aead,KeyInit,Payload};use flate2::{write::ZlibEncoder,Compression};use std::io::Write;
    fn fixture(plain:&[u8],compressed:bool)->(String,String){
      let key=[0x42u8;32];let iv=[0x18u8;16];let aad=[0x63u8;16];
      let body=if compressed{let mut z=ZlibEncoder::new(Vec::new(),Compression::default());z.write_all(plain).unwrap();z.finish().unwrap()}else{plain.to_vec()};
      let cipher=Aes256Gcm16::new_from_slice(&key).unwrap();let encrypted=cipher.encrypt(GenericArray::<u8,U16>::from_slice(&iv),Payload{msg:&body,aad:&aad}).unwrap();
      let mut wire=Vec::new();wire.extend_from_slice(&iv);wire.extend_from_slice(&aad);wire.extend_from_slice(&encrypted);
      (general_purpose::STANDARD.encode(wire),general_purpose::STANDARD.encode(key))
    }
    #[test]fn roundtrips_compressed_and_plain(){let p=br#"{"id":7}"#;for c in [false,true]{let(d,k)=fixture(p,c);assert_eq!(decode(&d,&k,c).unwrap(),String::from_utf8(p.to_vec()).unwrap());}}
    #[test]fn rejects_tampered_tag(){let(d,k)=fixture(br#"{"x":1}"#,false);let mut b=general_purpose::STANDARD.decode(d).unwrap();let n=b.len()-1;b[n]^=1;assert!(decode(&general_purpose::STANDARD.encode(b),&k,false).is_err());}
    #[test]fn enforces_inflate_limit(){let b=vec![b'x';(MAX_DECOMPRESSED_BYTES+1)as usize];assert!(bounded(b.as_slice()).unwrap_err().contains("64 MiB"));}
}
