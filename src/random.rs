//! CryptoAPI ephemeral provider contexts for CryptGenRandom only.
use std::{collections::HashSet,io::Read,sync::{LazyLock,Mutex,atomic::{AtomicUsize,Ordering}}};

static ACTIVE:LazyLock<Mutex<HashSet<usize>>>=LazyLock::new(Default::default);

fn fail(code:u32)->i32 {
    tux_abi::set_last_error(code);
    0
}

unsafe extern "win64" fn acquire(out:*mut usize,container:usize,provider:usize,kind:u32,flags:u32)->i32 {
    if out.is_null(){return fail(87);}
    *out=0;
    // CRYPT_VERIFYCONTEXT with optional CRYPT_SILENT, default RSA provider.
    if container!=0 || provider!=0 || kind!=1 || flags & !0x40 != 0xf0000000 {
        return fail(50);
    }
    static NEXT:AtomicUsize=AtomicUsize::new(1);
    let id=NEXT.fetch_add(1,Ordering::Relaxed);
    ACTIVE.lock().unwrap().insert(id);
    *out=id;
    1
}

extern "win64" fn release(id:usize,flags:u32)->i32{
    if flags!=0{return fail(87);}
    if !ACTIVE.lock().unwrap().remove(&id){return fail(6);}
    1
}

unsafe extern "win64" fn generate(id:usize,len:u32,buf:*mut u8)->i32{
    if !ACTIVE.lock().unwrap().contains(&id){return fail(6);}
    if buf.is_null(){return fail(87);}
    let bytes=std::slice::from_raw_parts_mut(buf,len as usize);
    if std::fs::File::open("/dev/urandom").and_then(|mut source|source.read_exact(bytes)).is_err(){
        return fail(31);
    }
    1
}

pub fn lookup(dll:&str,name:&str)->Option<usize>{
    let dll=tux_kernel::registry::normalize_dll_name(dll);
    if dll!="advapi32.dll" && !dll.starts_with("api-ms-win-security-cryptoapi-"){return None;}
    Some(match name{
        "CryptAcquireContextW"|"CryptAcquireContextA"=>acquire as *const (),
        "CryptGenRandom"=>generate as *const (),
        "CryptReleaseContext"=>release as *const (),
        _=>return None,
    } as usize)
}
