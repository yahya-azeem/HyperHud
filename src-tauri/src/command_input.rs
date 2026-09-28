// Parses a spoken/typed command, separating the instruction from any dictated
// text and pulling out web addresses, durations and counts. Ported from jev-use
// Sources/JevCore/CommandInput.swift, without the regex/NSDataDetector deps.

#[derive(Debug, Clone, PartialEq)]
pub struct CommandInput {
    /// The command with any dictated text removed. Empty when the command only dictates.
    pub instructions: String,
    pub text_to_type: Option<String>,
    /// True when a dictation verb is present, even if no text followed it.
    pub dictates: bool,
    /// Normalised web addresses (https://…), in order of appearance.
    pub websites: Vec<String>,
    /// A stated duration in seconds ("30 seconds", "2 minutes").
    pub seconds: Option<i64>,
    /// A stated repetition count ("three times").
    pub times: Option<i64>,
    /// A stated number of two or more that is not a duration ("3 new tabs").
    pub count: Option<i64>,
}

fn words_with_ranges(text: &str) -> Vec<(String, std::ops::Range<usize>)> {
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

fn number(text: &str) -> Option<i64> {
    if let Ok(n) = text.parse::<i64>() {
        return Some(n);
    }
    Some(match text {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "fifteen" => 15,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        _ => return None,
    })
}

/// Seconds per unit for a time word (minutes scale by 60).
fn time_unit_scale(word: &str) -> Option<i64> {
    match word {
        "second" | "seconds" | "sec" | "secs" => Some(1),
        "minute" | "minutes" | "min" | "mins" => Some(60),
        _ => None,
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i
}

fn word_at_ci(text: &str, i: usize, word: &str) -> bool {
    text.len() >= i + word.len()
        && text.is_char_boundary(i)
        && text.is_char_boundary(i + word.len())
        && text[i..i + word.len()].eq_ignore_ascii_case(word)
}

fn boundary_after(text: &str, i: usize) -> bool {
    text[i..].chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(true)
}

/// `^[ \t]+in\b[ \t]*:?[ \t]*`
fn strip_in(rest: &str) -> Option<&str> {
    let b = rest.as_bytes();
    let i = skip_ws(b, 0);
    if i == 0 || !word_at_ci(rest, i, "in") || !boundary_after(rest, i + 2) {
        return None;
    }
    let mut j = skip_ws(b, i + 2);
    if j < b.len() && b[j] == b':' {
        j += 1;
    }
    Some(&rest[skip_ws(b, j)..])
}

/// `^[ \t]+this[ \t]*:[ \t]*`
fn strip_this_colon(rest: &str) -> Option<&str> {
    let b = rest.as_bytes();
    let i = skip_ws(b, 0);
    if i == 0 || !word_at_ci(rest, i, "this") || !boundary_after(rest, i + 4) {
        return None;
    }
    let j = skip_ws(b, i + 4);
    if j >= b.len() || b[j] != b':' {
        return None;
    }
    Some(&rest[skip_ws(b, j + 1)..])
}

/// `^[ \t]+this\b[ \t]*` (chained form)
fn strip_this(rest: &str) -> Option<&str> {
    let b = rest.as_bytes();
    let i = skip_ws(b, 0);
    if i == 0 || !word_at_ci(rest, i, "this") || !boundary_after(rest, i + 4) {
        return None;
    }
    Some(&rest[skip_ws(b, i + 4)..])
}

/// `^[ \t]*:?[ \t]*`
fn strip_leading_colon(rest: &str) -> &str {
    let b = rest.as_bytes();
    let mut i = skip_ws(b, 0);
    if i < b.len() && b[i] == b':' {
        i += 1;
    }
    &rest[skip_ws(b, i)..]
}

fn strip_filler(rest: &str, chain: bool) -> &str {
    if let Some(r) = strip_in(rest) {
        return r;
    }
    if let Some(r) = strip_this_colon(rest) {
        return r;
    }
    if chain {
        if let Some(r) = strip_this(rest) {
            return r;
        }
    }
    rest
}

const FOLLOWUP_VERBS: [&str; 17] = [
    "post", "posted", "posts", "send", "sent", "submit", "press", "click", "hit", "tap", "pick",
    "choose", "select", "play", "open", "go", "search",
];

/// Cut a trailing "and post it" / "then send" style follow-up step from dictated
/// text, at the earliest connector that is followed by a follow-up verb.
fn strip_followup(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut best: Option<usize> = None;
    for (i, _) in lower.char_indices() {
        for kw in ["and", "then"] {
            if !lower[i..].starts_with(kw) {
                continue;
            }
            let preceded_by_ws = text[..i].chars().last().map(|c| c.is_whitespace()).unwrap_or(false);
            if !preceded_by_ws {
                continue;
            }
            let after = i + kw.len();
            let ws = lower[after..].len() - lower[after..].trim_start().len();
            let verb_pos = after + ws;
            let hit = FOLLOWUP_VERBS
                .iter()
                .any(|v| lower[verb_pos..].starts_with(v) && boundary_after(&lower, verb_pos + v.len()));
            if !hit {
                continue;
            }
            let mut cut = i;
            while cut > 0 && text[..cut].chars().last().map(|c| c.is_whitespace()).unwrap_or(false) {
                cut -= 1;
            }
            if cut > 0 && matches!(text[..cut].chars().last(), Some(',') | Some('.')) {
                cut -= 1;
            }
            if best.map(|b| cut < b).unwrap_or(true) {
                best = Some(cut);
            }
        }
    }
    match best {
        Some(cut) => text[..cut].trim_end().to_string(),
        None => text.to_string(),
    }
}

fn strip_suffix_word_ci(s: &str, kw: &str) -> Option<String> {
    let trimmed = s.trim_end();
    if trimmed.len() < kw.len() {
        return None;
    }
    let start = trimmed.len() - kw.len();
    if !trimmed.is_char_boundary(start) {
        return None;
    }
    if trimmed[start..].eq_ignore_ascii_case(kw) {
        let before = &trimmed[..start];
        if before.is_empty() || before.chars().last().map(|c| c.is_whitespace()).unwrap_or(false) {
            return Some(before.to_string());
        }
    }
    None
}

/// `[\s,]*(?:\b(?:and|then)\b)?[\s,]*$`
fn strip_trailing_connector(before: &str) -> String {
    let mut s = before
        .trim_end_matches(|c: char| c.is_whitespace() || c == ',')
        .to_string();
    for kw in ["and", "then"] {
        if let Some(rest) = strip_suffix_word_ci(&s, kw) {
            s = rest;
        }
    }
    s.trim_end_matches(|c: char| c.is_whitespace() || c == ',').to_string()
}

fn looks_like_domain(host: &str) -> bool {
    if host.is_empty() || host.contains('@') {
        return false;
    }
    let host = host.split(':').next().unwrap_or(host);
    if host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
        return false;
    }
    let tld = labels.last().unwrap();
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

fn site_token(raw: &str) -> Option<String> {
    let token: String = raw
        .trim_matches(|c: char| !(c.is_alphanumeric() || ".:/_-".contains(c)))
        .to_string();
    if token.is_empty() {
        return None;
    }
    let (scheme, rest) = match token.find("://") {
        Some(idx) => (token[..idx].to_ascii_lowercase(), token[idx + 3..].to_string()),
        None => (String::new(), token.clone()),
    };
    if !scheme.is_empty() {
        if scheme != "http" && scheme != "https" {
            return None; // file://, mailto:, etc.
        }
    } else if let Some(idx) = token.find(':') {
        let pre = &token[..idx];
        if !pre.is_empty() && pre.chars().all(|c| c.is_ascii_alphabetic()) {
            return None; // non-http scheme without //
        }
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_string();
    if !looks_like_domain(&host) {
        return None;
    }
    Some(if scheme.is_empty() {
        format!("https://{}", host)
    } else {
        format!("{}://{}", scheme, host)
    })
}

fn websites(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        if let Some(u) = site_token(raw) {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

fn plain_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect()
}

impl CommandInput {
    pub fn parse(command: &str) -> Self {
        let words = words_with_ranges(command);
        let type_match = words
            .iter()
            .find(|(w, _)| w == "type")
            .map(|(_, r)| (r.start, r.end));

        let (instructions, text_to_type, dictates) = match type_match {
            Some((s, e)) => {
                let before = &command[..s];
                let rest = &command[e..];
                let chain = !before.trim().is_empty();
                let rest = strip_filler(rest, chain);
                let rest = strip_leading_colon(rest);
                let text = strip_followup(rest).trim().to_string();
                (
                    strip_trailing_connector(before),
                    if text.is_empty() { None } else { Some(text) },
                    true,
                )
            }
            None => (command.trim().to_string(), None, false),
        };

        let websites = websites(&instructions);
        let toks = plain_tokens(&instructions);

        let mut seconds = None;
        let mut times = None;
        let mut count = None;
        for i in 0..toks.len() {
            if let Some(scale) = time_unit_scale(&toks[i]) {
                if i >= 2 && toks[i - 1] == "a" && toks[i - 2] == "half" {
                    seconds = Some(scale / 2);
                } else if i >= 1 {
                    if let Some(n) = number(&toks[i - 1]) {
                        seconds = Some(n * scale);
                    }
                }
            }
            let t = &toks[i];
            if t == "twice" {
                times = Some(2);
            } else if t == "times" && i >= 1 {
                if let Some(n) = number(&toks[i - 1]) {
                    times = Some(n);
                }
            } else if t.len() > 1 && t.ends_with('x') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = t[..t.len() - 1].parse::<i64>() {
                    times = Some(n);
                }
            }
        }
        for i in 0..toks.len() {
            if let Some(n) = number(&toks[i]) {
                if n > 1 {
                    let next_is_unit = toks.get(i + 1).map(|t| time_unit_scale(t).is_some()).unwrap_or(false);
                    if !next_is_unit {
                        count = Some(n);
                        break;
                    }
                }
            }
        }
        if count.is_none() {
            count = times;
        }

        CommandInput {
            instructions,
            text_to_type,
            dictates,
            websites,
            seconds,
            times,
            count,
        }
    }

    /// A planned step: instruction already separated, dictated text supplied.
    pub fn planned(instructions: &str, text_to_type: Option<String>) -> Self {
        let parsed = CommandInput::parse(instructions);
        CommandInput {
            instructions: instructions.trim().to_string(),
            dictates: text_to_type.is_some(),
            text_to_type,
            websites: parsed.websites,
            seconds: parsed.seconds,
            times: parsed.times,
            count: parsed.count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CommandInput;

    #[test]
    fn short_app_commands_preserve_literal_text_and_web_address() {
        let draft = CommandInput::parse("Open Codex and type this: Visit google.com, please.");
        assert_eq!(draft.instructions, "Open Codex");
        assert_eq!(draft.text_to_type.as_deref(), Some("Visit google.com, please."));
        assert!(draft.websites.is_empty());
        assert_eq!(
            CommandInput::parse("Open Codex and type this hello").text_to_type.as_deref(),
            Some("hello")
        );
        assert_eq!(
            CommandInput::parse("Open Codex and type this: this is good").text_to_type.as_deref(),
            Some("this is good")
        );
        assert_eq!(CommandInput::parse("type this is good").text_to_type.as_deref(), Some("this is good"));
        assert_eq!(CommandInput::parse("type this is good").instructions, "");

        let browser = CommandInput::parse("Open Brave and go to google.com");
        assert_eq!(browser.websites, vec!["https://google.com".to_string()]);
        assert_eq!(browser.text_to_type, None);

        let chain = CommandInput::parse("Open Brave, go to x.com, and type in hello world from Jev");
        assert_eq!(chain.instructions, "Open Brave, go to x.com");
        assert_eq!(chain.text_to_type.as_deref(), Some("hello world from Jev"));
        assert_eq!(chain.websites, vec!["https://x.com".to_string()]);

        assert_eq!(
            CommandInput::parse("Open Brave, go to x.com, type in hello world from Jev, and post it")
                .text_to_type
                .as_deref(),
            Some("hello world from Jev")
        );
        assert_eq!(
            CommandInput::parse("type in see you then and thanks").text_to_type.as_deref(),
            Some("see you then and thanks")
        );

        let youtube =
            CommandInput::parse("Go on youtube.com, type in Rick Astley, and pick the first music video of Never Gonna Give You Up.");
        assert_eq!(youtube.text_to_type.as_deref(), Some("Rick Astley"));
        assert_eq!(youtube.websites, vec!["https://youtube.com".to_string()]);

        assert_eq!(CommandInput::parse("Type in hello world and posted").text_to_type.as_deref(), Some("hello world"));
        assert_eq!(CommandInput::parse("Skip forward 30 seconds").seconds, Some(30));
        assert_eq!(CommandInput::parse("Fast forward one minute").seconds, Some(60));
        assert_eq!(CommandInput::parse("Scroll down three times").times, Some(3));
        assert_eq!(CommandInput::parse("Open Finder").seconds, None);
    }

    #[test]
    fn stated_count_is_parsed_but_durations_and_ordinals_are_not() {
        assert_eq!(CommandInput::parse("Open 3 new tabs").count, Some(3));
        assert_eq!(CommandInput::parse("Open twenty Brave windows").count, Some(20));
        assert_eq!(CommandInput::parse("Scroll down three times").count, Some(3));
        assert_eq!(CommandInput::parse("Skip forward 30 seconds").count, None);
        assert_eq!(CommandInput::parse("Go to 1password.com and click the first result").count, None);
    }

    #[test]
    fn file_address_is_not_treated_as_a_website() {
        assert!(CommandInput::parse("Open Brave and go to file:///etc/hosts").websites.is_empty());
    }
}
