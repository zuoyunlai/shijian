use super::*;

impl Core {
    /// Plaintext byte size of an attachment without reading (or decrypting) it.
    /// Used to enforce the outbound image budget BEFORE allocating the whole
    /// file + base64 string.
    pub fn attachment_plain_size(&self, rel: &str, name: &str) -> Result<u64> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if self.store.attachment_file(&note.id, name).is_none() {
            anyhow::bail!("附件路径不安全：{name}");
        }
        let file_name = if note.encrypted {
            format!("{name}.enc")
        } else {
            name.to_owned()
        };
        let path = self
            .store
            .attachment_file(&note.id, &file_name)
            .expect("validated above");
        let len = std::fs::metadata(&path)
            .with_context(|| format!("stat attachment {}", path.display()))?
            .len();
        if !note.encrypted {
            return Ok(len);
        }
        // Encrypted payload = base64 nonce line + '\n' + ciphertext, where the
        // GCM tag is the last 16 bytes of the ciphertext.
        Ok(len.saturating_sub(17 + 16))
    }

    /// Hard cap for any single attachment read: protects previews and AI
    /// context building from allocating an arbitrarily large file.
    const MAX_ATTACHMENT_READ_BYTES: u64 = 64 * 1024 * 1024;

    /// Stores a pasted image under `attachments/{id}/` as the next free
    /// `img-{n}.{ext}` and returns the Markdown snippet that references it.
    /// `ext` is whitelisted (lowercase); anything else is rejected. For an
    /// encrypted note the bytes are written as `img-{n}.{ext}.enc` (base64
    /// nonce line + ciphertext) while the Markdown still references the plain
    /// name.
    pub fn save_image(&mut self, rel: &str, bytes: Vec<u8>, ext: &str) -> Result<String> {
        let ext = ext.trim().to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
            anyhow::bail!("不支持的图片格式：{ext}");
        }
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        let Some(dir) = self.store.attachments_dir(&note.id) else {
            anyhow::bail!("note {rel} has an unsafe id: {:?}", note.id);
        };

        std::fs::create_dir_all(&dir)
            .with_context(|| format!("create attachment directory {}", dir.display()))?;
        self.record_write(dir.clone());

        let file_name = (1u64..)
            .map(|n| format!("img-{n}.{ext}"))
            .find(|name| {
                // Both layouts count as taken so encrypted and plain notes
                // sharing an id can never overwrite each other.
                !dir.join(name).exists() && !dir.join(format!("{name}.enc")).exists()
            })
            .expect("an unbounded sequence always has a free name");

        if note.encrypted {
            let aad = attachment_aad(&note.id, &file_name);
            let (nonce, ciphertext) = self
                .vault
                .encrypt_bytes(aad.as_bytes(), &bytes)
                .map_err(|err| anyhow::anyhow!("加密附件失败：{err}"))?;
            let path = dir.join(format!("{file_name}.enc"));
            std::fs::write(&path, encrypted_payload(&nonce, &ciphertext))
                .with_context(|| format!("write attachment {}", path.display()))?;
            self.record_write(path);
        } else {
            let path = dir.join(&file_name);
            std::fs::write(&path, bytes)
                .with_context(|| format!("write attachment {}", path.display()))?;
            self.record_write(path);
        }
        Ok(format!("![图片](attachments/{}/{file_name})", note.id))
    }

    /// Reads one attachment, decrypting it when the note is encrypted. Fails
    /// while the vault is locked (the plaintext is only ever held in memory).
    pub fn read_attachment(&self, rel: &str, name: &str) -> Result<Vec<u8>> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if self.store.attachment_file(&note.id, name).is_none() {
            anyhow::bail!("附件路径不安全：{name}");
        }
        if !note.encrypted {
            let path = self
                .store
                .attachment_file(&note.id, name)
                .expect("validated above");
            if std::fs::metadata(&path)
                .map(|meta| meta.len() > Self::MAX_ATTACHMENT_READ_BYTES)
                .unwrap_or(false)
            {
                anyhow::bail!("附件过大：{name}");
            }
            return std::fs::read(&path)
                .with_context(|| format!("read attachment {}", path.display()));
        }

        let enc_name = format!("{name}.enc");
        let path = self
            .store
            .attachment_file(&note.id, &enc_name)
            .ok_or_else(|| anyhow::anyhow!("附件路径不安全：{name}"))?;
        if std::fs::metadata(&path)
            .map(|meta| meta.len() > Self::MAX_ATTACHMENT_READ_BYTES + 64)
            .unwrap_or(false)
        {
            anyhow::bail!("附件过大：{name}");
        }
        let raw =
            std::fs::read(&path).with_context(|| format!("read attachment {}", path.display()))?;
        let Some((nonce, ciphertext)) = split_encrypted(&raw) else {
            anyhow::bail!("附件密文格式无效：{name}");
        };
        let aad = attachment_aad(&note.id, name);
        self.vault
            .decrypt_bytes(aad.as_bytes(), nonce, ciphertext)
            .map(|plaintext| plaintext.to_vec())
            .map_err(|err| anyhow::anyhow!("解密附件失败：{err}"))
    }

    /// Base64 `data:` URL of an attachment, for previewing images that are
    /// encrypted at rest (the plaintext never touches disk).
    ///
    /// The MIME type is decided here from the bytes themselves, not taken from
    /// the caller: a frontend that guesses wrong produces an image the webview
    /// refuses to render, and the guess would be the only thing standing
    /// between a mislabeled file and the renderer.
    pub fn attachment_data_url(&self, rel: &str, name: &str) -> Result<String> {
        let bytes = self.read_attachment(rel, name)?;
        let mime = sniff_mime(&bytes, name);
        Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
    }
}

/// Image MIME type from the file's magic bytes, falling back to its extension.
///
/// An encrypted attachment's ciphertext is decrypted before this runs, so the
/// bytes always carry their real signature.
fn sniff_mime(bytes: &[u8], name: &str) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"BM", "image/bmp"),
    ];
    for (signature, mime) in SIGNATURES {
        if bytes.starts_with(signature) {
            return mime;
        }
    }
    // WebP is `RIFF....WEBP`: the length field sits between the two markers.
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    // Nothing matched: the extension is the only remaining hint, and it is
    // already whitelisted when the file was written.
    match name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/png",
    }
}
