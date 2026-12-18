use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSString};

use super::{DateFormats, Part, unicode_pattern};

const SHORT: usize = 1;
const MEDIUM: usize = 2;
const LONG: usize = 3;

fn formatter() -> Retained<AnyObject> {
    unsafe {
        let formatter: Retained<AnyObject> = msg_send![class!(NSDateFormatter), new];
        let locale: Retained<AnyObject> = msg_send![class!(NSLocale), autoupdatingCurrentLocale];
        let _: () = msg_send![&*formatter, setLocale: &*locale];
        formatter
    }
}

fn pattern(formatter: &AnyObject, date: usize, time: usize) -> Vec<Part> {
    unsafe {
        let _: () = msg_send![formatter, setDateStyle: date];
        let _: () = msg_send![formatter, setTimeStyle: time];
        let format: Retained<NSString> = msg_send![formatter, dateFormat];
        unicode_pattern(&format.to_string())
    }
}

fn names(list: Option<Retained<NSArray<NSString>>>) -> Vec<String> {
    list.map(|list| (0..list.count()).map(|at| list.objectAtIndex(at).to_string()).collect()).unwrap_or_default()
}

fn text(name: Option<Retained<NSString>>) -> String {
    name.map(|name| name.to_string()).unwrap_or_default()
}

pub fn read() -> DateFormats {
    let formatter = formatter();
    let formatter = &*formatter;
    unsafe {
        DateFormats {
            short_date: pattern(formatter, SHORT, 0),
            long_date: pattern(formatter, LONG, 0),
            time: pattern(formatter, 0, MEDIUM),
            short_time: pattern(formatter, 0, SHORT),
            months: names(msg_send![formatter, monthSymbols]),
            months_alone: names(msg_send![formatter, standaloneMonthSymbols]),
            short_months: names(msg_send![formatter, shortMonthSymbols]),
            weekdays: names(msg_send![formatter, weekdaySymbols]),
            short_weekdays: names(msg_send![formatter, shortWeekdaySymbols]),
            am: text(msg_send![formatter, AMSymbol]),
            pm: text(msg_send![formatter, PMSymbol]),
        }
    }
}
