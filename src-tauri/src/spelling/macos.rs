use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSRange, NSString};

const NOT_FOUND: usize = isize::MAX as usize;

fn checker() -> Option<Retained<AnyObject>> {
    unsafe { msg_send![class!(NSSpellChecker), sharedSpellChecker] }
}

pub fn suggestions(word: &str) -> Option<Vec<String>> {
    let checker = checker()?;
    let text = NSString::from_str(word);
    let range: NSRange = unsafe { msg_send![&*checker, checkSpellingOfString: &*text, startingAt: 0isize] };
    if range.location == NOT_FOUND {
        return None;
    }
    let guesses: Option<Retained<NSArray<NSString>>> = unsafe {
        msg_send![&*checker, guessesForWordRange: range, inString: &*text, language: None::<&NSString>, inSpellDocumentWithTag: 0isize]
    };
    Some(guesses.map(|list| (0..list.count()).map(|at| list.objectAtIndex(at).to_string()).collect()).unwrap_or_default())
}

pub fn add(word: &str) {
    if let Some(checker) = checker() {
        let _: () = unsafe { msg_send![&*checker, learnWord: &*NSString::from_str(word)] };
    }
}
