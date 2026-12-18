//! Import from the Windows Sticky Notes app ("便笺").
//!
//! That app keeps every note in one SQLite database beside a write-ahead log,
//! and the schema is small: one `Note` table whose `Text` column is the plain
//! body, plus theme and creation timestamps in .NET ticks. There is no ink, no
//! media and no tags in practice, so the import is a straight mapping to
//! Markdown notes.
//!
//! Two rules shape the implementation:
//!
//! - **Never touch the live database.** A snapshot is taken into a temporary
//!   directory first: `VACUUM INTO` when SQLite can open the source, otherwise
//!   the `.sqlite` and `-wal` files are copied (never `-shm`, which is volatile)
//!   and the copy must pass `PRAGMA integrity_check`. The WAL usually holds
//!   everything written since the last checkpoint, and opening the live file
//!   would contend with the running app.
//! - **Never lose a note silently.** Empty entries are counted, unreadable rows
//!   are reported by position (never by content), and a repeat import adds
//!   nothing because every note carries an import key.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::classify::{Category, classify};
use crate::core::Core;
use crate::dedup::content_hash;
use crate::note::Note;

/// Where the modern Sticky Notes app keeps its database (MSIX package layout).
const DB_SUBPATH: &str =
    r"Packages\Microsoft.MicrosoftStickyNotes_8wekyb3d8bbwe\LocalState\plum.sqlite";

/// Written into `source_app` on every imported note, so the batch stays
/// identifiable after the import and can be found (or filtered) later.
pub const SOURCE_APP: &str = "Windows 便笺";

/// .NET ticks are 100 ns units counted from 0001-01-01.
const TICKS_PER_SEC: i64 = 10_000_000;
const TICKS_EPOCH_OFFSET_SECS: i64 = 62_135_596_800;

/// 逐文件复制的重试次数：对方正在检查点时，同一时刻的三份文件可能是撕裂的。
const SNAPSHOT_ATTEMPTS: u8 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SntProbe {
    /// The database that would be read; `None` only when unresolved.
    pub db_path: Option<String>,
    pub total_notes: usize,
    /// Whitespace-only entries, which are reported rather than imported.
    pub empty_notes: usize,
    pub with_url: usize,
    /// Notes whose import key is already present in the library.
    pub already_imported: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SntFailure {
    /// 1-based position in the source table. Never the note text.
    pub index: usize,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SntImportReport {
    pub imported: usize,
    pub skipped_empty: usize,
    pub skipped_duplicate: usize,
    pub failed: Vec<SntFailure>,
    /// Imported notes the local classifier read as secrets. Reported only, so
    /// the user can choose to encrypt them; the import never encrypts anything.
    pub detected_secrets: usize,
}

/// One row read from the source database.
struct SourceNote {
    /// 源行唯一 Id；时间戳无效时用它生成稳定的导入去重键（V10）。
    id: String,
    text: String,
    theme: Option<String>,
    created_ticks: i64,
    updated_ticks: i64,
}

/// `%LOCALAPPDATA%\Packages\...\LocalState\plum.sqlite`, when it exists.
pub fn default_db_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(base).join(DB_SUBPATH);
    path.is_file().then_some(path)
}

/// Resolves the database to read: the explicit choice, else the default.
fn resolve(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if !path.is_file() {
            anyhow::bail!("找不到这个文件：{}", path.display());
        }
        return Ok(path.to_path_buf());
    }
    default_db_path().ok_or_else(|| {
        anyhow::anyhow!("没找到 Windows 便笺的数据库，可以手动选择一个 plum.sqlite 文件")
    })
}

/// A private directory under the OS temp dir, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "shijian-snt-{}-{}",
            std::process::id(),
            ulid::Ulid::generate()
        ));
        std::fs::create_dir_all(&path).context("创建临时目录失败")?;
        Ok(TempDir(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Builds a consistent snapshot of the live database under `dir`.
///
/// 逐文件复制 `plum.sqlite` + `-wal` + `-shm` 有一个真实的一致性缺口：便笺应用
/// 可能正在提交，三份文件不是同一时刻的，拼在一起可能得到撕裂的库；`-shm` 更是
/// 纯易失的 WAL 索引，复制过来内容对不上时反而误导打开过程（#6）。
///
/// 因此优先让 SQLite 自己产出快照（`VACUUM INTO`，它在读事务里完成，跨进程写入
/// 下也是一致的）；只有源库打不开（例如无写权限时无法建立 WAL 的 `-shm`）才退回
/// 逐文件复制，并且复制后必须通过 `PRAGMA integrity_check` 才接受——不通过就重
/// 试，最终仍不通过则报错，而不是拿一个可能缺行的库继续导入。
fn snapshot(db: &Path, dir: &TempDir) -> Result<PathBuf> {
    let copy = dir.path().join("plum.sqlite");
    if vacuum_into(db, &copy) {
        if integrity_ok(&copy) {
            return Ok(copy);
        }
        let _ = std::fs::remove_file(&copy);
    }

    // 退路：只复制主库与 `-wal`（`-shm` 由 SQLite 打开时自行重建）。
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..SNAPSHOT_ATTEMPTS {
        match copy_with_wal(db, &copy) {
            Ok(()) if integrity_ok(&copy) => return Ok(copy),
            Ok(()) => last_error = Some(anyhow::anyhow!("完整性校验未通过")),
            Err(err) => last_error = Some(err),
        }
        // 复制期间对方可能正好在检查点，稍等再取一次，避免读到半份 WAL。
        if attempt + 1 < SNAPSHOT_ATTEMPTS {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let _ = std::fs::remove_file(&copy);
            let _ = std::fs::remove_file(PathBuf::from(format!("{}-wal", copy.display())));
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("复制便笺数据库失败")))
        .with_context(|| format!("无法取得 {:?} 的一致性快照", db.display()))
}

/// Asks SQLite for a snapshot; `false` when the source cannot be opened at all.
fn vacuum_into(db: &Path, target: &Path) -> bool {
    let open = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    let Ok(conn) = open else {
        return false;
    };
    // 目标路径走参数绑定：文件名里可能有单引号，拼接 SQL 会把它变成注入点。
    let target = target.to_string_lossy().to_string();
    conn.execute("VACUUM INTO ?1", [target]).is_ok()
}

/// Copies the main file and its write-ahead log, leaving `-shm` behind.
fn copy_with_wal(db: &Path, copy: &Path) -> Result<()> {
    std::fs::copy(db, copy).with_context(|| format!("复制 {} 失败", db.display()))?;
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    if wal.is_file() {
        let target = PathBuf::from(format!("{}-wal", copy.display()));
        std::fs::copy(&wal, &target).with_context(|| format!("复制 {} 失败", wal.display()))?;
    }
    Ok(())
}

/// `PRAGMA integrity_check` returning `ok`, i.e. the snapshot is not torn.
fn integrity_ok(copy: &Path) -> bool {
    let Ok(conn) = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
        .is_ok_and(|verdict| verdict == "ok")
}

/// Copies the database into a consistent snapshot, then reads every live note.
///
/// A malformed row (BLOB text, non-text timestamp, …) is reported by its
/// 1-based source position and skipped; it no longer aborts the whole import.
/// Parsed source rows (1-based position, note) plus rows that could not be read.
type NotesRead = (Vec<(usize, SourceNote)>, Vec<SntFailure>);

fn read_notes(db: &Path) -> Result<NotesRead> {
    let dir = TempDir::new()?;
    let copy = snapshot(db, &dir)?;

    let conn = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .context("打开便笺数据库失败")?;
    let mut stmt = conn
        .prepare("SELECT Id, Text, Theme, CreatedAt, UpdatedAt FROM Note WHERE DeletedAt IS NULL")
        .context("便笺数据库的表结构不是预期的那种（版本可能变了）")?;
    let rows = stmt.query_map([], |row| {
        // Read each column as a dynamic Value so a BLOB/number in a text
        // column degrades to a best-effort string instead of an error.
        let text_of = |value: rusqlite::types::Value| match value {
            rusqlite::types::Value::Text(text) => text,
            rusqlite::types::Value::Blob(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            rusqlite::types::Value::Null => String::new(),
            other => match other {
                rusqlite::types::Value::Integer(value) => value.to_string(),
                rusqlite::types::Value::Real(value) => value.to_string(),
                _ => String::new(),
            },
        };
        let ticks_of = |value: rusqlite::types::Value| match value {
            rusqlite::types::Value::Integer(ticks) => ticks,
            rusqlite::types::Value::Real(ticks) => ticks as i64,
            rusqlite::types::Value::Text(text) => text.trim().parse().unwrap_or(0),
            _ => 0,
        };
        let id = text_of(row.get::<_, rusqlite::types::Value>(0)?);
        let text = text_of(row.get::<_, rusqlite::types::Value>(1)?);
        let theme = match row.get::<_, rusqlite::types::Value>(2)? {
            rusqlite::types::Value::Text(theme) if !theme.is_empty() => Some(theme),
            _ => None,
        };
        let created_ticks = ticks_of(row.get::<_, rusqlite::types::Value>(3)?);
        let updated_ticks = ticks_of(row.get::<_, rusqlite::types::Value>(4)?);
        Ok(SourceNote {
            id,
            text,
            theme,
            created_ticks,
            updated_ticks,
        })
    })?;

    let mut notes = Vec::new();
    let mut failures = Vec::new();
    for (offset, row) in rows.enumerate() {
        match row {
            Ok(note) => notes.push((offset + 1, note)),
            Err(err) => failures.push(SntFailure {
                index: offset + 1,
                reason: err.to_string(),
            }),
        }
    }
    Ok((notes, failures))
}

/// .NET ticks to a local RFC3339 timestamp; `None` for clearly invalid values.
fn ticks_to_rfc3339(ticks: i64) -> Option<String> {
    if ticks <= TICKS_EPOCH_OFFSET_SECS * TICKS_PER_SEC {
        return None;
    }
    let secs = ticks / TICKS_PER_SEC - TICKS_EPOCH_OFFSET_SECS;
    // 100 ns ticks; the stored format keeps milliseconds.
    let nanos_part = (ticks % TICKS_PER_SEC) * 100;
    let millis = secs
        .checked_mul(1_000)?
        .checked_add(nanos_part / 1_000_000)?;
    crate::core::time::rfc3339_from_millis(millis)
}

fn now_rfc3339() -> String {
    crate::core::time::now_rfc3339()
}

/// The notes the source app stores with a colour, mapped to the palette.
fn theme_color(theme: Option<&str>) -> Option<String> {
    match theme? {
        "Purple" => Some("purple".to_owned()),
        "Yellow" => Some("yellow".to_owned()),
        "Blue" => Some("blue".to_owned()),
        "Green" => Some("green".to_owned()),
        "Pink" => Some("pink".to_owned()),
        "Gray" | "Grey" => Some("gray".to_owned()),
        _ => None,
    }
}

/// Identity used to keep repeated imports idempotent.
///
/// The key is built from the source's raw .NET ticks (a timezone-independent
/// instant) plus the hash of the imported body. Sticky Notes rows have no
/// stable business key across app versions, so content plus time is the
/// reliable pair — as long as the time is the source's, not the local clock's.
fn note_key(ticks: i64, body: &str) -> String {
    format!("{}|{}", ticks, content_hash(body))
}

/// 源行时间戳是否有效（可参与稳定去重键）。无效（0/负值/越界）→ 用 Id 兜底。
fn valid_ticks(ticks: i64) -> bool {
    ticks_to_rfc3339(ticks).is_some()
}

/// 当前时刻的 .NET ticks，仅在既无有效时间戳又无 Id 时兜底，保证键非 0。
fn now_ticks() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (secs + TICKS_EPOCH_OFFSET_SECS) * TICKS_PER_SEC
}

/// 导入去重键（V10）：
/// - 时间戳有效 → `"{ticks}|{hash}"`，与历史导入键一致，保证幂等；
/// - 时间戳无效但有源行 Id → `"id:{id}"`，跨次重导入稳定；
/// - 都没有 → 用导入时刻，至少不与旧库回退键冲突。
///
/// 关键点：无效时间戳绝不再用 `note_key(0, body)`——那会和旧库无 import_key 便笺
/// 的回退键落在同一空间，导致同正文便签被误判重复而漏导入。
fn import_key(source: &SourceNote, body: &str) -> String {
    // A stable source-row identity is the best idempotency key: editing the
    // body or re-syncing the source must not create another copy. Old imports
    // stored the ticks|hash key, which `already_seen` still accepts.
    if !source.id.is_empty() {
        return format!("id:{}", source.id);
    }
    if valid_ticks(source.created_ticks) {
        return note_key(source.created_ticks, body);
    }
    note_key(now_ticks(), body)
}

/// 是否已导入过：匹配新键，也兼容旧代码用 `note_key(0, body)` 存储的无效时间戳
/// 便签（旧库无 import_key 的便签已不再进入 seen，不会误判）。
fn already_seen(seen: &HashSet<String>, source: &SourceNote, body: &str) -> bool {
    if seen.contains(&import_key(source, body)) {
        return true;
    }
    if valid_ticks(source.created_ticks) && seen.contains(&note_key(source.created_ticks, body)) {
        return true;
    }
    !valid_ticks(source.created_ticks) && seen.contains(&note_key(0, body))
}

/// The body as it will be stored: trailing whitespace trimmed, nothing else.
fn imported_body(text: &str) -> String {
    strip_sticky_markers(text.trim_end())
}

/// A GUID is 8-4-4-4-12 hex digits.
const GUID_LEN: usize = 36;

/// Removes the Sticky Notes rich-text block markers.
///
/// The Windows app stores each text block as `\id=<guid> ` followed by the
/// text, so a copied note keeps those markers in its body. They are markup,
/// not content: left in place they end up in every search, in the classifier
/// (a marked body never looks like a bare URL or a token) and in the note the
/// user reads.
fn strip_sticky_markers(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(strip_marker(line));
    }
    out
}

/// Removes one leading `\id=<guid>` marker and the single space after it.
fn strip_marker(line: &str) -> &str {
    let Some(rest) = line.strip_prefix("\\id=") else {
        return line;
    };
    // Slice raw bytes first: a multi-byte (e.g. CJK) `rest` can have its 36th
    // byte inside a UTF-8 character, where `split_at` would panic.
    let Some(prefix) = rest.as_bytes().get(..GUID_LEN) else {
        return line;
    };
    if !is_guid_bytes(prefix) {
        return line;
    }
    // `prefix` is pure ASCII, so GUID_LEN is a valid UTF-8 char boundary here.
    let tail = &rest[GUID_LEN..];
    tail.strip_prefix(' ').unwrap_or(tail)
}

fn is_guid_bytes(bytes: &[u8]) -> bool {
    if bytes.len() != GUID_LEN {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        let ok = match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Import keys of everything already in the library.
///
/// Imported notes carry their key in the front matter, so they are still
/// recognised after the body was encrypted. Notes that predate the key have no
/// `import_key` and are intentionally **not** included: a hand-written library
/// note must never block an SNT import of a same-body note (V10 — that
/// collision is exactly what the old `note_key(0, body)` fallback caused).
fn existing_keys(core: &Core) -> Result<HashSet<String>> {
    let (loaded, skipped) = core.store.load_all();
    if !skipped.is_empty() {
        anyhow::bail!(
            "有 {} 个已导入便笺暂时无法读取，无法确认是否重复；请稍后重试 / {} existing notes are unreadable; retry later",
            skipped.len(),
            skipped.len()
        );
    }
    let mut keys: HashSet<String> = HashSet::new();
    for item in loaded {
        if let Some(key) = &item.note.import_key {
            keys.insert(key.clone());
        }
    }
    Ok(keys)
}

fn has_url(text: &str) -> bool {
    text.contains("http://") || text.contains("https://")
}

fn created_of(note: &SourceNote) -> Option<String> {
    ticks_to_rfc3339(note.created_ticks)
}

/// Reports what an import would do, without writing anything.
pub fn probe(core: &Core, db: Option<&Path>) -> Result<SntProbe> {
    let path = resolve(db)?;
    let (rows, _) = read_notes(&path)?;
    let notes: Vec<&SourceNote> = rows.iter().map(|(_, note)| note).collect();
    let seen = existing_keys(core)?;
    let already_imported = notes
        .iter()
        .filter(|note| {
            let body = imported_body(&note.text);
            if body.trim().is_empty() {
                return false;
            }
            already_seen(&seen, note, &body)
        })
        .count();

    Ok(SntProbe {
        db_path: Some(path.to_string_lossy().into_owned()),
        total_notes: notes.len(),
        empty_notes: notes
            .iter()
            .filter(|note| note.text.trim().is_empty())
            .count(),
        with_url: notes.iter().filter(|note| has_url(&note.text)).count(),
        already_imported,
    })
}

/// Imports the source notes, skipping empties and anything already present.
pub fn import(core: &mut Core, db: Option<&Path>) -> Result<SntImportReport> {
    let path = resolve(db)?;
    let (notes, row_failures) = read_notes(&path)?;
    let mut seen = existing_keys(core)?;
    let mut report = SntImportReport::default();
    report.failed.extend(row_failures);

    for (row_index, source) in notes.iter() {
        let body = imported_body(&source.text);
        if body.trim().is_empty() {
            report.skipped_empty += 1;
            continue;
        }

        // 缺失时间戳仍导入；去重键由 import_key 生成（有效时间戳 / 源行 Id /
        // 导入时刻兜底），不再用 note_key(0, body)，避免与旧库回退键冲突（V10）。
        let created = created_of(source).unwrap_or_else(now_rfc3339);
        let key = import_key(source, &body);
        if already_seen(&seen, source, &body) {
            report.skipped_duplicate += 1;
            continue;
        }

        let updated = ticks_to_rfc3339(source.updated_ticks).unwrap_or_else(|| created.clone());
        let note = Note {
            id: ulid::Ulid::generate().to_string(),
            created,
            updated,
            source_app: Some(SOURCE_APP.to_owned()),
            color: theme_color(source.theme.as_deref()),
            // The key travels with the note, so a second import recognises it
            // even after the body was encrypted.
            import_key: Some(key.clone()),
            body,
            ..Default::default()
        };
        let is_secret = matches!(classify(&note.body), Category::Secret);

        match core.import_note(note) {
            Ok(_) => {
                // Only mark as seen after the write succeeded: a failed row
                // must not cause a later row with the same key to be treated
                // as a duplicate.
                seen.insert(key);
                report.imported += 1;
                if is_secret {
                    report.detected_secrets += 1;
                }
            }
            // One bad note must not abort the batch, but it must be counted.
            Err(err) => report.failed.push(SntFailure {
                index: *row_index,
                reason: err.to_string(),
            }),
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// Builds a minimal database with the columns the importer reads.
    fn make_db(path: &Path, rows: &[(&str, Option<&str>, i64, i64)]) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE Note (
                Text TEXT, Theme TEXT, CreatedAt INTEGER, UpdatedAt INTEGER,
                DeletedAt INTEGER, Id TEXT PRIMARY KEY
            );",
        )
        .unwrap();
        for (index, (text, theme, created, updated)) in rows.iter().enumerate() {
            conn.execute(
                "INSERT INTO Note (Text, Theme, CreatedAt, UpdatedAt, DeletedAt, Id)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
                rusqlite::params![text, theme, created, updated, format!("id-{index}")],
            )
            .unwrap();
        }
        // Flush into the main file so the copy sees the rows.
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }

    fn core_with(dir: &Path) -> Core {
        Core::open(dir, &dir.join("index.sqlite")).unwrap()
    }

    const TICKS_2019: i64 = 637_061_943_880_000_000;

    #[test]
    fn sticky_notes_markers_are_stripped() {
        let body = "\\id=95153146-46d7-425e-938e-64672b064ea7 公众号\n\
                    \\id=a1253145-8b9b-45cb-a070-98eeb39f308f 云之一米";
        assert_eq!(
            strip_sticky_markers(body),
            "公众号\n云之一米",
            "the block markers are markup, not content"
        );
    }

    #[test]
    fn marker_stripping_keeps_ordinary_text_alone() {
        // A line that merely mentions \id= is left untouched.
        assert_eq!(
            strip_sticky_markers("see \\id= for details"),
            "see \\id= for details"
        );
        // A GUID that is not one is not a marker.
        assert_eq!(
            strip_sticky_markers("\\id=not-a-guid text"),
            "\\id=not-a-guid text"
        );
        // A truncated marker is left alone rather than half-eaten.
        assert_eq!(
            strip_sticky_markers("\\id=95153146-46d7"),
            "\\id=95153146-46d7"
        );
        // Empty lines and CRLF survive.
        assert_eq!(strip_sticky_markers("a\r\n\r\nb"), "a\r\n\r\nb");
        assert_eq!(strip_sticky_markers(""), "");
    }

    #[test]
    fn multibyte_id_lines_do_not_panic() {
        let cjk = "\\id=这是一段用来验证多字节边界不会崩溃的中文便签内容测试文本";
        assert_eq!(strip_sticky_markers(cjk), cjk);
        let emoji = "\\id=🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉🎉 end";
        assert_eq!(strip_sticky_markers(emoji), emoji);
    }

    #[test]
    fn a_marked_body_is_classified_by_its_content() {
        // With the marker in place the body never looks like a bare URL, so the
        // classifier called it a plain note instead of a link.
        let marked = "\\id=95153146-46d7-425e-938e-64672b064ea7 https://example.com";
        let cleaned = strip_sticky_markers(marked);
        assert_eq!(classify(&cleaned).as_str(), "link");
        assert_eq!(classify(marked).as_str(), "note");
    }

    #[test]
    fn ticks_convert_to_a_2019_timestamp() {
        let value = ticks_to_rfc3339(TICKS_2019).unwrap();
        assert!(value.starts_with("2019-"), "{value}");
        assert_eq!(ticks_to_rfc3339(0), None);
        assert_eq!(ticks_to_rfc3339(-5), None);
    }

    #[test]
    fn the_snapshot_never_copies_the_shm_file() {
        // `-shm` 是易失的 WAL 索引；复制它会让 SQLite 拿与主库不匹配的内存页
        // 打开快照。这里直接钉住「只复制主库 + `-wal`」的契约（#6）。
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        std::fs::write(&db, b"db").unwrap();
        std::fs::write(format!("{}-wal", db.display()), b"wal").unwrap();
        std::fs::write(format!("{}-shm", db.display()), b"shm").unwrap();

        let dst = tempfile::tempdir().unwrap();
        let copy = dst.path().join("plum.sqlite");
        copy_with_wal(&db, &copy).unwrap();

        assert!(copy.is_file());
        assert!(PathBuf::from(format!("{}-wal", copy.display())).is_file());
        assert!(
            !PathBuf::from(format!("{}-shm", copy.display())).exists(),
            "the volatile shm must not be copied"
        );
    }

    #[test]
    fn rows_that_only_live_in_the_wal_still_import() {
        // 便笺应用把最近的写入留在 `-wal` 里、尚未 checkpoint；快照必须看到它们，
        // 否则用户最新写的便签会静默漏导（#6）。
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE Note (
                 Text TEXT, Theme TEXT, CreatedAt INTEGER, UpdatedAt INTEGER,
                 DeletedAt INTEGER, Id TEXT PRIMARY KEY
             );
             INSERT INTO Note (Text, Theme, CreatedAt, UpdatedAt, DeletedAt, Id)
             VALUES ('only in wal', NULL, 0, 0, NULL, 'wal-id');",
        )
        .unwrap();
        // 连接保持打开：模拟便笺应用正在使用，且不做 checkpoint。
        let wal = PathBuf::from(format!("{}-wal", db.display()));
        assert!(
            std::fs::metadata(&wal).is_ok_and(|meta| meta.len() > 0),
            "the write must still be in the wal"
        );

        let (notes, _) = read_notes(&db).unwrap();
        let notes: Vec<SourceNote> = notes.into_iter().map(|(_, note)| note).collect();
        assert_eq!(notes.len(), 1, "{} read", notes.len());
        assert_eq!(notes[0].text, "only in wal");
        drop(conn);
    }

    #[test]
    fn import_maps_text_theme_and_time() {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        make_db(
            &db,
            &[
                ("note one", Some("Purple"), TICKS_2019, TICKS_2019),
                (
                    "https://example.com",
                    Some("Yellow"),
                    TICKS_2019,
                    TICKS_2019,
                ),
            ],
        );

        let dst = tempfile::tempdir().unwrap();
        let mut core = core_with(dst.path());
        let report = import(&mut core, Some(&db)).unwrap();
        assert_eq!(report.imported, 2);
        assert_eq!(report.skipped_empty, 0);
        assert_eq!(report.skipped_duplicate, 0);
        assert!(report.failed.is_empty());

        let notes = core.list();
        assert_eq!(notes.len(), 2);
        let first = notes
            .iter()
            .find(|record| record.note.body == "note one")
            .expect("imported body");
        assert_eq!(first.note.source_app.as_deref(), Some(SOURCE_APP));
        assert_eq!(first.note.color.as_deref(), Some("purple"));
        assert!(
            first.note.created.starts_with("2019-"),
            "{}",
            first.note.created
        );
    }

    #[test]
    fn a_second_import_adds_nothing() {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        make_db(&db, &[("only note", None, TICKS_2019, TICKS_2019)]);

        let dst = tempfile::tempdir().unwrap();
        let mut core = core_with(dst.path());
        assert_eq!(import(&mut core, Some(&db)).unwrap().imported, 1);

        let again = import(&mut core, Some(&db)).unwrap();
        assert_eq!(again.imported, 0);
        assert_eq!(again.skipped_duplicate, 1);
        assert_eq!(core.list().len(), 1);
    }

    #[test]
    fn invalid_timestamp_notes_do_not_collide_with_legacy_library_notes() {
        // V10 回归：时间戳无效的源便签改用源行 Id 作键，不再落入旧库
        // note_key(0, body) 的回退键空间，因此不会被同正文的旧库便笺（无
        // import_key）误判为重复，也不会彼此误判。
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        make_db(&db, &[("dup body", None, 0, 0), ("dup body", None, 0, 0)]);

        let dst = tempfile::tempdir().unwrap();
        let mut core = core_with(dst.path());
        // 预先写入一条无 import_key 的同正文库便签，模拟旧库回退键空间。
        let legacy = Note {
            body: "dup body".to_string(),
            ..Default::default()
        };
        core.store.save("notes/legacy.md", &legacy).unwrap();

        let report = import(&mut core, Some(&db)).unwrap();
        assert_eq!(
            report.imported, 2,
            "both invalid-timestamp notes should import: {report:?}"
        );
        assert_eq!(report.skipped_duplicate, 0);

        // 再次导入应全部判重（幂等），不产生重复。
        let again = import(&mut core, Some(&db)).unwrap();
        assert_eq!(again.imported, 0);
        assert_eq!(again.skipped_duplicate, 2);
    }

    #[test]
    fn probe_counts_empties_and_urls_without_writing() {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        make_db(
            &db,
            &[
                ("   ", None, TICKS_2019, TICKS_2019),
                ("see https://example.com", None, TICKS_2019, TICKS_2019),
            ],
        );
        let dst = tempfile::tempdir().unwrap();
        let core = core_with(dst.path());
        let probe = probe(&core, Some(&db)).unwrap();
        assert_eq!(probe.total_notes, 2);
        assert_eq!(probe.empty_notes, 1);
        assert_eq!(probe.with_url, 1);
        assert_eq!(probe.already_imported, 0);
        // Probing must not create notes.
        assert!(core.list().is_empty());
    }

    #[test]
    fn a_db_without_the_expected_table_is_an_error_not_a_panic() {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("plum.sqlite");
        make_db(&db, &[]);
        {
            // Recreate with a different schema to stand in for a future version.
            std::fs::remove_file(&db).unwrap();
            let mut file = std::fs::File::create(&db).unwrap();
            file.write_all(b"SQLite format 3\0not really a database")
                .unwrap();
        }
        let dst = tempfile::tempdir().unwrap();
        let core = core_with(dst.path());
        assert!(probe(&core, Some(&db)).is_err());
    }

    #[test]
    fn missing_explicit_path_is_reported() {
        let dst = tempfile::tempdir().unwrap();
        let core = core_with(dst.path());
        let missing = dst.path().join("nope.sqlite");
        let err = probe(&core, Some(&missing)).unwrap_err().to_string();
        assert!(err.contains("找不到"), "{err}");
    }

    #[test]
    #[ignore = "reads this machine's live Sticky Notes database"]
    fn live_smoke() {
        let Some(db) = default_db_path() else {
            println!("no live database on this machine");
            return;
        };
        let dst = tempfile::tempdir().unwrap();
        let mut core = core_with(dst.path());
        let probe = probe(&core, Some(&db)).unwrap();
        println!("PROBE {probe:?}");
        let report = import(&mut core, Some(&db)).unwrap();
        println!("REPORT {report:?}");
        let again = import(&mut core, Some(&db)).unwrap();
        println!("AGAIN {again:?}");
        assert_eq!(again.imported, 0, "second import must add nothing");
        assert_eq!(core.list().len(), report.imported);
    }
}
