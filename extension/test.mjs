import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { parseGitHubPrUrl, stripBypassParam, supUrlForClick, isExternalNavigation } = require("./lib.js");

test("parses GitHub PR URLs and tabs into sup:// deep links", () => {
  const conv = parseGitHubPrUrl("https://github.com/superultrainc/sup/pull/54");
  assert.deepEqual(conv, {
    owner: "superultrainc",
    repo: "sup",
    number: 54,
    tab: "conversation",
    supUrl: "sup://github.com/superultrainc/sup/pull/54",
    bypass: false,
    cleanUrl: "https://github.com/superultrainc/sup/pull/54",
  });

  const files = parseGitHubPrUrl(
    "https://github.com/superultrainc/sup/pull/54/files?w=1#diff-abc"
  );
  assert.equal(files.tab, "files");
  assert.equal(files.supUrl, "sup://github.com/superultrainc/sup/pull/54/files");

  const changes = parseGitHubPrUrl("https://www.github.com/acme/web/pull/7/changes");
  assert.equal(changes.tab, "files");
  assert.equal(changes.supUrl, "sup://github.com/acme/web/pull/7/files");

  const commits = parseGitHubPrUrl("https://github.com/acme/web/pull/7/commits");
  assert.equal(commits.tab, "commits");
  assert.equal(commits.supUrl, "sup://github.com/acme/web/pull/7/commits");

  const checks = parseGitHubPrUrl("https://github.com/acme/web/pull/7/checks");
  assert.equal(checks.tab, "checks");
  assert.equal(checks.supUrl, "sup://github.com/acme/web/pull/7/checks");
});

test("ignores non-PR URLs, reserved GitHub paths, and browser-only PR subpaths", () => {
  const ignored = [
    "https://meet.google.com/wus-yiht-wnx",
    "https://github.com/superultrainc/sup",
    "https://github.com/superultrainc/sup/pulls",
    "https://github.com/superultrainc/sup/issues/12",
    "https://github.com/superultrainc/sup/blob/main/README.md",
    "https://github.com/settings/profile",
    "https://github.com/orgs/superultrainc/pull/1",
    "https://github.com/superultrainc/sup/pull/54/conflicts",
    "https://github.com/superultrainc/sup/pull/54/edit",
    "https://github.com/superultrainc/sup/pull/0",
    "https://github.com/superultrainc/sup/pull/abc",
  ];
  for (const url of ignored) {
    assert.equal(parseGitHubPrUrl(url), null, `expected null for ${url}`);
  }
});

test("detects and strips sup_web=1 bypass parameter cleanly", () => {
  const res = parseGitHubPrUrl(
    "https://github.com/superultrainc/sup/pull/54/files?w=1&sup_web=1#diff-1"
  );
  assert.equal(res.bypass, true);
  assert.equal(res.cleanUrl, "https://github.com/superultrainc/sup/pull/54/files?w=1#diff-1");
  assert.equal(
    stripBypassParam("https://github.com/superultrainc/sup/pull/54?sup_web=1"),
    "https://github.com/superultrainc/sup/pull/54"
  );
  assert.equal(
    stripBypassParam("https://github.com/superultrainc/sup/pull/54#sup_web"),
    "https://github.com/superultrainc/sup/pull/54"
  );
});

test("distinguishes external PR links from in-GitHub browsing", () => {
  assert.equal(isExternalNavigation({ referrer: "", historyLength: 1 }), true);
  assert.equal(
    isExternalNavigation({ referrer: "https://linear.app/issue/1", historyLength: 1 }),
    true
  );
  assert.equal(
    isExternalNavigation({ referrer: "https://github.com/superultrainc/sup/pulls", historyLength: 1 }),
    false
  );
  assert.equal(isExternalNavigation({ referrer: "", historyLength: 5 }), false);
});

test("declarativeNetRequest regex rules intercept PRs before network and respect bypass", () => {
  const bgSrc = fs.readFileSync(new URL("./background.js", import.meta.url), "utf8");
  const extract = (name) => {
    const m = bgSrc.match(new RegExp(`const ${name} =\\s*"([^"]+)";`));
    assert.ok(m, `missing ${name}`);
    return new RegExp(JSON.parse(`"${m[1]}"`));
  };
  const prRe = extract("PR_REGEX_FILTER");
  const bypassRe = extract("BYPASS_REGEX_FILTER");

  const shouldRedirect = (url) => prRe.test(url) && !bypassRe.test(url);

  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55"), true);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55/files?w=1"), true);
  assert.equal(shouldRedirect("https://www.github.com/acme/web/pull/7/changes"), true);
  assert.equal(shouldRedirect("https://github.com/acme/web/pull/7/commits"), true);
  assert.equal(shouldRedirect("https://github.com/acme/web/pull/7/checks"), true);

  assert.equal(shouldRedirect("https://github.com/acme/web/pull/7#issuecomment-1"), true);
  assert.equal(shouldRedirect("https://github.com/acme/web/pull/7/files?w=1#diff-a"), true);

  assert.equal(shouldRedirect("https://github.com/acme/web/pull/7?sup_web=1#issuecomment-1"), false);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55?sup_web=1"), false);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55/files?w=1&sup_web=1"), false);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55/edit"), false);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup/pull/55/conflicts"), false);
  assert.equal(shouldRedirect("https://github.com/superultrainc/sup"), false);
  assert.equal(shouldRedirect("https://meet.google.com/wus-yiht-wnx"), false);
});

test("takes plain clicks on PR links and leaves the rest to GitHub", () => {
  const pr = "https://github.com/acme/web/pull/7";
  const link = (href, target = "") => ({ href, target, hasAttribute: () => false });
  const click = (href, over = {}, page = "https://github.com/acme/web/pulls") =>
    supUrlForClick({ button: 0, ...over }, link(href, over.target), page);

  assert.equal(click(pr), "sup://github.com/acme/web/pull/7");
  assert.equal(click(`${pr}/files`), "sup://github.com/acme/web/pull/7/files");
  assert.equal(click("https://github.com/acme/web/issues/7"), null);
  assert.equal(click(`${pr}?sup_web=1`), null);
  assert.equal(click(pr, { metaKey: true }), null);
  assert.equal(click(pr, { button: 1 }), null);
  assert.equal(click(pr, { defaultPrevented: true }), null);
  assert.equal(click(pr, { target: "_blank" }), null);
  assert.equal(click(`${pr}#issuecomment-1`, {}, pr), null);
  assert.equal(supUrlForClick({ button: 0 }, undefined, pr), null);
});
