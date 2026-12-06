use std::collections::HashMap;

/// The git config that applies to a checkout, system and user config included.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Config(HashMap<String, Option<String>>);

impl Config {
    /// From `git config --list -z`. Git prints section and key in lower case.
    pub fn parse(output: &[u8]) -> Self {
        let entries = output.split(|byte| *byte == 0).filter(|entry| !entry.is_empty());
        let entry = |entry: &[u8]| {
            let text = String::from_utf8_lossy(entry);
            match text.split_once('\n') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (text.into_owned(), None),
            }
        };
        Self(entries.map(entry).collect())
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.0.get(name)?.as_deref()
    }

    /// None when it isn't set, or isn't a boolean.
    pub fn bool(&self, name: &str) -> Option<bool> {
        // A name without a value means true.
        let Some(value) = self.0.get(name)? else {
            return Some(true);
        };
        match value.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" => Some(true),
            "false" | "no" | "off" | "" => Some(false),
            number => number.parse::<i64>().ok().map(|number| number != 0),
        }
    }
}
