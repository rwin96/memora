//! SQLite-backed clipboard history.
//!
//! Layout under the data directory (all private, 0700 / 0600):
//!   memora.db     — clips, assets metadata, settings, FTS5 index
//!   assets/       — original image bytes, named by content hash
//!   thumbnails/   — PNG thumbnails, named by content hash
//!   trash/        — assets of deleted clips while an undo is possible
//!
//! The store is synchronous and owned by a single thread; the app runs it on
//! a dedicated worker so the UI never blocks.

use std::fmt;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, params_from_iter};

use crate::flavor::{self, Flavor};
use crate::highlight;
use crate::normalize::search_key;
use crate::text;
use crate::{ContentKind, content_hash};

/// Hard limit on stored items.
pub const MAX_CAPACITY: u32 = 5000;
pub const MIN_CAPACITY: u32 = 100;
/// Characters shown in list previews.
pub const PREVIEW_CHARS: usize = 300;
/// Prefix of long texts used to build search snippets.
const SNIPPET_SOURCE_CHARS: i64 = 20_000;

const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_initial.sql")];
const CAPACITY_KEY: &str = "history_capacity";

pub type ClipId = i64;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    EmptyText,
    NotFound,
    NotText,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "database error: {e}"),
            StoreError::Io(e) => write!(f, "file error: {e}"),
            StoreError::EmptyText => f.write_str("text is empty"),
            StoreError::NotFound => f.write_str("item no longer exists"),
            StoreError::NotText => f.write_str("only text items can be edited"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq)]
pub struct ImageMeta {
    pub path: PathBuf,
    pub thumbnail: Option<PathBuf>,
    pub mime_type: String,
    pub file_size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// A list row: everything needed to display an item, without its full text.
#[derive(Debug, Clone)]
pub struct ClipSummary {
    pub id: ClipId,
    pub kind: ContentKind,
    /// One-line text preview (around the first match when searching).
    pub preview: String,
    pub pinned: bool,
    pub source_app: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: i64,
    pub byte_size: u64,
    pub image: Option<ImageMeta>,
    /// What the content looks like (link, code, colour, …).
    pub flavor: Flavor,
}

/// A complete item.
#[derive(Debug, Clone)]
pub struct Clip {
    pub id: ClipId,
    pub kind: ContentKind,
    pub text: Option<String>,
    pub pinned: bool,
    pub source_app: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: i64,
    pub image: Option<ImageMeta>,
}

/// An image ready to be stored. Dimensions and thumbnail are produced by the
/// caller (decoding needs an image library, which the core does not depend on).
#[derive(Debug, Clone)]
pub struct NewImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub thumbnail_png: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOutcome {
    /// A new record; `evicted` old unpinned records were removed to make room.
    Inserted { id: ClipId, evicted: usize },
    /// Identical content existed; it was moved to the top instead.
    Existing { id: ClipId },
    /// History is at capacity and every item is pinned: nothing was stored.
    RejectedFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOutcome {
    Unchanged,
    Updated,
    /// The new text equalled another item; that item was merged into this one.
    Merged {
        removed: ClipId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Text,
    Image,
    Pinned,
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub text: String,
    pub filter: Filter,
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub total: u32,
    pub pinned: u32,
}

/// A deleted item kept so the deletion can be undone. Its asset files sit in
/// `trash/` until [`Store::restore`] or [`Store::purge`] is called.
#[derive(Debug, Clone)]
pub struct Deleted {
    id: ClipId,
    kind: String,
    content_text: Option<String>,
    title: Option<String>,
    hash: String,
    source_app: String,
    pinned: bool,
    byte_size: i64,
    created_at: i64,
    updated_at: i64,
    last_used_at: i64,
    search_body: String,
    search_meta: String,
    asset: Option<AssetRow>,
}

impl Deleted {
    pub fn id(&self) -> ClipId {
        self.id
    }
}

#[derive(Debug, Clone)]
struct AssetRow {
    file_name: String,
    thumb_name: Option<String>,
    mime_type: String,
    file_size: i64,
    width: Option<i64>,
    height: Option<i64>,
}

pub struct Store {
    conn: Connection,
    root: PathBuf,
    capacity: u32,
}

const SUMMARY_COLUMNS: &str = "c.id, c.kind, substr(c.content_text, 1, ?snip), c.is_pinned, \
     c.source_app, c.created_at, c.updated_at, c.last_used_at, c.byte_size, \
     a.file_name, a.thumb_name, a.mime_type, a.file_size, a.width, a.height";

impl Store {
    /// Opens (creating if needed) the store in `dir`.
    pub fn open(dir: &Path) -> Result<Store> {
        for sub in ["", "assets", "thumbnails", "trash"] {
            let path = dir.join(sub);
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)?;
            // Recursive creation does not reliably honour the mode, and older
            // installs may have looser permissions: enforce it explicitly.
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        let db_path = dir.join("memora.db");
        if !db_path.exists() {
            // Create it private before SQLite does; -wal/-shm inherit the mode.
            fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(&db_path)?;
        }
        fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600))?;
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let mut store = Store {
            conn,
            root: dir.to_path_buf(),
            capacity: MAX_CAPACITY,
        };
        store.migrate()?;
        store.capacity = store
            .setting(CAPACITY_KEY)?
            .and_then(|v| v.parse().ok())
            .map_or(MAX_CAPACITY, |c: u32| c.clamp(MIN_CAPACITY, MAX_CAPACITY));
        store.purge_all_trash();
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    fn thumbs_dir(&self) -> PathBuf {
        self.root.join("thumbnails")
    }

    fn trash_dir(&self) -> PathBuf {
        self.root.join("trash")
    }

    // ---- settings -----------------------------------------------------------

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    /// Sets the history capacity (clamped to 100..=5000) and evicts old
    /// unpinned items above it. Returns the number evicted.
    pub fn set_capacity(&mut self, capacity: u32) -> Result<usize> {
        self.capacity = capacity.clamp(MIN_CAPACITY, MAX_CAPACITY);
        self.set_setting(CAPACITY_KEY, &self.capacity.to_string())?;
        let root = self.root.clone();
        let tx = self.conn.transaction()?;
        let (n, files) = evict(&tx, self.capacity, &root)?;
        tx.commit()?;
        remove_files(&files);
        Ok(n)
    }

    pub fn counts(&self) -> Result<Counts> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(is_pinned), 0) FROM clips",
            [],
            |r| {
                Ok(Counts {
                    total: r.get(0)?,
                    pinned: r.get(1)?,
                })
            },
        )?)
    }

    // ---- capture ------------------------------------------------------------

    /// Strictly increasing "last used" clock, so ordering is stable even for
    /// several events within one millisecond.
    fn tick(&self, now: i64) -> Result<i64> {
        let max: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(last_used_at), 0) FROM clips",
            [],
            |r| r.get(0),
        )?;
        Ok(now.max(max + 1))
    }

    fn id_by_hash(&self, hash: &str) -> Result<Option<ClipId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM clips WHERE content_hash = ?1",
                [hash],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn full_of_pinned(&self) -> Result<bool> {
        let c = self.counts()?;
        Ok(c.total >= self.capacity && c.pinned >= c.total)
    }

    pub fn insert_text(&mut self, text: &str, source_app: &str, now: i64) -> Result<InsertOutcome> {
        if text.trim().is_empty() {
            return Err(StoreError::EmptyText);
        }
        let hash = content_hash(ContentKind::Text, text.as_bytes());
        let t = self.tick(now)?;
        if let Some(id) = self.id_by_hash(&hash)? {
            self.touch(id, t)?;
            return Ok(InsertOutcome::Existing { id });
        }
        if self.full_of_pinned()? {
            return Ok(InsertOutcome::RejectedFull);
        }
        let capacity = self.capacity;
        let root = self.root.clone();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO clips (kind, content_text, content_hash, source_app, byte_size,
                                created_at, updated_at, last_used_at, search_body, search_meta)
             VALUES ('text', ?1, ?2, ?3, ?4, ?5, ?5, ?5, ?6, ?7)",
            params![
                text,
                hash,
                source_app,
                text.len() as i64,
                t,
                search_key(text),
                search_key(source_app)
            ],
        )?;
        let id = tx.last_insert_rowid();
        let (evicted, files) = evict(&tx, capacity, &root)?;
        tx.commit()?;
        remove_files(&files);
        Ok(InsertOutcome::Inserted { id, evicted })
    }

    pub fn insert_image(
        &mut self,
        image: &NewImage,
        source_app: &str,
        now: i64,
    ) -> Result<InsertOutcome> {
        let hash = content_hash(ContentKind::Image, &image.bytes);
        let t = self.tick(now)?;
        if let Some(id) = self.id_by_hash(&hash)? {
            self.touch(id, t)?;
            return Ok(InsertOutcome::Existing { id });
        }
        if self.full_of_pinned()? {
            return Ok(InsertOutcome::RejectedFull);
        }
        let file_name = format!("{hash}.{}", extension_for(&image.mime_type));
        let asset_path = self.assets_dir().join(&file_name);
        write_private(&asset_path, &image.bytes)?;
        let thumb_name = match &image.thumbnail_png {
            Some(png) => {
                let name = format!("{hash}.png");
                write_private(&self.thumbs_dir().join(&name), png)?;
                Some(name)
            }
            None => None,
        };
        let mut written = vec![asset_path];
        written.extend(thumb_name.as_ref().map(|n| self.thumbs_dir().join(n)));

        let dims = match (image.width, image.height) {
            (Some(w), Some(h)) => format!(" {w}x{h}"),
            _ => String::new(),
        };
        let meta = search_key(&format!("{source_app} image{dims}"));
        let capacity = self.capacity;
        let root = self.root.clone();
        let result = (|| {
            let tx = self.conn.transaction()?;
            tx.execute(
                "INSERT INTO clips (kind, content_hash, source_app, byte_size, created_at,
                                    updated_at, last_used_at, search_body, search_meta)
                 VALUES ('image', ?1, ?2, ?3, ?4, ?4, ?4, '', ?5)",
                params![hash, source_app, image.bytes.len() as i64, t, meta],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO clip_assets (clip_id, file_name, thumb_name, mime_type, file_size, width, height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, file_name, thumb_name, image.mime_type, image.bytes.len() as i64,
                        image.width, image.height],
            )?;
            let (evicted, files) = evict(&tx, capacity, &root)?;
            tx.commit()?;
            Ok::<_, StoreError>((id, evicted, files))
        })();
        match result {
            Ok((id, evicted, files)) => {
                remove_files(&files);
                Ok(InsertOutcome::Inserted { id, evicted })
            }
            Err(e) => {
                remove_files(&written);
                Err(e)
            }
        }
    }

    fn touch(&self, id: ClipId, t: i64) -> Result<()> {
        if self.conn.execute(
            "UPDATE clips SET last_used_at = ?1 WHERE id = ?2",
            params![t, id],
        )? == 0
        {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// Marks an item as just used (copied back), moving it to the top.
    pub fn mark_used(&self, id: ClipId, now: i64) -> Result<()> {
        let t = self.tick(now)?;
        self.touch(id, t)
    }

    // ---- reading ------------------------------------------------------------

    pub fn get(&self, id: ClipId) -> Result<Option<Clip>> {
        Ok(self
            .conn
            .query_row(
                "SELECT c.id, c.kind, c.content_text, c.is_pinned, c.source_app, c.created_at,
                        c.updated_at, c.last_used_at, a.file_name, a.thumb_name, a.mime_type,
                        a.file_size, a.width, a.height
                 FROM clips c LEFT JOIN clip_assets a ON a.clip_id = c.id WHERE c.id = ?1",
                [id],
                |r| self.clip_from_row(r),
            )
            .optional()?)
    }

    /// Most recently used items, complete.
    pub fn recent(&self, limit: usize) -> Result<Vec<Clip>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.kind, c.content_text, c.is_pinned, c.source_app, c.created_at,
                    c.updated_at, c.last_used_at, a.file_name, a.thumb_name, a.mime_type,
                    a.file_size, a.width, a.height
             FROM clips c LEFT JOIN clip_assets a ON a.clip_id = c.id
             ORDER BY c.last_used_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| self.clip_from_row(r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn clip_from_row(&self, r: &Row<'_>) -> rusqlite::Result<Clip> {
        Ok(Clip {
            id: r.get(0)?,
            kind: kind_from(&r.get::<_, String>(1)?),
            text: r.get(2)?,
            pinned: r.get(3)?,
            source_app: r.get(4)?,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
            last_used_at: r.get(7)?,
            image: self.image_from_row(r, 8)?,
        })
    }

    fn image_from_row(&self, r: &Row<'_>, at: usize) -> rusqlite::Result<Option<ImageMeta>> {
        let Some(file_name) = r.get::<_, Option<String>>(at)? else {
            return Ok(None);
        };
        Ok(Some(ImageMeta {
            path: self.assets_dir().join(file_name),
            thumbnail: r
                .get::<_, Option<String>>(at + 1)?
                .map(|t| self.thumbs_dir().join(t)),
            mime_type: r.get(at + 2)?,
            file_size: r.get::<_, i64>(at + 3)? as u64,
            width: r.get(at + 4)?,
            height: r.get(at + 5)?,
        }))
    }

    /// Searches history. Empty query text lists by recency. Matching is
    /// case-insensitive substring matching on normalized text (FTS5 trigram
    /// index for terms of 3+ characters, a scan for shorter terms), ranked by
    /// relevance with a recency bias.
    pub fn search(&self, query: &Query, now: i64) -> Result<Vec<ClipSummary>> {
        let terms = highlight::terms(&query.text);
        let (long, short): (Vec<_>, Vec<_>) = terms.iter().partition(|t| t.chars().count() >= 3);
        let mut args: Vec<Value> = vec![Value::Integer(SNIPPET_SOURCE_CHARS)];
        let columns = SUMMARY_COLUMNS.replace("?snip", "?1");
        let mut sql = if long.is_empty() {
            format!(
                "SELECT {columns} FROM clips c LEFT JOIN clip_assets a ON a.clip_id = c.id WHERE 1"
            )
        } else {
            let expr = long
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" ");
            args.push(Value::Text(expr));
            format!(
                "SELECT {columns} FROM clips_fts JOIN clips c ON c.id = clips_fts.rowid
                 LEFT JOIN clip_assets a ON a.clip_id = c.id WHERE clips_fts MATCH ?{}",
                args.len()
            )
        };
        match query.filter {
            Filter::All => {}
            Filter::Text => sql.push_str(" AND c.kind = 'text'"),
            Filter::Image => sql.push_str(" AND c.kind = 'image'"),
            Filter::Pinned => sql.push_str(" AND c.is_pinned = 1"),
        }
        for term in &short {
            args.push(Value::Text(format!("%{}%", escape_like(term))));
            let n = args.len();
            sql.push_str(&format!(
                " AND (c.search_body LIKE ?{n} ESCAPE '\\' OR c.search_meta LIKE ?{n} ESCAPE '\\')"
            ));
        }
        if long.is_empty() {
            sql.push_str(" ORDER BY c.last_used_at DESC");
        } else {
            // bm25 is negative (lower = better). Add a recency penalty in
            // [0, 0.5): a day-old item loses 0.25, never more than 0.5.
            args.push(Value::Integer(now));
            let n = args.len();
            sql.push_str(&format!(
                " ORDER BY bm25(clips_fts, 1.0, 0.25)
                   + 0.5 * max(0, ?{n} - c.last_used_at) / (max(0, ?{n} - c.last_used_at) + 86400000.0),
                   c.last_used_at DESC"
            ));
        }
        args.push(Value::Integer(query.limit.max(1) as i64));
        sql.push_str(&format!(" LIMIT ?{}", args.len()));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args.iter()), |r| {
            let kind = kind_from(&r.get::<_, String>(1)?);
            let text: Option<String> = r.get(2)?;
            let preview = match &text {
                Some(t) if query.text.trim().is_empty() => text::preview(t, PREVIEW_CHARS),
                Some(t) => highlight::snippet(t, &query.text, PREVIEW_CHARS),
                None => String::new(),
            };
            let flavor = match (&text, kind) {
                (_, ContentKind::Image) => Flavor::Image,
                (Some(t), _) => flavor::classify(t),
                (None, _) => Flavor::Text,
            };
            Ok(ClipSummary {
                id: r.get(0)?,
                kind,
                flavor,
                preview,
                pinned: r.get(3)?,
                source_app: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                last_used_at: r.get(7)?,
                byte_size: r.get::<_, i64>(8)? as u64,
                image: self.image_from_row(r, 9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- editing ------------------------------------------------------------

    /// Replaces the text of a text item, keeping its identity, pin and
    /// history position. If another item already has exactly this text, that
    /// item is merged into this one (no duplicate records).
    pub fn update_text(&mut self, id: ClipId, new_text: &str, now: i64) -> Result<EditOutcome> {
        if new_text.trim().is_empty() {
            return Err(StoreError::EmptyText);
        }
        let (kind, old_hash): (String, String) = self
            .conn
            .query_row(
                "SELECT kind, content_hash FROM clips WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::NotFound)?;
        if kind != "text" {
            return Err(StoreError::NotText);
        }
        let hash = content_hash(ContentKind::Text, new_text.as_bytes());
        if hash == old_hash {
            return Ok(EditOutcome::Unchanged);
        }
        let other = self.id_by_hash(&hash)?;
        let tx = self.conn.transaction()?;
        if let Some(other) = other {
            let other_pinned: bool =
                tx.query_row("SELECT is_pinned FROM clips WHERE id = ?1", [other], |r| {
                    r.get(0)
                })?;
            tx.execute("DELETE FROM clips WHERE id = ?1", [other])?;
            if other_pinned {
                tx.execute("UPDATE clips SET is_pinned = 1 WHERE id = ?1", [id])?;
            }
        }
        tx.execute(
            "UPDATE clips SET content_text = ?1, content_hash = ?2, byte_size = ?3,
                              updated_at = ?4, search_body = ?5
             WHERE id = ?6",
            params![
                new_text,
                hash,
                new_text.len() as i64,
                now,
                search_key(new_text),
                id
            ],
        )?;
        tx.commit()?;
        Ok(match other {
            Some(removed) => EditOutcome::Merged { removed },
            None => EditOutcome::Updated,
        })
    }

    pub fn set_pinned(&self, id: ClipId, pinned: bool) -> Result<()> {
        if self.conn.execute(
            "UPDATE clips SET is_pinned = ?1 WHERE id = ?2",
            params![pinned, id],
        )? == 0
        {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    // ---- deletion -----------------------------------------------------------

    /// Deletes one item. Its files move to `trash/` so the deletion can be
    /// undone with [`Store::restore`]; call [`Store::purge`] once it can't be.
    pub fn delete(&mut self, id: ClipId) -> Result<Deleted> {
        let deleted = self
            .conn
            .query_row(
                "SELECT c.id, c.kind, c.content_text, c.title, c.content_hash, c.source_app,
                        c.is_pinned, c.byte_size, c.created_at, c.updated_at, c.last_used_at,
                        c.search_body, c.search_meta, a.file_name, a.thumb_name, a.mime_type,
                        a.file_size, a.width, a.height
                 FROM clips c LEFT JOIN clip_assets a ON a.clip_id = c.id WHERE c.id = ?1",
                [id],
                |r| {
                    let asset = match r.get::<_, Option<String>>(13)? {
                        Some(file_name) => Some(AssetRow {
                            file_name,
                            thumb_name: r.get(14)?,
                            mime_type: r.get(15)?,
                            file_size: r.get(16)?,
                            width: r.get(17)?,
                            height: r.get(18)?,
                        }),
                        None => None,
                    };
                    Ok(Deleted {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        content_text: r.get(2)?,
                        title: r.get(3)?,
                        hash: r.get(4)?,
                        source_app: r.get(5)?,
                        pinned: r.get(6)?,
                        byte_size: r.get(7)?,
                        created_at: r.get(8)?,
                        updated_at: r.get(9)?,
                        last_used_at: r.get(10)?,
                        search_body: r.get(11)?,
                        search_meta: r.get(12)?,
                        asset,
                    })
                },
            )
            .optional()?
            .ok_or(StoreError::NotFound)?;
        self.conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        if let Some(a) = &deleted.asset {
            move_if_exists(
                &self.assets_dir().join(&a.file_name),
                &self.trash_dir().join(&a.file_name),
            );
            if let Some(t) = &a.thumb_name {
                move_if_exists(
                    &self.thumbs_dir().join(t),
                    &self.trash_dir().join(format!("thumb-{t}")),
                );
            }
        }
        Ok(deleted)
    }

    /// Undoes a deletion. If identical content was captured again in the
    /// meantime, the existing item is kept (pinned if the deleted one was).
    pub fn restore(&mut self, d: Deleted) -> Result<ClipId> {
        if let Some(existing) = self.id_by_hash(&d.hash)? {
            if d.pinned {
                self.set_pinned(existing, true)?;
            }
            self.purge(&d);
            return Ok(existing);
        }
        if let Some(a) = &d.asset {
            move_if_exists(
                &self.trash_dir().join(&a.file_name),
                &self.assets_dir().join(&a.file_name),
            );
            if let Some(t) = &a.thumb_name {
                move_if_exists(
                    &self.trash_dir().join(format!("thumb-{t}")),
                    &self.thumbs_dir().join(t),
                );
            }
        }
        let capacity = self.capacity;
        let root = self.root.clone();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO clips (id, kind, content_text, title, content_hash, source_app, is_pinned,
                                byte_size, created_at, updated_at, last_used_at, search_body, search_meta)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![d.id, d.kind, d.content_text, d.title, d.hash, d.source_app, d.pinned, d.byte_size,
                    d.created_at, d.updated_at, d.last_used_at, d.search_body, d.search_meta],
        )?;
        if let Some(a) = &d.asset {
            tx.execute(
                "INSERT INTO clip_assets (clip_id, file_name, thumb_name, mime_type, file_size, width, height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![d.id, a.file_name, a.thumb_name, a.mime_type, a.file_size, a.width, a.height],
            )?;
        }
        let (_, files) = evict(&tx, capacity, &root)?;
        tx.commit()?;
        remove_files(&files);
        Ok(d.id)
    }

    /// Permanently removes the files of a deleted item.
    pub fn purge(&self, d: &Deleted) {
        if let Some(a) = &d.asset {
            let mut files = vec![self.trash_dir().join(&a.file_name)];
            files.extend(
                a.thumb_name
                    .as_ref()
                    .map(|t| self.trash_dir().join(format!("thumb-{t}"))),
            );
            remove_files(&files);
        }
    }

    fn purge_all_trash(&self) {
        if let Ok(entries) = fs::read_dir(self.trash_dir()) {
            let files: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
            remove_files(&files);
        }
    }

    /// Clears history. Pinned items are kept unless `include_pinned`.
    /// Returns the number of items removed.
    pub fn clear(&mut self, include_pinned: bool) -> Result<usize> {
        let cond = if include_pinned {
            "1"
        } else {
            "c.is_pinned = 0"
        };
        let files = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT a.file_name, a.thumb_name FROM clips c JOIN clip_assets a ON a.clip_id = c.id WHERE {cond}"
            ))?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            let mut files = Vec::new();
            for row in rows {
                let (f, t) = row?;
                files.push(self.assets_dir().join(f));
                files.extend(t.map(|t| self.thumbs_dir().join(t)));
            }
            files
        };
        let n = self
            .conn
            .execute(&format!("DELETE FROM clips AS c WHERE {cond}"), [])?;
        remove_files(&files);
        self.purge_all_trash();
        // Move deleted pages out of the WAL so cleared text doesn't linger on disk.
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(n)
    }
}

/// Removes the oldest unpinned items above `capacity`. Pinned items are never
/// removed. Returns (count, files to delete after commit).
fn evict(tx: &Transaction<'_>, capacity: u32, root: &Path) -> Result<(usize, Vec<PathBuf>)> {
    let total: i64 = tx.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0))?;
    let excess = total - i64::from(capacity);
    if excess <= 0 {
        return Ok((0, Vec::new()));
    }
    let victims: Vec<(ClipId, Option<String>, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT c.id, a.file_name, a.thumb_name FROM clips c
             LEFT JOIN clip_assets a ON a.clip_id = c.id
             WHERE c.is_pinned = 0 ORDER BY c.last_used_at ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map([excess], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut files = Vec::new();
    for (id, file, thumb) in &victims {
        tx.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        files.extend(file.as_ref().map(|f| root.join("assets").join(f)));
        files.extend(thumb.as_ref().map(|t| root.join("thumbnails").join(t)));
    }
    Ok((victims.len(), files))
}

fn kind_from(s: &str) -> ContentKind {
    if s == "image" {
        ContentKind::Image
    } else {
        ContentKind::Text
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub fn extension_for(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/jxl" => "jxl",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        _ => "img",
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.exists() {
        return Ok(()); // content-addressed: same name means same bytes
    }
    let part = path.with_extension("part");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&part, path)
}

fn move_if_exists(from: &Path, to: &Path) {
    if from.exists() {
        let _ = fs::rename(from, to);
    }
}

fn remove_files(files: &[PathBuf]) {
    for f in files {
        let _ = fs::remove_file(f);
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
