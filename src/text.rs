//! Small helpers for the text that we print.

/// `1 file`, `2 files`.
pub fn count(number: usize, noun: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{plural}")
}

/// A git command that a shell can run.
pub fn git_command(args: &[&str]) -> String {
    let words: Vec<String> = args.iter().map(|arg| quote(arg)).collect();
    format!("git {}", words.join(" "))
}

/// A word that a shell reads as one argument.
pub fn quote(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-./@%+=:,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}
