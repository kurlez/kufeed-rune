//! Admin/member full-text fetch helpers and AES-256-GCM shard decryption.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::model::{doc_html, parse_reader_doc, ReaderDoc};

pub const READER_AAD: &[u8] = b"df-reader";

pub fn derive_reader_key(reader_key: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"df-reader-v1:");
    hasher.update(reader_key.as_bytes());
    hasher.finalize().into()
}

pub fn decrypt_shard(bytes: &[u8], reader_key: &str) -> Result<Vec<u8>, String> {
    if bytes.len() < 12 + 16 {
        return Err("加密分片太短".into());
    }
    let (iv, rest) = bytes.split_at(12);
    let key = derive_reader_key(reader_key);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    cipher
        .decrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: rest,
                aad: READER_AAD,
            },
        )
        .map_err(|_| "无法解密阅读分片".into())
}

pub fn encrypt_shard(plain: &[u8], reader_key: &str, iv: [u8; 12]) -> Result<Vec<u8>, String> {
    let key = derive_reader_key(reader_key);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let sealed = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: plain,
                aad: READER_AAD,
            },
        )
        .map_err(|_| "无法加密阅读分片".to_string())?;
    let mut out = iv.to_vec();
    out.extend(sealed);
    Ok(out)
}

pub fn looks_like_pub(v: &Value) -> bool {
    v.get("items").map(Value::is_object).unwrap_or(false)
        && v.get("imgs").map(Value::is_object).unwrap_or(false)
}

pub fn parse_readerkey(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.get("key")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

#[derive(Clone, Debug, Default)]
pub struct PubIndex {
    pub imgs: std::collections::HashMap<String, ImgRef>,
    pub items: std::collections::HashMap<String, PubItem>,
}

#[derive(Clone, Debug)]
pub struct ImgRef {
    pub shard: i64,
    pub offset: usize,
    pub length: usize,
    pub width: f32,
    pub height: f32,
    pub mime: String,
}

#[derive(Clone, Debug, Default)]
pub struct PubItem {
    pub tabs: Vec<String>,
    pub rt: i64,
    pub g: Option<i64>,
    pub sum: Option<ReaderDoc>,
    pub web_fail: Option<(String, String)>,
}

pub fn parse_pub(text: &str) -> Result<PubIndex, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    parse_pub_value(&v)
}

pub fn parse_pub_value(v: &Value) -> Result<PubIndex, String> {
    let mut out = PubIndex::default();
    if let Some(Value::Object(imgs)) = v.get("imgs") {
        for (k, val) in imgs {
            if let Some(img) = parse_img_ref(val) {
                out.imgs.insert(k.clone(), img);
            }
        }
    }
    if let Some(Value::Object(items)) = v.get("items") {
        for (id, val) in items {
            out.items.insert(id.clone(), parse_pub_item(val));
        }
    }
    Ok(out)
}

fn parse_img_ref(v: &Value) -> Option<ImgRef> {
    let arr = v.as_array()?;
    if arr.len() < 6 {
        return None;
    }
    Some(ImgRef {
        shard: arr[0].as_i64().or_else(|| arr[0].as_u64().map(|n| n as i64))?,
        offset: arr[1].as_u64()? as usize,
        length: arr[2].as_u64()? as usize,
        width: arr[3].as_f64().unwrap_or(0.0) as f32,
        height: arr[4].as_f64().unwrap_or(0.0) as f32,
        mime: arr[5].as_str().unwrap_or("w").to_string(),
    })
}

fn parse_pub_item(v: &Value) -> PubItem {
    let mut tabs = Vec::new();
    if let Some(Value::Array(a)) = v.get("tabs") {
        for t in a {
            if let Some(s) = t.as_str() {
                tabs.push(s.to_string());
            }
        }
    }
    let web_fail = v.get("webFail").map(|w| {
        (
            w.get("reason").and_then(Value::as_str).unwrap_or("").to_string(),
            w.get("excerpt").and_then(Value::as_str).unwrap_or("").to_string(),
        )
    });
    PubItem {
        tabs,
        rt: v.get("rt").and_then(Value::as_i64).unwrap_or(0),
        g: v.get("g").and_then(Value::as_i64),
        sum: v.get("sum").and_then(parse_reader_doc),
        web_fail,
    }
}

pub fn slice_image<'a>(shard: &'a [u8], img: &ImgRef) -> Result<&'a [u8], String> {
    let end = img.offset.saturating_add(img.length);
    if end > shard.len() {
        return Err("图片分片切片越界".into());
    }
    Ok(&shard[img.offset..end])
}

pub fn gated_docs(v: &Value, id: &str) -> (Option<ReaderDoc>, Option<ReaderDoc>) {
    let node = v.get(id).unwrap_or(v);
    (
        node.get("full").and_then(parse_reader_doc),
        node.get("web").and_then(parse_reader_doc),
    )
}

pub fn doc_body(doc: &ReaderDoc) -> String {
    doc_html(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_shard_roundtrip_matches_layout() {
        let key = "dGVzdC1yZWFkZXIta2V5LTMyLWJ5dGVzLWxvbmchIQ==";
        let plain = br#"{"e8facf02c1":{"full":{"html":"<p>full</p>","chars":4,"mins":1.0,"props":{}},"web":{"html":"<p>web</p>","chars":3,"mins":1.0,"props":{},"meta":{"site":"X"}}}}"#;
        let iv = [7u8; 12];
        let packed = encrypt_shard(plain, key, iv).unwrap();
        assert_eq!(&packed[..12], &iv);
        let opened = decrypt_shard(&packed, key).unwrap();
        assert_eq!(opened, plain);
        let v: Value = serde_json::from_slice(&opened).unwrap();
        let (full, web) = gated_docs(&v, "e8facf02c1");
        assert_eq!(full.unwrap().html, "<p>full</p>");
        assert_eq!(web.unwrap().html, "<p>web</p>");
    }

    #[test]
    fn rejects_wrong_key_and_short_buffers() {
        let packed = encrypt_shard(b"hello-reader", "right-key", [1u8; 12]).unwrap();
        assert!(decrypt_shard(&packed, "wrong-key").is_err());
        assert!(decrypt_shard(&[0u8; 8], "right-key").is_err());
    }
}
