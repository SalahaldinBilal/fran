use std::ffi::CStr;
use std::sync::Once;

use super::{DateFormats, date_only, strftime_pattern, without_seconds};

static LOCALE: Once = Once::new();

fn info(item: libc::nl_item) -> String {
    let text = unsafe { libc::nl_langinfo(item) };
    if text.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

fn names(first: libc::nl_item, count: libc::nl_item) -> Vec<String> {
    (0..count).map(|at| info(first + at)).collect()
}

fn expand(named: char) -> Option<String> {
    match named {
        'r' => Some(info(libc::T_FMT_AMPM)),
        'x' => Some(info(libc::D_FMT)),
        'X' => Some(info(libc::T_FMT)),
        'c' => Some(info(libc::D_T_FMT)),
        _ => None,
    }
}

pub fn read() -> DateFormats {
    LOCALE.call_once(|| unsafe {
        libc::setlocale(libc::LC_TIME, c"".as_ptr());
    });
    let time = strftime_pattern("%X", &expand);
    let months = names(libc::MON_1, 12);
    DateFormats {
        short_date: strftime_pattern("%x", &expand),
        long_date: date_only(&strftime_pattern("%c", &expand)),
        short_time: without_seconds(&time),
        time,
        months_alone: months.clone(),
        months,
        short_months: names(libc::ABMON_1, 12),
        weekdays: names(libc::DAY_1, 7),
        short_weekdays: names(libc::ABDAY_1, 7),
        am: info(libc::AM_STR),
        pm: info(libc::PM_STR),
    }
}
