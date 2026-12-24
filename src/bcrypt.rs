//! CNG (bcrypt.dll) hashing, HMAC and RSA signature verification.
//! Real cryptography: a failed check reports STATUS_INVALID_SIGNATURE, never success.
//! Supports algorithm handles from BCryptOpenAlgorithmProvider and the Windows 10
//! pseudo-handles (BCRYPT_SHA256_ALG_HANDLE and friends). Private-key operations,
//! symmetric ciphers and key export are not implemented and report STATUS_NOT_SUPPORTED.
use md5::Md5;
use num_bigint::BigUint;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex},
};
use tux_kernel::extra::read_utf16;

const SUCCESS: u32 = 0;
const INVALID_HANDLE: u32 = 0xc000_0008;
const INVALID_PARAMETER: u32 = 0xc000_000d;
const BUFFER_TOO_SMALL: u32 = 0xc000_0023;
const NOT_SUPPORTED: u32 = 0xc000_00bb;
const NOT_FOUND: u32 = 0xc000_0225;
const INVALID_SIGNATURE: u32 = 0xc000_a000;

const HMAC_FLAG: u32 = 0x8; // BCRYPT_ALG_HANDLE_HMAC_FLAG
const PAD_PKCS1: u32 = 0x2;
const PAD_PSS: u32 = 0x8;
const RSA_PUBLIC_MAGIC: u32 = 0x3141_5352; // "RSA1"

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Rsa,
    Rng,
}

impl Kind {
    fn from_name(name: &str) -> Option<Kind> {
        Some(match name.to_ascii_uppercase().as_str() {
            "MD5" => Kind::Md5,
            "SHA1" => Kind::Sha1,
            "SHA256" => Kind::Sha256,
            "SHA384" => Kind::Sha384,
            "SHA512" => Kind::Sha512,
            "RSA" => Kind::Rsa,
            "RNG" => Kind::Rng,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Md5 => "MD5",
            Kind::Sha1 => "SHA1",
            Kind::Sha256 => "SHA256",
            Kind::Sha384 => "SHA384",
            Kind::Sha512 => "SHA512",
            Kind::Rsa => "RSA",
            Kind::Rng => "RNG",
        }
    }
    fn digest_len(self) -> usize {
        match self {
            Kind::Md5 => 16,
            Kind::Sha1 => 20,
            Kind::Sha256 => 32,
            Kind::Sha384 => 48,
            Kind::Sha512 => 64,
            _ => 0,
        }
    }
    fn block_len(self) -> usize {
        match self {
            Kind::Sha384 | Kind::Sha512 => 128,
            Kind::Md5 | Kind::Sha1 | Kind::Sha256 => 64,
            _ => 0,
        }
    }
    fn is_hash(self) -> bool { self.digest_len() != 0 }
    /// DER DigestInfo prefix for EMSA-PKCS1-v1_5.
    fn digest_info(self) -> &'static [u8] {
        match self {
            Kind::Md5 => &[0x30, 0x20, 0x30, 0x0c, 0x06, 0x08, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x05, 0x05, 0x00, 0x04, 0x10],
            Kind::Sha1 => &[0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14],
            Kind::Sha256 => &[0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20],
            Kind::Sha384 => &[0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00, 0x04, 0x30],
            Kind::Sha512 => &[0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00, 0x04, 0x40],
            _ => &[],
        }
    }
}

#[derive(Clone)]
enum Hasher {
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
}
impl Hasher {
    fn new(kind: Kind) -> Option<Hasher> {
        Some(match kind {
            Kind::Md5 => Hasher::Md5(Md5::new()),
            Kind::Sha1 => Hasher::Sha1(Sha1::new()),
            Kind::Sha256 => Hasher::Sha256(Sha256::new()),
            Kind::Sha384 => Hasher::Sha384(Sha384::new()),
            Kind::Sha512 => Hasher::Sha512(Sha512::new()),
            _ => return None,
        })
    }
    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
            Hasher::Sha384(h) => h.update(data),
            Hasher::Sha512(h) => h.update(data),
        }
    }
    fn finish(self) -> Vec<u8> {
        match self {
            Hasher::Md5(h) => h.finalize().to_vec(),
            Hasher::Sha1(h) => h.finalize().to_vec(),
            Hasher::Sha256(h) => h.finalize().to_vec(),
            Hasher::Sha384(h) => h.finalize().to_vec(),
            Hasher::Sha512(h) => h.finalize().to_vec(),
        }
    }
}
fn digest(kind: Kind, parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Hasher::new(kind).expect("hash algorithm");
    for p in parts {
        h.update(p);
    }
    h.finish()
}

struct Alg {
    kind: Kind,
    hmac: bool,
}
/// Hash or HMAC in progress. HMAC keeps the padded key for the outer pass.
#[derive(Clone)]
struct Hash {
    kind: Kind,
    inner: Hasher,
    outer_key: Option<Vec<u8>>,
    secret: Option<Vec<u8>>,
}
impl Hash {
    fn new(kind: Kind, secret: Option<&[u8]>) -> Hash {
        let mut inner = Hasher::new(kind).expect("hash algorithm");
        let outer_key = secret.map(|key| {
            let mut key = if key.len() > kind.block_len() { digest(kind, &[key]) } else { key.to_vec() };
            key.resize(kind.block_len(), 0);
            inner.update(&key.iter().map(|b| b ^ 0x36).collect::<Vec<_>>());
            key.iter().map(|b| b ^ 0x5c).collect()
        });
        Hash { kind, inner, outer_key, secret: secret.map(<[u8]>::to_vec) }
    }
    fn finish(self) -> Vec<u8> {
        let inner = self.inner.finish();
        match self.outer_key {
            Some(key) => digest(self.kind, &[&key, &inner]),
            None => inner,
        }
    }
}
struct RsaKey {
    n: BigUint,
    e: BigUint,
    bits: u32,
}

enum Object {
    Alg(Alg),
    Hash(Hash),
    Key(RsaKey),
}

/// Live handles, so a stale or foreign pointer is rejected instead of dereferenced.
static HANDLES: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(Default::default);

fn insert(object: Object) -> usize {
    let handle = Box::into_raw(Box::new(object)) as usize;
    HANDLES.lock().unwrap().insert(handle);
    handle
}
fn with<T>(handle: usize, f: impl FnOnce(&mut Object) -> T) -> Option<T> {
    let handles = HANDLES.lock().unwrap();
    // The lock serializes access; guest threads may share a handle.
    handles.contains(&handle).then(|| f(unsafe { &mut *(handle as *mut Object) }))
}
fn remove(handle: usize) -> Option<Object> {
    HANDLES.lock().unwrap().remove(&handle).then(|| *unsafe { Box::from_raw(handle as *mut Object) })
}

/// Windows 10 pseudo-handles for algorithms that need no BCryptOpenAlgorithmProvider.
fn pseudo(handle: usize) -> Option<(Kind, bool)> {
    Some(match handle {
        0x21 => (Kind::Md5, false),
        0x31 => (Kind::Sha1, false),
        0x41 => (Kind::Sha256, false),
        0x51 => (Kind::Sha384, false),
        0x61 => (Kind::Sha512, false),
        0x81 => (Kind::Rng, false),
        0x91 => (Kind::Md5, true),
        0xa1 => (Kind::Sha1, true),
        0xb1 => (Kind::Sha256, true),
        0xc1 => (Kind::Sha384, true),
        0xd1 => (Kind::Sha512, true),
        0xe1 => (Kind::Rsa, false),
        _ => return None,
    })
}
fn algorithm(handle: usize) -> Option<(Kind, bool)> {
    pseudo(handle).or_else(|| with(handle, |o| match o { Object::Alg(a) => Some((a.kind, a.hmac)), _ => None }).flatten())
}

unsafe fn bytes<'a>(p: *const u8, len: u32) -> Option<&'a [u8]> {
    if len == 0 { Some(&[]) } else if p.is_null() { None } else { Some(std::slice::from_raw_parts(p, len as usize)) }
}
unsafe fn text(p: *const u16) -> Option<String> { (!p.is_null()).then(|| read_utf16(p)) }

unsafe extern "win64" fn open(out: *mut usize, id: *const u16, _implementation: *const u16, flags: u32) -> u32 {
    let Some(name) = text(id) else { return INVALID_PARAMETER };
    if out.is_null() { return INVALID_PARAMETER; }
    let Some(kind) = Kind::from_name(&name) else {
        eprintln!("[upp] BCryptOpenAlgorithmProvider({name:?}) not supported");
        return NOT_FOUND;
    };
    let hmac = flags & HMAC_FLAG != 0;
    if hmac && !kind.is_hash() { return NOT_SUPPORTED; }
    *out = insert(Object::Alg(Alg { kind, hmac }));
    SUCCESS
}
extern "win64" fn close(handle: usize, _flags: u32) -> u32 {
    if pseudo(handle).is_some() { return SUCCESS; }
    match remove(handle) {
        Some(Object::Alg(_)) => SUCCESS,
        Some(other) => { HANDLES.lock().unwrap().insert(Box::into_raw(Box::new(other)) as usize); INVALID_HANDLE }
        None => INVALID_HANDLE,
    }
}

enum Value {
    Dword(u32),
    Text(&'static str),
}
unsafe extern "win64" fn get_property(handle: usize, name: *const u16, out: *mut u8, cap: u32, written: *mut u32, _flags: u32) -> u32 {
    let Some(name) = text(name) else { return INVALID_PARAMETER };
    if written.is_null() { return INVALID_PARAMETER; }
    let kind = algorithm(handle).map(|a| a.0).or_else(|| with(handle, |o| match o {
        Object::Hash(h) => Some(h.kind),
        Object::Key(_) => Some(Kind::Rsa),
        Object::Alg(a) => Some(a.kind),
    }).flatten());
    let Some(kind) = kind else { return INVALID_HANDLE };
    let key_bits = with(handle, |o| if let Object::Key(k) = o { Some(k.bits) } else { None }).flatten();
    let value = match name.as_str() {
        // Callers allocate this for the hash object; UPP keeps its own state.
        "ObjectLength" => Value::Dword(if kind.is_hash() { 0x200 } else { 0 }),
        "HashDigestLength" if kind.is_hash() => Value::Dword(kind.digest_len() as u32),
        "HashBlockLength" if kind.is_hash() => Value::Dword(kind.block_len() as u32),
        "AlgorithmName" => Value::Text(kind.name()),
        "KeyLength" | "KeyStrength" if key_bits.is_some() => Value::Dword(key_bits.unwrap()),
        _ => {
            eprintln!("[upp] BCryptGetProperty({:?}, {name:?}) not supported", kind.name());
            return NOT_SUPPORTED;
        }
    };
    let data: Vec<u8> = match value {
        Value::Dword(v) => v.to_le_bytes().to_vec(),
        Value::Text(s) => s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(),
    };
    *written = data.len() as u32;
    if out.is_null() { return SUCCESS; }
    if (cap as usize) < data.len() { return BUFFER_TOO_SMALL; }
    std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    SUCCESS
}

#[allow(clippy::too_many_arguments)]
unsafe extern "win64" fn create_hash(alg: usize, out: *mut usize, _object: *mut u8, _object_len: u32,
                                     secret: *const u8, secret_len: u32, _flags: u32) -> u32 {
    let Some((kind, hmac)) = algorithm(alg) else { return INVALID_HANDLE };
    if !kind.is_hash() { return NOT_SUPPORTED; }
    if out.is_null() { return INVALID_PARAMETER; }
    let Some(secret) = bytes(secret, secret_len) else { return INVALID_PARAMETER };
    *out = insert(Object::Hash(Hash::new(kind, hmac.then_some(secret))));
    SUCCESS
}
unsafe extern "win64" fn hash_data(handle: usize, data: *const u8, len: u32, _flags: u32) -> u32 {
    let Some(data) = bytes(data, len) else { return INVALID_PARAMETER };
    with(handle, |o| match o {
        Object::Hash(h) => { h.inner.update(data); SUCCESS }
        _ => INVALID_HANDLE,
    }).unwrap_or(INVALID_HANDLE)
}
unsafe extern "win64" fn finish_hash(handle: usize, out: *mut u8, len: u32, _flags: u32) -> u32 {
    let Some(kind) = with(handle, |o| if let Object::Hash(h) = o { Some(h.kind) } else { None }).flatten() else { return INVALID_HANDLE };
    if out.is_null() || len as usize != kind.digest_len() { return INVALID_PARAMETER; }
    // A finished hash object is reset, ready for reuse, as in CNG.
    let Some(state) = with(handle, |o| match o {
        Object::Hash(h) => {
            let fresh = Hash::new(h.kind, h.secret.as_deref());
            Some(std::mem::replace(h, fresh))
        }
        _ => None,
    }).flatten() else { return INVALID_HANDLE };
    let result = state.finish();
    std::ptr::copy_nonoverlapping(result.as_ptr(), out, result.len());
    SUCCESS
}
unsafe extern "win64" fn duplicate_hash(handle: usize, out: *mut usize, _object: *mut u8, _len: u32, _flags: u32) -> u32 {
    if out.is_null() { return INVALID_PARAMETER; }
    let Some(copy) = with(handle, |o| if let Object::Hash(h) = o { Some(h.clone()) } else { None }).flatten() else { return INVALID_HANDLE };
    *out = insert(Object::Hash(copy));
    SUCCESS
}
extern "win64" fn destroy_hash(handle: usize) -> u32 {
    match remove(handle) {
        Some(Object::Hash(_)) => SUCCESS,
        Some(other) => { HANDLES.lock().unwrap().insert(Box::into_raw(Box::new(other)) as usize); INVALID_HANDLE }
        None => INVALID_HANDLE,
    }
}
#[allow(clippy::too_many_arguments)]
unsafe extern "win64" fn hash_once(alg: usize, secret: *const u8, secret_len: u32, input: *const u8, input_len: u32,
                                   out: *mut u8, out_len: u32) -> u32 {
    let Some((kind, hmac)) = algorithm(alg) else { return INVALID_HANDLE };
    if !kind.is_hash() { return NOT_SUPPORTED; }
    let (Some(secret), Some(input)) = (bytes(secret, secret_len), bytes(input, input_len)) else { return INVALID_PARAMETER };
    if out.is_null() || out_len as usize != kind.digest_len() { return INVALID_PARAMETER; }
    let mut h = Hash::new(kind, hmac.then_some(secret));
    h.inner.update(input);
    let result = h.finish();
    std::ptr::copy_nonoverlapping(result.as_ptr(), out, result.len());
    SUCCESS
}

/// BCRYPT_RSAKEY_BLOB: Magic, BitLength, cbPublicExp, cbModulus, cbPrime1, cbPrime2,
/// then the exponent and modulus in big-endian order.
#[allow(clippy::too_many_arguments)]
unsafe extern "win64" fn import_key_pair(alg: usize, _import: usize, blob_type: *const u16, out: *mut usize,
                                         input: *const u8, len: u32, _flags: u32) -> u32 {
    let Some((Kind::Rsa, _)) = algorithm(alg) else {
        return if algorithm(alg).is_some() { NOT_SUPPORTED } else { INVALID_HANDLE };
    };
    let Some(blob_type) = text(blob_type) else { return INVALID_PARAMETER };
    if blob_type != "RSAPUBLICBLOB" {
        eprintln!("[upp] BCryptImportKeyPair({blob_type:?}) not supported");
        return NOT_SUPPORTED;
    }
    let (Some(blob), false) = (bytes(input, len), out.is_null()) else { return INVALID_PARAMETER };
    if blob.len() < 24 { return INVALID_PARAMETER; }
    let field = |i: usize| u32::from_le_bytes(blob[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    let (magic, bits, exp_len, mod_len) = (field(0) as u32, field(1) as u32, field(2), field(3));
    if magic != RSA_PUBLIC_MAGIC || exp_len == 0 || mod_len == 0 || blob.len() < 24 + exp_len + mod_len {
        return INVALID_PARAMETER;
    }
    let e = BigUint::from_bytes_be(&blob[24..24 + exp_len]);
    let n = BigUint::from_bytes_be(&blob[24 + exp_len..24 + exp_len + mod_len]);
    *out = insert(Object::Key(RsaKey { n, e, bits }));
    SUCCESS
}
extern "win64" fn destroy_key(handle: usize) -> u32 {
    match remove(handle) {
        Some(Object::Key(_)) => SUCCESS,
        Some(other) => { HANDLES.lock().unwrap().insert(Box::into_raw(Box::new(other)) as usize); INVALID_HANDLE }
        None => INVALID_HANDLE,
    }
}

/// RSAVP1 followed by the encoding check. Returns whether the signature is valid.
fn verify(key: &RsaKey, hash: &[u8], signature: &[u8], scheme: Scheme) -> Result<bool, u32> {
    let k = (key.n.bits() as usize).div_ceil(8);
    if signature.len() != k { return Ok(false); }
    let s = BigUint::from_bytes_be(signature);
    if s >= key.n { return Ok(false); }
    let m = s.modpow(&key.e, &key.n).to_bytes_be();
    let mut em = vec![0u8; k - m.len().min(k)];
    em.extend_from_slice(&m);
    match scheme {
        Scheme::Pkcs1(kind) => {
            let prefix = kind.map_or(&[][..], Kind::digest_info);
            if let Some(kind) = kind { if hash.len() != kind.digest_len() { return Err(INVALID_PARAMETER); } }
            let t_len = prefix.len() + hash.len();
            if k < t_len + 11 { return Ok(false); }
            let mut expected = vec![0x00, 0x01];
            expected.resize(k - t_len - 1, 0xff);
            expected.push(0x00);
            expected.extend_from_slice(prefix);
            expected.extend_from_slice(hash);
            Ok(expected == em)
        }
        Scheme::Pss(kind, salt_len) => Ok(pss_verify(kind, hash, &em, key.n.bits() as usize - 1, salt_len)),
    }
}

#[derive(Clone, Copy)]
enum Scheme {
    Pkcs1(Option<Kind>),
    Pss(Kind, usize),
}

fn mgf1(kind: Kind, seed: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + kind.digest_len());
    let mut counter = 0u32;
    while out.len() < len {
        out.extend(digest(kind, &[seed, &counter.to_be_bytes()]));
        counter += 1;
    }
    out.truncate(len);
    out
}

/// EMSA-PSS-VERIFY (RFC 8017 9.1.2). `em` is k bytes; emLen may be one less.
fn pss_verify(kind: Kind, m_hash: &[u8], em: &[u8], em_bits: usize, salt_len: usize) -> bool {
    let h_len = kind.digest_len();
    let em_len = em_bits.div_ceil(8);
    let em = &em[em.len() - em_len..];
    if m_hash.len() != h_len || em_len < h_len + salt_len + 2 || em[em_len - 1] != 0xbc {
        return false;
    }
    let (masked_db, h) = em[..em_len - 1].split_at(em_len - h_len - 1);
    let unused = 8 * em_len - em_bits;
    if unused > 0 && masked_db[0] >> (8 - unused) != 0 {
        return false;
    }
    let mut db: Vec<u8> = masked_db.iter().zip(mgf1(kind, h, masked_db.len())).map(|(a, b)| a ^ b).collect();
    if unused > 0 { db[0] &= 0xff >> unused; }
    let pad = em_len - h_len - salt_len - 2;
    if db[..pad].iter().any(|&b| b != 0) || db[pad] != 0x01 {
        return false;
    }
    let salt = &db[db.len() - salt_len..];
    digest(kind, &[&[0u8; 8], m_hash, salt]) == h
}

#[allow(clippy::too_many_arguments)]
unsafe extern "win64" fn verify_signature(key: usize, padding: *const usize, hash: *const u8, hash_len: u32,
                                          signature: *const u8, signature_len: u32, flags: u32) -> u32 {
    let (Some(hash), Some(signature)) = (bytes(hash, hash_len), bytes(signature, signature_len)) else { return INVALID_PARAMETER };
    let named = |p: *const usize| -> Result<Option<Kind>, u32> {
        if p.is_null() || *p == 0 { return Ok(None); }
        let name = read_utf16(*p as *const u16);
        Kind::from_name(&name).filter(|k| k.is_hash()).map(Some).ok_or(NOT_SUPPORTED)
    };
    let scheme = if flags & PAD_PKCS1 != 0 {
        match named(padding) { Ok(kind) => Scheme::Pkcs1(kind), Err(e) => return e }
    } else if flags & PAD_PSS != 0 {
        if padding.is_null() { return INVALID_PARAMETER; }
        let salt = *(padding.add(1) as *const u32) as usize;
        match named(padding) { Ok(Some(kind)) => Scheme::Pss(kind, salt), Ok(None) => return INVALID_PARAMETER, Err(e) => return e }
    } else {
        return NOT_SUPPORTED;
    };
    let result = with(key, |o| match o {
        Object::Key(k) => Some(verify(k, hash, signature, scheme)),
        _ => None,
    }).flatten();
    match result {
        None => INVALID_HANDLE,
        Some(Err(status)) => status,
        Some(Ok(true)) => SUCCESS,
        Some(Ok(false)) => INVALID_SIGNATURE,
    }
}

pub fn lookup(dll: &str, name: &str) -> Option<usize> {
    let dll = tux_kernel::registry::normalize_dll_name(dll);
    if dll != "bcrypt.dll" && !dll.starts_with("api-ms-win-security-cryptoapi-") {
        return None;
    }
    let f: *const () = match name {
        "BCryptOpenAlgorithmProvider" => open as _,
        "BCryptCloseAlgorithmProvider" => close as _,
        "BCryptGetProperty" => get_property as _,
        "BCryptCreateHash" => create_hash as _,
        "BCryptHashData" => hash_data as _,
        "BCryptFinishHash" => finish_hash as _,
        "BCryptDuplicateHash" => duplicate_hash as _,
        "BCryptDestroyHash" => destroy_hash as _,
        "BCryptHash" => hash_once as _,
        "BCryptImportKeyPair" => import_key_pair as _,
        "BCryptDestroyKey" => destroy_key as _,
        "BCryptVerifySignature" => verify_signature as _,
        _ => return None,
    };
    Some(f as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

    #[test]
    fn hashes_and_hmac_match_reference_vectors() {
        unsafe {
            let mut alg = 0;
            assert_eq!(open(&mut alg, wide("SHA256").as_ptr(), std::ptr::null(), 0), SUCCESS);
            let (mut len, mut written) = (0u32, 0u32);
            assert_eq!(get_property(alg, wide("HashDigestLength").as_ptr(), (&mut len as *mut u32).cast(), 4, &mut written, 0), SUCCESS);
            assert_eq!((len, written), (32, 4));
            let mut h = 0;
            assert_eq!(create_hash(alg, &mut h, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0), SUCCESS);
            assert_eq!(hash_data(h, b"ab".as_ptr(), 2, 0), SUCCESS);
            assert_eq!(hash_data(h, b"c".as_ptr(), 1, 0), SUCCESS);
            let mut out = [0u8; 32];
            assert_eq!(finish_hash(h, out.as_mut_ptr(), 32, 0), SUCCESS);
            assert_eq!(out.to_vec(), hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
            // The object is reusable after FinishHash.
            assert_eq!(hash_data(h, b"abc".as_ptr(), 3, 0), SUCCESS);
            assert_eq!(finish_hash(h, out.as_mut_ptr(), 32, 0), SUCCESS);
            assert_eq!(out.to_vec(), hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
            assert_eq!(destroy_hash(h), SUCCESS);
            assert_eq!(destroy_hash(h), INVALID_HANDLE);
            assert_eq!(close(alg, 0), SUCCESS);

            // RFC 4231 test case 2, through the BCRYPT_HMAC_SHA256_ALG_HANDLE pseudo-handle.
            let mut mac = [0u8; 32];
            let data = b"what do ya want for nothing?";
            assert_eq!(hash_once(0xb1, b"Jefe".as_ptr(), 4, data.as_ptr(), data.len() as u32, mac.as_mut_ptr(), 32), SUCCESS);
            assert_eq!(mac.to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
            let mut h = 0;
            assert_eq!(create_hash(0xb1, &mut h, std::ptr::null_mut(), 0, b"Jefe".as_ptr(), 4, 0), SUCCESS);
            for _ in 0..2 {
                assert_eq!(hash_data(h, data.as_ptr(), data.len() as u32, 0), SUCCESS);
                assert_eq!(finish_hash(h, mac.as_mut_ptr(), 32, 0), SUCCESS);
                assert_eq!(mac.to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
            }
            let mut sha1 = [0u8; 20];
            assert_eq!(hash_once(0x31, std::ptr::null(), 0, b"abc".as_ptr(), 3, sha1.as_mut_ptr(), 20), SUCCESS);
            assert_eq!(sha1.to_vec(), hex("a9993e364706816aba3e25717850c26c9cd0d89d"));
        }
    }

    // RSA-1024 key and signatures over "UPP bcrypt test" made with OpenSSL 3.5.
    const N: &str = "C4168C08992CF755A4735F63856F8DF3E00E7E7F3667DE83FF53EF1FBE875583F9517E7AE68B813495BBAF6143B20E3ADD7E049F75C37710CE74D3350DE980D3E02960C19E854946B514E06E418888F57BAD17BBA06D37A6AADD5A32B35D69B78BF1DCF1E2D4682BC32456EB14A2B7526F8C0EF915EA910ED8942187D35638A7";
    const PKCS1: &str = "5b750c15663945f648a40958922c0b72836f4b153ca2b2cbb2e0d82b27fc0600937b3c1badcb1eed35d07fb2045edb81cd20a758184a9191e2c2269c57a163d5a4a1762e4c62f1722006908ae2025d08760e18435fa6857f829aeab2ff90983f1160813f9a56f2d3d24af655136217121c5cfcce7aa3e650b0ecd371353cdbfb";
    const PSS: &str = "37df69345200f2e83d033083702c538a818d850111f1089e1a57fba11bceed9e043455ea5031f997d206f2471193bb5404c4c591fd4cbd14b302f97da05881496a9582e1cbac061a29f1e58401544ad1f69ca716948b0d5529c10a4721946d0195e33ece2f8801e869359660c717bf05e9c32a517a3bcb61bd498fd1331fc6ba";

    #[test]
    fn rsa_signatures_verify_and_forgeries_fail() {
        unsafe {
            let n = hex(&N.to_ascii_lowercase());
            let e = [0x01, 0x00, 0x01];
            let mut blob = Vec::new();
            for v in [RSA_PUBLIC_MAGIC, 1024, e.len() as u32, n.len() as u32, 0, 0] {
                blob.extend_from_slice(&v.to_le_bytes());
            }
            blob.extend_from_slice(&e);
            blob.extend_from_slice(&n);
            let mut rsa = 0;
            assert_eq!(open(&mut rsa, wide("RSA").as_ptr(), std::ptr::null(), 0), SUCCESS);
            let mut key = 0;
            assert_eq!(import_key_pair(rsa, 0, wide("RSAPUBLICBLOB").as_ptr(), &mut key, blob.as_ptr(), blob.len() as u32, 0), SUCCESS);
            let mut hash = [0u8; 32];
            assert_eq!(hash_once(0x41, std::ptr::null(), 0, b"UPP bcrypt test".as_ptr(), 15, hash.as_mut_ptr(), 32), SUCCESS);

            let sha256 = wide("SHA256");
            let pkcs1_info = [sha256.as_ptr() as usize];
            let pss_info = [sha256.as_ptr() as usize, 32];
            let check = |sig: &[u8], info: &[usize], flags: u32, h: &[u8]| {
                verify_signature(key, info.as_ptr(), h.as_ptr(), h.len() as u32, sig.as_ptr(), sig.len() as u32, flags)
            };
            let pkcs1 = hex(PKCS1);
            let pss = hex(PSS);
            assert_eq!(check(&pkcs1, &pkcs1_info, PAD_PKCS1, &hash), SUCCESS);
            assert_eq!(check(&pss, &pss_info, PAD_PSS, &hash), SUCCESS);
            // Wrong scheme, altered signature, altered hash, wrong salt length.
            assert_eq!(check(&pss, &pkcs1_info, PAD_PKCS1, &hash), INVALID_SIGNATURE);
            assert_eq!(check(&pkcs1, &pss_info, PAD_PSS, &hash), INVALID_SIGNATURE);
            let mut bad = pkcs1.clone();
            bad[40] ^= 1;
            assert_eq!(check(&bad, &pkcs1_info, PAD_PKCS1, &hash), INVALID_SIGNATURE);
            let mut other = hash;
            other[0] ^= 1;
            assert_eq!(check(&pkcs1, &pkcs1_info, PAD_PKCS1, &other), INVALID_SIGNATURE);
            assert_eq!(check(&pss, &[sha256.as_ptr() as usize, 20], PAD_PSS, &hash), INVALID_SIGNATURE);
            assert_eq!(check(&pkcs1[1..], &pkcs1_info, PAD_PKCS1, &hash), INVALID_SIGNATURE);

            let (mut bits, mut written) = (0u32, 0u32);
            assert_eq!(get_property(key, wide("KeyLength").as_ptr(), (&mut bits as *mut u32).cast(), 4, &mut written, 0), SUCCESS);
            assert_eq!(bits, 1024);
            assert_eq!(destroy_key(key), SUCCESS);
            assert_eq!(close(rsa, 0), SUCCESS);
        }
    }
}
