# Changelog

All notable user-facing, operational, and security changes are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and release versions follow semantic versioning.

## [1.2.0] - Unreleased

### Added

- A "What's new" page on the web, public and in both languages: what was added
  and what was fixed, newest first, each feature with a button that leads to it.
  A card on the home page announces it once and a sign in the menu stays until
  the page is opened. Accounts made after a release are not told about it, and a
  release of fixes alone announces nothing.
- Streaming services: pick the ones you have in Settings, and "What do I watch
  tonight" puts first what you can start right away. When a title on your list
  arrives on one of them you get a notification, under the bell and, with
  release alerts on, on the phone. What was already there when a title is first
  looked up is not announced.
- A quick start: a new account sees well-known posters and taps the ones it has
  seen, or wants to see. No dates are asked for, and none are made up: what was
  marked this way counts in totals and hours, and stays out of the streak, the
  heatmap, the recap, and the activity feed.
- Something to watch together: "What do I watch tonight" can be asked for two.
  Pick somebody you follow and who follows you back, there or on their profile,
  and what is on both lists comes first, then what is on yours and new to them.
  What is only on their list is not shown.
- Imports from Letterboxd, IMDb, and MyAnimeList, beside TV Time: send the file
  each of them exports, as it is. An import adds to the library and replaces
  nothing in it, so the same file can be sent again. What could not be found is
  listed.
- "Still watching these?" in the library: titles marked as being watched and
  untouched for two months, one at a time, to keep, pause, or drop.
- Complete Romanian and English interfaces across the web and native apps,
  including locale-aware dates, numbers, country names, and accessibility copy.
- Versioned Terms of Service and Community Guidelines with explicit acceptance
  before community features can be used.
- User blocking and reporting for profiles and public lists on web and mobile.
- A database-backed, two-factor-gated moderation queue with append-only
  decision auditing, retention controls, metrics, alerts, and an operator
  runbook.
- Automated WCAG A/AA scans and WebKit/iPhone coverage in the web E2E gate.
- End-to-end encrypted direct messages on web and mobile. Once both accounts
  have set up encryption, Văzute stores their messages without being able to
  read them. Keys are generated on the device; the server holds one copy of the
  private key, sealed by a recovery code that is generated on the device, shown
  once, and never sent. Losing that code means losing access to encrypted
  history, because nobody else holds a key.
- Safety numbers, so two people can confirm through another channel that the
  key directory gave each of them the right key.
- Badges earned from watch history: runs of one show in a sitting, episodes
  caught within a day of release, shows followed at once, and total episodes.
  They are recomputed from history rather than counted up, so removing episodes
  removes the badge they earned.
- Reporting an encrypted message. The reporter discloses that one message
  together with proof of what the sender wrote, so moderation still works on
  content the service cannot read.
- The yearly recap plays as a full-screen story on web and mobile, one thing at a time,
  and can be shared: as a picture sized for Instagram, Facebook and WhatsApp
  stories, or as a public link that shows its own card when pasted into a chat.
  The link is off until its owner turns it on, names nobody unless asked to, and
  a link that was turned off never works again. The dashboard announces the
  recap from December to the middle of January.
- Films, series and episodes can be sent as a picture from their own page, on
  web and mobile: the poster or the episode's still, what the member is saying
  about it (watched, watching, want to watch) and the rating they gave.
- "What do I watch tonight?" on the home screen, on web and mobile: three titles
  from the member's own list, a film, a series to start and one to go on with,
  each with the reason it was picked and where it can be watched. The picks can
  be narrowed to a film or an episode and to a genre, "Others" shows three more,
  and "Not interested" stops suggesting a title without taking it off the list.
- A finished title offers ten stars on its own page, for whoever wants to rate
  it. Nothing asks for a rating, and it can be cleared at any time.

### Changed

- A paused series no longer appears in Up Next, except for an episode planned
  by hand.
- Rating a finished title that has no dates no longer dates it today.
- Văzute moved to vazute.com. Pages on vazute.micutu.com and www.vazute.com
  redirect there permanently, path and query intact. The old host keeps
  serving the API, so installed Android builds and calendar subscriptions made
  before the move keep working, and the Android app opens links on both hosts.
  Web sessions are tied to the host, so everybody signs in once more on the
  new address. A web app installed from the old address replaces its service
  worker with one that unregisters itself and reloads into the new address.
  Mail is still sent from micutu.com.
- The Terms of Service, Community Guidelines, and Privacy Policy describe how
  message encryption works, including the key material the service stores and
  cannot open. **The terms version moves to `2026-08-19`, so every existing
  user is asked to accept again on their next visit.**
- Up Next no longer offers an episode before it has aired. Availability was
  decided by three different rules — the server's date, the server's date plus
  fourteen hours, and the date the client reported — and the last let a caller
  decide what counted as aired. There is now one rule, applied against the
  origin network's own clock, so an episode broadcast on Sunday night in the
  United States stops appearing on Saturday afternoon in Romania.
- Up Next prioritizes the most recently released eligible episodes before older
  backlog entries while preserving sequential episode progress.
- The native client is aligned with Expo SDK 57 and uses runtime `1.2.0`; this
  runtime must be distributed as a new native build, not as an update to an
  older runtime.
- Destructive and primary theme colors now use contrast-safe foreground pairs
  in light and dark modes.
- Release metadata is validated in CI before native compilation.

### Fixed

- The web menu fits windows between 768 and 1280 px wide. In Romanian its last
  buttons were past the edge; the words now give way to the icons.
- The count of new episodes and the buttons on posters are readable against
  their background (WCAG AA contrast). On a phone, the Calendar tab
  is named by the text it shows.
- The Android build no longer fails when Maven Central misses one request.
  expo-updates brings a library that asks for another by a range of versions,
  which was looked up in every build; it is now pinned to the only version in
  that range.
- The yearly recap no longer counts old history as this year's watching. Marking
  a whole series dates every episode to that moment, so an account could show
  hundreds of hours on one day. Days holding more than 16 hours are left out of
  the recap, which says how many plays that was; the statistics page is
  unchanged.
- In January the recap opens on the year that just ended instead of an empty
  new one.
- The yearly recap calls Japanese animation Anime, as the library filter does,
  instead of TMDB's Animation.
- A series added to a library soon after it was refreshed as an untracked
  title waited up to a day for its next schedule refresh. It now follows the
  six-hour cadence of tracked series from the moment it is tracked, so its
  calendar and release alerts are never more than about six hours behind.
- Plan to Watch changes persist from touch-sized discovery cards on iOS/WebKit.
- Mobile web logout consistently lands on the clean sign-in route.
- Report dialogs trap keyboard focus, close with Escape, and restore focus to
  their trigger.
- Inline links no longer rely on color alone for identification.
- Message encryption can be turned on in the native app. Key generation read
  its randomness from `crypto.getRandomValues`, which React Native does not
  provide, so setup failed on every phone before anything reached the server;
  the app now supplies it from expo-crypto.
- The web app's first page load is 26.5 KiB (gzipped) lighter, about 15%. The
  message-encryption code loads only when a conversation needs it, as it was
  meant to; since September a sign-out helper imported from the same module
  had been pulling all of it onto every page. The bundle check now fails if
  that code reaches the initial route again.

### Security

- From the 2026-11-30 audit validation:
  - Confirming a new email address now cancels password-reset and
    verification links sent to the old one.
  - A message is sent in plain text only when the key directory answers 404
    for the recipient. An outage, a timeout or a 5xx stops the send instead.
    So does a 404 for a contact this device has pinned a key for, or for a
    thread that already holds encrypted messages.
  - A message is no longer sealed to a contact's changed key until the
    change is accepted on this device. The warning above the thread used
    to be the only safeguard; sending ignored it.
  - Conversation previews are verified like the thread. A preview whose
    signature or franking commitment does not check out is no longer shown.
  - Every route that hashes a password now takes a per-address share of the
    four hashing workers, not only sign-in and registration.
  - A reset link is checked before the breach lookup.
  - A sixth sign-in now evicts the oldest session's whole token family and
    revokes its access token at once. A retry from that device is no longer
    read as token theft, which used to sign out every other session.
  - A private account's picture is no longer shown in an old conversation to
    someone who no longer follows it.
  - Reports require a verified email address.
  - An account that blocks you is no longer named to you. Your old
    conversation with it stays readable and reportable, but it is shown as
    "Unavailable account" with no picture or profile link. The same applies to
    your block list and your account export. Before, all three showed its
    current username, even after a rename.
  - A report on a private account keeps only what the reporter could see.
    Its bio and picture are no longer copied into moderation evidence for
    someone who is not a follower.
  - Batch modes (migrate, sync, cleanup) open two database connections, not
    the server's twenty. The application role's connection limit is raised to
    30, so a batch run alongside the server cannot exhaust it.
  - On Android, the end-to-end encryption recovery code cannot be
    screenshotted and is hidden from the app switcher. The restore field
    keeps the code out of keyboard suggestions and autofill.
  - Account deletion removes the avatar files before the database row. It is
    refused if the avatar changes during the deletion.
  - `auto_deploy.sh` holds its own lock, so a run started by hand cannot race
    the cron run's build.
  - The R2 key exposed in `r2_api_key.txt` was still valid three months after
    its replacement. It is now disabled and the file is deleted.
  - The account-wide R2 token that was the runtime key before 2026-08-31 was
    also still active, with write access to every bucket. It is now disabled.
  - The npm dependency policy fails on any package with an install script
    that is not on a reviewed allowlist.
  - security.txt and SECURITY.md name the project's mailbox.
  - CodeQL now also analyzes the GitHub Actions workflows.

- cross-spawn GHSA-ghv9-86vm-4v8m (critical, Windows batch-file command
  injection) and glob GHSA-qxr8-q827-836c (unbounded brace expansion in
  `ignore` patterns), both published 2026-12-01, are resolved by moving to
  cross-spawn 7.1.2 and glob 14.0.7 on web and mobile. Both releases were
  diffed against the previous ones before the upgrade. cross-spawn changes
  only its Windows escaping, and glob 14.0.7 carries SLSA provenance.

- minimatch GHSA-cf2h-pxjq-68xw (quadratic compile time for long wildcard
  patterns) and GHSA-hqmv-qgp3-jx75 (the global pattern cache retains large
  expansions), both published 2026-12-01, are resolved by minimatch 11.0.10 on
  web and mobile. It is published from the minimatch repository with SLSA
  provenance. The daily advisory sweep's ws (GHSA-37g9-w4hg-h9qr), terser
  (GHSA-6jpm-p5cq-9q44) and node-forge (GHSA-w73w-hhm4-q25p) lockfile fixes
  ship with it.

- glob GHSA-c6wh-w8c3-cv3g (2026-12-04) is accepted after review for the
  glob 7.2.3 copies Jest 29 brings to the mobile test tooling. The flaw is in
  the TypeScript rewrite's `src/ignore.ts`, which pastes the root path into an
  ignore pattern. glob 7 compiles ignore patterns as given and has no such
  step. There is no patched 7.x. The exception is pinned to every glob version
  in the lockfile, so any change re-opens it.

- semver moves to 6.3.2 and 7.8.6 on web and mobile for GHSA-rfgr-cjwv-66j6
  (2026-12-15), a ReDoS in range parsing. Both releases are published from
  the node-semver repository with SLSA provenance.

- lettre moves to 0.11.26 for five advisories published on 2026-12-09:
  RUSTSEC-2026-0669 (line breaks in SMTP command arguments), RUSTSEC-2026-0668
  (CR and LF in custom header names), RUSTSEC-2026-0666 (quadratic line-ending
  conversion), RUSTSEC-2026-0665 (`FileTransport` path traversal) and
  RUSTSEC-2026-0667 (predictable MIME boundaries on wasm32). serde_json moves to
  1.0.157 for RUSTSEC-2026-0650 (stack overflow parsing a `Value` from untrusted
  input), RUSTSEC-2026-0649 and RUSTSEC-2026-0659. serde 1.0.229 and
  pin-project-lite 0.2.17, both yanked, move to 1.0.230 and 0.2.19.
- The cookie RUSTSEC-2026-0594 exception is retired: the backend now takes
  cookie 0.18.4 through actix-web 4.21's `cookies-0_18` feature, and cookie
  0.16 is gone from the build.
- css-what GHSA-2xp8-p559-r942, GHSA-4x64-245j-54h4 and GHSA-9j36-46c5-8qff
  (2026-12-10) are accepted after review for mobile's css-what 6.2.2. It is
  reached only through `react-native-svg/css`, which the app never imports, so
  it is not bundled. The fix is css-what 8.1, which css-select 5 and the
  latest react-native-svg do not accept. A test fails if app code imports it.
- domutils GHSA-42h4-gpjh-8xhf, GHSA-qx47-vpjg-465w, GHSA-f3vc-4w2g-4762,
  GHSA-5pwf-qwq7-cwxj, GHSA-pvqx-4ghw-x6gp (2026-12-22) and GHSA-67qx-9g9r-35qr
  (2026-12-25) are accepted after review for mobile's domutils 3.2.2, reached the same way as css-what. A
  production Android bundle holds none of its code. The fix, 4.1, is outside the
  range of css-select 5. The same test guards it.
- glibc CVE-2026-136270 (privilege escalation in setuid programs through
  OUTPUT_CHARSET) is accepted in the backend image until 2027-01-15. Debian has
  fixed it, but distroless has not yet published an image with the fix. The
  image has no setuid or setgid file, runs as nonroot, and runs under
  no-new-privileges, so no program in it runs with AT_SECURE. A check holds
  those conditions.

- The frontend image takes BusyBox 1.37.0-r32 for CVE-2026-140044 (HIGH,
  BusyBox httpd). The image's BusyBox does not build httpd and nginx serves
  the site, so it was unreachable. It is fixed in Alpine main and taken like
  the other base-image fixes.

- cookie RUSTSEC-2026-0594 (2026-11-23) is accepted after review: the nonce
  reuse is in private, encrypted cookies, which this build does not compile,
  and it needs a server that forks, which this one does not. actix-web 4.20,
  the latest, still requires the affected cookie 0.16. A check fails if
  secure cookies are ever enabled or the server starts forking.
- url moves to 2.5.9, which fixes RUSTSEC-2026-0592 (published on
  2026-11-20): `Url::origin()` could overflow the stack on nested `blob:`
  URLs.
- actix-http moves to 3.22.0, which fixes three HTTP/1.1 parsing advisories
  published on 2026-11-16: RUSTSEC-2026-0552 (a bare LF in chunked trailers
  could consume pipelined requests), RUSTSEC-2026-0553 (malformed chunk
  extensions could end a request body early) and RUSTSEC-2026-0554 (partial
  requests on a keep-alive connection could slip past the header timeout).
- lettre moves to 0.11.24, which fixes six SMTP advisories published on
  2026-11-17, RUSTSEC-2026-0560 to RUSTSEC-2026-0565. Among them are SMTP
  command injection through missing dot-stuffing, mail for a quoted local
  part being delivered to a different address, and STARTTLS reply
  injection.
- The mobile app's build tooling takes minimatch 11.0.5, which fixes
  GHSA-g3hv-75wg-m249. @expo/fingerprint and the TypeScript ESLint parser are
  overridden onto it; the Expo fingerprint hashes are unchanged.
- The web audit gate keeps reviewed exceptions under the same policy as the
  mobile one. Its first entry, picomatch GHSA-fc5q-39xc-vjpf, was removed from
  both gates once GitHub withdrew that advisory; neither list has an entry now.
- The block list no longer shows a private account's photo. It was the one
  list that returned the avatar regardless of the account's privacy, and since
  blocking ends any follow between the two accounts, whoever blocked a private
  account could read its photo there and nowhere else.
- Viewed without signing in, a private profile no longer includes the account's
  id or the date it joined. It shows that the account exists and is private,
  which is what the link preview card for the same name already showed.
  Signed-in viewers still get the id, which reporting the account needs.
- The URL decoder behind deep-link routing no longer degrades on malformed
  input. `expo-router` parses links through `query-string`, which requires
  `decode-uri-component`; every published version it can load decodes malformed
  percent-encoding by recursing over splits of the token list, so cost climbs
  far faster than the length of the input — 1 200 characters took 7.5 seconds
  here, and kept climbing. A link crafted to exploit it would spin the app on
  whatever device opened it. The fixed upstream release is ESM-only and
  `query-string` is CommonJS, so it cannot simply be required; the fixed
  algorithm is vendored as CommonJS instead and wired in, with tests that check
  both the timing and that it agrees with upstream output.
- Two-factor recovery codes carry 80 bits instead of 64: sixteen base32
  characters in the same `xxxx-xxxx-xxxx-xxxx` shape. They are stored as
  unsalted SHA-256, so after a database leak their size is what keeps them out
  of reach. Codes can now be typed in capitals or without dashes, and codes
  issued before keep working. The native app accepts the new format from this
  release on; until then, a new code can be used on the web.
- On the web, a sign-in without "Keep me signed in" no longer leaves the
  message keys behind. They are stored unwrapped in the browser, and signing
  out kept them unless a second button was used, so a borrowed browser handed
  the next person every past message. Now they are removed on sign-out, or on
  the next visit after the browser was closed, and the sign-in form says so
  when the box is unticked. A kept sign-in still keeps them.
- The encrypted key backup is no longer sealed under the account password. It
  used to be sealed twice — once under a recovery code the server never sees,
  and once under a key derived from the account password, which the server
  receives in plaintext on every sign-in. That second copy was one the server
  could open, so "Văzute cannot read your messages" described how much work an
  operator would have to do rather than what the protocol allowed. New accounts
  store the recovery-code copy only. Accounts that already have the password
  copy keep it until their owner saves a fresh recovery code from Settings →
  Message encryption, which writes the new wrap and deletes the old copy in one
  transaction; taking it away on deploy would have locked out anyone who had
  mislaid their code. The cost is real and deliberate: restoring on a new device
  now needs the recovery code, and a forgotten password is no longer a way back
  in.
- One Content-Security-Policy report writes at most ten log lines, plus one
  line saying how many more it held. The endpoint takes reports without
  credentials, as browsers send them, and logged every entry of a report array:
  an 8 KB body of 227 entries wrote 59 KB into the container log that also
  keeps the `audit:` lines, so a few addresses could push those out within
  minutes. Every entry is still counted in the metric.
- Changing a password no longer carries a re-sealed key backup. Nothing is
  derived from the password any more, so there is nothing to re-seal — and the
  step that used to fail silently, leaving a backup sealed under a password
  nobody would use again, no longer exists.
- A stolen refresh token can no longer be used to take over a session quietly.
  Presenting a token again within a minute of its rotation is answered as a
  retry, so a thief who presented it just before the owner's app did got a
  session of their own, and the next rotation deleted the other side's copy:
  the owner looked signed out by expiry and nothing was flagged. That copy is
  now kept as used, so presenting it is reuse: every session on the account
  ends, and the event is logged and counted.
- A message's signature now names the sending and receiving accounts. It
  covered the commitment and nonce only, so anyone who knew a message's text
  and franking key, such as its recipient, could seal it to a third person and
  have it verify there as the sender's. The server checks the new layout at
  send and at report, and the apps check it against the conversation they are
  showing, not the ids written in the row. The old layout is refused rather
  than kept as a fallback; production held no encrypted messages when it
  changed. Builds of the Android app before this one can no longer send
  encrypted messages, and need updating.
- Plain-text messages are refused once both accounts have published keys. The
  choice between plain text and an encrypted envelope is made by the client,
  which is the only side that knows whether it can encrypt — so the server
  re-derives the same rule from its own key directory, and stripping the
  lookup is not a way to have plain text stored.
- Signing out, revoking a session, changing or resetting a password, and
  refresh-token reuse detection now take effect immediately. Previously they
  revoked only the refresh token, leaving an already-issued access token usable
  for the rest of its lifetime — up to fifteen minutes after the owner had
  deliberately cut off access. Access tokens carry a session identifier that is
  checked against a durable revocation record on every authenticated request.
  Access tokens issued before this change stop working when it is deployed;
  both clients recover automatically by refreshing.
- Asking to move an account to an address that another account already uses
  is answered exactly like a request for a free address. The answer used to be
  a 409 "already in use", given before the five-minute cooldown, so any
  signed-in account could test addresses one after another while sign-in and
  password reset take care to hide the same fact. Now the cooldown comes first,
  the request is recorded and the current address told as usual, and no
  confirmation link is sent, so the change can never complete.
- Usernames that read as the service or its staff (`admin`, `support`,
  `moderator`, anything containing `vazute` or `cinetrack`, and route names such
  as `search`) can no longer be registered or taken later, in any case and with
  or without `_` and `-`. No existing account held one.
- The native app's dependency gate fails on moderate advisories as well as high
  and critical ones. Nine moderate findings had gone unreported; all were one
  minimatch advisory in build and lint tooling, now accepted by name and pinned
  version so the next dependency move forces another look.
- Credential files are audited by permission mode, not only by whether they are
  gitignored, closing a gap that left a live object-storage key world-readable
  on a host shared with unrelated services.
- The Prometheus scrape endpoint requires a bearer token. It was previously
  protected only by not being proxied, which is not a boundary on a host that
  publishes the application port beside unrelated services. `METRICS_BEARER_TOKEN`
  is required in production; see `docs/release-process.md` for the one-time
  setup a deploy needs before it will start.
- "Sign out everywhere" also turns off the calendar feed link and removes push
  registrations, as a password change already did. Both work without a
  session, so a token held for a moment was enough to create either, and both
  kept delivering the owner's titles and air dates after the button. A pending
  email change or reset link is cancelled too. Creating or turning off a feed
  link now appears in the security timeline, and the timeline names the
  message-encryption events it used to show as a generic update.
- Blocking is enforced server-side across profiles, follows, activity, lists,
  notifications, and reports rather than being only a client-side filter.
- Report snapshots are bounded and moderator decisions require a recorded note.
- The public image proxy has a daily budget for images it has not stored yet:
  1,000 per address and 20,000 in all. Each new name used to cost a download
  from TMDB and a stored copy kept for 175 days, on a route that needs no
  sign-in, and a name TMDB does not have was asked for again every time. Names
  TMDB does not have are now remembered for an hour, only the image sizes the
  apps use are fetched (no more `original`, up to 15 MB each), cached images
  keep serving when the budget is spent, and an alert fires when it is.
- Sign-in can no longer be crowded out by a few dozen addresses. Every
  sign-in and registration costs an Argon2 hash from a pool of four workers,
  and each address's burst used to queue in full, so a coordinated burst left
  real sign-ins answering "busy". An address now holds at most two places in
  that pool, the rest of its burst is refused before hashing, and the edge
  allows sign-in and registration six times a minute per address instead of
  thirty.
- Moderator eligibility is checked from the database on every request and
  requires a verified email address plus enabled two-factor authentication.
- Community safety data has explicit least-privilege grants and bounded
  retention.
- A sign-in that was already in progress when the password changed, or was
  reset, no longer comes back with a working session. Sign-in checks the
  password, then issues the session; a change that committed between those two
  steps revoked every session that existed, but not the one about to be issued
  under the old password. The account row is now re-read and locked when the
  session is issued, so the sign-in either finishes before the change, which
  then revokes it, or sees the new password and is refused.
