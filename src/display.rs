//! Single headless monitor matching the kernel's 1920x1080 client rectangle.
const MONITOR:usize=0x20001;
const DESKTOP:usize=0x10000;
const WIDTH:i32=1920;
const HEIGHT:i32=1080;

extern "win64" fn desktop()->usize{DESKTOP}
extern "win64" fn dpi(hwnd:usize)->u32{if hwnd==0{0}else{96}}
extern "win64" fn metrics(which:i32)->i32{
    match which{
        0|16|61|78=>WIDTH,
        1|17|62|79=>HEIGHT,
        2|3=>17,
        4=>23,
        5|6|19|80|81=>1,
        7|8=>3,
        11..=14=>32,
        32|33=>8,
        49|50=>16,
        _=>0,
    }
}
extern "win64" fn from_window(hwnd:usize,flags:u32)->usize{
    if hwnd==0 && flags==0{0}else{MONITOR}
}
extern "win64" fn from_point(bits:u64,flags:u32)->usize{
    let point=[bits as i32,(bits>>32) as i32];
    if flags!=0 || ((0..WIDTH).contains(&point[0]) && (0..HEIGHT).contains(&point[1])){MONITOR}else{0}
}
unsafe extern "win64" fn monitor_info(h:usize,out:*mut i32)->i32{
    if h!=MONITOR || out.is_null() || !matches!(*out,40|104){return 0;}
    let data=[0,0,WIDTH,HEIGHT,0,0,WIDTH,HEIGHT,1];
    std::ptr::copy_nonoverlapping(data.as_ptr(),out.add(1),9);
    if *out==104{
        let name=out.add(10).cast::<u16>();
        for (i,c) in r"\\.\DISPLAY1".encode_utf16().chain([0]).enumerate(){*name.add(i)=c;}
    }
    1
}

pub fn lookup(dll:&str,name:&str)->Option<usize>{
    let dll=tux_kernel::registry::normalize_dll_name(dll);
    if dll!="user32.dll" && !dll.starts_with("api-ms-win-ntuser-"){return None;}
    Some(match name{
        "GetDesktopWindow"=>desktop as *const (),
        "AdjustWindowRectEx"=>adjust as *const (),
        "OffsetRect"=>offset as *const (),
        "SetRect"=>set_rect as *const (),
        "PtInRect"=>contains as *const (),
        "IntersectRect"=>intersect as *const (),
        "MonitorFromRect"=>from_rect as *const (),
        "CreateWindowExW"=>create as *const (),
        "LoadCursorW"|"LoadIconW"=>load_image as *const (),
        "GetWindowRect"=>tux_kernel::extra::win_get_client_rect as *const (),
        "GetDpiForWindow"=>dpi as *const (),
        "GetSystemMetrics"=>metrics as *const (),
        "MonitorFromWindow"=>from_window as *const (),
        "MonitorFromPoint"=>from_point as *const (),
        "GetMonitorInfoW"=>monitor_info as *const (),
        _=>return None,
    } as usize)
}

// Non-client area at 96 DPI, using the same fixed metrics as GetSystemMetrics.
unsafe extern "win64" fn adjust(rect:*mut [i32;4],style:u32,menu:i32,ex:u32)->i32{
    if rect.is_null(){return 0;}
    let mut border=if style & 0x40000!=0 {metrics(32)} else if style & 0x400000!=0 || ex&1!=0 {metrics(7)} else if style&0x800000!=0{metrics(5)}else{0};
    if ex&0x200!=0 {border+=2;}
    let title=if style & 0xc00000==0xc00000{metrics(4)}else{0};
    let [l,t,r,b]=*rect;
    *rect=[l.saturating_sub(border),t.saturating_sub(border+title+if menu!=0{19}else{0}),r.saturating_add(border),b.saturating_add(border)];
    1
}

extern "win64" fn load_image(instance:usize,id:usize)->usize{
    // Only shared system resources have handles on the headless display.
    if instance==0 && (32512..=32672).contains(&id){return 0x30000+id;}
    tux_abi::set_last_error(1814);
    0
}

unsafe extern "win64" fn create(ex:u32,class:usize,title:usize,style:u32,x:i32,y:i32,w:i32,h:i32,parent:usize,menu:usize,instance:usize,param:usize)->usize {
    use std::ffi::CString;
    let to_utf8=|v:usize|if v>65535{CString::new(tux_kernel::extra::read_utf16(v as *const u16)).ok()}else{None};
    let c=to_utf8(class);
    let t=to_utf8(title);
    let hwnd=tux_kernel::extra::win_create_window_ex_a(ex,c.as_ref().map_or(class,|s|s.as_ptr() as usize),t.as_ref().map_or(title,|s|s.as_ptr() as usize),style,x,y,w,h,parent,menu,instance,param);
    eprintln!("[upp] headless CreateWindowExW {w}x{h} -> {hwnd:#x}");
    hwnd
}

type Rect=[i32;4];
unsafe extern "win64" fn offset(rect:*mut Rect,x:i32,y:i32)->i32{
    if rect.is_null(){return 0;}
    for (n,delta) in (*rect).iter_mut().zip([x,y,x,y]){*n=n.wrapping_add(delta);}
    1
}
unsafe extern "win64" fn set_rect(rect:*mut Rect,l:i32,t:i32,r:i32,b:i32)->i32{
    if rect.is_null(){return 0;}
    *rect=[l,t,r,b];1
}
unsafe extern "win64" fn contains(rect:*const Rect,bits:u64)->i32{
    if rect.is_null(){return 0;}
    let [l,t,r,b]=*rect;
    ((l..r).contains(&(bits as i32)) && (t..b).contains(&((bits>>32) as i32))) as i32
}
unsafe extern "win64" fn intersect(dst:*mut Rect,a:*const Rect,b:*const Rect)->i32{
    if dst.is_null() || a.is_null() || b.is_null(){return 0;}
    let (a,b)=(*a,*b);
    let result=[a[0].max(b[0]),a[1].max(b[1]),a[2].min(b[2]),a[3].min(b[3])];
    let valid=result[0]<result[2] && result[1]<result[3];
    *dst=if valid{result}else{[0;4]};
    valid as i32
}
unsafe extern "win64" fn from_rect(rect:*const Rect,flags:u32)->usize{
    let mut tmp=[0;4];
    if flags!=0 || intersect(&mut tmp,rect,&[0,0,WIDTH,HEIGHT])!=0 {MONITOR}else{0}
}
