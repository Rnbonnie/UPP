//! Headless Windows.UI.Xaml.Application startup. No dispatcher or visual tree yet.
use super::*;

pub(super) const CLASS:&str="Windows.UI.Xaml.Application";
pub(super) const PROPERTY_METADATA:&str="Windows.UI.Xaml.PropertyMetadata";
pub(super) const DEPENDENCY_PROPERTY:&str="Windows.UI.Xaml.DependencyProperty";
// {94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90}
const IAGILE_OBJECT:Guid=[0x94,0x2b,0xea,0x94,0xcc,0xe9,0xe0,0x49,0xc0,0xff,0xee,0x64,0xca,0x8f,0x5b,0x90];
const STATICS:Guid=[0x97,0x99,0x49,0x06,0xb4,0xf7,0xfe,0x45,0xb7,0x63,0x75,0x77,0xd1,0xd3,0xcb,0x4a];
const PARAMS:Guid=[0x2e,0x79,0x1b,0x75,0x72,0x57,0x88,0x44,0x8b,0x87,0xf5,0x47,0xfa,0xa6,0x44,0x74];
// {c1b81cc0-57cd-4f2f-b0a9-e1801b28f76b}
const IPROPERTY_METADATA_FACTORY:Guid=[0xc0,0x1c,0xb8,0xc1,0xcd,0x57,0x2f,0x4f,0xb0,0xa9,0xe1,0x80,0x1b,0x28,0xf7,0x6b];
// {814ef30d-8d18-448a-8644-f2cb51e70380}
const IPROPERTY_METADATA:Guid=[0x0d,0xf3,0x4e,0x81,0x18,0x8d,0x8a,0x44,0x86,0x44,0xf2,0xcb,0x51,0xe7,0x03,0x80];
// {49e5f28f-8259-4d5c-aae0-83d56dbb68d9}
const IDEPENDENCY_PROPERTY_STATICS:Guid=[0x8f,0xf2,0xe5,0x49,0x59,0x82,0x5c,0x4d,0xaa,0xe0,0x83,0xd5,0x6d,0xbb,0x68,0xd9];
// {85b13970-9bc4-4e96-acf1-30c8fd3d55c8}
const IDEPENDENCY_PROPERTY:Guid=[0x70,0x39,0xb1,0x85,0xc4,0x9b,0x96,0x4e,0xac,0xf1,0x30,0xc8,0xfd,0x3d,0x55,0xc8];

type Obj=*const Object;
#[repr(C)]
struct Object {
    vtable:&'static Inspectable,
    iid:Guid,
    name:&'static str,
}

#[repr(C)]
struct Inspectable{
    query:unsafe extern "win64" fn(Obj,*const Guid,*mut Obj)->Hr,
    add_ref:extern "win64" fn(Obj)->u32,
    release:extern "win64" fn(Obj)->u32,
    iids:unsafe extern "win64" fn(Obj,*mut u32,*mut *mut Guid)->Hr,
    name:unsafe extern "win64" fn(Obj,*mut H)->Hr,
    trust:unsafe extern "win64" fn(Obj,*mut i32)->Hr,
}
#[repr(C)]
struct Methods{
    base:Inspectable,
    current:unsafe extern "win64" fn(Obj,*mut usize)->Hr,
    start:unsafe extern "win64" fn(Obj,*const Callback)->Hr,
    load:extern "win64" fn(Obj,usize,usize)->Hr,
    load_at:extern "win64" fn(Obj,usize,usize,i32)->Hr,
}
#[repr(C)]
struct Callback(*const CallbackMethods);
#[repr(C)]
struct CallbackMethods{
    unknown:[usize;3],
    invoke:unsafe extern "win64" fn(*const Callback,Obj)->Hr,
}
const BASE:Inspectable=Inspectable{query,add_ref,release,iids,name,trust};
static METHODS:Methods=Methods{base:BASE,current,start,load,load_at};
static APP:Object=Object{vtable:&METHODS.base,iid:STATICS,name:CLASS};
static ARGS:Object=Object{vtable:&BASE,iid:PARAMS,name:"Windows.UI.Xaml.ApplicationInitializationCallbackParams"};

pub(super) unsafe fn factory(iid:*const Guid,out:*mut This)->Hr{
    let hr=query(&APP,iid,out.cast());
    if hr!=0{eprintln!("[upp] unsupported XAML application interface {:02x?}",iid.as_ref());}
    hr
}

unsafe extern "win64" fn query(this:Obj,iid:*const Guid,out:*mut Obj)->Hr{
    if out.is_null(){return POINTER;}
    *out=ptr::null();
    if iid.is_null(){return POINTER;}
    if matches!((*this).iid,STATICS|FACTORY) {
        *out=match *iid {
            UNKNOWN|INSPECTABLE|IAGILE_OBJECT|STATICS=>&APP,
            FACTORY=>&BUILDER,
            _=>return NO_INTERFACE,
        };
        return 0;
    }
    if !matches!(*iid,UNKNOWN|INSPECTABLE|IAGILE_OBJECT) && *iid!=(*this).iid{return NO_INTERFACE;}
    *out=this;
    0
}
extern "win64" fn add_ref(_:Obj)->u32{2}
extern "win64" fn release(_:Obj)->u32{1}
unsafe extern "win64" fn iids(this:Obj,count:*mut u32,out:*mut *mut Guid)->Hr{
    if out.is_null() || count.is_null(){return POINTER;}
    *count=0;
    *out=tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null(){return 0x8007000eu32 as Hr;}
    **out=(*this).iid;
    *count=1;
    0
}
unsafe extern "win64" fn name(this:Obj,out:*mut H)->Hr{string((*this).name,out)}
unsafe extern "win64" fn trust(_:Obj,out:*mut i32)->Hr{
    if out.is_null(){return POINTER;}
    *out=0;0
}
unsafe extern "win64" fn current(_:Obj,out:*mut usize)->Hr{
    if out.is_null(){return POINTER;}
    *out=if CREATED.get().is_some(){&INSTANCE as Obj as usize}else{0};
    0
}
unsafe extern "win64" fn start(_:Obj,callback:*const Callback)->Hr{
    if callback.is_null(){return INVALID_ARG;}
    eprintln!("[upp] XAML Application.Start: invoking initialization callback");
    let hr=((*(*callback).0).invoke)(callback,&ARGS);
    if hr<0{return hr;}
    eprintln!("[upp] XAML initialization returned; dispatcher unavailable");
    NOT_IMPL
}
extern "win64" fn load(_:Obj,_:usize,_:usize)->Hr{NOT_IMPL}
extern "win64" fn load_at(_:Obj,_:usize,_:usize,_:i32)->Hr{NOT_IMPL}

const FACTORY:Guid=[0x61,0xe3,0xbb,0x93,0x5a,0xbe,0xe3,0x4e,0xb4,0xa3,0x95,0x11,0x8d,0xc9,0x7a,0x89];
const IAPP:Guid=[0xa1,0x61,0xb8,0x74,0x87,0x74,0xa9,0x46,0x9a,0x6e,0xc7,0x8b,0x51,0x27,0x26,0xc5];
#[repr(C)]
struct Builder{
    base:Inspectable,
    create:unsafe extern "win64" fn(Obj,usize,*mut Obj,*mut Obj)->Hr,
}
static BUILDER:Object=Object{vtable:&Builder{base:BASE,create}.base,iid:FACTORY,name:CLASS};
static CREATED:OnceLock<()>=OnceLock::new();
unsafe extern "win64" fn create(_:Obj,_outer:usize,inner:*mut Obj,value:*mut Obj)->Hr{
    if value.is_null(){return POINTER;}
    *value=ptr::null();
    if !inner.is_null(){*inner=ptr::null();}
    if CREATED.set(()).is_err(){return 0x8000000eu32 as Hr;}
    if !inner.is_null(){*inner=&INSTANCE;}
    *value=&INSTANCE;
    eprintln!("[upp] XAML Application instance created");
    0
}

type Handler=extern "win64" fn(Obj,usize,*mut i64)->Hr;
type Accessor=extern "win64" fn(Obj,usize)->Hr;
#[repr(C)]
struct Application{
    base:Inspectable,
    resources:Accessor,
    set_resources:Accessor,
    debug_settings:Accessor,
    theme:unsafe extern "win64" fn(Obj,*mut i32)->Hr,
    set_theme:extern "win64" fn(Obj,i32)->Hr,
    add_unhandled:Handler,
    remove_unhandled:Accessor,
    add_suspending:Handler,
    remove_suspending:Accessor,
    add_resuming:Handler,
    remove_resuming:Accessor,
    exit:extern "win64" fn(Obj)->Hr,
}
static INSTANCE:Object=Object{vtable:&Application{
    base:BASE,resources:unavailable,set_resources:unavailable,debug_settings:unavailable,theme,set_theme,
    add_unhandled:subscribe,remove_unhandled:unavailable,add_suspending:subscribe,remove_suspending:unavailable,add_resuming:subscribe,remove_resuming:unavailable,exit,
}.base,iid:IAPP,name:CLASS};

static THEME:std::sync::atomic::AtomicI32=std::sync::atomic::AtomicI32::new(0);
unsafe extern "win64" fn theme(_:Obj,out:*mut i32)->Hr{
    if out.is_null(){return POINTER;}
    *out=THEME.load(std::sync::atomic::Ordering::Relaxed);0
}
extern "win64" fn set_theme(_:Obj,value:i32)->Hr{
    if !(0..=1).contains(&value){return INVALID_ARG;}
    THEME.store(value,std::sync::atomic::Ordering::Relaxed);0
}
extern "win64" fn unavailable(_:Obj,_:usize)->Hr{NOT_IMPL}
extern "win64" fn subscribe(_:Obj,_:usize,_:*mut i64)->Hr{eprintln!("[upp] XAML event subscription unavailable");NOT_IMPL}
extern "win64" fn exit(_:Obj)->Hr{NOT_IMPL}

// --- PropertyMetadata ---
// IPropertyMetadataFactory is composable (unsealed): outer + inner precede out.
#[repr(C)]
struct PropMetaFactoryVtbl {
    base: Inspectable,
    create_default: unsafe extern "win64" fn(Obj, usize, usize, *mut usize, *mut usize) -> Hr,
    create_default_cb: unsafe extern "win64" fn(Obj, usize, usize, usize, *mut usize, *mut usize) -> Hr,
}
#[repr(C)]
struct PropMetaVtbl {
    query: unsafe extern "win64" fn(*mut PropMetaObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut PropMetaObj) -> u32,
    release: unsafe extern "win64" fn(*mut PropMetaObj) -> u32,
    iids: unsafe extern "win64" fn(*mut PropMetaObj, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut PropMetaObj, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut PropMetaObj, *mut i32) -> Hr,
    default_value: unsafe extern "win64" fn(*mut PropMetaObj, *mut usize) -> Hr,
    default_cb: unsafe extern "win64" fn(*mut PropMetaObj, *mut usize) -> Hr,
}
#[repr(C)]
struct PropMetaObj {
    vtbl: &'static PropMetaVtbl,
    refs: std::sync::atomic::AtomicU32,
    default_value: usize,
    callback: usize,
}
unsafe extern "win64" fn pm_qi(this: *mut PropMetaObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    if !matches!(*iid, UNKNOWN | INSPECTABLE | IPROPERTY_METADATA) { return NO_INTERFACE; }
    pm_add_ref(this);
    *out = this as usize;
    0
}
unsafe extern "win64" fn pm_add_ref(this: *mut PropMetaObj) -> u32 {
    (*this).refs.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}
unsafe extern "win64" fn pm_release(this: *mut PropMetaObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let obj = Box::from_raw(this);
        if obj.default_value != 0 { crate::oleaut::com_release(obj.default_value); }
        if obj.callback != 0 { crate::oleaut::com_release(obj.callback); }
        0
    } else {
        prev - 1
    }
}
unsafe extern "win64" fn pm_iids(_: *mut PropMetaObj, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() { return POINTER; }
    *count = 0;
    *out = tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null() { return 0x8007_000eu32 as Hr; }
    **out = IPROPERTY_METADATA;
    *count = 1;
    0
}
unsafe extern "win64" fn pm_name(_: *mut PropMetaObj, out: *mut H) -> Hr {
    string(PROPERTY_METADATA, out)
}
unsafe extern "win64" fn pm_trust(_: *mut PropMetaObj, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn pm_default_value(this: *mut PropMetaObj, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    let v = (*this).default_value;
    if v != 0 { crate::oleaut::com_add_ref(v); }
    *out = v;
    0
}
unsafe extern "win64" fn pm_default_cb(this: *mut PropMetaObj, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    let v = (*this).callback;
    if v != 0 { crate::oleaut::com_add_ref(v); }
    *out = v;
    0
}
static PM_VTBL: PropMetaVtbl = PropMetaVtbl {
    query: pm_qi, add_ref: pm_add_ref, release: pm_release, iids: pm_iids,
    name: pm_name, trust: pm_trust, default_value: pm_default_value, default_cb: pm_default_cb,
};
unsafe extern "win64" fn pm_create(default_val: usize, cb: usize, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    if default_val != 0 { crate::oleaut::com_add_ref(default_val); }
    if cb != 0 { crate::oleaut::com_add_ref(cb); }
    let obj = Box::into_raw(Box::new(PropMetaObj {
        vtbl: &PM_VTBL,
        refs: std::sync::atomic::AtomicU32::new(1),
        default_value: default_val,
        callback: cb,
    }));
    *out = obj as usize;
    0
}
unsafe extern "win64" fn pm_create_default(
    _: Obj,
    val: usize,
    _outer: usize,
    inner: *mut usize,
    out: *mut usize,
) -> Hr {
    if !inner.is_null() {
        *inner = 0;
    }
    let hr = pm_create(val, 0, out);
    if hr == 0 && !inner.is_null() {
        crate::oleaut::com_add_ref(*out);
        *inner = *out;
    }
    hr
}
unsafe extern "win64" fn pm_create_default_cb(
    _: Obj,
    val: usize,
    cb: usize,
    _outer: usize,
    inner: *mut usize,
    out: *mut usize,
) -> Hr {
    if !inner.is_null() {
        *inner = 0;
    }
    let hr = pm_create(val, cb, out);
    if hr == 0 && !inner.is_null() {
        crate::oleaut::com_add_ref(*out);
        *inner = *out;
    }
    hr
}
static PM_FACTORY_VTBL: PropMetaFactoryVtbl = PropMetaFactoryVtbl {
    base: BASE, create_default: pm_create_default, create_default_cb: pm_create_default_cb,
};
static PM_FACTORY: Object = Object {
    vtable: &PM_FACTORY_VTBL.base, iid: IPROPERTY_METADATA_FACTORY, name: PROPERTY_METADATA,
};
pub(super) unsafe fn property_metadata_factory(iid: *const Guid, out: *mut This) -> Hr {
    let hr = query(&PM_FACTORY, iid, out.cast());
    if hr != 0 { eprintln!("[upp] unsupported PropertyMetadata interface {:02x?}", iid.as_ref()); }
    hr
}

// --- DependencyProperty ---
#[repr(C)]
struct DepPropStaticsVtbl {
    base: Inspectable,
    unset_value: unsafe extern "win64" fn(Obj, *mut usize) -> Hr,
    // TypeName is a 16-byte struct passed by hidden pointer on Win64.
    register: unsafe extern "win64" fn(Obj, H, usize, usize, usize, *mut usize) -> Hr,
    register_attached: unsafe extern "win64" fn(Obj, H, usize, usize, usize, *mut usize) -> Hr,
}
#[repr(C)]
struct DepPropVtbl {
    query: unsafe extern "win64" fn(*mut DepPropObj, *const Guid, *mut usize) -> Hr,
    add_ref: unsafe extern "win64" fn(*mut DepPropObj) -> u32,
    release: unsafe extern "win64" fn(*mut DepPropObj) -> u32,
    iids: unsafe extern "win64" fn(*mut DepPropObj, *mut u32, *mut *mut Guid) -> Hr,
    name: unsafe extern "win64" fn(*mut DepPropObj, *mut H) -> Hr,
    trust: unsafe extern "win64" fn(*mut DepPropObj, *mut i32) -> Hr,
    get_metadata: unsafe extern "win64" fn(*mut DepPropObj, usize, *mut usize) -> Hr,
}
#[repr(C)]
struct DepPropObj {
    vtbl: &'static DepPropVtbl,
    refs: std::sync::atomic::AtomicU32,
    metadata: usize,
}
unsafe extern "win64" fn dp_qi(this: *mut DepPropObj, iid: *const Guid, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0;
    if iid.is_null() { return POINTER; }
    if !matches!(*iid, UNKNOWN | INSPECTABLE | IDEPENDENCY_PROPERTY) { return NO_INTERFACE; }
    dp_add_ref(this);
    *out = this as usize;
    0
}
unsafe extern "win64" fn dp_add_ref(this: *mut DepPropObj) -> u32 {
    (*this).refs.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}
unsafe extern "win64" fn dp_release(this: *mut DepPropObj) -> u32 {
    let prev = (*this).refs.fetch_sub(1, std::sync::atomic::Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let obj = Box::from_raw(this);
        if obj.metadata != 0 { crate::oleaut::com_release(obj.metadata); }
        0
    } else {
        prev - 1
    }
}
unsafe extern "win64" fn dp_iids(_: *mut DepPropObj, count: *mut u32, out: *mut *mut Guid) -> Hr {
    if out.is_null() || count.is_null() { return POINTER; }
    *count = 0;
    *out = tux_kernel::extra::win_co_task_mem_alloc(16) as *mut Guid;
    if (*out).is_null() { return 0x8007_000eu32 as Hr; }
    **out = IDEPENDENCY_PROPERTY;
    *count = 1;
    0
}
unsafe extern "win64" fn dp_name(_: *mut DepPropObj, out: *mut H) -> Hr {
    string(DEPENDENCY_PROPERTY, out)
}
unsafe extern "win64" fn dp_trust(_: *mut DepPropObj, out: *mut i32) -> Hr {
    if out.is_null() { return POINTER; }
    *out = 0; 0
}
unsafe extern "win64" fn dp_get_metadata(this: *mut DepPropObj, _for_type: usize, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    let m = (*this).metadata;
    if m != 0 { crate::oleaut::com_add_ref(m); }
    *out = m;
    0
}
static DP_VTBL: DepPropVtbl = DepPropVtbl {
    query: dp_qi, add_ref: dp_add_ref, release: dp_release, iids: dp_iids,
    name: dp_name, trust: dp_trust, get_metadata: dp_get_metadata,
};
static UNSET_OBJ: Object = Object { vtable: &BASE, iid: UNKNOWN, name: "Windows.UI.Xaml.DependencyProperty.UnsetValue" };
unsafe extern "win64" fn dp_unset(_: Obj, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    *out = &UNSET_OBJ as Obj as usize;
    0
}
unsafe extern "win64" fn dp_register(_: Obj, _name: H, _prop_type: usize, _owner_type: usize, metadata: usize, out: *mut usize) -> Hr {
    if out.is_null() { return POINTER; }
    if metadata != 0 { crate::oleaut::com_add_ref(metadata); }
    let obj = Box::into_raw(Box::new(DepPropObj {
        vtbl: &DP_VTBL,
        refs: std::sync::atomic::AtomicU32::new(1),
        metadata,
    }));
    *out = obj as usize;
    0
}
static DP_STATICS_VTBL: DepPropStaticsVtbl = DepPropStaticsVtbl {
    base: BASE, unset_value: dp_unset, register: dp_register, register_attached: dp_register,
};
static DP_STATICS: Object = Object {
    vtable: &DP_STATICS_VTBL.base, iid: IDEPENDENCY_PROPERTY_STATICS, name: DEPENDENCY_PROPERTY,
};
pub(super) unsafe fn dependency_property_factory(iid: *const Guid, out: *mut This) -> Hr {
    let hr = query(&DP_STATICS, iid, out.cast());
    if hr != 0 { eprintln!("[upp] unsupported DependencyProperty interface {:02x?}", iid.as_ref()); }
    hr
}
