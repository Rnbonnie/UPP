//! Keep Windows stream descriptors separate from Linux descriptor numbers.
use std::{collections::HashMap,ffi::CStr,fs::File, sync::{LazyLock,Mutex}};
use tux_crt::stdio::{self,CrtFile};

struct Descriptor { id:i32, sync:Option<File> }
static FILES:LazyLock<Mutex<HashMap<usize,Descriptor>>>=LazyLock::new(Default::default);

fn track(stream:*mut CrtFile,path:&str){
    // The underlying CRT uses unbuffered Rust File I/O. Open a second reference
    // to the same file for sync_all, since it exposes no file handle of its own.
    let sync=File::open(tux_kernel::vfs::resolve_guest_path(path,false)).ok();
    let mut files=FILES.lock().unwrap();
    let id=(3..i32::MAX).find(|n|!files.values().any(|d|d.id==*n)).unwrap();
    files.insert(stream as usize,Descriptor{id,sync});
}

unsafe extern "win64" fn open_a(name:*const i8,mode:*const i8)->*mut CrtFile {
    let f=stdio::crt_fopen(name,mode);
    if !f.is_null(){track(f,&CStr::from_ptr(name).to_string_lossy());}
    f
}
unsafe extern "win64" fn open_w(name:*const u16,mode:*const u16)->*mut CrtFile {
    let f=stdio::crt_wfopen(name,mode);
    if !f.is_null(){track(f,&tux_kernel::extra::read_utf16(name));}
    f
}
unsafe extern "win64" fn open_sa(out:*mut *mut CrtFile,name:*const i8,mode:*const i8)->i32 {
    let rc=stdio::crt_fopen_s(out,name,mode);
    if rc==0 {track(*out,&CStr::from_ptr(name).to_string_lossy());}
    rc
}
unsafe extern "win64" fn open_sw(out:*mut *mut CrtFile,name:*const u16,mode:*const u16)->i32 {
    let rc=stdio::crt_wfopen_s(out,name,mode);
    if rc==0 {track(*out,&tux_kernel::extra::read_utf16(name));}
    rc
}
extern "win64" fn close(f:*mut CrtFile)->i32 {
    FILES.lock().unwrap().remove(&(f as usize));
    stdio::crt_fclose(f)
}
extern "win64" fn fileno(f:*mut CrtFile)->i32 {
    FILES.lock().unwrap().get(&(f as usize)).map_or_else(||stdio::crt_fileno(f),|d|d.id)
}
extern "win64" fn commit(fd:i32)->i32 {
    let files=FILES.lock().unwrap();
    let Some(file)=files.values().find(|f| f.id==fd).and_then(|d| d.sync.as_ref()) else {
        tux_crt::runtime::crt_set_errno(libc::EBADF);
        return -1;
    };
    if file.sync_all().is_ok(){return 0;}
    tux_crt::runtime::crt_set_errno(libc::EIO);
    -1
}

extern "win64" fn setmaxstdio(new_max: i32) -> i32 {
    if new_max < 20 || new_max > 8192 {
        tux_crt::runtime::crt_set_errno(libc::EINVAL);
        return -1;
    }
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return new_max;
    }
    let target = (new_max as libc::rlim_t).min(lim.rlim_max);
    if target > lim.rlim_cur {
        lim.rlim_cur = target;
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) };
    }
    lim.rlim_cur.min(new_max as libc::rlim_t) as i32
}

pub fn lookup(name:&str)->Option<usize>{
    Some(match name{
        "fopen"|"_fsopen"=>open_a as *const (),
        "_wfopen"|"_wfsopen"=>open_w as *const (),
        "fopen_s"=>open_sa as *const (),
        "_wfopen_s"=>open_sw as *const (),
        "_fileno"=>fileno as *const (),
        "fclose"=>close as *const (),
        "_commit"=>commit as *const (),
        "_setmaxstdio"=>setmaxstdio as *const (),
        _=>return None,
    } as usize)
}
