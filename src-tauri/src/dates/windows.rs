use windows::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_RETURN_GENITIVE_NAMES, LOCALE_S1159, LOCALE_S2359, LOCALE_SABBREVDAYNAME1, LOCALE_SABBREVMONTHNAME1,
    LOCALE_SDAYNAME1, LOCALE_SLONGDATE, LOCALE_SMONTHNAME1, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME, LOCALE_STIMEFORMAT,
};
use windows::core::PCWSTR;

use super::{DateFormats, windows_pattern};

fn info(kind: u32) -> String {
    let mut text = [0u16; 128];
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut text)) };
    String::from_utf16_lossy(&text[..(length.max(1) - 1) as usize])
}

fn names(first: u32, count: u32, flags: u32) -> Vec<String> {
    (0..count).map(|at| info((first + at) | flags)).collect()
}

fn sunday_first(mut days: Vec<String>) -> Vec<String> {
    days.rotate_right(1);
    days
}

pub fn read() -> DateFormats {
    DateFormats {
        short_date: windows_pattern(&info(LOCALE_SSHORTDATE)),
        long_date: windows_pattern(&info(LOCALE_SLONGDATE)),
        time: windows_pattern(&info(LOCALE_STIMEFORMAT)),
        short_time: windows_pattern(&info(LOCALE_SSHORTTIME)),
        months: names(LOCALE_SMONTHNAME1, 12, LOCALE_RETURN_GENITIVE_NAMES),
        months_alone: names(LOCALE_SMONTHNAME1, 12, 0),
        short_months: names(LOCALE_SABBREVMONTHNAME1, 12, 0),
        weekdays: sunday_first(names(LOCALE_SDAYNAME1, 7, 0)),
        short_weekdays: sunday_first(names(LOCALE_SABBREVDAYNAME1, 7, 0)),
        am: info(LOCALE_S1159),
        pm: info(LOCALE_S2359),
    }
}
