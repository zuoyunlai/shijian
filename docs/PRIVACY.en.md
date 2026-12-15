# Shijian (拾笺) Privacy Policy

**Effective date: December 15, 2026**
**Last updated: December 15, 2026**
**Applies to: Shijian desktop application version 0.8.0 and later**
**Developer: zuoyunlai (individual developer)**
**Contact email: [Please fill in contact email]**

[中文版](隐私协议-拾笺.md)

---

## Summary

Shijian is a **local-first** desktop sticky-notes app. We do not operate any server that receives your personal information, we do not require you to register or sign in, and we do not integrate advertising, analytics, behavioral tracking, or crash-reporting services. Your notes are stored as Markdown files in a local directory you choose, which the developer cannot access.

Shijian communicates with third-party AI providers that you configure yourself, or with GitHub, only when you **explicitly enable and trigger** the relevant features (see Section 3).

---

## 1. Information We Collect

**Shijian does not collect, upload, or store any personally identifiable information**, including but not limited to: name, phone number, email address, account credentials, device identifiers, IP-based profiles, location data, contacts, photos, or microphone data.

Specifically:

- No account system; no registration or login;
- No analytics, tracking, advertising, or crash-reporting SDKs;
- The developer has no backend server and cannot access your notes, vault master password, recovery key, or API keys;
- We do not read files unrelated to note functionality, record your screen, or log keystrokes.

---

## 2. Data Stored Only on Your Device

The following data is stored **only on your device** and is never sent back to us:

| Data type | Contents | Storage location | Purpose |
|---|---|---|---|
| Notes & attachments | Note body, title, category, timestamps, color, to-dos, attachments | Markdown files and attachment folder in your chosen data directory (default: `Documents/StickyNotes`) | Core note-taking, search, import/export |
| Source context (Windows) | Foreground window title and app name when a note is created; source URL and page title from clipboard HTML | Front matter fields in the note file | Help you recall where a note came from |
| App settings | Language, hotkeys, appearance, data directory, AI provider/model/base URL (**no API keys**) | `settings.json` in the system config directory | Remember your preferences |
| Vault & secrets | Master-password-wrapped vault master key (`vault.json`); encrypted AI API keys (`ai.json.enc`) | System config directory or data directory | Encrypt notes and protect API keys |
| Search index & vectors | Full-text index, semantic vectors and ANN cache derived from notes | System local cache directory (`LocalAppData` on Windows) | Local full-text and semantic search; can be deleted and rebuilt |
| Other local state | Window position/size, trash, AI outbound consent records | System config or data directory | Restore your experience |
| Clipboard | Read only when you trigger "new card from clipboard", web clipping, etc. Text copied from sensitive content is cleared after 30 seconds if unchanged | Saved locally as a note | Quick capture. **Shijian does not continuously monitor or upload your clipboard** |

**Remember source:** On Windows this feature is enabled by default. Shijian records the foreground window title and app name at the moment a note is created (only at capture time; keystrokes are never recorded). You can turn it off anytime in Settings. Web clipping only parses the HTML already present on the clipboard; it does not fetch web pages over the network on its own.

**Search index:** The body of unencrypted notes classified as "secret" is not written into the index or full-text search. Encrypted notes do not participate in matching while the vault is locked; once unlocked, matching happens in memory only.

---

## 3. Optional Features and Outbound Data Transfers

The following features are **off by default or run only when you take an explicit action**. The developer does not participate in, relay, or receive these communications.

### 3.1 AI Assistant (off by default; bring your own provider)

- **Data sent:** When you trigger summarization, to-do extraction, chat, translation, AI classification, web search, or semantic indexing, Shijian sends the relevant note body/title/context, conversation history, text to be processed, or search query to the model provider you configured.
- **Recipients:** Third-party or local services you choose, such as DeepSeek, SiliconFlow, OpenAI, Zhipu GLM, Alibaba Bailian, Moonshot Kimi, OpenRouter, a custom OpenAI-compatible endpoint, or a locally running Ollama. Their handling of data is governed by their own privacy policies.
- **Trigger:** Only when you click the corresponding action. Shijian makes no background calls and does not automatically retry. Before the first outbound request to a provider, the app shows which provider will receive the content and asks for your confirmation.
- **API keys:** Used only to authenticate requests to your chosen provider. Stored encrypted in local `ai.json.enc` (requires vault unlock) or kept in memory for the session only, at your choice. Never written to `settings.json`, the search index, or logs, and never sent anywhere other than your chosen provider.
- **Encrypted notes:** While the vault is locked, AI is unavailable and the session is cleared. Locked encrypted notes are never sent; encrypted notes are sent as context only if you explicitly allow it in Settings.
- **Web search:** When enabled, the model provider (or its gateway) performs the web search. The query and accompanying context are sent to that provider.
- **Conversation history:** Kept in memory only and cleared when the vault locks or the app exits.
- Billing and accounts are between you and your provider, not the developer.

### 3.2 Semantic Search

- When building or updating the semantic index, plaintext note bodies are sent to your configured embedding provider to compute vectors. The app shows how many notes will be sent and asks for your confirmation first.
- Encrypted notes are excluded from the semantic index.
- Vectors are stored only in the local cache directory.

### 3.3 Update Checks

- Shijian contacts GitHub Releases (`github.com/zuoyunlai/shijian`) to check for updates **only when you click "Check for updates"**.
- That request discloses standard network information (such as IP address and User-Agent) to GitHub under GitHub's privacy statement.
- Update packages are signature-verified before installation; updates never upload your note data.

### 3.4 Opening External Links

- Clicking external links in notes or AI replies opens them in your system default browser. The destination website handles data under its own privacy policy.

### 3.5 Mobile LAN Capture (if offered in your version)

- Optional feature, off by default, enabled manually in Settings.
- When enabled, Shijian runs a local HTTP server bound only to this computer's LAN IPv4 address so a phone browser on the same LAN can connect. After pairing with a 6-digit one-time code, text typed on the phone is sent directly over the local network to your computer — **no internet relay and no developer server**.
- The service uses plaintext HTTP on the LAN and the page displays a security warning. Use it only on trusted networks and do not send secrets or passwords.
- The phone browser stores a session token in its local storage, which you can clear on the phone page at any time. Disabling the feature or exiting the app stops the service and releases the port.

---

## 4. What We Do Not Do

- We do not sell, rent, or trade any of your data;
- We do not use your data for advertising or profiling;
- We do not transmit your note content to third parties without your explicit action;
- We do not publicly disclose your data except as required by law — and since the developer holds no data about you, we are technically unable to do so.

---

## 5. Retention, Deletion and Export

- **Retention:** Your notes and settings remain on your device until you delete them or uninstall the app.
- **Deleting notes:** Deleted notes go to the trash, which you can empty or permanently delete in the app.
- **Deleting all data:** Delete the data directory to remove all notes and attachments. Changing the data directory in Settings does not automatically delete the old directory.
- **Uninstalling:** Uninstalling via Windows "Apps & features" or Microsoft Store removes the app, configuration, and cache; **note files in your data directory are not automatically deleted** — remove that directory manually if you no longer want them.
- **AI sessions & API keys:** AI conversations exist in memory only and are cleared on lock or exit. API keys can be removed in Settings or by deleting `ai.json.enc` / clearing vault data.
- **Export & portability:** All notes are standard Markdown files you can read, copy, or move with any editor. If you place the data directory in a third-party sync folder such as OneDrive or Nutstore, that sync provider's privacy policy governs its handling of the data.

---

## 6. Data Security

Shijian applies the following safeguards to local data:

- The vault derives keys with Argon2id and encrypts note bodies and attachments with AES-256-GCM, binding note IDs and attachment paths as additional authenticated data (AAD);
- Master password, recovery key, and API keys are zeroized from memory after use; the vault supports auto-lock and locks immediately on screen lock/sleep;
- On Windows, copying sensitive content marks the clipboard payload so it is excluded from clipboard history, cloud clipboard sync, and clipboard monitors where supported;
- Communications with AI providers and GitHub use HTTPS/TLS; AI request bodies are size-limited, and key fragments in error messages are redacted.

No technical measure is absolutely secure. Device security, OS accounts, and safekeeping of your master password and recovery key are your responsibility. If you lose both the master password and the recovery key, encrypted notes and `ai.json.enc` cannot be recovered. Note metadata (source title, time, color) remains plaintext. If you sync the data directory through a third-party cloud drive, its security also depends on that provider.

---

## 7. Children's Privacy

Shijian is a general productivity tool not directed at children under 14. We do not knowingly collect personal information from children. Because Shijian collects no personal information, minors may use it under guardian guidance. Guardians with concerns may contact us using the details below.

---

## 8. Your Rights

Because all data resides on your device, you can exercise the following rights directly in the app or file system:

- **Access and copy:** open the Markdown files in your data directory, or use the app's copy/export functions;
- **Correct:** edit notes and settings directly;
- **Delete:** delete individual notes, empty the trash, or delete the data directory;
- **Withdraw consent:** disable the AI assistant, delete API keys, or turn off optional features such as "Remember source" and LAN capture;
- **Explanation and complaints:** contact us using the details below with any questions about this policy or data handling; we will respond within 15 business days. You may also complain to your competent personal information protection authority.

Shijian has no account system, so there is no account to cancel.

---

## 9. Third-Party Services and Distribution

- **Microsoft Store:** If you obtain and install Shijian through Microsoft Store, Microsoft may process information related to store accounts, purchases, app updates, and crash diagnostics under its own privacy statement. Microsoft is independently responsible for that processing; please refer to the Microsoft Privacy Statement.
- **GitHub:** Used for update checks, installer downloads, and issue reporting, subject to GitHub's privacy statement.
- **AI model providers:** Chosen and configured by you, subject to their respective privacy policies.

Other than the above, Shijian does not share data with any third party.

---

## 10. Changes to This Policy

We may update this policy due to feature changes or legal requirements. Updated versions will be published in the project repository and on the app's store listing with an effective date. For material changes, we will notify you via in-app notice or release notes. Continued use of the updated version constitutes acceptance of the updated policy.

---

## 11. Contact Us

For any questions, comments, or complaints about this privacy policy or Shijian's data handling:

- **Developer:** zuoyunlai
- **Email:** [Please fill in contact email]
- **Project / Issue tracker:** https://github.com/zuoyunlai/shijian/issues
