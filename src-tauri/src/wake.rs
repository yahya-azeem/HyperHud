// Wake phrase ("Hey Jev"). The phrase must lead the utterance; the remainder is
// the command. Ported from jev-use Sources/JevDesktop/WakePhrase.swift.

/// Split text into alphanumeric words with their byte ranges, lowercased.
fn words(text: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            out.push((text[s..i].to_lowercase(), s..i));
        }
    }
    if let Some(s) = start {
        out.push((text[s..].to_lowercase(), s..text.len()));
    }
    out
}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || ",.:;!?—–-".contains(c)
}

/// If `utterance` begins with `phrase`, return the command after it (possibly
/// empty). Returns None when the phrase does not lead the utterance.
pub fn command(utterance: &str, phrase: &str) -> Option<String> {
    let expected: Vec<String> = words(phrase).into_iter().map(|w| w.0).collect();
    let spoken = words(utterance);
    if expected.is_empty() || spoken.len() < expected.len() {
        return None;
    }
    let spoken_words: Vec<&str> = spoken[..expected.len()].iter().map(|w| w.0.as_str()).collect();
    let expected_refs: Vec<&str> = expected.iter().map(|s| s.as_str()).collect();
    // Apple/Speech transcribes "Jev" as "Jeff" on some systems; keep this narrow.
    let variant = expected_refs == ["hey", "jev"] && spoken_words == ["hey", "jeff"];
    if spoken_words != expected_refs && !variant {
        return None;
    }
    let end = spoken[expected.len() - 1].1.end;
    let rest = utterance[end..].trim_start_matches(is_separator);
    Some(rest.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::command;

    #[test]
    fn wake_phrase_rules() {
        assert_eq!(command("Hey Jev", "Hey Jev").as_deref(), Some(""));
        assert_eq!(command("HEY, JEV! Open Finder", "Hey Jev").as_deref(), Some("Open Finder"));
        assert_eq!(command("Hey Jev, type Hello, world!", "Hey Jev").as_deref(), Some("type Hello, world!"));
        assert_eq!(command("Hey Jevons open Finder", "Hey Jev"), None);
        assert_eq!(command("Someone said Hey Jev", "Hey Jev"), None);
        assert_eq!(command("Open Finder", "Hey Jev"), None);
        assert_eq!(command("Hey", "Hey Jev"), None);
        assert_eq!(command("Hey Jev", ""), None);
        assert_eq!(command("Hey Jeff", "Hey Jev").as_deref(), Some(""));
        assert_eq!(command("Hey Jeff, open Finder", "Hey Jev").as_deref(), Some("open Finder"));
        assert_eq!(command("Hey Jefferson", "Hey Jev"), None);
        assert_eq!(command("Hey Jeff", "Hey Sam"), None);
    }
}
