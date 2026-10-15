//! Default exclusion lists. Matching is on lowercase app ids and lowercase hosts.
//!
//! Apps: password managers, keychains and authenticators, by macOS bundle id and Windows
//! executable name. Domains: banks, payment and brokerage sites, and health portals. The user
//! adds their own on top; nothing here can be switched off one entry at a time yet (I6).
//! Browsers: their windows never keep a title, URL or path (see [`BROWSER_APPS`]).

/// Stable app ids that are never recorded.
pub const EXCLUDED_APPS: &[&str] = &[
    // 1Password
    "com.1password.1password",
    "com.agilebits.onepassword7",
    "com.agilebits.onepassword-osx",
    "com.agilebits.onepassword4",
    "1password.exe",
    // Bitwarden
    "com.bitwarden.desktop",
    "bitwarden.exe",
    // KeePass family
    "org.keepassxc.keepassxc",
    "keepassxc.exe",
    "keepass.exe",
    "com.hicknhacksoftware.macpass",
    "com.markmcguill.strongbox.mac",
    "com.markmcguill.strongbox",
    // Apple
    "com.apple.keychainaccess",
    "com.apple.passwords",
    // Dashlane
    "com.dashlane.dashlanephonefinal",
    "com.dashlane.dashlane",
    "dashlane.exe",
    // LastPass
    "com.lastpass.lastpassmacdesktop",
    "com.lastpass.lastpass",
    "lastpass.exe",
    // Others
    "in.sinew.enpass-desktop",
    "enpass.exe",
    "com.nordsec.nordpass",
    "nordpass.exe",
    "com.siber.roboform",
    "roboform.exe",
    "me.proton.pass.electron",
    "proton pass.exe",
    "protonpass.exe",
    "com.keepersecurity.passwordmanager",
    "keeperpasswordmanager.exe",
    "com.outercorner.secrets",
    // Windows-only password managers and Windows' own credential tools
    "pwsafe.exe",
    "keeweb.exe",
    "buttercup.exe",
    "stpass.exe",
    "passwordboss.exe",
    "credentialuibroker.exe",
    "credwiz.exe",
    // Authenticators and key managers
    "com.authy.authy-mac",
    "authy desktop.exe",
    "com.yubico.yubioath",
    "yubioath-desktop.exe",
    "authenticator.exe",
    "org.gpgtools.gpgkeychain",
    "kleopatra.exe",
];

/// Domain rules that are never recorded. `d` matches `d` and its subdomains, `*.d` matches
/// subdomains of a top-level domain, `d.*` matches hosts whose first label is `d`.
pub const EXCLUDED_DOMAINS: &[&str] = &[
    // Whole top-level domains for banks
    "*.bank",
    // United States
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citi.com",
    "citibank.com",
    "capitalone.com",
    "usbank.com",
    "pnc.com",
    "truist.com",
    "ally.com",
    "discover.com",
    "americanexpress.com",
    "schwab.com",
    "fidelity.com",
    "vanguard.com",
    "etrade.com",
    "robinhood.com",
    "interactivebrokers.com",
    "sofi.com",
    "chime.com",
    "navyfederal.org",
    // Payments and money transfer
    "paypal.com",
    "venmo.com",
    "wise.com",
    "revolut.com",
    "coinbase.com",
    "kraken.com",
    "binance.com",
    // United Kingdom and Europe
    "monzo.com",
    "starlingbank.com",
    "barclays.co.uk",
    "hsbc.com",
    "hsbc.co.uk",
    "lloydsbank.com",
    "natwest.com",
    "santander.co.uk",
    "nationwide.co.uk",
    "n26.com",
    "ing.com",
    "bunq.com",
    "deutsche-bank.de",
    "commerzbank.de",
    "bnpparibas.com",
    "*.bnpparibas",
    "credit-agricole.fr",
    "societegenerale.fr",
    "ubs.com",
    // Canada and Australia
    "rbc.com",
    "rbcroyalbank.com",
    "td.com",
    "scotiabank.com",
    "bmo.com",
    "cibc.com",
    "commbank.com.au",
    "westpac.com.au",
    "anz.com.au",
    "nab.com.au",
    // Middle East and Africa
    "nbe.com.eg",
    "cibeg.com",
    "banquemisr.com",
    "emiratesnbd.com",
    "bankfab.com",
    "adcb.com",
    "mashreq.com",
    "alrajhibank.com.sa",
    "qnb.com",
    // Health portals and services
    "mychart.*",
    "healthcare.gov",
    "kp.org",
    "kaiserpermanente.org",
    "myhealth.va.gov",
    "nhs.uk",
    "labcorp.com",
    "questdiagnostics.com",
    "zocdoc.com",
    "teladoc.com",
    "onemedical.com",
    "betterhelp.com",
    "talkspace.com",
    "goodrx.com",
    "23andme.com",
    "patient.info",
    "followmyhealth.com",
];

/// Browsers, by macOS bundle id and Windows executable name. Their windows fail closed: the
/// time is recorded under the browser, but never the window's title, URL or path, because a
/// window title can't be checked against the domain rules or the private flag. A page lands
/// only through the browser bucket, from the browser's own extension (I4), which knows the
/// URL and whether the window is private. An unknown browser is not on this list and is
/// treated like any app; add new ones here.
pub const BROWSER_APPS: &[&str] = &[
    // Safari
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    // Chrome and Chromium
    "com.google.chrome",
    "com.google.chrome.beta",
    "com.google.chrome.dev",
    "com.google.chrome.canary",
    // Chrome for Testing (the extension's tests, I4)
    "com.google.chrome.for.testing",
    "org.chromium.chromium",
    "chrome.exe",
    "chromium.exe",
    // Edge
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.beta",
    "com.microsoft.edgemac.dev",
    "com.microsoft.edgemac.canary",
    "msedge.exe",
    // Brave
    "com.brave.browser",
    "com.brave.browser.beta",
    "com.brave.browser.nightly",
    "brave.exe",
    // Arc
    "company.thebrowser.browser",
    "arc.exe",
    // Firefox
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "firefox.exe",
    // Opera
    "com.operasoftware.opera",
    "com.operasoftware.operagx",
    "com.operasoftware.operanext",
    "opera.exe",
    // Vivaldi
    "com.vivaldi.vivaldi",
    "vivaldi.exe",
    // Others
    "org.torproject.torbrowser",
    "com.duckduckgo.macos.browser",
    "duckduckgo.exe",
    "com.kagi.kagimacos",
    "app.zen-browser.zen",
    "zen.exe",
    "org.waterfoxproject.waterfox",
    "waterfox.exe",
    "com.sigmaos.sigmaos.macos",
    "net.imput.helium",
    "ai.perplexity.comet",
    "comet.exe",
    "com.openai.atlas",
    "com.pushplaylabs.sidekick",
    "sidekick.exe",
    "com.naver.whale",
    "whale.exe",
    "ru.yandex.desktop.yandex-browser",
    "browser.exe",
    "org.mozilla.librewolf",
    "librewolf.exe",
    "io.orion.browser",
    // Exam and kiosk browsers (Safe Exam Browser was frontmost on the first real hour, I2)
    "org.safeexambrowser.safeexambrowser",
    "safeexambrowser.exe",
    "com.respondus.lockdownbrowser",
    "lockdownbrowser.exe",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_password_managers_are_excluded_by_their_exe_names() {
        // The Windows executables of the password managers people use (I3); app ids are
        // lowercased exe names.
        for exe in [
            "1password.exe",
            "bitwarden.exe",
            "keepassxc.exe",
            "keepass.exe",
            "dashlane.exe",
            "lastpass.exe",
            "nordpass.exe",
            "protonpass.exe",
            "proton pass.exe",
            "enpass.exe",
            "roboform.exe",
            "keeperpasswordmanager.exe",
            "credentialuibroker.exe",
        ] {
            assert!(EXCLUDED_APPS.contains(&exe), "{exe} is not excluded");
            assert_eq!(exe, exe.to_ascii_lowercase(), "ids are lowercase");
        }
        for list in [EXCLUDED_APPS, BROWSER_APPS] {
            for id in list {
                assert_eq!(*id, id.to_ascii_lowercase(), "{id} must be lowercase");
            }
        }
    }

    #[test]
    fn windows_browsers_are_on_the_list() {
        for exe in [
            "msedge.exe",
            "chrome.exe",
            "firefox.exe",
            "brave.exe",
            "opera.exe",
            "vivaldi.exe",
        ] {
            assert!(BROWSER_APPS.contains(&exe), "{exe}");
        }
    }
}
