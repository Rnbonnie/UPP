//! Known user folders inside the guest C: drive.
use std::ptr;

pub const PROFILE:&str=r"C:\Users\Player";
pub const LOCAL:&str=r"C:\Users\Player\AppData\Local";
pub const ROAMING:&str=r"C:\Users\Player\AppData\Roaming";

fn folder(id:u128)->Option<&'static str>{
    Some(match id {
        0x3eb685db_65f9_4cf6_a03a_e3ef65729f3d=>ROAMING,
        0xf1b32785_6fba_4fcf_9d55_7b8e7f157091=>LOCAL,
        0xa520a1a4_1780_4ff6_bd18_167343c5af16=>r"C:\Users\Player\AppData\LocalLow",
        0x5e6c858f_0e22_4760_9afe_ea3317b67173=>PROFILE,
        0xfdd39ad0_238f_46af_adb4_6c85480369c7=>r"C:\Users\Player\Documents",
        0x4c5c32ff_bb9d_43b0_b5b4_2d72e54eaaa4=>r"C:\Users\Player\Saved Games",
        0x62ab5d82_fdc1_4dc3_a9dd_070d1d495d97=>r"C:\ProgramData",
        0xb4bfcc3a_db2c_424c_b029_7fe99a87c641=>r"C:\Users\Player\Desktop",
        _=>return None,
    })
}

unsafe extern "win64" fn known_folder(id:*const [u8;16],_flags:u32,token:usize,out:*mut *mut u16)->u32 {
    if out.is_null() || id.is_null(){return 0x80070057;}
    *out=ptr::null_mut();
    if token != 0 {return 0x80070006;}
    let mut bytes=*id;
    bytes[..4].reverse(); bytes[4..6].reverse(); bytes[6..8].reverse();
    let guid=u128::from_be_bytes(bytes);
    let Some(path)=folder(guid) else {
        eprintln!("[upp] unknown folder {guid:032x}");return 0x80070057;
    };
    if std::fs::create_dir_all(tux_kernel::vfs::resolve_guest_path(path,false)).is_err(){
        return 0x80070005;
    }
    let buf:Vec<_>=path.encode_utf16().chain([0]).collect();
    let mem=tux_kernel::extra::win_co_task_mem_alloc(buf.len()*2) as *mut u16;
    if mem.is_null(){return 0x8007000e;}
    ptr::copy_nonoverlapping(buf.as_ptr(),mem,buf.len());
    *out=mem;
    0
}

/// Matches the TEMP and TMP environment variables.
pub const TEMP:&str=r"C:\Temp\";

/// Windows returns the length without NUL on success and the required size with NUL otherwise.
unsafe fn temp_path<T:Copy>(cap:u32,out:*mut T,units:&[T],zero:T)->u32 {
    let _=std::fs::create_dir_all(tux_kernel::vfs::resolve_guest_path(TEMP,false));
    if out.is_null() || (cap as usize)<=units.len() {return units.len() as u32+1;}
    ptr::copy_nonoverlapping(units.as_ptr(),out,units.len());
    *out.add(units.len())=zero;
    units.len() as u32
}
unsafe extern "win64" fn temp_a(cap:u32,out:*mut u8)->u32 { temp_path(cap,out,TEMP.as_bytes(),0) }
unsafe extern "win64" fn temp_w(cap:u32,out:*mut u16)->u32 {
    let units:Vec<u16>=TEMP.encode_utf16().collect();
    temp_path(cap,out,&units,0)
}

pub fn lookup(dll:&str,name:&str)->Option<usize>{
    let dll=tux_kernel::registry::normalize_dll_name(dll);
    let kernel=matches!(dll.as_str(),"kernel32.dll"|"kernelbase.dll") || dll.starts_with("api-ms-win-core-file-");
    Some(match name {
        "SHGetKnownFolderPath" if dll=="shell32.dll"=>known_folder as *const (),
        "GetTempPathA"|"GetTempPath2A" if kernel=>temp_a as *const (),
        "GetTempPathW"|"GetTempPath2W" if kernel=>temp_w as *const (),
        _=>return None,
    } as usize)
}
