use std::cell::OnceCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::transmute;

type BrokerInit = unsafe extern "C" fn() -> *mut c_void;
type RequestDict = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type Check = unsafe extern "C" fn(*mut c_void, *const c_char, isize) -> c_int;
type Suggest = unsafe extern "C" fn(*mut c_void, *const c_char, isize, *mut usize) -> *mut *mut c_char;
type FreeList = unsafe extern "C" fn(*mut c_void, *mut *mut c_char);
type Add = unsafe extern "C" fn(*mut c_void, *const c_char, isize);

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;

struct Enchant {
    dict: *mut c_void,
    check: Check,
    suggest: Suggest,
    free_list: FreeList,
    add: Add,
}

thread_local! {
    static ENCHANT: OnceCell<Option<Enchant>> = const { OnceCell::new() };
}

fn languages() -> Vec<CString> {
    let own = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty() && value != "C" && value != "POSIX")
        .and_then(|value| value.split(['.', '@']).next().map(str::to_string));
    own.into_iter().chain(["en_US".to_string()]).filter_map(|tag| CString::new(tag).ok()).collect()
}

// WebKitGTK already has enchant loaded for its own checking, so this finds that copy and needs nothing at build time.
fn open() -> Option<Enchant> {
    let library = unsafe { dlopen(c"libenchant-2.so.2".as_ptr(), RTLD_NOW) };
    if library.is_null() {
        return None;
    }
    let symbol = |name: &CStr| {
        let found = unsafe { dlsym(library, name.as_ptr()) };
        (!found.is_null()).then_some(found)
    };
    unsafe {
        let init = transmute::<*mut c_void, BrokerInit>(symbol(c"enchant_broker_init")?);
        let request = transmute::<*mut c_void, RequestDict>(symbol(c"enchant_broker_request_dict")?);
        let check = transmute::<*mut c_void, Check>(symbol(c"enchant_dict_check")?);
        let suggest = transmute::<*mut c_void, Suggest>(symbol(c"enchant_dict_suggest")?);
        let free_list = transmute::<*mut c_void, FreeList>(symbol(c"enchant_dict_free_string_list")?);
        let add = transmute::<*mut c_void, Add>(symbol(c"enchant_dict_add")?);
        let broker = init();
        if broker.is_null() {
            return None;
        }
        let dict = languages().iter().map(|tag| request(broker, tag.as_ptr())).find(|dict| !dict.is_null())?;
        Some(Enchant { dict, check, suggest, free_list, add })
    }
}

fn with_enchant<T>(work: impl FnOnce(&Enchant) -> Option<T>) -> Option<T> {
    ENCHANT.with(|cell| cell.get_or_init(open).as_ref().and_then(work))
}

pub fn suggestions(word: &str) -> Option<Vec<String>> {
    with_enchant(|enchant| {
        let text = CString::new(word).ok()?;
        let length = word.len() as isize;
        if unsafe { (enchant.check)(enchant.dict, text.as_ptr(), length) } <= 0 {
            return None;
        }
        let mut count = 0usize;
        let list = unsafe { (enchant.suggest)(enchant.dict, text.as_ptr(), length, &mut count) };
        if list.is_null() {
            return Some(Vec::new());
        }
        let guesses = (0..count).map(|at| unsafe { CStr::from_ptr(*list.add(at)) }.to_string_lossy().into_owned()).collect();
        unsafe { (enchant.free_list)(enchant.dict, list) };
        Some(guesses)
    })
}

pub fn add(word: &str) {
    with_enchant(|enchant| {
        let text = CString::new(word).ok()?;
        unsafe { (enchant.add)(enchant.dict, text.as_ptr(), word.len() as isize) };
        Some(())
    });
}
