use std::cell::OnceCell;

use windows::Win32::Foundation::S_OK;
use windows::Win32::Globalization::{GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::core::{HSTRING, PWSTR};

thread_local! {
    static CHECKER: OnceCell<Option<ISpellChecker>> = const { OnceCell::new() };
}

fn open() -> Option<ISpellChecker> {
    let factory: ISpellCheckerFactory = unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let mut name = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(&mut name) };
    let own = HSTRING::from_wide(&name[..(length.max(1) - 1) as usize]);
    [own, HSTRING::from("en-US")]
        .into_iter()
        .find(|tag| unsafe { factory.IsSupported(tag) }.is_ok_and(|supported| supported.as_bool()))
        .and_then(|tag| unsafe { factory.CreateSpellChecker(&tag) }.ok())
}

fn with_checker<T>(work: impl FnOnce(&ISpellChecker) -> Option<T>) -> Option<T> {
    CHECKER.with(|cell| cell.get_or_init(open).as_ref().and_then(work))
}

pub fn suggestions(word: &str) -> Option<Vec<String>> {
    with_checker(|checker| {
        let word = HSTRING::from(word);
        let errors = unsafe { checker.Check(&word) }.ok()?;
        let mut error = None;
        if unsafe { errors.Next(&mut error) } != S_OK {
            return None;
        }
        let found = unsafe { checker.Suggest(&word) }.ok()?;
        let mut guesses = Vec::new();
        let mut one = [PWSTR::null()];
        while unsafe { found.Next(&mut one, None) } == S_OK {
            guesses.extend(unsafe { one[0].to_string() }.ok());
            unsafe { CoTaskMemFree(Some(one[0].0 as _)) };
        }
        Some(guesses)
    })
}

pub fn add(word: &str) {
    with_checker(|checker| unsafe { checker.Add(&HSTRING::from(word)) }.ok());
}
