# Shijian (拾笺)

[中文](README.md) · **English**

[![build](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml/badge.svg)](https://github.com/zuoyunlai/shijian/actions/workflows/build.yml)

Shijian collects the notes that pile up on the edges of your desktop. It lives in the system
tray, opens a new note on a global hotkey, and keeps every note as a Markdown file on disk —
drop the data folder into OneDrive, Nextcloud or any synced directory and your notes follow you.
Search, tag filtering, timeline, duplicate cleanup, a master-password vault (0.2), a
bring-your-own-key AI assistant (0.3), and semantic search, capture suggestions and
paragraph-by-paragraph translation (0.4) are all part of it. The first public release was 0.5, and
the current feature set also includes trash, web clipping, Windows Sticky Notes import, due-date
reminders, the centered work window, a daily review and phone capture. Version 0.9 adds tags, plus
an automatic read of every clipped page that proposes tags for it.
The current version is **0.9** — see the [CHANGELOG](CHANGELOG.md) for the version-by-version story.

## Download

On Windows 10/11, install from Microsoft Store:
[Shijian (拾笺)](https://apps.microsoft.com/detail/xp8kl58b32rrzs).
The Store package carries a trusted code signature and is updated by the Store.

For other platforms, or if you prefer an offline installer, grab the installer for your platform
from [Releases](https://github.com/zuoyunlai/shijian/releases/latest):

| Platform | Installer |
|----------|-----------|
| Windows 10/11 (x64) | [Microsoft Store](https://apps.microsoft.com/detail/xp8kl58b32rrzs) / `shijian_<version>_x64-setup.exe` |
| macOS (universal: Intel and Apple Silicon) | `shijian_<version>_universal.dmg` |
| Linux (amd64) | `shijian_<version>_amd64.deb` / `shijian_<version>_amd64.AppImage` |

> The version in the file name changes with each release; trust whatever the Releases page lists.

- The Microsoft Store build is code-signed. The Windows installer downloaded directly from Releases
  is not code-signed, so SmartScreen may warn about an unknown publisher: choose **More info** →
  **Run anyway**.
- The macOS build is unsigned; right-click → **Open** the first time.
- On Linux, prefer an X11 session. Under Wayland, edge snapping and global hotkeys are limited.

### Package managers (winget / scoop)

Every release also ships manifests generated from the **SHA256 of that release's installer**:
`ZuoYunlai.Shijian.yaml`, `ZuoYunlai.Shijian.installer.yaml`,
`ZuoYunlai.Shijian.locale.en-US.yaml`, `ZuoYunlai.Shijian.locale.zh-CN.yaml` (winget) and
`shijian.json` (scoop). There is no copy in the repository — the hash only exists once the build
is done, so a committed copy would always be stale.

```powershell
# winget: create a winget folder and move the four ZuoYunlai.Shijian*.yaml files into it
New-Item -ItemType Directory -Force .\winget | Out-Null
Move-Item .\ZuoYunlai.Shijian*.yaml .\winget\
winget install --manifest .\winget
# scoop
scoop install .\shijian.json
```

The two behave differently:

- **winget** runs the NSIS installer silently, so the app still lands in `%LOCALAPPDATA%\拾笺`,
  upgrades in place, and must be uninstalled from **Apps & features**.
- **scoop** unpacks `shijian.exe` into the scoop directory and uninstalls through
  `scoop uninstall shijian`. It skips the installer's WebView2 bootstrapper: Windows 11 ships
  WebView2, Windows 10 needs it installed once.

The manifests are not yet submitted to winget-pkgs or the official scoop bucket, so
`winget install ZuoYunlai.Shijian` and `scoop install shijian` do not resolve yet — use the local
manifests above. They are ready to be used as the basis of a pull request.

## Vault (0.2)

Sensitive notes — tokens, API keys, passphrases — can live in the vault, encrypted under a master
password:

- **Encryption**: the master password is stretched with Argon2id to wrap a randomly generated
  vault master key (VMK). Note bodies and attachments are encrypted with AES-256-GCM, with the
  note id / attachment path bound as AAD so ciphertext cannot be swapped between notes.
- **Per-note, not per-library**: ordinary notes stay plain Markdown that any editor can open,
  search and sync. Only the notes you choose become ciphertext. `vault.json` (the wrapped VMK)
  travels with the data folder, so another device unlocks with the same master password.
- **Lock and unlock**: the vault starts locked, locks itself after the panel has been collapsed
  for a while (5 minutes by default), and can be locked immediately from the lock icon. While
  locked, encrypted notes are masked and their text cannot be searched, copied or edited.
- **Clipboard**: 30 seconds after copying a note, the clipboard is cleared if it still holds that
  content (can be turned off in settings).
- **Bulk migration**: Settings → Vault can encrypt every note currently filed as a secret
  (by category or flag) along with its attachments, or decrypt them all again.
- **Recovery key**: generate the one-time recovery key when you set the master password. If you
  forget the password, tick "Use recovery key" in the unlock dialog and paste it. You can then set
  a new password in "Change master password" (entering the recovery key as the current password).
  An existing vault can also add or replace its recovery key once unlocked. Keep the recovery key
  offline; the UI shows it exactly once.
- **Losing both is permanent**: without a recovery key, a forgotten master password means the
  encrypted notes and `ai.json.enc` cannot be decrypted.

Trade-offs: note metadata (source title, timestamps, colour) stays in plain text. If cloud sync
produces several `vault*.json` files, Shijian picks the newest one it can unlock and says so in
settings. **Once the vault is enabled, do not edit that folder with v0.1.x** — those builds drop
the encryption fields on save and leave undecryptable ciphertext behind.

## AI assistant (0.3)

Bring your own model API and use it from the panel to tidy notes, extract tasks and ask follow-up
questions:

- **What it does**: summarize (summary + keywords), extract todos from a body, and hold a
  multi-turn conversation with the current note or a set of search results as context. Answers and
  summaries can be saved as note cards in one click; the tray item "New card from clipboard"
  turns replies from other AI tools into notes.
- **Streamed answers**: replies render as the provider pushes them, so a long answer appears while
  it is still being written; sources found by "Ask notes" are listed once the answer lands.
- **Reading what you capture**: after a clipboard or phone capture is saved, the assistant reads it
  once and offers a few points, tag candidates and similar notes. The points are shown once and
  never stored; tags are written only when you accept them, and the candidates come from the tags
  already in your library.
- **Images**: when a question carries notes with image attachments, those images travel with the
  last user message to a vision model (encrypted notes must be unlocked and allowed for outbound
  use; images are decrypted in memory). If the model cannot see images, they exceed the limits
  (4 MiB each, at most 4 images, 10 MiB total) or cannot be read, the turn degrades to text only
  and the answer explains why. Zhipu vision models take bare base64; the others take data URLs.
  SiliconFlow and custom providers are not assumed to support vision, so images are not sent.
- **Model setup**: Settings → AI assistant ships presets for OpenAI-compatible providers
  (DeepSeek / Zhipu GLM / Alibaba Bailian / Moonshot Kimi / SiliconFlow / OpenAI / Ollama /
  custom); base URL and model name are editable, and local models such as Ollama need no API key.
- **Key handling**: API keys are stored in `ai.json.enc`, encrypted under the vault master key
  (so the vault must be unlocked), or kept in memory only via "This session only". They never go
  into `settings.json`, the index or the logs.
- **Privacy boundary**: AI is off by default and every request is started by you; the first
  outbound request explains which provider will receive the text. Locking makes AI unavailable and
  clears the conversation; locked encrypted notes are never sent, and encrypted notes (including
  their images) need to be explicitly allowed in settings; secret notes never send their text or
  images; cards generated from an encrypted note are encrypted by default. Conversations live in
  memory only and vanish on lock or exit.
- **Cost**: token charges come from your provider. Shijian never calls in the background and never
  retries on its own.

### Ask notes (retrieval across notes)

With the "Ask notes" context selected, the assistant retrieves matching passages from all your
notes for each question and sends them to the model as numbered sources:

- **Chunked retrieval**: long notes are split into roughly 800-character passages with a small
  overlap and embedded separately, so a hit points at the actual passage instead of the note's
  "average topic". Legacy whole-note vectors are kept as chunk 0 until the next reindex.
- **Traceable sources**: answers cite passages as `[1]`, `[2]`, and the source notes are listed
  under the answer — click one to open it.
- **Semantic first, keyword fallback**: when the `embedding` role is configured and consented,
  retrieval is semantic; if embeddings are unavailable, unindexed or the request fails, it falls
  back to keyword search and says which mode ran. Point the embedding role at local Ollama (e.g.
  `nomic-embed-text`) to keep the whole retrieval path on this machine.
- **Same safety gate**: locked encrypted notes, encrypted notes not allowed while unlocked, and
  notes filed or classified as secrets never contribute passages.

### Web search

With web search enabled, the assistant can look things up and cite sources under its answer.
Providers differ in how this works, but none of them needs a **second API key**:

| Provider | How to set it up | Notes |
|---|---|---|
| **DeepSeek** | Just select DeepSeek | The provider runs the search, billed as tokens only; the answer carries clickable sources |
| **Zhipu GLM** | Select Zhipu GLM (default base URL `https://open.bigmodel.cn/api/paas/v4`) | Billed per search (roughly ¥0.01–0.05); sources appear inline as `[来源：ref_1]` and are not links yet |
| **Alibaba Qwen** | Select Alibaba Bailian with a model name starting with `qwen` (default base URL `https://dashscope.aliyuncs.com/compatible-mode/v1`) | Billed per search; sources are inline markers, as above |
| **Kimi** | Select Moonshot Kimi (default base URL `https://api.moonshot.cn/v1`) | Shijian calls its search endpoint first, then asks the model; billed per search; sources are clickable |
| **OpenAI** | Select OpenAI and use the model name **`gpt-5-search-api`** | Search runs on the provider side and is billed per search; sources are clickable. Ordinary models (e.g. `gpt-6.3-astra`) do not work this way |
| **GPT / Claude** | Select "Custom", base URL `https://openrouter.ai/api/v1`, and append **`:online`** to the model name (e.g. `openai/gpt-5.2:online`) | The gateway does the searching and bills per search; Shijian cannot see the search count, so no "searched N times" line. `:online` also sends any attached note text to the gateway for retrieval, so switch context to "None" for private material |

For other providers (SiliconFlow, Ollama, …) the web search switch appears **disabled** with a
reason: they either have no server-side search or need a different protocol that this version does
not support.

The model decides whether to search. Ask "explain vector search" and it will stay offline; the UI
then says "no search this turn", which is expected rather than a failure.

## Semantic search, capture suggestions and translation (0.4)

Three optional features on top of the AI assistant. All of them require the assistant to be
enabled and a model to be configured:

- **Semantic search**: note bodies are embedded in roughly 800-character chunks (with a
  100-character overlap) so you can search by meaning.
  - **Plaintext only**: the semantic index covers unencrypted notes only; encrypted notes are
    never indexed and never appear in semantic results.
  - **Consent before sending**: vectors stay on this machine, but (re)building the index sends
    plaintext bodies to the selected provider. You are shown the number of notes first and asked
    to confirm.
  - **Merged results**: keyword and semantic search run in parallel; results are merged and
    labelled "includes semantic results". If semantics are unavailable, search quietly falls back
    to keywords only.
- **Capture suggestions**: when a note is captured from the clipboard, the assistant may suggest a
  category (secret / link / note) and an "excerpt" flag.
  - **Suggestions only**: they appear as a hint bar and never change the note's flags. You can ask
    again from the card menu ("AI classify") and decide whether to apply the result.
- **Translation**: translate a body paragraph by paragraph from the editor or the card menu.
  - **Inserted per paragraph**: each translation is inserted after its source paragraph as a
    `> 译文：…` block; fenced code is left untouched.
  - **Re-translation replaces**: switching languages removes the old translation blocks before
    writing new ones, so they never stack up.
  - **Staleness guard**: if the source changes after a translation preview, the insert button is
    disabled and says the source changed, instead of writing a mismatched translation.
- **Model roles**: settings separate `chat` (conversation / summaries / translation), `embedding`
  (semantic search) and `fast` (quick capture classification), each with its own provider, model
  and API key. An empty `fast` role falls back to the general model.

## The work window

The side panel is narrow, which is fine for short notes and unpleasant for long ones. "Edit in a
larger window", from the note editor header, moves the note into a centered window:

- **Opens in the middle of the screen**: centered on the work area of the display the panel is on,
  at roughly 65% of it. Size and position are remembered for next time and pulled back on screen if
  the monitor shrank; the minimum size is 520×380.
- **Editor left, preview right**: source on the left, live preview on the right, with a divider you
  can drag (or nudge with the arrow keys) so neither pane becomes unusable. Below 700 px of window
  width it switches to a single column with an edit/preview toggle at the top.
- **Esc saves first, then closes**: Esc, the close button and Alt+F4 all take the same path — write
  pending changes, then close. If the save fails the window stays open and offers a retry or a
  conflict resolution. Locking the vault closes the window with it, so no plaintext window is left
  behind.
- **One editing surface per note**: while the window holds a note, the same note in the panel turns
  read-only and says it is being edited in the larger window. Close the window and you are back at
  the same caret and scroll position.
- **Translation on demand**: the "Translate" button in the window header swaps the preview for a
  paragraph-aligned comparison; the ✕ closes it and returns to the preview. "Insert translation"
  still writes `> 译文：…` quote blocks after each source paragraph, the insert button is disabled
  once the source has changed, and the first outbound request still tells you which provider will
  receive the text.

## Version history

Every body edit keeps the version it replaced, so a bad edit can be undone:

- **Only real body changes are versioned**: colour, pin, category, source and excerpt
  are metadata and never create a version, and saving an unchanged body does not
  pile versions up.
- **Where it lives**: note editor → "···" → "Version history". Versions are listed
  newest first with time and size, and can be previewed, restored, deleted
  individually or cleared.
- **Restoring is just saving the old text again**: the `id` and creation time stay,
  and the body being replaced is itself kept as a version first, so a restore can be
  undone too.
- **Retention**: up to 20 versions per note, 90 days, 200 MB in total; the oldest go
  first. Pruning runs at startup and once an hour.
- **Encrypted notes keep ciphertext versions**: the snapshot is a byte copy of the
  previous file, so a locked vault shows only time and size, and preview/restore
  work after unlocking.
- Versions live in the hidden `.history/<id>/` directory of the data folder, outside
  the list and search, and travel with a data-directory migration. See the
  [folder contract](docs/目录契约-拾笺-20261215.md).

In "Clean up duplicates", two conflict copies of the same `id` can also be
**compared side by side**: they share no common ancestor, so it is a read-only line
diff (deletions on the left, additions on the right) with no automatic merge —
you still decide which copy to keep.

## Daily review

The first time the panel expands each day, a "Today's review" card appears above the list. It
starts collapsed as a single summary line (counts of captured notes, todos and older notes);
click the title to expand its three blocks. An expansion lasts for the rest of the local day and
resets to collapsed the next day; "Later" hides the card for the rest of the day and it returns
tomorrow. Three blocks:

- **Captured today** — notes created today, counted by local date rather than UTC.
- **Still open** — unchecked todos gathered across notes, with recently edited notes first.
- **From the archive** — notes untouched for more than 30 days. Once opened from here they stop
  being suggested.

Everything on the card is a light action: click a row to open the note, use the ⋯ menu to pin it or
change its category (encrypted notes cannot be re-filed), or tick a todo to complete it in its own
note without opening the editor. Dormant rows also offer "Snooze 7 days", which keeps that note
out of the archive block for a week. While the vault is locked, encrypted notes show "content
hidden" and notes merely filed as secrets show "not shown here" — the review is never a second way
to read a body the lock is protecting. The card steps aside while you search or switch to the
timeline or todo view.

**Weekly review**: on local Fridays and Sundays an expanded card also shows "This week" above the
daily blocks: new notes, category breakdown, top 5 sources, completed todos (counted when a task
goes from unchecked to checked; only the path and instant are recorded, never task text), dormant
notes awakened from the review, and a local daily history (kept for 120 days). Everything is
computed from the local index — no network, no AI.

## Todos and due dates

Todos are GFM checkboxes in the body (`- [ ]` / `- [x]`). Nothing extra is stored, so they sync and
search with the note. Add a date suffix at the end of a task line to give it a due date:

```markdown
- [ ] File the quarterly report @2026-12-20
```

- The suffix is ordinary text: any Markdown editor still sees a normal task line. Due dates compare
  as local dates, and overdue tasks count as due.
- Shijian scans shortly after launch and then once an hour. Due tasks produce a system notification,
  and clicking it opens the note.
- A given note and due date are announced at most once per day; one notification lists up to three
  tasks and summarizes the rest as "N more".
- If notifications are unavailable (permission denied, dev build without an app identity), the
  reminder is skipped quietly and retried on the next sweep instead of failing or interrupting.
- With the vault locked, a due task in an encrypted note only says "unlock to see it"; no body text
  goes into the notification.
- **Finding todos you never wrote down**: the todo view has "Find missing todos", which reads your
  most recently updated notes for sentences that read like tasks but are not task lines. It only
  suggests; a todo is written when you accept it, together with an `@date` when the body implies
  one. Needs the AI assistant enabled.

## Phone capture (local network)

There is no mobile app and no third party in the loop: flip one switch, then send text back to this
machine from a phone browser. This is **plain HTTP on your own network** — enable it on trusted
networks only.

- **Off by default.** Nothing listens until you turn it on in Settings → Phone capture, and that
  switch explains that it opens a port on your network. Turning it off or quitting stops the
  listener and releases the port immediately; switching the data directory stops it, rebinds for
  the new directory, and invalidates every paired phone.
- **One LAN IPv4 address only.** It binds the address of the current interface — never `0.0.0.0`,
  never an IPv6 wildcard — and refuses any request whose source is outside that subnet before a body
  is read. The address, the pairing code and the instructions all live in that one settings card.
- **One-time pairing code plus a session token.** Type the 6-digit code on the phone and it is spent
  (generate a new code for another phone). Tokens live in memory only, so a restart requires pairing
  again. No account, no password login, no cloud.
- **Plain text only.** The body is stored as an ordinary note whose source says "手机网页"
  (phone web page). Requests that claim to be encrypted, or whose text looks like key material, are
  refused with a reason. No attachments, and existing notes cannot be edited.
- **Abuse limits.** Requests are capped at 16 KiB (note text 8 KiB) and pairing and sending are
  rate-limited per source address, so a device on the same network cannot use the page as a bulk
  write channel. The card shows "listening / paired devices / last write".
- **No duplicates.** Writing reuses the `inbox/` external-write contract (file → parse → note →
  archive), so duplicate detection is exactly the inbox rule: the same text arriving from the page
  or from `inbox/` becomes one note, not two.
- **No HTTPS.** A self-signed certificate would only produce warnings on a phone, so this is plain
  HTTP. Devices on the same subnet can read the traffic — **do not enable it on public Wi-Fi**.
- **Windows firewall.** The first time it starts, Windows may ask whether to allow network access.
  Choose Allow and tick private networks only. Cancelling shows no error in the app — the port is
  simply blocked and the phone cannot open the page. You can re-allow it under Windows Security →
  Firewall & network protection → Allow an app through firewall.

## Lists, cards and previews

- List cards, the timeline, the todo view and the review card all show a **summary**: Markdown
  markers (headings, bold, links, inline code) are stripped and shown as plain text, fenced code
  collapses into a small monospace chip, search hits are marked, and links keep only their text —
  image and link addresses never appear in the list.
- Summaries come from the truncated previews the backend returns page by page. Full bodies are read
  only when an action needs them — opening the editor, copying a body, applying an AI result. For
  large libraries, scroll to the bottom of the list or use "Load more" to fetch the next page.
- **Full Markdown rendering happens in exactly two places**: the preview inside the note editor and
  the right-hand preview of the work window. List views render no HTML, so scrolling stays cheap and
  there is no second rendering path to keep safe.

## Tags

- **Stored in the front matter**: tags are a `tags:` list, which Obsidian reads as tags too. On save
  a leading `#` is dropped, inner whitespace collapsed and duplicates removed case-insensitively
  (the first spelling wins). A hand-written `tags: work` single value is accepted, and a malformed
  type costs the tags rather than the note.
- **Edited in place**: the sidebar editor keeps an "Add a tag…" field at the bottom — Enter adds,
  ✕ removes, no mode switching. While the work window owns the note, the panel shows its tags
  read-only.
- **Click to filter**: a tag on a card is a filter of its own; click once to show only notes carrying
  it, click again to clear.
- **Suggested by the assistant**: capture suggestions draw their candidates from the tags already in
  your library, and only the ones you accept are written.

## Index and search

- The index is a rebuildable local cache, kept outside the data folder. Deleting it only triggers a
  rebuild; no note is lost.
- **Secret notes leave no plaintext behind**: for notes filed as secrets but not encrypted, the body
  is not written to the index or the full-text search. Encrypted notes are stored in the index as
  **ciphertext** (dedicated columns); their text columns and full-text rows stay empty, so the
  plaintext only ever exists in memory.
- **Unlocking builds the temporary index**: the vault key decrypts the indexed ciphertext into
  in-memory searchable text, instead of re-reading the whole library from disk. While locked the
  index holds only metadata and ciphertext, and encrypted bodies cannot match. If the data folder is
  temporarily unavailable (an unmounted cloud drive), indexed encrypted notes can still be listed
  and searched.
- So those notes remain findable, keyword search reads a bounded number of such files per query
  instead of writing their text back into the index. The fallback is capped, so search does not
  degrade into a full-library disk scan as the vault grows.
- Search covers body, title and source URL, newest first. For how semantic results merge and fall
  back, see the semantic search section above.

## Sharing a folder with Obsidian

A note is just a `.md` file (front matter plus body), so the data folder can live inside an Obsidian
vault and both apps can use it:

- Shijian reads only the `.md` files **directly under** `notes/`. Subfolders and Markdown files in
  the vault root are neither read nor written.
- **Unknown front matter fields are preserved verbatim**: a `rating:`, an `aliases:` list or a
  comment you add elsewhere survives every save. Shijian only maintains the fields it owns; `tags:`
  is one of them (rules in [Tags](#tags)), so outside writers should use a YAML list.
- You can rename notes freely: identity comes from `id` in the front matter, so the note and its
  attachment folder still line up after a rename.
- **New-note filename template**: Settings → Data directory has "New note filename template",
  default `{id}` (i.e. `<ULID>.md`). Change it to something like `{date}-{time}-{slug}`; tokens
  are `{date}` (local `YYYY-MM-DD`), `{time}` (local `HHmm`), `{slug}`/`{title}` (title or first
  line) and `{id}`. It only affects notes created afterwards, collisions get `-2`, `-3`; existing
  files and ids are never renamed.
- `[[wikilinks]]` / `[[Target|alias]]` are clickable in the editor preview: they resolve by file
  stem (without `.md`), source title or `id` and open that note, with a message when nothing
  matches. `#tags` and `![[embeds]]` stay verbatim (no embedding render).

The full directory layout, field ownership (which keys Shijian manages and which formats outside
writers should follow) and known limitations are documented in
[docs/目录契约-拾笺-20261215.md](docs/目录契约-拾笺-20261215.md).

## Platform support

| Platform | Status | Installer |
|----------|--------|-----------|
| Windows 10/11 | Full feature set | NSIS installer |
| macOS | Builds and packages | dmg |
| Linux (X11) | Builds and packages | deb / AppImage |

Not yet cross-platform:

- **Remember source** (foreground window title/app, clipboard web page) is Windows-only. On macOS
  and Linux notes are still saved, just without a source.
- Wayland does not let an app position its own windows, so edge snapping and global hotkeys degrade
  on Linux. Use X11.

Builds for all three platforms are produced by GitHub Actions — see
[Actions](https://github.com/zuoyunlai/shijian/actions).

## Install location and auto-update

The Windows installer defaults to **`%LOCALAPPDATA%\拾笺`** — current user only, no administrator
rights needed. The wizard lets you pick another path, but **updates never ask again**: the updater
runs silently, reads the previous install location from the registry, and falls back to the default
directory only when that record is missing.

Two practical consequences:

- **Staying with the default path is the easy route.** A custom path is usually kept across updates,
  but if the registry record and the current install mode disagree (say, an older administrator
  install under `C:\` followed by a per-user update), the update lands in the default directory and
  you end up with two installations.
- **Uninstall from "Apps and features"**, not by deleting the folder. A manually deleted folder
  leaves a copy with no uninstall entry that still starts and takes over the single-instance slot,
  which looks exactly like a failed update.

Auto-update lives at the very bottom of settings: the card shows the running version, and "Check for
updates" offers "Download and install" when a newer build exists. Packages are signature-checked
before installing, and neither downloading nor installing touches your notes.

## Running and building

You need Node.js, Rust and the Tauri 2 system dependencies.

```bash
npm install          # frontend dependencies
npm run tauri dev    # development build
npm run tauri build  # NSIS installer (src-tauri/target/release/bundle/nsis/)
```

## License

Apache License 2.0 — see [LICENSE](LICENSE).

Commercial use, modification, closed-source distribution and relicensing are all permitted.
Redistribution requires keeping the copyright notice, including a copy of the license, retaining
the [NOTICE](NOTICE) file, and stating what you changed.

Versions up to 0.4.0 were released under the MIT license, which continues to apply to anyone who
already has those versions.
