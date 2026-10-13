//! Masks email addresses and long digit runs in free text. See `docs/EVENTS.md#redaction`.

use std::borrow::Cow;

pub const EMAIL_MASK: &str = "[email]";
pub const NUMBER_MASK: &str = "[number]";
/// A digit run with at least this many digits is masked.
pub const MIN_MASKED_DIGITS: usize = 9;

/// Redacts `s`. Allocates only when something is masked.
pub fn redact(s: &str) -> Cow<'_, str> {
    match redact_emails(s) {
        Cow::Borrowed(b) => redact_digit_runs(b),
        Cow::Owned(o) => Cow::Owned(redact_digit_runs(&o).into_owned()),
    }
}

fn is_local_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_domain_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

/// Returns the end of a valid email domain starting at `start`, if there is one.
fn email_domain_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut end = start;
    while end < bytes.len() && is_domain_char(bytes[end]) {
        end += 1;
    }
    // A sentence may end right after the address: "mail x@y.com." or "x@y.com-".
    while end > start && matches!(bytes[end - 1], b'.' | b'-') {
        end -= 1;
    }
    let domain = &bytes[start..end];
    let mut labels = domain.split(|&b| b == b'.');
    let count = domain.split(|&b| b == b'.').count();
    if count < 2 || labels.any(|l| l.is_empty()) {
        return None;
    }
    let last = domain.rsplit(|&b| b == b'.').next()?;
    (last.len() >= 2 && last.iter().all(u8::is_ascii_alphabetic)).then_some(end)
}

fn redact_emails(s: &str) -> Cow<'_, str> {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'@') {
        return Cow::Borrowed(s);
    }
    let mut out = String::new();
    let mut copied = 0; // bytes of `s` already copied or masked
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }
        let mut start = i;
        while start > copied && is_local_char(bytes[start - 1]) {
            start -= 1;
        }
        match (start < i)
            .then(|| email_domain_end(bytes, i + 1))
            .flatten()
        {
            Some(end) => {
                // Only ASCII bytes were scanned, so both cut points are char boundaries.
                out.push_str(&s[copied..start]);
                out.push_str(EMAIL_MASK);
                copied = end;
                i = end;
            }
            None => i += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(s);
    }
    out.push_str(&s[copied..]);
    Cow::Owned(out)
}

fn redact_digit_runs(s: &str) -> Cow<'_, str> {
    let bytes = s.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut digits = 0;
        let mut j = i;
        loop {
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                digits += 1;
                j += 1;
            }
            let sep = j + 1 < bytes.len()
                && matches!(bytes[j], b' ' | b'-')
                && bytes[j + 1].is_ascii_digit();
            if !sep {
                break;
            }
            j += 1;
        }
        if digits >= MIN_MASKED_DIGITS {
            let o = out.get_or_insert_with(|| String::with_capacity(s.len()));
            o.push_str(&s[copied..start]);
            o.push_str(NUMBER_MASK);
            copied = j;
        }
        i = j;
    }
    match out {
        None => Cow::Borrowed(s),
        Some(mut o) => {
            o.push_str(&s[copied..]);
            Cow::Owned(o)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn r(input: &str, expected: &str) {
        assert_eq!(redact(input), expected, "input: {input:?}");
    }

    #[test]
    fn emails_are_masked() {
        r(
            "Inbox - jane.doe.7731@example.com - Gmail",
            "Inbox - [email] - Gmail",
        );
        r("a@b.co", "[email]");
        r("Mail to first+tag@sub.example.co.uk.", "Mail to [email].");
        r(
            "contract (jane.doe@example.com).pdf",
            "contract ([email]).pdf",
        );
        r("two: a@x.org, b@y.net", "two: [email], [email]");
        r("über x@ex.com ünïcode", "über [email] ünïcode");
    }

    #[test]
    fn non_emails_are_kept() {
        r("@mention in Slack", "@mention in Slack");
        r("user@localhost", "user@localhost");
        r("a@b.c1", "a@b.c1");
        r("x@.com", "x@.com");
        r("price @ 5.00", "price @ 5.00");
        r("", "");
    }

    #[test]
    fn long_digit_runs_are_masked() {
        r(
            "Order 4111 1111 1111 1111 receipt",
            "Order [number] receipt",
        );
        r("card 4111-1111-1111-1111", "card [number]");
        r("4111111111111111", "[number]");
        r("Acct 123456789", "Acct [number]");
        r("call +1 415 555 0100 now", "call +[number] now");
        r("Statement 123456789012.pdf", "Statement [number].pdf");
        r("zoom.us/j/81234567890", "zoom.us/j/[number]");
        r("ts 1697041234", "ts [number]");
    }

    #[test]
    fn short_runs_and_dates_are_kept() {
        r("Notes 2026-10-13", "Notes 2026-10-13");
        r("Acct 12345678", "Acct 12345678");
        r("Call 555-0100", "Call 555-0100");
        r("Page 3 of 12", "Page 3 of 12");
        r("Meeting 10 - 12", "Meeting 10 - 12");
        r("1234  5678 9012", "1234  5678 9012"); // two spaces break the run
        r(
            "Screenshot 2026-10-13 at 14.30.22",
            "Screenshot 2026-10-13 at 14.30.22",
        );
    }

    #[test]
    fn both_kinds_together() {
        r(
            "Receipt for jane@ex.com card 4111 1111 1111 1111",
            "Receipt for [email] card [number]",
        );
    }

    #[test]
    fn no_allocation_when_clean() {
        assert!(matches!(
            redact("Quarterly plan - Google Docs"),
            Cow::Borrowed(_)
        ));
    }
}
