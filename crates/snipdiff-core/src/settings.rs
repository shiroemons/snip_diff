//! 設定ファイル（config.json）の読み書きと検証（設計書 11 章）。
//!
//! Electron 版（electron-store）と同じファイルを同じ書式で読み書きし、Electron 版に戻しても読めるように
//! する。キーの名前は変えない。未知のキーと、Rust 版が使わずに保持だけするキー（`accentColor` など）は、
//! 読んだ値のまま書き戻す。
//!
//! 安全のための決まり:
//! - 読む前に大きさを確かめ、上限（1 MiB）を超えたら中身を使わない。
//! - `config.json` がシンボリックリンクなら辿らない。読まずに既定値で起動し、書くときはリンク自体を
//!   置き換える（リンク先には触らない）。
//! - 書くときは、同じディレクトリの一時ファイル（持ち主だけが読み書きできる 0600）に書いてから rename
//!   する。途中で落ちても、元のファイルか新しいファイルのどちらかが残る。`config.json.bak` も同じ。
//! - 読めなかったファイルは `config.json.bak` に写し、元のファイルは書き換えない。読むだけでは書かず、
//!   書くのは利用者が設定を変えたとき（[`Writer`]）だけなので、変えるまで元のファイルが残る。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use serde_json::ser::PrettyFormatter;
use serde_json::{Map, Serializer, Value};

use crate::highlight::Language;
use crate::session::{
    Command, DefaultEol, Defaults, FONT_SIZE_MAX, FONT_SIZE_MIN, FONT_SIZE_STEP, Options,
    UnicodeHighlight, ViewMode,
};
use crate::view::{RenderWhitespace, Side};

/// 設定ファイルの名前（`~/Library/Application Support/SnipDiff/` の下）。
pub const FILE_NAME: &str = "config.json";
/// 読めなかった設定ファイルを写す先。
pub const BACKUP_FILE_NAME: &str = "config.json.bak";
/// 読む設定ファイルの大きさの上限。既定値だけのファイルは 1 KiB に満たない。
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// タブ幅の選択肢（現行の設定画面と同じ）。
pub const TAB_SIZES: [u8; 3] = [2, 4, 8];
/// `defaultLanguage` で Plain Text を表す ID（現行と同じ）。ほかの言語の ID は [`Language::id`]。
const PLAIN_TEXT_ID: &str = "plaintext";

/// 外観（設定の `theme`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Theme {
    Light,
    Dark,
    /// システムの外観に従う。
    #[default]
    Auto,
}

impl Theme {
    const fn id(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Auto => "auto",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        [Self::Light, Self::Dark, Self::Auto]
            .into_iter()
            .find(|theme| theme.id() == id)
    }
}

/// 設定のうち、Rust 版が読んで使う項目と、書き戻すための元のファイルの中身。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    /// `defaultOptions`。
    pub options: Options,
    /// `defaultLanguage`。`None` は Plain Text。
    pub default_language: Option<Language>,
    pub default_eol: DefaultEol,
    pub auto_update: bool,
    pub dev_mode: bool,
    /// 読んだファイルの全体（キーの順を保つ）。書き出すときの土台にし、未知のキーと、保持だけするキーを
    /// 読んだ値のまま残す。
    base: Map<String, Value>,
}

impl Default for Settings {
    /// 現行の既定値（app/main/main.ts の defaults と、renderer の `INITIAL_DEFAULT_OPTIONS`）。
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            options: Options::default(),
            default_language: None,
            default_eol: DefaultEol::Auto,
            auto_update: true,
            dev_mode: false,
            base: Map::new(),
        }
    }
}

/// 「デフォルトに戻す」の対象（設定ウィンドウのタブ）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResetScope {
    /// 一般タブ: `theme` と `autoUpdate`。
    General,
    /// デフォルトタブ: `defaultOptions`・`defaultLanguage`・`defaultEOL`。
    Defaults,
    /// 開発者向けタブ: `devMode`。
    Developer,
}

/// 設定ウィンドウでの 1 項目の変更。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    Theme(Theme),
    AutoUpdate(bool),
    DevMode(bool),
    FontSize(u8),
    RenderWhitespace(RenderWhitespace),
    InsertSpaces(bool),
    TabSize(u8),
    ViewMode(ViewMode),
    Compact(bool),
    /// `defaultLanguage`。`None` は Plain Text。
    Language(Option<Language>),
    Eol(DefaultEol),
}

impl Settings {
    /// 新しいセッションと「既定値を今のセッションにも反映」に使う値。
    #[must_use]
    pub fn session_defaults(&self) -> Defaults {
        Defaults {
            options: self.options,
            language: self.default_language,
            eol: self.default_eol,
        }
    }

    /// そのタブの項目だけを既定値に戻し、今のセッションにも同じ変更を及ぼすコマンドを返す。
    /// `accentColor` と未使用のキー（`shortcuts` など）、未知のキーは書き換えない（設計書 11 章）。
    ///
    /// デフォルトタブは、項目を 1 つずつ変えたときと同じく今のセッションの既定値の項目を上書きする
    /// （[`Settings::change`]）。一般と開発者向けの項目はセッションの項目ではないので、コマンドはない。
    pub fn reset(&mut self, scope: ResetScope) -> Vec<Command> {
        let initial = Self::default();
        match scope {
            ResetScope::General => {
                self.theme = initial.theme;
                self.auto_update = initial.auto_update;
            }
            ResetScope::Defaults => {
                self.options = initial.options;
                self.default_language = initial.default_language;
                self.default_eol = initial.default_eol;
                // 現行の「デフォルトに戻す」は defaultOptions を丸ごと既定値にするので、保持だけの項目も
                // 戻す。未知のキーは、現行の保存と同じく残す（保存は読んだ値に重ねて書く）。
                if let Some(Value::Object(options)) = self.base.get_mut("defaultOptions") {
                    for (key, value) in held_options() {
                        options.insert(key.to_owned(), value);
                    }
                }
                return vec![Command::ApplyDefaults(self.session_defaults())];
            }
            ResetScope::Developer => self.dev_mode = initial.dev_mode,
        }
        Vec::new()
    }

    /// `change` を設定に入れ、今のセッションにも同じ変更を及ぼすコマンドを返す（設計書 11 章）。
    ///
    /// 既定値の項目は、今のセッションの同じ項目を上書きする。現行は「保存」の時点で options・言語・
    /// 改行コードを今のセッションにも適用しており、項目ごとの即時反映でも同じ範囲にする。
    /// `DefaultEol::Auto` は今の改行コードを変えない（左右の改行コードは貼り付けた文字列で決まる）。
    /// 外観・自動更新・開発者モードはセッションの項目ではないので、コマンドはない。
    /// 選択肢にない文字の大きさとタブ幅は、設定ファイルに書かないよう無視する。
    pub fn change(&mut self, change: Change) -> Vec<Command> {
        match change {
            Change::Theme(theme) => self.theme = theme,
            Change::AutoUpdate(on) => self.auto_update = on,
            Change::DevMode(on) => self.dev_mode = on,
            Change::FontSize(size) if valid_font_size(size) => {
                self.options.font_size = size;
                return vec![Command::SetFontSize(size)];
            }
            Change::TabSize(size) if TAB_SIZES.contains(&size) => {
                self.options.tab_size = size;
                return vec![Command::SetTabSize(size)];
            }
            Change::FontSize(_) | Change::TabSize(_) => {}
            Change::RenderWhitespace(mode) => {
                self.options.render_whitespace = mode;
                return vec![Command::SetRenderWhitespace(mode)];
            }
            Change::InsertSpaces(on) => {
                self.options.insert_spaces = on;
                return vec![Command::SetInsertSpaces(on)];
            }
            Change::ViewMode(mode) => {
                self.options.view_mode = mode;
                return vec![Command::SetViewMode(mode)];
            }
            Change::Compact(on) => {
                self.options.compact = on;
                return vec![Command::SetCompact(on)];
            }
            Change::Language(language) => {
                self.default_language = language;
                return vec![Command::SetLanguage(language)];
            }
            Change::Eol(eol) => {
                self.default_eol = eol;
                return eol.fixed().map_or_else(Vec::new, |eol| {
                    [Side::Original, Side::Modified]
                        .map(|side| Command::SetEol(side, eol))
                        .to_vec()
                });
            }
        }
        Vec::new()
    }

    /// electron-store と同じ書式の JSON（タブで字下げし、末尾に改行を付けない）。
    ///
    /// キーは読んだファイルの順を保ち、なかったキーは現行の既定値の順で末尾に足す。現行に戻したときに
    /// 既定値と浅いマージで欠ける項目がないよう、現行の既定値のキーは全部書く。
    ///
    /// # Panics
    /// キーが文字列の JSON をメモリに書くだけなので、panic しない。
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut root = self.base.clone();
        root.insert("theme".to_owned(), self.theme.id().into());
        hold(&mut root, "accentColor", || "blue".into());
        root.insert(
            "defaultOptions".to_owned(),
            Value::Object(self.options_json()),
        );
        root.insert(
            "defaultLanguage".to_owned(),
            self.default_language
                .map_or(PLAIN_TEXT_ID, Language::id)
                .into(),
        );
        root.insert("defaultEOL".to_owned(), eol_id(self.default_eol).into());
        hold(&mut root, "shortcuts", || Value::Object(Map::new()));
        hold(&mut root, "clipboardHistorySize", || 50.into());
        hold(&mut root, "clipboardHistoryTTL", || 86_400_000.into());
        root.insert("autoUpdate".to_owned(), self.auto_update.into());
        hold(&mut root, "crashReport", || false.into());
        root.insert("devMode".to_owned(), self.dev_mode.into());
        let mut out = Vec::new();
        let mut serializer =
            Serializer::with_formatter(&mut out, PrettyFormatter::with_indent(b"\t"));
        serde::Serialize::serialize(&root, &mut serializer)
            .expect("文字列のキーの JSON は、メモリへの書き出しで失敗しない");
        String::from_utf8(out).expect("serde_json は UTF-8 を書く")
    }

    /// `defaultOptions` の書き出し。読んだオブジェクトに重ねる（現行の保存も読んだ値に重ねて書く）。
    fn options_json(&self) -> Map<String, Value> {
        let mut map = match self.base.get("defaultOptions") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        let options = &self.options;
        let [normalize_eol, diff_algorithm] = held_options();
        // 現行の INITIAL_DEFAULT_OPTIONS の順。保持だけの項目は、この順の位置に既定値を置く。
        map.insert(
            "ignoreWhitespace".to_owned(),
            options.ignore_whitespace.into(),
        );
        hold(&mut map, normalize_eol.0, || normalize_eol.1);
        map.insert(
            "viewMode".to_owned(),
            view_mode_id(options.view_mode).into(),
        );
        map.insert("compactMode".to_owned(), options.compact.into());
        map.insert("wordWrap".to_owned(), options.word_wrap.into());
        map.insert("tabSize".to_owned(), options.tab_size.into());
        map.insert("fontSize".to_owned(), options.font_size.into());
        map.insert("insertSpaces".to_owned(), options.insert_spaces.into());
        hold(&mut map, diff_algorithm.0, || diff_algorithm.1);
        map.insert(
            "hideUnchangedRegions".to_owned(),
            options.hide_unchanged_regions.into(),
        );
        map.insert(
            "renderWhitespace".to_owned(),
            render_whitespace_id(options.render_whitespace).into(),
        );
        map.insert(
            "renderControlCharacters".to_owned(),
            options.render_control_characters.into(),
        );
        let mut unicode = match map.get("unicodeHighlight") {
            Some(Value::Object(unicode)) => unicode.clone(),
            _ => Map::new(),
        };
        for (key, flag) in unicode_flags(options.unicode_highlight) {
            unicode.insert(key.to_owned(), flag.into());
        }
        map.insert("unicodeHighlight".to_owned(), Value::Object(unicode));
        map
    }
}

/// 保持だけする `defaultOptions` の項目と既定値。意味は固定（改行の違いは無視、advanced）なので、Rust 版は
/// 読まない（設計書 11 章）。
fn held_options() -> [(&'static str, Value); 2] {
    [
        ("normalizeEOL", Value::Bool(true)),
        ("diffAlgorithm", Value::String("advanced".to_owned())),
    ]
}

/// 保持だけするキー。あれば読んだ値のまま、なければ既定値を置く。
fn hold(map: &mut Map<String, Value>, key: &str, default: impl FnOnce() -> Value) {
    map.entry(key).or_insert_with(default);
}

const fn eol_id(eol: DefaultEol) -> &'static str {
    match eol {
        DefaultEol::Auto => "auto",
        DefaultEol::Lf => "LF",
        DefaultEol::Crlf => "CRLF",
    }
}

const fn view_mode_id(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::Unified => "unified",
        ViewMode::SideBySide => "side-by-side",
    }
}

const fn render_whitespace_id(mode: RenderWhitespace) -> &'static str {
    match mode {
        RenderWhitespace::None => "none",
        RenderWhitespace::Boundary => "boundary",
        RenderWhitespace::Selection => "selection",
        RenderWhitespace::Trailing => "trailing",
        RenderWhitespace::All => "all",
    }
}

/// `unicodeHighlight` の項目（現行の `INITIAL_DEFAULT_OPTIONS` の順）。
const fn unicode_flags(flags: UnicodeHighlight) -> [(&'static str, bool); 5] {
    [
        ("invisibleCharacters", flags.invisible_characters),
        ("ambiguousCharacters", flags.ambiguous_characters),
        ("nonBasicASCII", flags.non_basic_ascii),
        ("includeComments", flags.include_comments),
        ("includeStrings", flags.include_strings),
    ]
}

/// 項目ごとに型と範囲を確かめながら読む。不正な項目は名前を残し、呼び出し側は既定値のままにする。
struct Reader {
    invalid_keys: Vec<String>,
}

impl Reader {
    /// `map` の `key` を `parse` で読む。キーがなければ `None`。あるのに読めなければ、`prefix` を付けた
    /// 名前を残して `None`。
    fn read<'a, T>(
        &mut self,
        map: &'a Map<String, Value>,
        prefix: &str,
        key: &str,
        parse: impl FnOnce(&'a Value) -> Option<T>,
    ) -> Option<T> {
        let value = map.get(key)?;
        let parsed = parse(value);
        if parsed.is_none() {
            self.invalid_keys.push(format!("{prefix}{key}"));
        }
        parsed
    }

    /// オブジェクトであるべき項目を読む。
    fn object<'a>(
        &mut self,
        map: &'a Map<String, Value>,
        prefix: &str,
        key: &str,
    ) -> Option<&'a Map<String, Value>> {
        self.read(map, prefix, key, Value::as_object)
    }

    fn settings(&mut self, root: Map<String, Value>) -> Settings {
        let mut settings = Settings::default();
        if let Some(theme) = self.read(&root, "", "theme", |value| {
            value.as_str().and_then(Theme::from_id)
        }) {
            settings.theme = theme;
        }
        if let Some(options) = self.object(&root, "", "defaultOptions") {
            self.options(options, &mut settings.options);
        }
        if let Some(language) = self.read(&root, "", "defaultLanguage", |value| {
            let id = value.as_str()?;
            if id == PLAIN_TEXT_ID {
                Some(None)
            } else {
                Language::from_id(id).map(Some)
            }
        }) {
            settings.default_language = language;
        }
        if let Some(eol) = self.read(&root, "", "defaultEOL", |value| {
            [DefaultEol::Auto, DefaultEol::Lf, DefaultEol::Crlf]
                .into_iter()
                .find(|eol| value.as_str() == Some(eol_id(*eol)))
        }) {
            settings.default_eol = eol;
        }
        if let Some(flag) = self.read(&root, "", "autoUpdate", Value::as_bool) {
            settings.auto_update = flag;
        }
        if let Some(flag) = self.read(&root, "", "devMode", Value::as_bool) {
            settings.dev_mode = flag;
        }
        settings.base = root;
        settings
    }

    fn options(&mut self, map: &Map<String, Value>, options: &mut Options) {
        const PREFIX: &str = "defaultOptions.";
        let flag = |reader: &mut Self, key: &str, target: &mut bool| {
            if let Some(value) = reader.read(map, PREFIX, key, Value::as_bool) {
                *target = value;
            }
        };
        flag(self, "ignoreWhitespace", &mut options.ignore_whitespace);
        if let Some(mode) = self.read(map, PREFIX, "viewMode", |value| {
            [ViewMode::Unified, ViewMode::SideBySide]
                .into_iter()
                .find(|mode| value.as_str() == Some(view_mode_id(*mode)))
        }) {
            options.view_mode = mode;
        }
        flag(self, "compactMode", &mut options.compact);
        flag(self, "wordWrap", &mut options.word_wrap);
        if let Some(size) = self.read(map, PREFIX, "tabSize", |value| {
            small_integer(value).filter(|size| TAB_SIZES.contains(size))
        }) {
            options.tab_size = size;
        }
        if let Some(size) = self.read(map, PREFIX, "fontSize", |value| {
            small_integer(value).filter(|&size| valid_font_size(size))
        }) {
            options.font_size = size;
        }
        flag(self, "insertSpaces", &mut options.insert_spaces);
        flag(
            self,
            "hideUnchangedRegions",
            &mut options.hide_unchanged_regions,
        );
        if let Some(mode) = self.read(map, PREFIX, "renderWhitespace", |value| {
            [
                RenderWhitespace::None,
                RenderWhitespace::Boundary,
                RenderWhitespace::Selection,
                RenderWhitespace::Trailing,
                RenderWhitespace::All,
            ]
            .into_iter()
            .find(|mode| value.as_str() == Some(render_whitespace_id(*mode)))
        }) {
            options.render_whitespace = mode;
        }
        flag(
            self,
            "renderControlCharacters",
            &mut options.render_control_characters,
        );
        if let Some(unicode) = self.object(map, PREFIX, "unicodeHighlight") {
            let flags = &mut options.unicode_highlight;
            for (key, target) in [
                ("invisibleCharacters", &mut flags.invisible_characters),
                ("ambiguousCharacters", &mut flags.ambiguous_characters),
                ("nonBasicASCII", &mut flags.non_basic_ascii),
                ("includeComments", &mut flags.include_comments),
                ("includeStrings", &mut flags.include_strings),
            ] {
                if let Some(value) = self.read(
                    unicode,
                    "defaultOptions.unicodeHighlight.",
                    key,
                    Value::as_bool,
                ) {
                    *target = value;
                }
            }
        }
    }
}

/// 文字の大きさの選択肢（現行の画面と同じ 10〜36 の偶数）か。
fn valid_font_size(size: u8) -> bool {
    (FONT_SIZE_MIN..=FONT_SIZE_MAX).contains(&size)
        && (size - FONT_SIZE_MIN).is_multiple_of(FONT_SIZE_STEP)
}

/// 0〜255 の整数。`4.0` のような小数の書き方は受け付けない（現行の画面は整数しか書かない）。
fn small_integer(value: &Value) -> Option<u8> {
    value.as_u64().and_then(|number| u8::try_from(number).ok())
}

/// 中身を使えなかった理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unusable {
    /// 大きさが [`MAX_FILE_BYTES`] を超えた。
    TooLarge,
    /// JSON のオブジェクトとして読めなかった（UTF-8 でない、JSON の誤り、配列など）。
    NotJsonObject,
}

/// 読み込みの結果。どの場合も、使える値（読めなければ既定値）の [`Settings`] と一緒に返す。
#[derive(Debug)]
pub enum LoadStatus {
    /// ファイルがない（初めての起動）。
    Missing,
    /// 読めた。`invalid_keys` は、型か範囲が不正で既定値にした項目（`defaultOptions.tabSize` の形）。
    Read { invalid_keys: Vec<String> },
    /// シンボリックリンクなので辿らなかった。
    Symlink,
    /// 通常のファイルでない（ディレクトリなど）。
    NotAFile,
    /// 中身を使えなかった。元のファイルを `config.json.bak` に写した結果を `backup` に入れる。
    Unusable {
        reason: Unusable,
        backup: io::Result<()>,
    },
    /// 読む途中で失敗した（権限、読む間に置き換わったなど）。
    Failed(io::Error),
}

/// `dir` の `config.json` を読む。ファイルには書かない（`config.json.bak` に写すときを除く）。
#[must_use]
pub fn load(dir: &Path) -> (Settings, LoadStatus) {
    let path = dir.join(FILE_NAME);
    let contents = match read_contents(&path) {
        Ok(contents) => contents,
        Err(error) => return (Settings::default(), LoadStatus::Failed(error)),
    };
    let status = match contents {
        Contents::Missing => LoadStatus::Missing,
        Contents::Symlink => LoadStatus::Symlink,
        Contents::NotAFile => LoadStatus::NotAFile,
        Contents::TooLarge(mut file) => LoadStatus::Unusable {
            reason: Unusable::TooLarge,
            backup: file.seek(SeekFrom::Start(0)).and_then(|_| {
                write_atomic(dir, BACKUP_FILE_NAME, |out| {
                    io::copy(&mut file, out).map(drop)
                })
            }),
        },
        Contents::Bytes(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(root)) => {
                let mut reader = Reader {
                    invalid_keys: Vec::new(),
                };
                let settings = reader.settings(root);
                return (
                    settings,
                    LoadStatus::Read {
                        invalid_keys: reader.invalid_keys,
                    },
                );
            }
            Ok(_) | Err(_) => LoadStatus::Unusable {
                reason: Unusable::NotJsonObject,
                backup: write_atomic(dir, BACKUP_FILE_NAME, |out| out.write_all(&bytes)),
            },
        },
    };
    (Settings::default(), status)
}

enum Contents {
    Missing,
    Symlink,
    NotAFile,
    /// 上限を超えた。写すために開いたまま渡す。
    TooLarge(File),
    Bytes(Vec<u8>),
}

/// シンボリックリンクを辿らずに、上限までの大きさで読む。
fn read_contents(path: &Path) -> io::Result<Contents> {
    let link = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Contents::Missing),
        Err(error) => return Err(error),
    };
    if link.file_type().is_symlink() {
        return Ok(Contents::Symlink);
    }
    if !link.is_file() {
        return Ok(Contents::NotAFile);
    }
    let mut file = File::open(path)?;
    // 確かめてから開くまでの間に、シンボリックリンクや別のファイルに置き換わっていないか。開いたファイルが
    // 確かめたファイルと同じ（同じ装置の同じ inode）なら、リンクを辿っていない。
    let opened = file.metadata()?;
    if opened.dev() != link.dev() || opened.ino() != link.ino() {
        return Err(io::Error::other("読む間に config.json が置き換わった"));
    }
    if opened.len() > MAX_FILE_BYTES {
        return Ok(Contents::TooLarge(file));
    }
    let mut bytes = Vec::new();
    // 確かめた後に伸びても、上限より 1 バイトだけ多く読んで止める。
    (&mut file)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_FILE_BYTES) {
        return Ok(Contents::TooLarge(file));
    }
    Ok(Contents::Bytes(bytes))
}

/// `dir` の `config.json` を `json` に置き換える。`dir` がなければ作る。
///
/// # Errors
/// ディレクトリを作れない、一時ファイルを書けない、置き換えられないときは、そのエラーを返す。
pub fn save(dir: &Path, json: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    write_atomic(dir, FILE_NAME, |out| out.write_all(json.as_bytes()))
}

/// `dir` の `name` を、同じディレクトリの一時ファイルに `write_contents` で書いてから rename で置き換える。
/// rename は `name` がシンボリックリンクでもリンク自体を置き換え、リンク先には触らない。
fn write_atomic(
    dir: &Path,
    name: &str,
    write_contents: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let (temp_path, mut file) = create_temp(dir, name)?;
    let written = write_contents(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::rename(&temp_path, dir.join(name))
        });
    let Err(error) = written else {
        return Ok(());
    };
    match fs::remove_file(&temp_path) {
        Ok(()) => Err(error),
        Err(cleanup) if cleanup.kind() == io::ErrorKind::NotFound => Err(error),
        Err(cleanup) => Err(io::Error::new(
            error.kind(),
            format!(
                "{error}（一時ファイル {} も消せなかった: {cleanup}）",
                temp_path.display()
            ),
        )),
    }
}

/// 持ち主だけが読み書きできる（0600）新しい一時ファイルを作る。名前が重なったら番号を変える。
fn create_temp(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{name}.{}.{serial}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// 設定の書き出しを、新しい内容だけ、1 回ずつ行う。
///
/// まとめ書き（変更から少し待って書く）はバックグラウンドのスレッドで、終了時の書き出しはメインスレッドで
/// [`Writer::write_pending`] を呼ぶ。待っている内容を取り出すところからファイルを置き換えるところまでを
/// 1 つのロックの中で行うので、2 つが重なっても、古い内容が新しい内容の後に書かれることはない。
#[derive(Debug)]
pub struct Writer {
    dir: PathBuf,
    /// 次に書く内容。渡すたびに差し替え、書いたら空にする。
    pending: Mutex<Option<String>>,
    /// 書き出しの間だけ持つ。
    writing: Mutex<()>,
}

impl Writer {
    #[must_use]
    pub const fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            pending: Mutex::new(None),
            writing: Mutex::new(()),
        }
    }

    /// 書く内容を差し替える（まだ書かない）。
    pub fn submit(&self, json: String) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(json);
    }

    /// 待っている内容があれば書く。書いたら `true`、待っている内容がなければ `false`。
    ///
    /// # Errors
    /// 書けなかったときは [`save`] のエラーを返す。書けなかった内容は、新しい内容が来ていなければ戻し、
    /// 次の呼び出し（終了時など）でもう一度書く。
    pub fn write_pending(&self) -> io::Result<bool> {
        self.write_pending_with(save)
    }

    /// [`Writer::write_pending`] の本体。テストは `write` で書き出しの途中に止まり、重なり方を決めて確かめる。
    fn write_pending_with(
        &self,
        write: impl FnOnce(&Path, &str) -> io::Result<()>,
    ) -> io::Result<bool> {
        // 書き出しを 1 つずつにするため、ファイルを置き換え終えるまで持つ（取り出してから書くまでの間に、
        // ほかの呼び出しが新しい内容を先に書いてしまわないように）。
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(json) = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return Ok(false);
        };
        if let Err(error) = write(&self.dir, &json) {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(json);
            return Err(error);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::session::{Session, ViewMode};
    use crate::test_support::TempDir;
    use crate::text::Eol;

    /// electron-store が既定値で書く config.json（app/main/main.ts の defaults を
    /// `JSON.stringify(value, undefined, '\t')` で書いたもの。末尾に改行がない）。
    const ELECTRON_DEFAULT: &str = "{
\t\"theme\": \"auto\",
\t\"accentColor\": \"blue\",
\t\"defaultOptions\": {
\t\t\"ignoreWhitespace\": false,
\t\t\"normalizeEOL\": true,
\t\t\"viewMode\": \"side-by-side\",
\t\t\"compactMode\": false,
\t\t\"wordWrap\": false,
\t\t\"tabSize\": 4,
\t\t\"fontSize\": 14,
\t\t\"insertSpaces\": true,
\t\t\"diffAlgorithm\": \"advanced\",
\t\t\"hideUnchangedRegions\": false,
\t\t\"renderWhitespace\": \"all\"
\t},
\t\"defaultLanguage\": \"plaintext\",
\t\"defaultEOL\": \"auto\",
\t\"shortcuts\": {},
\t\"clipboardHistorySize\": 50,
\t\"clipboardHistoryTTL\": 86400000,
\t\"autoUpdate\": true,
\t\"crashReport\": false,
\t\"devMode\": false
}";

    fn write_config(dir: &TempDir, contents: &[u8]) {
        fs::write(dir.path().join(FILE_NAME), contents).expect("config.json を書ける");
    }

    fn read_config(dir: &TempDir) -> Vec<u8> {
        fs::read(dir.path().join(FILE_NAME)).expect("config.json を読める")
    }

    fn keys(map: &Map<String, Value>) -> Vec<&str> {
        map.keys().map(String::as_str).collect()
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new("settings-missing");
        let (settings, status) = load(dir.path());
        assert_matches!(status, LoadStatus::Missing);
        assert_eq!(settings, Settings::default(), "ファイルがなければ既定値");
    }

    #[test]
    fn writes_in_the_electron_store_format() {
        let dir = TempDir::new("settings-format");
        write_config(&dir, ELECTRON_DEFAULT.as_bytes());
        let (settings, status) = load(dir.path());
        assert_matches!(status, LoadStatus::Read { invalid_keys } if invalid_keys.is_empty());
        // 現行の設定画面が保存のたびに書く 2 項目（renderer の INITIAL_DEFAULT_OPTIONS）が末尾に足される
        // ほかは、読んだとおりの順と書式で書き戻す。
        let expected = ELECTRON_DEFAULT.replace(
            "\t\t\"renderWhitespace\": \"all\"\n",
            "\t\t\"renderWhitespace\": \"all\",
\t\t\"renderControlCharacters\": true,
\t\t\"unicodeHighlight\": {
\t\t\t\"invisibleCharacters\": true,
\t\t\t\"ambiguousCharacters\": true,
\t\t\t\"nonBasicASCII\": false,
\t\t\t\"includeComments\": true,
\t\t\t\"includeStrings\": true
\t\t}
",
        );
        assert_eq!(
            settings.to_json(),
            expected,
            "タブで字下げし、末尾に改行を付けない"
        );
    }

    #[test]
    fn keeps_key_order_and_unknown_keys() {
        let dir = TempDir::new("settings-order");
        write_config(
            &dir,
            br#"{"zzz": [1, {"a": null}], "defaultOptions": {"custom": true, "fontSize": 16, "normalizeEOL": false, "diffAlgorithm": "legacy"}, "theme": "dark", "accentColor": "green", "shortcuts": {"x": "y"}}"#,
        );
        let (mut settings, _) = load(dir.path());
        assert_eq!(settings.theme, Theme::Dark, "theme を読む");
        assert_eq!(settings.options.font_size, 16, "fontSize を読む");
        settings.theme = Theme::Light;
        let written: Map<String, Value> =
            serde_json::from_str(&settings.to_json()).expect("書いた JSON を読める");
        assert_eq!(
            keys(&written),
            [
                "zzz",
                "defaultOptions",
                "theme",
                "accentColor",
                "shortcuts",
                "defaultLanguage",
                "defaultEOL",
                "clipboardHistorySize",
                "clipboardHistoryTTL",
                "autoUpdate",
                "crashReport",
                "devMode",
            ],
            "あったキーは元の位置に、なかったキーは既定値の順で末尾に"
        );
        assert_eq!(
            written["zzz"],
            serde_json::json!([1, {"a": null}]),
            "未知のキーを残す"
        );
        assert_eq!(written["theme"], "light", "変えた値を書く");
        assert_eq!(
            written["accentColor"], "green",
            "保持だけのキーは読んだ値のまま"
        );
        assert_eq!(
            written["shortcuts"],
            serde_json::json!({"x": "y"}),
            "保持だけのキーは読んだ値のまま"
        );
        let options = written["defaultOptions"]
            .as_object()
            .expect("defaultOptions はオブジェクト");
        assert_eq!(
            keys(options)[..4],
            ["custom", "fontSize", "normalizeEOL", "diffAlgorithm"],
            "defaultOptions の中も順を保つ"
        );
        assert_eq!(options["custom"], true, "defaultOptions の未知のキーを残す");
        assert_eq!(
            options["normalizeEOL"], false,
            "保持だけの項目は読んだ値のまま"
        );
        assert_eq!(
            options["diffAlgorithm"], "legacy",
            "保持だけの項目は読んだ値のまま"
        );
    }

    #[test]
    fn replaces_only_invalid_items_with_defaults() {
        let dir = TempDir::new("settings-invalid");
        let contents = br#"{"theme": "blue", "defaultOptions": {"tabSize": 3, "fontSize": 13, "wordWrap": true, "viewMode": "unified", "unicodeHighlight": {"nonBasicASCII": "yes", "invisibleCharacters": false}}, "defaultLanguage": "cobol", "defaultEOL": "LF", "autoUpdate": "no"}"#;
        write_config(&dir, contents);
        let (settings, status) = load(dir.path());
        let LoadStatus::Read { invalid_keys } = status else {
            panic!("読めたファイルは Read になる: {status:?}");
        };
        assert_eq!(
            invalid_keys,
            [
                "theme",
                "defaultOptions.tabSize",
                "defaultOptions.fontSize",
                "defaultOptions.unicodeHighlight.nonBasicASCII",
                "defaultLanguage",
                "autoUpdate",
            ],
            "型か範囲が不正な項目を、読んだ順に挙げる"
        );
        let defaults = Settings::default();
        assert_eq!(settings.theme, defaults.theme, "不正な theme は既定値");
        assert_eq!(settings.options.tab_size, 4, "選択肢にないタブ幅は既定値");
        assert_eq!(settings.options.font_size, 14, "奇数の文字の大きさは既定値");
        assert!(settings.options.word_wrap, "正しい項目は読む");
        assert_eq!(
            settings.options.view_mode,
            ViewMode::Unified,
            "正しい項目は読む"
        );
        assert!(
            !settings.options.unicode_highlight.non_basic_ascii,
            "不正な項目は既定値"
        );
        assert!(
            !settings.options.unicode_highlight.invisible_characters,
            "正しい項目は読む"
        );
        assert_eq!(settings.default_language, None, "知らない言語は既定値");
        assert_eq!(settings.default_eol, DefaultEol::Lf, "正しい項目は読む");
        assert!(settings.auto_update, "不正な項目は既定値");
        assert_eq!(read_config(&dir), contents, "読むだけでは書き換えない");
    }

    #[test]
    fn reads_every_item_the_app_uses() {
        let dir = TempDir::new("settings-every-item");
        write_config(
            &dir,
            br#"{"theme": "light", "defaultOptions": {"ignoreWhitespace": true, "viewMode": "unified", "compactMode": true, "wordWrap": true, "tabSize": 8, "fontSize": 36, "insertSpaces": false, "hideUnchangedRegions": true, "renderWhitespace": "trailing", "renderControlCharacters": false, "unicodeHighlight": {"invisibleCharacters": false, "ambiguousCharacters": false, "nonBasicASCII": true, "includeComments": false, "includeStrings": false}}, "defaultLanguage": "rust", "defaultEOL": "CRLF", "autoUpdate": false, "devMode": true}"#,
        );
        let (settings, status) = load(dir.path());
        assert_matches!(status, LoadStatus::Read { invalid_keys } if invalid_keys.is_empty());
        let expected = Options {
            ignore_whitespace: true,
            view_mode: ViewMode::Unified,
            compact: true,
            word_wrap: true,
            tab_size: 8,
            font_size: 36,
            insert_spaces: false,
            hide_unchanged_regions: true,
            render_whitespace: RenderWhitespace::Trailing,
            render_control_characters: false,
            unicode_highlight: UnicodeHighlight {
                invisible_characters: false,
                ambiguous_characters: false,
                non_basic_ascii: true,
                include_comments: false,
                include_strings: false,
            },
        };
        assert_eq!(settings.options, expected, "defaultOptions の全項目");
        assert_eq!(settings.theme, Theme::Light, "theme");
        assert_eq!(
            settings.default_language,
            Some(Language::Rust),
            "defaultLanguage"
        );
        assert_eq!(settings.default_eol, DefaultEol::Crlf, "defaultEOL");
        assert!(!settings.auto_update, "autoUpdate");
        assert!(settings.dev_mode, "devMode");
    }

    #[test]
    fn missing_items_take_the_defaults() {
        let dir = TempDir::new("settings-missing-items");
        write_config(&dir, br#"{"theme": "dark"}"#);
        let (settings, status) = load(dir.path());
        assert_matches!(
            status,
            LoadStatus::Read { invalid_keys } if invalid_keys.is_empty(),
            "ない項目は不正ではない"
        );
        let defaults = Settings::default();
        assert_eq!(settings.theme, Theme::Dark, "ある項目は読む");
        assert_eq!(settings.options, defaults.options, "defaultOptions");
        assert_eq!(settings.default_language, None, "defaultLanguage");
        assert_eq!(settings.default_eol, DefaultEol::Auto, "defaultEOL");
        assert!(settings.auto_update, "autoUpdate");
        assert!(!settings.dev_mode, "devMode がなければ false");
    }

    #[test]
    fn reads_and_writes_every_theme() {
        let dir = TempDir::new("settings-theme");
        for (id, theme) in [
            ("auto", Theme::Auto),
            ("light", Theme::Light),
            ("dark", Theme::Dark),
        ] {
            write_config(&dir, format!(r#"{{"theme": "{id}"}}"#).as_bytes());
            let (settings, status) = load(dir.path());
            assert_matches!(
                status,
                LoadStatus::Read { invalid_keys } if invalid_keys.is_empty(),
                "{id} は正しい値"
            );
            assert_eq!(settings.theme, theme, "{id}");
            let written: Map<String, Value> =
                serde_json::from_str(&settings.to_json()).expect("書いた JSON を読める");
            assert_eq!(written["theme"], id, "読んだ ID のまま書く");
        }
    }

    #[test]
    fn reads_and_writes_every_language_of_the_current_app() {
        // 現行の言語の一覧（app/shared/constants.ts の SUPPORTED_LANGUAGES）の ID。
        let current_ids = [
            "plaintext",
            "javascript",
            "typescript",
            "python",
            "java",
            "csharp",
            "cpp",
            "c",
            "go",
            "rust",
            "php",
            "ruby",
            "swift",
            "kotlin",
            "html",
            "css",
            "scss",
            "json",
            "xml",
            "yaml",
            "markdown",
            "sql",
            "shell",
        ];
        let dir = TempDir::new("settings-language");
        for id in current_ids {
            write_config(&dir, format!(r#"{{"defaultLanguage": "{id}"}}"#).as_bytes());
            let (settings, status) = load(dir.path());
            assert_matches!(
                status,
                LoadStatus::Read { invalid_keys } if invalid_keys.is_empty(),
                "{id} は正しい値"
            );
            let expected = (id != "plaintext").then(|| {
                Language::ALL
                    .into_iter()
                    .find(|language| language.id() == id)
                    .expect("現行の言語はハイライトできる")
            });
            assert_eq!(
                settings.session_defaults().language,
                expected,
                "{id} で開く"
            );
            let written: Map<String, Value> =
                serde_json::from_str(&settings.to_json()).expect("書いた JSON を読める");
            assert_eq!(written["defaultLanguage"], id, "読んだ ID のまま書く");
        }
    }

    #[test]
    fn backs_up_an_unparsable_file_and_leaves_it_alone() {
        for contents in [&b"{ not json"[..], b"[1, 2]", b"\xff\xfe"] {
            let dir = TempDir::new("settings-unparsable");
            write_config(&dir, contents);
            let (settings, status) = load(dir.path());
            assert_matches!(
                status,
                LoadStatus::Unusable {
                    reason: Unusable::NotJsonObject,
                    backup: Ok(())
                },
                "JSON のオブジェクトでなければ使わない"
            );
            assert_eq!(settings, Settings::default(), "既定値で起動する");
            assert_eq!(
                fs::read(dir.path().join(BACKUP_FILE_NAME)).expect(".bak を読める"),
                contents,
                ".bak に同じ中身を写す"
            );
            assert_eq!(read_config(&dir), contents, "元のファイルは書き換えない");
        }
    }

    #[test]
    fn does_not_read_a_file_over_the_size_limit() {
        let dir = TempDir::new("settings-large");
        let padding = "x".repeat(usize::try_from(MAX_FILE_BYTES).expect("1 MiB は usize に入る"));
        let contents = format!(r#"{{"theme": "dark", "pad": "{padding}"}}"#);
        write_config(&dir, contents.as_bytes());
        let (settings, status) = load(dir.path());
        assert_matches!(
            status,
            LoadStatus::Unusable {
                reason: Unusable::TooLarge,
                backup: Ok(())
            },
            "上限を超えたら読まない"
        );
        assert_eq!(settings.theme, Theme::Auto, "中身は使わない");
        assert_eq!(
            fs::read(dir.path().join(BACKUP_FILE_NAME)).expect(".bak を読める"),
            contents.as_bytes(),
            ".bak に同じ中身を写す"
        );
        assert_eq!(
            read_config(&dir),
            contents.as_bytes(),
            "元のファイルは書き換えない"
        );
    }

    #[test]
    fn does_not_follow_a_symlinked_config() {
        let dir = TempDir::new("settings-symlink");
        let outside = dir.path().join("outside.json");
        fs::write(&outside, r#"{"theme": "dark"}"#).expect("リンク先を書ける");
        symlink(&outside, dir.path().join(FILE_NAME)).expect("シンボリックリンクを作れる");
        let (mut settings, status) = load(dir.path());
        assert_matches!(status, LoadStatus::Symlink);
        assert_eq!(settings.theme, Theme::Auto, "リンク先を読まない");
        settings.theme = Theme::Light;
        save(dir.path(), &settings.to_json()).expect("書ける");
        assert_eq!(
            fs::read_to_string(&outside).expect("リンク先を読める"),
            r#"{"theme": "dark"}"#,
            "リンク先に書かない"
        );
        assert!(
            fs::symlink_metadata(dir.path().join(FILE_NAME))
                .expect("config.json がある")
                .is_file(),
            "リンク自体を通常のファイルに置き換える"
        );
    }

    #[test]
    fn does_not_follow_a_symlinked_backup() {
        let dir = TempDir::new("settings-backup-symlink");
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "keep").expect("リンク先を書ける");
        symlink(&outside, dir.path().join(BACKUP_FILE_NAME)).expect("シンボリックリンクを作れる");
        write_config(&dir, b"{ not json");
        let (_, status) = load(dir.path());
        assert_matches!(status, LoadStatus::Unusable { backup: Ok(()), .. });
        assert_eq!(
            fs::read_to_string(&outside).expect("リンク先を読める"),
            "keep",
            "リンク先に書かない"
        );
        assert!(
            fs::symlink_metadata(dir.path().join(BACKUP_FILE_NAME))
                .expect(".bak がある")
                .is_file(),
            ".bak のリンク自体を置き換える"
        );
    }

    #[test]
    fn saves_only_the_owner_can_read() {
        let base = TempDir::new("settings-save");
        let dir = base.path().join("SnipDiff");
        let mut settings = Settings::default();
        settings.options.font_size = 20;
        let json = settings.to_json();
        save(&dir, &json).expect("ディレクトリを作って書ける");
        let path = dir.join(FILE_NAME);
        assert_eq!(
            fs::read_to_string(&path).expect("書いたファイルを読める"),
            json,
            "渡した内容を書く"
        );
        let mode = fs::metadata(&path)
            .expect("メタデータを読める")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "持ち主だけが読み書きできる");
        let names: Vec<_> = fs::read_dir(&dir)
            .expect("ディレクトリを読める")
            .map(|entry| entry.expect("項目を読める").file_name())
            .collect();
        assert_eq!(names, [FILE_NAME], "一時ファイルを残さない");
        let (reloaded, _) = load(&dir);
        assert_eq!(reloaded.options.font_size, 20, "書いた設定を読める");
    }

    #[test]
    fn reset_changes_only_the_keys_of_the_tab() {
        let dir = TempDir::new("settings-reset");
        write_config(
            &dir,
            br#"{"theme": "dark", "accentColor": "green", "defaultOptions": {"fontSize": 20, "normalizeEOL": false, "diffAlgorithm": "legacy", "custom": 1}, "defaultLanguage": "javascript", "defaultEOL": "CRLF", "shortcuts": {"x": "y"}, "clipboardHistorySize": 5, "autoUpdate": false, "devMode": true, "extra": "keep"}"#,
        );
        let (mut settings, _) = load(dir.path());

        settings.reset(ResetScope::General);
        assert_eq!(settings.theme, Theme::Auto, "一般タブは theme を戻す");
        assert!(settings.auto_update, "一般タブは autoUpdate を true に戻す");
        assert_eq!(
            settings.options.font_size, 20,
            "一般タブはほかのタブの項目を変えない"
        );
        assert!(settings.dev_mode, "一般タブはほかのタブの項目を変えない");

        settings.reset(ResetScope::Defaults);
        assert_eq!(
            settings.options,
            Options::default(),
            "デフォルトタブは defaultOptions を戻す"
        );
        assert_eq!(
            settings.default_language, None,
            "デフォルトタブは defaultLanguage を戻す"
        );
        assert_eq!(
            settings.default_eol,
            DefaultEol::Auto,
            "デフォルトタブは defaultEOL を戻す"
        );
        assert!(
            settings.dev_mode,
            "デフォルトタブはほかのタブの項目を変えない"
        );

        settings.reset(ResetScope::Developer);
        assert!(!settings.dev_mode, "開発者向けタブは devMode を戻す");

        let written: Map<String, Value> =
            serde_json::from_str(&settings.to_json()).expect("書いた JSON を読める");
        assert_eq!(
            written["defaultOptions"]["normalizeEOL"], true,
            "現行と同じく defaultOptions は丸ごと戻す"
        );
        assert_eq!(
            written["defaultOptions"]["diffAlgorithm"], "advanced",
            "現行と同じく defaultOptions は丸ごと戻す"
        );
        assert_eq!(
            written["defaultOptions"]["custom"], 1,
            "defaultOptions の未知のキーは残す"
        );
        assert_eq!(written["accentColor"], "green", "accentColor は戻さない");
        assert_eq!(
            written["shortcuts"],
            serde_json::json!({"x": "y"}),
            "未使用のキーは戻さない"
        );
        assert_eq!(written["clipboardHistorySize"], 5, "未使用のキーは戻さない");
        assert_eq!(written["extra"], "keep", "未知のキーは戻さない");
    }

    #[test]
    fn resetting_the_defaults_tab_also_resets_the_current_session() {
        let mut settings = Settings::default();
        let mut session = Session::new(&settings.session_defaults());
        for change in [
            Change::FontSize(36),
            Change::Compact(true),
            Change::Language(Some(Language::JavaScript)),
            Change::Eol(DefaultEol::Crlf),
        ] {
            change_both(&mut settings, &mut session, change);
        }
        // ツールバーで変えた今の比較だけの値も、既定値の項目なので戻る。
        drop(session.apply(Command::SetWordWrap(true)));

        for scope in [ResetScope::General, ResetScope::Developer] {
            assert_eq!(
                settings.reset(scope),
                [],
                "{scope:?} はセッションの項目ではない"
            );
        }
        for command in settings.reset(ResetScope::Defaults) {
            drop(session.apply(command));
        }
        assert_eq!(*session.options(), Options::default(), "今の比較の表示");
        assert_eq!(session.language(), None, "今の比較の言語");
        // 既定の Auto は、変えたときと同じく今の改行コードを変えない（テキストは LF で持つので、
        // 検出し直せない）。
        for side in [Side::Original, Side::Modified] {
            assert_eq!(session.eol(side), Eol::Crlf, "{side:?} の改行コード");
        }
    }

    /// 設定に `change` を入れ、返したコマンドを今のセッションに通す。
    fn change_both(settings: &mut Settings, session: &mut Session, change: Change) -> usize {
        let commands = settings.change(change);
        for &command in &commands {
            drop(session.apply(command));
        }
        commands.len()
    }

    #[test]
    fn a_changed_default_also_applies_to_the_current_session() {
        let mut settings = Settings::default();
        let mut session = Session::new(&settings.session_defaults());
        for change in [
            Change::FontSize(36),
            Change::TabSize(8),
            Change::InsertSpaces(false),
            Change::RenderWhitespace(RenderWhitespace::Trailing),
            Change::ViewMode(ViewMode::Unified),
            Change::Compact(true),
            Change::Language(Some(Language::JavaScript)),
            Change::Eol(DefaultEol::Crlf),
        ] {
            assert_ne!(
                change_both(&mut settings, &mut session, change),
                0,
                "{change:?} は今のセッションにも及ぶ"
            );
        }
        let options = session.options();
        assert_eq!(options.font_size, 36, "文字の大きさ");
        assert_eq!(options.tab_size, 8, "タブ幅");
        assert!(!options.insert_spaces, "インデントの方式");
        assert_eq!(
            options.render_whitespace,
            RenderWhitespace::Trailing,
            "空白の表示"
        );
        assert_eq!(options.view_mode, ViewMode::Unified, "比較の方式");
        assert!(options.compact, "Compact");
        assert_eq!(session.language(), Some(Language::JavaScript), "言語");
        for side in [Side::Original, Side::Modified] {
            assert_eq!(session.eol(side), Eol::Crlf, "{side:?} の改行コード");
        }
        assert_eq!(
            settings.session_defaults(),
            Defaults {
                options: *options,
                language: Some(Language::JavaScript),
                eol: DefaultEol::Crlf,
            },
            "設定にも同じ値が入る"
        );
        let written: Map<String, Value> =
            serde_json::from_str(&settings.to_json()).expect("書いた JSON を読める");
        assert_eq!(written["defaultOptions"]["fontSize"], 36, "書き出しに入る");
        assert_eq!(written["defaultLanguage"], "javascript", "書き出しに入る");
        assert_eq!(written["defaultEOL"], "CRLF", "書き出しに入る");
    }

    #[test]
    fn auto_eol_keeps_the_current_eol() {
        let mut settings = Settings {
            default_eol: DefaultEol::Lf,
            ..Settings::default()
        };
        let mut session = Session::new(&settings.session_defaults());
        drop(session.apply(Command::SetEol(Side::Original, Eol::Crlf)));
        assert_eq!(
            change_both(&mut settings, &mut session, Change::Eol(DefaultEol::Auto)),
            0,
            "Auto は今の改行コードを変えない"
        );
        assert_eq!(settings.default_eol, DefaultEol::Auto, "設定には入る");
        assert_eq!(session.eol(Side::Original), Eol::Crlf, "左は CRLF のまま");
        assert_eq!(session.eol(Side::Modified), Eol::Lf, "右は LF のまま");
    }

    #[test]
    fn app_wide_changes_do_not_touch_the_session() {
        let mut settings = Settings::default();
        for change in [
            Change::Theme(Theme::Dark),
            Change::AutoUpdate(false),
            Change::DevMode(true),
        ] {
            assert_eq!(
                settings.change(change),
                [],
                "{change:?} はセッションの項目ではない"
            );
        }
        assert_eq!(settings.theme, Theme::Dark, "外観");
        assert!(!settings.auto_update, "自動更新");
        assert!(settings.dev_mode, "開発者モード");
        assert_eq!(
            settings.session_defaults(),
            Defaults::default(),
            "既定値は変わらない"
        );
    }

    #[test]
    fn sizes_outside_the_choices_are_ignored() {
        let mut settings = Settings::default();
        for change in [
            Change::FontSize(11),
            Change::FontSize(8),
            Change::FontSize(38),
            Change::TabSize(3),
        ] {
            assert_eq!(settings.change(change), [], "{change:?} は無視する");
        }
        assert_eq!(
            settings,
            Settings::default(),
            "設定ファイルに書く値を変えない"
        );
    }

    #[test]
    fn writer_does_not_let_an_older_write_land_last() {
        // まとめ書き（バックグラウンド）が古い内容を取り出して書いている途中で、終了時の書き出しが新しい
        // 内容を書こうとする。終了時の書き出しは、まとめ書きが終わるまで待ってから新しい内容を書く。
        let dir = TempDir::new("settings-writer-race");
        let writer = Arc::new(Writer::new(dir.path().to_owned()));
        writer.submit("old".to_owned());
        let (taken_tx, taken_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel::<()>();
        let background = Arc::clone(&writer);
        let debounced = thread::Builder::new()
            .spawn(move || {
                background.write_pending_with(|dir, json| {
                    taken_tx.send(()).expect("取り出したことを知らせられる");
                    resume_rx.recv().expect("続ける合図を受け取れる");
                    save(dir, json)
                })
            })
            .expect("スレッドを作れる");
        taken_rx.recv().expect("まとめ書きが古い内容を取り出す");
        writer.submit("new".to_owned());
        let (exited_tx, exited_rx) = mpsc::channel();
        let exiting = Arc::clone(&writer);
        let exit = thread::Builder::new()
            .spawn(move || {
                let written = exiting.write_pending();
                exited_tx.send(()).expect("終えたことを知らせられる");
                written
            })
            .expect("スレッドを作れる");
        // 待たずに書く作りなら、終了時の書き出しはここで終わり、その後にまとめ書きが古い内容で上書きする。
        let exit_finished_first = exited_rx.recv_timeout(Duration::from_millis(200)).is_ok();
        resume_tx.send(()).expect("まとめ書きに続ける合図を送れる");
        let debounced_written = debounced
            .join()
            .expect("まとめ書きのスレッドが panic しない");
        let exit_written = exit
            .join()
            .expect("終了時の書き出しのスレッドが panic しない");
        assert!(
            debounced_written.expect("まとめ書きで書ける"),
            "まとめ書きは古い内容を書く"
        );
        assert!(
            exit_written.expect("終了時に書ける"),
            "終了時の書き出しは新しい内容を書く"
        );
        assert!(
            !exit_finished_first,
            "終了時の書き出しは、まとめ書きが終わるまで待つ"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(FILE_NAME)).expect("書いたファイルを読める"),
            "new",
            "古い内容が後から書かれない"
        );
    }

    #[test]
    fn writer_retries_contents_it_could_not_write() {
        let base = TempDir::new("settings-writer-retry");
        let dir = base.path().join("SnipDiff");
        // ディレクトリの場所にファイルがあるので、書けない。
        fs::write(&dir, "").expect("ファイルを置ける");
        let writer = Writer::new(dir.clone());
        writer.submit("{}".to_owned());
        assert!(writer.write_pending().is_err(), "書けなければエラーを返す");
        fs::remove_file(&dir).expect("ファイルを消せる");
        assert!(
            writer.write_pending().expect("今度は書ける"),
            "書けなかった内容を次に書く"
        );
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("書いたファイルを読める"),
            "{}",
            "渡した内容を書く"
        );
        assert!(
            !writer.write_pending().expect("待っている内容がない"),
            "書いた内容は 2 度書かない"
        );
    }
}
