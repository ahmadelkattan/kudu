// The extension's privacy rules, with the same cases as the core's (crates/core/src/privacy,
// `domain_rules`), so the two matchers agree.
//
//     node --test extension/test/

import assert from "node:assert/strict";
import { test } from "node:test";
import { hostExcluded, report } from "../privacy.js";

const DEFAULTS = ["*.bank", "chase.com", "mychart.*"];
const USER = ["therapy-notes.example", "*.internal", "portal.*"];
const RULES = [...DEFAULTS, ...USER];

test("domain rules match as the core's do", () => {
  for (const host of [
    "chase.com",
    "secure.chase.com",
    "www.chase.com",
    "my.online.bank",
    "mychart.examplehealth.org",
    "therapy-notes.example",
    "x.therapy-notes.example",
    "a.internal",
    "portal.anything.org",
    "SECURE.CHASE.COM",
  ]) {
    assert.ok(hostExcluded(host, RULES), `${host} should be excluded`);
  }
  for (const host of [
    "notchase.com",
    "chase.com.evil.org",
    "bank",
    "online.bankx",
    "mychartx.org",
    "internal",
    "github.com",
  ]) {
    assert.ok(!hostExcluded(host, RULES), `${host} should not be excluded`);
  }
});

const tab = (url, title, incognito = false) => ({ url, title, incognito, active: true });

test("an incognito tab says only that it is private", () => {
  assert.deepEqual(report(tab("https://github.com/x", "PLANTED", true), RULES), { private: true });
});

test("an excluded page says only that it is excluded", () => {
  assert.deepEqual(report(tab("https://user:pw@secure.chase.com/x?y#z", "PLANTED"), RULES), {
    excluded: true,
  });
  assert.deepEqual(report(tab("chrome-extension://abcdefghijklmnopabcdefghijklmnop/vault.html", "PLANTED"), RULES), {
    excluded: true,
  });
});

test("any other page sends its URL, title and private flag, nothing else", () => {
  const r = report(tab("https://github.com/kudu?token=t#f", "Issues"), RULES);
  assert.deepEqual(r, { url: "https://github.com/kudu?token=t#f", title: "Issues", private: false });
  // A browser page and a blank tab have no host: they are sent, and the core keeps their scheme.
  assert.deepEqual(report(tab("chrome://newtab/", "New Tab"), RULES), {
    url: "chrome://newtab/",
    title: "New Tab",
    private: false,
  });
  // No rules yet (the daemon hasn't answered): nothing is excluded here, the core still is.
  assert.equal(report(tab("https://chase.com/", "x"), null).url, "https://chase.com/");
});
