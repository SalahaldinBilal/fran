//! A commit's message, with the people its `Co-authored-by` trailers name kept apart from it.

use serde::{Deserialize, Serialize};

use crate::error::{GitError, GitResult};

const CO_AUTHOR: &str = "Co-authored-by";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub email: String,
}

impl Person {
    /// `Name <email>`, also over several lines.
    fn parse(text: &str) -> Option<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let (name, email) = text.strip_suffix('>')?.rsplit_once('<')?;
        let (name, email) = (name.trim(), email.trim());
        (!name.is_empty() && !email.is_empty()).then(|| Self { name: name.to_string(), email: email.to_string() })
    }

    pub(crate) fn trailer(&self) -> GitResult<String> {
        let (name, email) = (self.name.trim(), self.email.trim());
        let odd = |text: &str| text.is_empty() || text.contains(|character: char| character.is_control() || matches!(character, '<' | '>'));
        if odd(name) || odd(email) {
            return Err(GitError::general("A co-author needs a name and an email, without line breaks, < or >"));
        }
        Ok(format!("{CO_AUTHOR}: {name} <{email}>"))
    }
}

/// The people these trailer values name, each email once and never the author's.
pub(crate) fn co_authors<'a>(values: impl Iterator<Item = &'a str>, author: &str) -> Vec<Person> {
    let mut found: Vec<Person> = Vec::new();
    for person in values.filter_map(Person::parse) {
        if !person.email.eq_ignore_ascii_case(author) && !found.iter().any(|known| known.email.eq_ignore_ascii_case(&person.email)) {
            found.push(person);
        }
    }
    found
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMessage {
    /// Without the co-authors. Other trailers stay.
    pub text: String,
    pub co_authors: Vec<Person>,
}

impl CommitMessage {
    pub fn of(message: &str) -> Self {
        // The subject is never a trailer.
        if message.trim_end().contains("\n\n") { Self::of_body(message) } else { Self { text: message.trim_end().to_string(), co_authors: Vec::new() } }
    }

    /// A message after its subject.
    pub(crate) fn of_body(body: &str) -> Self {
        let body = body.trim_end();
        let (before, last) = body.rsplit_once("\n\n").unwrap_or(("", body));
        let Some(trailers) = trailers(last) else {
            return Self { text: body.to_string(), co_authors: Vec::new() };
        };
        let co_author = |trailer: &str| {
            let (key, value) = trailer.split_once(':')?;
            key.trim().eq_ignore_ascii_case(CO_AUTHOR).then(|| Person::parse(value))?
        };
        let others: Vec<&str> = trailers.iter().filter(|trailer| co_author(trailer).is_none()).map(String::as_str).collect();
        let values = trailers.iter().filter(|trailer| co_author(trailer).is_some()).filter_map(|trailer| trailer.split_once(':')).map(|(_, value)| value);
        let text = [before.trim_end(), &others.join("\n")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        Self { text, co_authors: co_authors(values, "") }
    }
}

/// The trailers of a paragraph, each with the lines it goes on over. None when it has a line of another kind.
fn trailers(paragraph: &str) -> Option<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for line in paragraph.lines() {
        let named = line.split_once(':').is_some_and(|(key, _)| !key.is_empty() && key.trim_end().chars().all(|character| character.is_ascii_alphanumeric() || character == '-'));
        if line.starts_with([' ', '\t']) {
            let before = found.last_mut()?;
            before.push('\n');
            before.push_str(line);
        } else if named || line.starts_with("(cherry picked from commit ") {
            found.push(line.to_string());
        } else {
            return None;
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(message: &str) -> (String, Vec<String>) {
        let found = CommitMessage::of(message);
        (found.text, found.co_authors.into_iter().map(|person| format!("{} <{}>", person.name, person.email)).collect())
    }

    #[test]
    fn co_authors_leave_the_message_and_the_rest_of_it_stays() {
        let people = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(split("Fix it\n\nCo-authored-by: Ana <ana@x.org>\nco-authored-by: Ben B. <ben@x.org>\n"), ("Fix it".into(), people(&["Ana <ana@x.org>", "Ben B. <ben@x.org>"])));
        assert_eq!(
            split("Fix it\n\nIt broke.\n\nSigned-off-by: Cy <cy@x.org>\nCo-authored-by: Ana <ana@x.org>\nCo-authored-by: Ana <ANA@x.org>\n"),
            ("Fix it\n\nIt broke.\n\nSigned-off-by: Cy <cy@x.org>".into(), people(&["Ana <ana@x.org>"]))
        );
        // Text that only mentions the trailer, which git doesn't read as one either.
        for text in ["Fix it\n\nAdds the line\nCo-authored-by: Ana <ana@x.org>", "Co-authored-by: Ana <ana@x.org>", "Fix it\n\nCo-authored-by: Ana <ana@x.org>\n\nMore after it"] {
            assert_eq!(split(text), (text.to_string(), Vec::new()));
        }
        // One without an email can't be a chip, so it isn't lost.
        assert_eq!(split("Fix it\n\nCo-authored-by: Ana"), ("Fix it\n\nCo-authored-by: Ana".into(), Vec::new()));
    }
}
