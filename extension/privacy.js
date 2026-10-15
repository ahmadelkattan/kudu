// What the extension may say about the tab in front, decided before anything leaves the
// browser. The core applies the same rules again (crates/core/src/privacy), so nothing depends
// on this file alone. See docs/BROWSER_EXTENSION.md.

/**
 * A domain rule as the daemon sends it (the core's `DomainRule`, crates/core/src/privacy):
 * `d` matches d and its subdomains, `*.d` only subdomains of d (whole top-level domains such
 * as `*.bank`), `d.*` hosts whose first label is d (portals under many domains, `mychart.*`).
 */
export function parseRule(rule) {
  let r = String(rule).trim().replace(/\.+$/, "").toLowerCase();
  if (r.startsWith("www.")) r = r.slice(4);
  if (r.startsWith("*.")) {
    const d = r.slice(2);
    return d ? { kind: "subdomain", d } : null;
  }
  if (r.endsWith(".*")) {
    const d = r.slice(0, -2);
    return d ? { kind: "first-label", d } : null;
  }
  return r ? { kind: "suffix", d: r } : null;
}

function subdomainOf(host, d) {
  return host.length > d.length + 1 && host.endsWith(d) && host[host.length - d.length - 1] === ".";
}

function matches(rule, host) {
  switch (rule.kind) {
    case "suffix":
      return host === rule.d || subdomainOf(host, rule.d);
    case "subdomain":
      return subdomainOf(host, rule.d);
    case "first-label":
      return host.length > rule.d.length + 1 && host.startsWith(rule.d) && host[rule.d.length] === ".";
    default:
      return false;
  }
}

/** Whether `host` (lowercase) is excluded by any of `rules` (the daemon's rule strings). */
export function hostExcluded(host, rules) {
  const h = String(host).toLowerCase().replace(/\.+$/, "");
  return (rules || []).some((r) => {
    const rule = parseRule(r);
    return rule !== null && matches(rule, h);
  });
}

/** Pages of other extensions (password managers, wallets) are never described. */
const EXTENSION_SCHEMES = new Set(["chrome-extension:", "extension:", "moz-extension:"]);

/**
 * What may be sent about `tab` (a `chrome.tabs.Tab`) under the exclusion `rules`:
 *
 * - `{ private: true }` for a tab in an incognito or private window: nothing else;
 * - `{ excluded: true }` for a page on an excluded domain, or another extension's page:
 *   nothing else;
 * - `{ url, title, private }` otherwise. The URL goes as the browser has it: the core drops
 *   its query, fragment and user-info, and redacts it.
 *
 * Only the tab's URL and title are read, never the page. `private` is the tab's own flag,
 * read again here and sent with every page, so the core can refuse a private page even if
 * the check above were ever skipped.
 */
export function report(tab, rules) {
  if (tab.incognito) {
    return { private: true };
  }
  const url = tab.url || tab.pendingUrl || "";
  let parsed = null;
  try {
    parsed = new URL(url);
  } catch {
    parsed = null;
  }
  if (parsed && EXTENSION_SCHEMES.has(parsed.protocol)) {
    return { excluded: true };
  }
  if (parsed && (parsed.protocol === "http:" || parsed.protocol === "https:") && hostExcluded(parsed.hostname, rules)) {
    return { excluded: true };
  }
  return { url, title: tab.title || "", private: tab.incognito === true };
}
