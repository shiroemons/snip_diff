//! テストだけで使う道具。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// テストごとの一時ディレクトリ。手放すと中身ごと消す。
///
/// 設定ファイルと後始末のテストで共通に使う。どちらも実物のファイルの種類（通常のファイル・
/// シンボリックリンク・ディレクトリ）と権限で振る舞いが変わるので、偽の層を挟まずに実物で確かめる。
#[derive(Debug)]
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    /// `label` は、失敗したときにどのテストのディレクトリかを見分けるための名前。
    pub(crate) fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "snipdiff-test-{}-{label}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("一時ディレクトリを作れる");
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "一時ディレクトリを消せなかった: {}: {error}",
                self.0.display()
            );
        }
    }
}
