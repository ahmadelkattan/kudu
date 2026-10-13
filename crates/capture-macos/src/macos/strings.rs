//! The system's own words for "Untitled" and "Edited", from AppKit's localised tables in the
//! user's language, so untitled and edited documents are recognised in any language.

use crate::doc::DocStrings;
use objc2_foundation::{NSBundle, NSString};

fn appkit_string(bundle: &NSBundle, key: &str, table: &str) -> Option<String> {
    let s = bundle
        .localizedStringForKey_value_table(
            &NSString::from_str(key),
            None,
            Some(&NSString::from_str(table)),
        )
        .to_string();
    // A missing key comes back as the key itself; that is still the right English word.
    (!s.trim().is_empty()).then_some(s)
}

/// AppKit's "Untitled" (Document.strings) and "Edited" (AutosaveButton.strings) in the user's
/// language, plus English: apps that aren't localised fall back to it.
pub fn doc_strings() -> DocStrings {
    let mut s = DocStrings::english();
    let Some(appkit) = NSBundle::bundleWithIdentifier(&NSString::from_str("com.apple.AppKit"))
    else {
        return s;
    };
    if let Some(u) = appkit_string(&appkit, "Untitled", "Document") {
        if !s.untitled.contains(&u) {
            s.untitled.insert(0, u);
        }
    }
    if let Some(e) = appkit_string(&appkit, "Edited", "AutosaveButton") {
        if !s.edited.contains(&e) {
            s.edited.insert(0, e);
        }
    }
    s
}
