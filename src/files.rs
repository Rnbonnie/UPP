//! Keep Windows stream descriptors separate from Linux descriptor numbers.
//! CRT descriptors (`_open`, `_fileno`) share one numbering starting at 3;
//! 0 to 2 are the standard streams.
use std::{collections::HashMap,ffi::CStr,fs::{File,OpenOptions},io::{Read,Seek,SeekFrom,Write},
          os::unix::fs::OpenOptionsExt,path::PathBuf,sync::{LazyLock,Mutex}};
use tux_crt::stdio::{self,CrtFile};

struct Descriptor { id:i32, sync:Option<File> }
static FILES:LazyLock<Mutex<HashMap<usize,Descriptor>>>=LazyLock::new(Default::default);
/// Descriptors from `_open`. `_O_TEMPORARY` files are deleted on `_close`.
struct Fd { file:File, path:PathBuf, temporary:bool }
static FDS:LazyLock<Mutex<HashMap<i32,Fd>>>=LazyLock::new(Default::default);

fn free_id(files:&HashMap<usize,Descriptor>,fds:&HashMap<i32,Fd>)->i32{
    (3..i32::MAX).find(|n|!files.values().any(|d|d.id==*n) && !fds.contains_key(n)).unwrap()
}

/// Windows refuses to open a directory as a file (EACCES); Linux allows it read-only.
/// Titles probe "is this pack a zip archive?" by opening the path.
fn is_dir(path:&str)->bool{ tux_kernel::vfs::resolve_guest_path(path,false).is_dir() }
unsafe fn dir_a(name:*const i8)->bool{ !name.is_null() && is_dir(&CStr::from_ptr(name).to_string_lossy()) }
unsafe fn dir_w(name:*const u16)->bool{ !name.is_null() && is_dir(&tux_kernel::extra::read_utf16(name)) }

fn track(stream:*mut CrtFile,path:&str){
    // The underlying CRT uses unbuffered Rust File I/O. Open a second reference
    // to the same file for sync_all, since it exposes no file handle of its own.
    let sync=File::open(tux_kernel::vfs::resolve_guest_path(path,false)).ok();
    let mut files=FILES.lock().unwrap();
    let id=free_id(&files,&FDS.lock().unwrap());
    files.insert(stream as usize,Descriptor{id,sync});
}

unsafe extern "win64" fn open_a(name:*const i8,mode:*const i8)->*mut CrtFile {
    let f=if dir_a(name) { errno(libc::EACCES); std::ptr::null_mut() } else { stdio::crt_fopen(name,mode) };
    if !name.is_null() && trace_files().is_some() && (f.is_null() || trace_files()==Some(true)) {
        eprintln!("[upp] fopen({:?}, {:?}) -> {}", CStr::from_ptr(name), if mode.is_null(){c""}else{CStr::from_ptr(mode)}, if f.is_null(){"FAILED"}else{"ok"});
    }
    if !f.is_null(){track(f,&CStr::from_ptr(name).to_string_lossy());}
    f
}
unsafe extern "win64" fn open_w(name:*const u16,mode:*const u16)->*mut CrtFile {
    let f=if dir_w(name) { errno(libc::EACCES); std::ptr::null_mut() } else { stdio::crt_wfopen(name,mode) };
    if !name.is_null() && trace_files().is_some() && (f.is_null() || trace_files()==Some(true)) {
        eprintln!("[upp] _wfopen({:?}, {:?}) -> {}", tux_kernel::extra::read_utf16(name),
                  if mode.is_null(){String::new()}else{tux_kernel::extra::read_utf16(mode)}, if f.is_null(){"FAILED"}else{"ok"});
    }
    if !f.is_null(){track(f,&tux_kernel::extra::read_utf16(name));}
    f
}
unsafe extern "win64" fn open_sa(out:*mut *mut CrtFile,name:*const i8,mode:*const i8)->i32 {
    if dir_a(name) { if !out.is_null() { *out=std::ptr::null_mut(); } errno(libc::EACCES); return libc::EACCES; }
    let rc=stdio::crt_fopen_s(out,name,mode);
    if rc==0 {track(*out,&CStr::from_ptr(name).to_string_lossy());}
    rc
}
unsafe extern "win64" fn open_sw(out:*mut *mut CrtFile,name:*const u16,mode:*const u16)->i32 {
    if dir_w(name) { if !out.is_null() { *out=std::ptr::null_mut(); } errno(libc::EACCES); return libc::EACCES; }
    let rc=stdio::crt_wfopen_s(out,name,mode);
    if rc==0 {track(*out,&tux_kernel::extra::read_utf16(name));}
    rc
}
extern "win64" fn close(f:*mut CrtFile)->i32 {
    let id=FILES.lock().unwrap().remove(&(f as usize)).map(|d|d.id);
    let rc=stdio::crt_fclose(f);
    // A stream from _fdopen owns its descriptor, as on Windows.
    if let Some(id)=id { if FDS.lock().unwrap().contains_key(&id) { close_fd(id); } }
    rc
}

/// Streams over an `_open` descriptor reopen the same file without truncating it
/// and continue at the descriptor's offset; `_fileno` reports the original number.
unsafe extern "win64" fn fdopen(fd:i32,mode:*const i8)->*mut CrtFile {
    if mode.is_null(){ errno(libc::EINVAL); return std::ptr::null_mut(); }
    let mode=CStr::from_ptr(mode).to_string_lossy();
    let (path,offset)={
        let mut fds=FDS.lock().unwrap();
        let Some(f)=fds.get_mut(&fd) else { errno(libc::EBADF); return std::ptr::null_mut() };
        (f.path.clone(),f.file.stream_position().unwrap_or(0))
    };
    let plus=mode.contains('+');
    let reopen=match mode.chars().next() { Some('a')=>if plus{"a+b"}else{"ab"}, Some('w')=>"r+b", Some('r')=>if plus{"r+b"}else{"rb"}, _=>{ errno(libc::EINVAL); return std::ptr::null_mut(); } };
    let (Ok(path),Ok(reopen))=(std::ffi::CString::new(path.to_string_lossy().into_owned()),std::ffi::CString::new(reopen)) else { errno(libc::EINVAL); return std::ptr::null_mut() };
    let f=stdio::crt_fopen(path.as_ptr(),reopen.as_ptr());
    if f.is_null(){ return f; }
    if let Some(seek)=tux_crt::lookup_symbol("_fseeki64") {
        std::mem::transmute::<usize,unsafe extern "win64" fn(*mut CrtFile,i64,i32)->i32>(seek)(f,offset as i64,0);
    }
    FILES.lock().unwrap().insert(f as usize,Descriptor{id:fd,sync:None});
    f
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

// --- Low-level I/O: _open, _read, _write, _lseek, _close --------------------
const O_WRONLY:i32=1; const O_RDWR:i32=2; const O_APPEND:i32=8; const O_CREAT:i32=0x100;
const O_TRUNC:i32=0x200; const O_EXCL:i32=0x400; const O_TEMPORARY:i32=0x40;

fn errno(e:i32)->i32{ tux_crt::runtime::crt_set_errno(e); -1 }
fn io_errno(e:&std::io::Error)->i32{ errno(e.raw_os_error().unwrap_or(libc::EIO)) }

fn open_path(path:&str,flags:i32,_mode:i32)->i32{
    let resolved=tux_kernel::vfs::resolve_guest_path(path,flags&O_CREAT!=0);
    if resolved.is_dir() { return errno(libc::EACCES); }
    let mut options=OpenOptions::new();
    match flags&3 { 0=>{options.read(true);} O_WRONLY=>{options.write(true);} O_RDWR=>{options.read(true).write(true);} _=>return errno(libc::EINVAL) }
    if flags&O_APPEND!=0 { options.append(true); }
    if flags&O_TRUNC!=0 { options.truncate(true); }
    if flags&O_CREAT!=0 { if flags&O_EXCL!=0 { options.create_new(true); } else { options.create(true); } }
    options.mode(0o644);
    match options.open(&resolved) {
        Ok(file)=>{
            let files=FILES.lock().unwrap();
            let mut fds=FDS.lock().unwrap();
            let id=free_id(&files,&fds);
            fds.insert(id,Fd{file,path:resolved,temporary:flags&O_TEMPORARY!=0});
            id
        }
        Err(e)=>io_errno(&e),
    }
}
unsafe extern "win64" fn open_fd_a(path:*const i8,flags:i32,mode:i32)->i32{
    if path.is_null(){return errno(libc::EINVAL);}
    open_path(&CStr::from_ptr(path).to_string_lossy(),flags,mode)
}
unsafe extern "win64" fn open_fd_w(path:*const u16,flags:i32,mode:i32)->i32{
    if path.is_null(){return errno(libc::EINVAL);}
    open_path(&tux_kernel::extra::read_utf16(path),flags,mode)
}
// _sopen(path, flags, share, mode): sharing modes do not apply on Linux.
unsafe extern "win64" fn sopen_a(path:*const i8,flags:i32,_share:i32,mode:i32)->i32{ open_fd_a(path,flags,mode) }
unsafe extern "win64" fn sopen_w(path:*const u16,flags:i32,_share:i32,mode:i32)->i32{ open_fd_w(path,flags,mode) }
unsafe extern "win64" fn sopen_s_a(out:*mut i32,path:*const i8,flags:i32,_share:i32,mode:i32)->i32{
    if out.is_null(){return libc::EINVAL;}
    let fd=open_fd_a(path,flags,mode);
    *out=fd;
    if fd<0 {*tux_crt::runtime::crt_errno()} else {0}
}
unsafe extern "win64" fn sopen_s_w(out:*mut i32,path:*const u16,flags:i32,_share:i32,mode:i32)->i32{
    if out.is_null(){return libc::EINVAL;}
    let fd=open_fd_w(path,flags,mode);
    *out=fd;
    if fd<0 {*tux_crt::runtime::crt_errno()} else {0}
}
extern "win64" fn close_fd(fd:i32)->i32{
    match FDS.lock().unwrap().remove(&fd) {
        Some(Fd{file,path,temporary})=>{ drop(file); if temporary { let _=std::fs::remove_file(path); } 0 }
        None=>errno(libc::EBADF),
    }
}
unsafe extern "win64" fn read_fd(fd:i32,buf:*mut u8,n:u32)->i32{
    if buf.is_null() && n!=0 {return errno(libc::EINVAL);}
    if fd==0 { return libc::read(0,buf.cast(),n as usize) as i32; }
    let mut fds=FDS.lock().unwrap();
    let Some(f)=fds.get_mut(&fd) else {return errno(libc::EBADF)};
    match f.file.read(std::slice::from_raw_parts_mut(buf,n as usize)) { Ok(k)=>k as i32, Err(e)=>io_errno(&e) }
}
unsafe extern "win64" fn write_fd(fd:i32,buf:*const u8,n:u32)->i32{
    if buf.is_null() && n!=0 {return errno(libc::EINVAL);}
    if matches!(fd,1|2) { return libc::write(fd,buf.cast(),n as usize) as i32; }
    let mut fds=FDS.lock().unwrap();
    let Some(f)=fds.get_mut(&fd) else {return errno(libc::EBADF)};
    match f.file.write(std::slice::from_raw_parts(buf,n as usize)) { Ok(k)=>k as i32, Err(e)=>io_errno(&e) }
}
extern "win64" fn seek_fd64(fd:i32,offset:i64,origin:i32)->i64{
    let mut fds=FDS.lock().unwrap();
    let Some(f)=fds.get_mut(&fd) else {return errno(libc::EBADF) as i64};
    let pos=match origin { 0 if offset>=0=>SeekFrom::Start(offset as u64), 0=>return errno(libc::EINVAL) as i64,
                           1=>SeekFrom::Current(offset), 2=>SeekFrom::End(offset), _=>return errno(libc::EINVAL) as i64 };
    match f.file.seek(pos) { Ok(p)=>p as i64, Err(e)=>io_errno(&e) as i64 }
}
extern "win64" fn seek_fd(fd:i32,offset:i32,origin:i32)->i32{
    let p=seek_fd64(fd,offset as i64,origin);
    if p>i32::MAX as i64 { errno(libc::EINVAL) } else { p as i32 }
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
        "_open"=>open_fd_a as *const (),
        "_fdopen"=>fdopen as *const (),
        "_wopen"=>open_fd_w as *const (),
        "_sopen"=>sopen_a as *const (),
        "_wsopen"=>sopen_w as *const (),
        "_sopen_s"|"_sopen_dispatch"=>sopen_s_a as *const (),
        "_wsopen_s"|"_wsopen_dispatch"=>sopen_s_w as *const (),
        "_close"=>close_fd as *const (),
        "_read"=>read_fd as *const (),
        "_write"=>write_fd as *const (),
        "_lseek"=>seek_fd as *const (),
        "_lseeki64"=>seek_fd64 as *const (),
        _=>return None,
    } as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptors_read_write_seek_and_delete_temporary_files() {
        let path=std::env::temp_dir().join(format!("upp-fd-{}",std::process::id()));
        let name=std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        unsafe {
            // The flags Minecraft uses: write-only, create, truncate, exclusive, binary.
            let fd=open_fd_a(name.as_ptr(),0x8721,0x180);
            assert!(fd>=3);
            assert_eq!(open_fd_a(name.as_ptr(),0x8721,0x180),-1); // _O_EXCL
            assert_eq!(write_fd(fd,b"hello world".as_ptr(),11),11);
            assert_eq!(close_fd(fd),0);
            assert_eq!(close_fd(fd),-1);
            let fd=open_fd_a(name.as_ptr(),O_RDWR,0);
            assert_eq!(seek_fd64(fd,6,0),6);
            let mut buf=[0u8;5];
            assert_eq!(read_fd(fd,buf.as_mut_ptr(),5),5);
            assert_eq!(&buf,b"world");
            assert_eq!(seek_fd(fd,-5,2),6);
            assert_eq!(close_fd(fd),0);
            // _fdopen continues at the descriptor's offset and fclose closes the descriptor.
            let fd=open_fd_a(name.as_ptr(),O_RDWR,0);
            assert_eq!(seek_fd64(fd,6,0),6);
            let f=fdopen(fd,c"r".as_ptr());
            assert!(!f.is_null());
            assert_eq!(fileno(f),fd);
            let mut buf=[0u8;5];
            assert_eq!(stdio::crt_fread(buf.as_mut_ptr(),1,5,f),5);
            assert_eq!(&buf,b"world");
            assert_eq!(close(f),0);
            assert_eq!(close_fd(fd),-1);
            let fd=open_fd_a(name.as_ptr(),O_RDWR|O_TEMPORARY,0);
            assert_eq!(close_fd(fd),0);
        }
        assert!(!path.exists(),"_O_TEMPORARY file deleted on close");
        // Directories cannot be opened as files, as on Windows.
        let dir=std::ffi::CString::new(std::env::temp_dir().to_str().unwrap()).unwrap();
        unsafe {
            assert!(open_a(dir.as_ptr(),c"rb".as_ptr()).is_null());
            assert_eq!(open_fd_a(dir.as_ptr(),0,0),-1);
        }
    }
}

// --- UPP_TRACE_FILES: failed (or, with "all", every) CreateFile call -----------
fn trace_files()->Option<bool>{
    static MODE:std::sync::OnceLock<Option<bool>>=std::sync::OnceLock::new();
    *MODE.get_or_init(||std::env::var("UPP_TRACE_FILES").ok().map(|v|v=="all"))
}
fn report(api:&str,path:&str,access:u32,disposition:u32,handle:usize){
    let failed=handle==usize::MAX||handle==0;
    if failed || trace_files()==Some(true) {
        eprintln!("[upp] {api}({path:?}, access={access:#x}, disposition={disposition}) -> {} err={}",
                  if failed {"FAILED".into()} else {format!("{handle:#x}")}, tux_abi::get_last_error());
    }
}
unsafe extern "win64" fn create_file_w(name:*const u16,access:u32,share:u32,sa:usize,disposition:u32,flags:u32,template:usize)->usize{
    let h=tux_kernel::extra::win_create_file_w(name,access,share,sa,disposition,flags,template);
    let e=tux_abi::get_last_error();
    report("CreateFileW",&if name.is_null(){String::new()}else{tux_kernel::extra::read_utf16(name)},access,disposition,h);
    tux_abi::set_last_error(e);
    h
}
unsafe extern "win64" fn create_file_a(name:*const i8,access:u32,share:u32,sa:usize,disposition:u32,flags:u32,template:usize)->usize{
    let h=tux_kernel::extra::win_create_file_a(name,access,share,sa,disposition,flags,template);
    let e=tux_abi::get_last_error();
    report("CreateFileA",&if name.is_null(){String::new()}else{CStr::from_ptr(name).to_string_lossy().into_owned()},access,disposition,h);
    tux_abi::set_last_error(e);
    h
}
unsafe extern "win64" fn create_file2(name:*const u16,access:u32,share:u32,disposition:u32,params:usize)->usize{
    let h=tux_kernel::extra::win_create_file2(name,access,share,disposition,params);
    let e=tux_abi::get_last_error();
    report("CreateFile2",&if name.is_null(){String::new()}else{tux_kernel::extra::read_utf16(name)},access,disposition,h);
    tux_abi::set_last_error(e);
    h
}
pub fn kernel_lookup(dll:&str,name:&str)->Option<usize>{
    trace_files()?;
    let dll=tux_kernel::registry::normalize_dll_name(dll);
    if !matches!(dll.as_str(),"kernel32.dll"|"kernelbase.dll") && !dll.starts_with("api-ms-win-core-file-") {return None;}
    Some(match name {
        "CreateFileW"=>create_file_w as *const () as usize,
        "CreateFileA"=>create_file_a as *const () as usize,
        "CreateFile2"=>create_file2 as *const () as usize,
        _=>return None,
    })
}
