# Blood desktop parity with the Rust app

Where the work stopped. Missing: New Window (cmd-n, File menu, dock menu); nothing of it is built.
Baseline: race-rust gpui/src. Blood paths are under blood/desktop unless they start with vendor/ (blood/vendor).
The test drivers and shots named below lived in a session temp folder and are not in the repository.
P present, M missing, D different. "Present" means the code path exists; what was run in the app is listed at the end.
Totals: 148 rows, 147 present, 1 missing, 0 different. Run in both apps 127, in Blood only 7, not run 14.



## list: clicks

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| list_view.rs:635 | scope All | list_view.blood:161 | P | run: scope-all |  |
| list_view.rs:642 | scope Mine | list_view.blood:162 | P | run: scope-mine |  |
| list_view.rs:648 | scope Reviews | list_view.blood:163 | P | run: scope-reviews |  |
| list_view.rs:724 | clear search (typing) | list_view.blood:207 | P | run: clear-search |  |
| list_view.rs:885 | clear filter chips | list_view.blood:220 | P | run: chips-state |  |
| list_view.rs:981 | search pill focus | list_view.blood:194 | P | run: search-pill |  |
| list_view.rs:1091 | column header sort | list_view.blood:256 | P | run: sort-status sort-repo sort-num sort-title sort-author sort-reviewer sort-size |  |
| list_view.rs:1880 | row click / second click opens | list_view.blood:477 | P | run: row-click row-click-again |  |
| list_view.rs:1315 | device code cells copy | setup.blood:52 | P | run: r8c | fixed: "Copied" now clears after 1.6 s |
| list_view.rs:1471 | device: open browser | setup.blood:193 | P | run: r9 |  |
| list_view.rs:1495 | device: cancel | setup.blood:194 | P | run: r10 |  |
| list_view.rs:1579 | setup: sign in | setup.blood:199 | P | run: r8 |  |
| list_view.rs:1605 | setup: retry link | setup.blood:122 | P | run: r12 |  |
| list_view.rs:1691 | error: Retry | setup.blood:124 | P | run: r13 |  |
| list_view.rs:2283 | footer update progress | setup.blood:52 | P | run: upd-pill |  |
| list_view.rs:2343 | footer update dismiss | setup.blood:52 | P | run: upd-dismiss |  |
| list_view.rs:2373 | footer Feedback | list_view.blood:611 | P | run: footer-feedback | had no click before this pass |
| list_view.rs:2391 | footer Commands | list_view.blood:614 | P | run: footer-commands |  |
| list_view.rs:2396 | footer Preview | list_view.blood:417 | P | run: footer-preview |  |
| list_view.rs:2401 | footer Shortcuts | list_view.blood:624 | P | run: footer-shortcuts | had no click before this pass |
| list_view.rs:2663 | help close | modal_view.blood:59 | P | run: help-close |  |
| list_view.rs:2715 | help clear query | modal_view.blood:264 | P | run: help-clear | added in this pass |
| list_view.rs:2746 | help backdrop closes | modal_view.blood:59 | P | run: help-backdrop |  |

## list: preview pane

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| list_view.rs:119 | divider drag | list_view.blood:118 | P | run: prev-drag |  |
| list_view.rs:133 | divider double-click resets | list_view.blood:176 | P | run: prev-dblreset |  |
| pr_view.rs:508 | title copies | list_view.blood:406 | P | run: prev-title |  |
| pr_view.rs:535 | open full PR | list_view.blood:411 | P | run: prev-openfull |  |
| pr_view.rs:561 | close pane | list_view.blood:417 | P | run: prev-close |  |

## PR view

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| pr_view.rs:1134 | back | prview.blood:23 | P | run: pr-back |  |
| pr_view.rs:1199 | open in browser | prview.blood:56 | P | run: r29 |  |
| pr_view.rs:1289 | title copies | prview.blood:94 | P | run: pr-title-copy | added in this pass |
| pr_view.rs:1360 | tabs | prview.blood:126 | P | run: pr-tab-files pr-tab-commits pr-tab-checks pr-tab-conv |  |
| pr_view.rs:1022 | merge button | prview.blood:81 | P | run: pr-merge-btn |  |
| pr_view.rs:1041 | merge method chevron | prview.blood:85 | P | run: menu-open |  |
| pr_view.rs:666 | merge method option | merge_menu.blood:35 | P | run: menu-pick |  |
| pr_view.rs:731 | menu actions (comment, draft, close) | merge_menu.blood:89 | P | run: menu-comment |  |
| pr_view.rs:874 | menu backdrop closes | merge_menu.blood:49 | P | run: menu-backdrop |  |
| pr_view.rs:1101 | header drag / double-click zoom | prview.blood:64 mac.m:374 | P | not run: needs a key window: the headless window is not one, so zoom cannot be seen | added; not driven in a real window yet |
| pr_view.rs:2367 | approve workflows | page.blood:315 | P | run: approve-wf-click |  |
| pr_view.rs:3304 | inline image opens gallery | page.blood:288 | P | run: img-click | added in this pass |
| pr_view.rs:3972 | commit sha copies | page.blood:269 | P | run: sha-click | added in this pass |
| pr_view.rs:4325 | gallery backdrop closes | modal_view.blood:59 | P | run: gallery-backdrop |  |
| mod.rs:open_gallery_at | gallery includes diff pictures | extras.blood:159 | P | Blood only: the baseline never asks the fake server for diff pictures, so its gallery count cannot include them | added; needs a live image diff to see |

## Files tab

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| diff_view.rs:814 | Split / Unified | diff_view.blood:314 | P | run: unified split |  |
| diff_view.rs:839 | Wrap | diff_view.blood:321 | P | run: wrap-off wrap-on |  |
| diff_view.rs:1120 | file tree jumps | page.blood:270 | P | run: tree-jump tree-back | added in this pass |
| diff_view.rs:1207 | file header collapses | diff_view.blood:165 | P | run: file-collapse file-expand |  |
| diff_view.rs:1319 | notice collapses/expands | diff_view.blood:165 | P | run: r47c |  |
| diff_view.rs:1937 | image card opens | imgdiff.blood:84 | P | Blood only: the baseline copy never asks the fake server for diff pictures, so it stays on Loading; cause not traced |  |

## dialogs

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| modals.rs:1294 | palette item | modal_view.blood:140 | P | run: pal-click |  |
| modals.rs:1477 | palette backdrop | modal_view.blood:59 | P | run: pal-backdrop |  |
| modals.rs:1600 | merge method row | dialog_view.blood:136 | P | run: merge-method |  |
| modals.rs:1711 | delete branch | dialog_view.blood:191 | P | run: merge-delete |  |
| modals.rs:1719 | auto-merge | dialog_view.blood:179 | P | run: merge-auto |  |
| modals.rs:1740 | admin bypass | dialog_view.blood:193 | P | run: r54 |  |
| modals.rs:1859 | merge confirm/cancel/close/backdrop | dialog_view.blood:153 | P | run: merge-confirm merge-backdrop |  |
| modals.rs:2024 | confirm ok/cancel/backdrop | dialog_view.blood:216 | P | run: approve-confirm close-cancel draft-backdrop |  |
| modals.rs:2128 | mention row | dialog_view.blood:335 | P | run: mention-click |  |
| modals.rs:2311 | comment send/cancel/backdrop | dialog_view.blood:303 | P | run: comment-empty-send comment-backdrop |  |
| modals.rs:2414 | picker row | dialog_view.blood:395 | P | run: rev-click |  |
| modals.rs:2640 | picker save/cancel/backdrop | dialog_view.blood:398 | P | run: rev-cancel rev-save |  |
| modals.rs:2783 | theme row | modal_view.blood:215 | P | run: theme-row |  |
| modals.rs:2890 | theme search click focuses | modal_view.blood:177 | P | run: theme-search-click | fixed |
| modals.rs:3095 | font row | dialog_view.blood:604 | P | run: font-row |  |
| modals.rs:3188 | font target tabs | dialog_view.blood:544 | P | run: font-tab |  |
| modals.rs:3282 | font search click | dialog_view.blood:573 | P | run: font-search-click |  |
| modals.rs:3455 | feedback category | dialog_view.blood:485 | P | run: fb-cat |  |
| modals.rs:3483 | feedback star | dialog_view.blood:474 | P | run: r67 |  |
| modals.rs:3692 | feedback submit/cancel/fields | dialog_view.blood:499 | P | run: fb-summary fb-details fb-cancel fb-backdrop |  |
| modals.rs:4119 | update dialog buttons (10) | dialog_view.blood:649 | P | run: upd-open |  |
| modals.rs:4475 | extension copy url/path, done, reveal | dialog_view.blood:761 | P | run: ext-url ext-path ext-done |  |

## keys, menus, actions

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| mod.rs:6197 | key handling: list, modals | keys.blood:246 | P | run: key-nav key-top key-ctrl key-views merge-keys theme-keys font-keys fb-keys |  |
| mod.rs:6198 | click outside leaves search typing | keys.blood:35 | P | run: click-outside | fixed |
| macos_app.rs:App menu | About, Updates, Theme, Font, Extension, Palette, Services | mac.m:128 | P | run: theme font palette |  |
| macos_app.rs:App menu | Hide, Hide Others, Show All, Quit | vendor/ui/mac/shell_mac.m:2143 | P | not run: needs the real menu bar, dock or window |  |
| macos_app.rs:File | Refresh (cmd-r) | mac.m:88 | P | run: cmd-r |  |
| macos_app.rs:File | New Window (cmd-n, menu, dock) | - | M | not run: missing feature (New Window) | needs a second app window; not built |
| macos_app.rs:File | Close Window (cmd-w) | vendor/ui/mac/shell_mac.m:2176 | P | not run: needs the real menu bar, dock or window | fixed: Close Window moved to File |
| macos_app.rs:Edit | Undo, Redo, Cut, Copy, Paste, Select All | vendor/ui/mac/shell_mac.m:2153 | P | run: edit-all-cut edit-paste edit-undo edit-redo edit-copy |  |
| macos_app.rs:Edit | Find (cmd-f) | mac.m:143 | P | run: cmd-f |  |
| macos_app.rs:View | palette, preview, theme, font, All/Mine/Reviews | mac.m:146 | P | not run: needs the real menu bar, dock or window |  |
| macos_app.rs:View | Full Screen (ctrl-cmd-f) | vendor/ui/mac/shell_mac.m:2167 | P | not run: needs the real menu bar, dock or window |  |
| macos_app.rs:Window | Minimize, Zoom, Bring All to Front | mac.m:162 | P | not run: needs the real menu bar, dock or window |  |
| macos_app.rs:Help | Feedback, Star, Shortcuts | mac.m:169 | P | not run: needs the real menu bar, dock or window |  |
| macos_app.rs:dock | dock menu Refresh | mac.m:86 | P | not run: needs the real menu bar, dock or window |  |
| list_view.rs:1869 | row hover off during keyboard movement | list_view.blood:460 | P | run: hover-row-keys | added in this pass |
| (all) | tooltips and right-click context menus | - | P | not run: gpui has none, so nothing to compare | gpui has none |
| shell | live redraw during resize, menu tracking, title-bar drag | - | P | not run: needs a real mouse drag; the other desktop agent simulated it | done by the other desktop agent, 6aa2610 |

## cursors

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| (cursor_pointer) | pointer over controls | dialog_view.blood:10 | P | not run: needs a real pointer: cursors are in no screenshot | vendor ea2665f |
| list_view.rs:769 | I-beam over text fields | field.blood:30 | P | not run: needs a real pointer: cursors are in no screenshot |  |
| list_view.rs:117 | col-resize on the divider | main.blood:273 | P | not run: needs a real pointer: cursors are in no screenshot |  |

## empty, loading, error

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| diff_view.rs:545 | Loading diff… | diff_view.blood:364 | P | Blood only: loading state: the baseline harness waits for the network before its shot; text checked against source |  |
| diff_view.rs:557 | No file changes. | diff_view.blood:365 | P | run: r92 |  |
| diff_view.rs:530 | diff fetch error | diff_view.blood:363 | P | run: r93 |  |
| pr_view.rs:1555 | Failed to load pull request | prview.blood:266 | P | run: r94 |  |
| pr_view.rs:1568 | No details loaded | prview.blood:214 | P | run: r95 |  |
| pr_view.rs:3835 | Loading commits… / No commits loaded. | prview.blood:283 | P | Blood only: loading state: the baseline harness waits for the network before its shot; text checked against source |  |
| pr_view.rs:3849 | No commits loaded. Press R to reload. | detail.blood:317 | P | run: r97 |  |
| pr_view.rs:4083 | Loading checks… / No checks loaded. | prview.blood:284 | P | Blood only: loading state: the baseline harness waits for the network before its shot; text checked against source |  |
| pr_view.rs:4100 | No checks reported on the latest commit. | detail.blood:384 | P | run: r99 |  |
| pr_view.rs:3363 | Image unavailable (…) / Loading image… | conv.blood:250 | P | run: r100 |  |
| pr_view.rs:4303 | gallery: Could not load image | dialog_view.blood:813 | P | run: r101 |  |
| diff_view.rs:907 | binary notice with sizes (live) | diff_view.blood:409 | P | run: r102b | added in this pass |
| diff_view.rs:858 | binary size labels in header, tree, cards | diff_view.blood:387 imgdiff.blood:93 | P | Blood only: the baseline copy never asks the fake server for diff pictures, so it stays on Loading; cause not traced | added in this pass |
| modals.rs:163 | merge: Loading pull request… | dialogs.blood:197 | P | run: r104 |  |
| modals.rs:1504 | merge: Loading pull request status… | dialog_view.blood:156 | P | run: r104 |  |
| modals.rs:2711 | No matching themes | modal_view.blood:201 | P | run: theme-none |  |
| modals.rs:3042 | No matching fonts installed | dialog_view.blood:583 | P | run: font-none |  |
| list_view.rs:2610 | No shortcuts match "q" | modal_view.blood:272 | P | run: help-nomatch |  |
| list_view.rs:1719 | Loading pull requests | setup.blood:130 | P | run: r109 |  |
| list_view.rs:1700 | load error + Retry, sign-in screens | setup.blood:119 | P | run: r110 r116 |  |
| mod.rs:2636 | "Copied PR title" | keys.blood:137 | P | run: key-copytitle | said "Copied title" |

## disabled and failure states

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| modals.rs:178 | merge blocked reasons; confirm disabled | dialogs.blood:195 | P | run: r112 |  |
| modals.rs:comment | send disabled while empty | dialog_view.blood:522 | P | run: comment-empty-send |  |
| mod.rs:2911 | failed write: "Error: …" (merge, approve, close, comment, reviewers) | dialogs.blood:761 | P | run: r114m r114a r114x r114c |  |
| list_view.rs:1667 | no network with nothing cached: error + Retry | live.blood:360 | P | run: r115 |  |
| list_view.rs:1700 | no token: sign-in screens | setup.blood:153 | P | run: r116 |  |
| list_view.rs:1737 | no search results | setup.blood:134 | P | run: nores |  |
| mod.rs:already merging | second merge refused while one is in flight | dialogs.blood:212 | P | run: r118 |  |

## hover styles

| baseline | what | Blood | | run | note |
|---|---|---|---|---|---|
| diff_view.rs:751 | layout segments | diff_view.blood:323 | P | run: seg-hover |  |
| diff_view.rs:838 | Wrap | diff_view.blood:319 | P | run: wrap-hover |  |
| diff_view.rs:1038 | file tree rows | page.blood:258 | P | run: tree-hover |  |
| diff_view.rs:1206 | file header | diff_view.blood:201 | P | run: file-hover |  |
| diff_view.rs:1936 | image card opacity | - | P | Blood only: the baseline copy never asks the fake server for diff pictures, so it stays on Loading; cause not traced | fixed |
| list_view.rs:602 | scope buttons | list_view.blood:38 | P | run: hover-scope |  |
| list_view.rs:723 | clear search / chips | list_view.blood:156 | P | run: chip-hover |  |
| list_view.rs:992 | search pill | list_view.blood:409 | P | run: hover-pill |  |
| list_view.rs:1090 | column headers | list_view.blood:38 | P | run: hover-col |  |
| list_view.rs:1119 | sort arrows opacity | - | P | run: hover-sortarrow | fixed |
| list_view.rs:1345 | setup screen buttons | setup.blood:81 | P | run: r129 |  |
| list_view.rs:1867 | PR rows | list_view.blood:488 | P | run: hover-row |  |
| list_view.rs:2281 | footer items | list_view.blood:555 | P | run: hover-feedback hover-commands hover-shortcuts |  |
| list_view.rs:2662 | help close / clear | modal_view.blood:249 | P | run: help-hover-close help-hover-clear |  |
| pr_view.rs:504 | preview title, open, close | list_view.blood:38 | P | run: prev-hover-title prev-hover-open prev-hover-close |  |
| pr_view.rs:665 | merge menu rows | merge_menu.blood:24 | P | run: menu-hover |  |
| pr_view.rs:1021 | merge button / chevron | prview.blood:74 | P | run: pr-hover-merge pr-hover-chevron | fixed |
| pr_view.rs:1133 | back, browser | prview.blood:21 | P | run: pr-hover-back pr-hover-github |  |
| pr_view.rs:1288 | title, tabs | prview.blood:92 | P | run: pr-hover-title pr-hover-tab |  |
| pr_view.rs:2366 | approve workflows | page.blood:313 | P | run: approve-wf-hover |  |
| pr_view.rs:3303 | inline image opacity | - | P | run: img-hover | fixed |
| pr_view.rs:3916 | commit row, sha | page.blood:258 | P | run: commit-hover sha-hover |  |
| modals.rs:1293 | palette, theme, font rows | modal_view.blood:31 | P | run: pal-hover theme-hover font-hover-row |  |
| modals.rs:1833 | neutral dialog buttons | dialog_view.blood:50 | P | run: merge-hover-cancel close-hover-cancel | fixed |
| modals.rs:1857 | primary pills | dialog_view.blood:60 | P | run: merge-hover-ok close-hover-ok fb-submit-hover | fixed |
| modals.rs:3185 | font target tab text | dialog_view.blood:541 | P | run: font-tab-hover |  |
| modals.rs:3452 | feedback category chips | dialog_view.blood:467 | P | run: fb-cat-hover |  |
| modals.rs:3489 | feedback star | dialog_view.blood:468 | P | run: fb-star-hover | fixed |
| modals.rs:4474 | extension buttons | dialog_view.blood:50 | P | run: ext-hover-url |  |

## Keys

Read handler by handler (rust mod.rs `handle_key_down`, Blood keys.blood and dialogs.blood), then theme, font, palette, feedback and update dialog keys line by line (fixed in 43b9d91). Not one row per key.

## Wheel

Sent to both apps through the driver (line and precise events) and offsets compared by text position: list, conversation, files, help and theme agree within 2 pt after the fixes. Before them a wheel over an image or clickable node did nothing in Blood.
On PR 1409's Files tab the baseline moves less than the 600 pt it is sent (about 390) on two steps; Blood moves 600. Cause in the baseline not proved.

## Ellipsis

gpui sums per-character advances, reserves the width of "...", and drops trailing spaces and punctuation before it. Blood `Metrics.clip` does the same for PR list titles, file tree names, the preview title, the merge subtitle and unwrapped diff lines. Its instruction cost has not been measured.

## Run

Scripted rows kept a shot and a state dump per app; the "run" column above names them. A row marked run was compared by joined text and by the changed pixel region, with the images looked at where those differed; it is not a pixel-exact claim. Some fixes were made after their row ran and only the rows of their groups were run again.

## Known small differences left

- Hovering a commit sha drops the row's own hover tint (Blood asks only the topmost node).
- New Window is missing.
- Hovering a device-code cell lights that cell only; the baseline lights all of them.
- After a merge whose branch delete failed, Blood's header says Merged at once; the baseline says so after its refetch.
- A dead server gives each app's own transport error text (curl in Blood, ureq in the baseline).

## Fake-server rows

Rows named r* ran in both apps against a fake GitHub on 127.0.0.1. The baseline copy is patched only to accept a loopback API base and to leave the clipboard alone. Writes reached only the fake server.

## Why rows are not in both

- Run in Blood only: loading states (91, 96, 98) because the baseline harness waits for the network before its shot; diff pictures (42, 48, 103, 123) because the baseline copy never asks the fake server for them, cause not traced.
- Not run: see the reason on each row. All need a key window, the menu bar or dock, or a real pointer.


## Screenshot sweep

406 demo states, last full run on f3ad6f8. Joined text was last compared on 5d3b009: 370 identical after reading the i gallery hint as g; the rest were the same characters grouped differently, an icon for a check mark, the two baseline wheel clamps below, one partly clipped line and one baseline shot still loading.
Pixels: all 406 differ at glyph level. Largest region over 60 px in 179 states, over 200 px in 43, over 1000 px in 10. All 43 over 200 px, and one per screen position between 60 and 200, were looked at.

Causes found:
- Not Blood: one baseline shot still loading (preview-00), two baseline wheel clamps (PR 1409 files), relative dates one day apart because the two sweeps ran hours apart.
- Anti-aliasing and sub-point text placement: most of the rest.
- Real offsets, fixed after that run: "No description provided." (italic, 3 pt), "No reviewers" / "No one assigned" / "None yet" (3 pt), shortcut sheet section spacing (9 pt), confirm and extension dialog heights, the empty-filter lines, the resolved-thread file label in the Files tab, the extension step title weight.

The fixes made after f3ad6f8 build and pass the 132 unit tests; the sweep was not run again.
Also fixed after it, on the sign-in screens: "Copied to clipboard" now clears after 1.6 s, the copy and external-link icons, the animated spinner and the secondary button colours.
Looked at after fixing: shortcut sheet, extension dialog, a PR with no description, a PR with no reviewers, the copy note clearing.
Not looked at after fixing: confirm dialog heights, empty-filter lines, resolved-thread label, final sign-in button colours and spinner.
The content gate run by the other desktop agent on f3ad6f8 graded 7 of 10 cases "different content": the i/g gallery hint plus small tiles its eye-check list does not cover.
