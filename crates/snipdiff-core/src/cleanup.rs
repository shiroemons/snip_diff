//! Electron 版の残りの後始末（設計書 13 章）。
//!
//! Electron 版から更新した利用者の `~/Library/Application Support/SnipDiff` には、Chromium のキャッシュや
//! ストレージが残る。Rust 版は使わないので、移行後の 1 回目と 2 回目の起動で消す（2 回目は、更新の直後に
//! 終了中の旧 Electron のプロセスが書き直した分を消すため）。どの起動で何を消すかは [`crate::migration`]
//! が決め、ここはファイルの削除だけを行う。AppKit に触らないので、バックグラウンドのスレッドから呼べる。
//!
//! 安全のための決まり:
//! - 消すのは、ディレクトリの直下の、一覧と完全に一致する名前だけ。名前を組み立てて消すと、大文字と小文字を
//!   区別しないファイルシステムで、一覧の「Cache」が「cache」にも当たるので、ディレクトリを読んで名前を比べる。
//! - ディレクトリ自体がシンボリックリンクなら何もしない（利用者が別の場所に置いたものかもしれない）。
//! - 一覧の名前がシンボリックリンクなら、リンク自体だけを消し、リンク先には触らない。ディレクトリの中の
//!   リンクも辿らない（`std::fs::remove_dir_all` はリンクを辿らない）。
//! - 1 つ消せなくても、ほかは消す。失敗は [`Report`] で返し、呼び出し側がログに残す。何度呼んでもよい。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `~/Library/Application Support/SnipDiff` の直下の、Electron 版（Chromium と electron-updater）の残り。
/// `config.json` とほかのファイルには触らない。`.updaterId` は electron-updater が置く利用者の識別子で、
/// Rust 版は使わない。
pub const APP_SUPPORT_LEFTOVERS: [&str; 26] = [
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "GPUPersistentCache",
    "Local Storage",
    "Session Storage",
    "blob_storage",
    "Cookies",
    "Cookies-journal",
    "DIPS",
    "DIPS-wal",
    "SharedStorage",
    "Shared Dictionary",
    "Trust Tokens",
    "Trust Tokens-journal",
    "Network Persistent State",
    "Local State",
    "Preferences",
    "declarative_performance_observer.db",
    "declarative_performance_observer.db-journal",
    "DevToolsActivePort",
    ".updaterId",
];

/// `~/Library/Caches` の直下の、Electron 版の更新（electron-updater と Squirrel）の残り。2 回目以降の起動で
/// 消す（1 回目は、Squirrel が更新を終えるのに使っているかもしれないため）。
pub const CACHE_LEFTOVERS: [&str; 2] = ["snipdiff-updater", "com.snipdiff.app.ShipIt"];

/// 片付けようとしたディレクトリの状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DirState {
    /// ディレクトリを読んで、一覧の名前を消した（消せなかった分は [`Report::failures`]）。
    #[default]
    Cleaned,
    /// ディレクトリがない。
    Missing,
    /// シンボリックリンクなので、何もしなかった。
    Symlink,
    /// ディレクトリでない。
    NotADirectory,
}

/// 消せなかった項目。
#[derive(Debug)]
pub struct Failure {
    pub path: PathBuf,
    pub error: io::Error,
}

/// 後始末の結果。
#[derive(Debug, Default)]
pub struct Report {
    pub dir: DirState,
    pub removed: Vec<PathBuf>,
    /// 消せなかった項目。ディレクトリを読めなかったときは、ディレクトリの場所が入る。
    pub failures: Vec<Failure>,
}

/// Electron 版の残りがあるか（Electron 版から更新した最初の起動かの判定に使う）。読むだけなので、
/// ディレクトリがシンボリックリンクでも辿って調べる。読めなければ `false`。
#[must_use]
pub fn has_electron_leftovers(app_support: &Path) -> bool {
    fs::read_dir(app_support).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            APP_SUPPORT_LEFTOVERS
                .iter()
                .any(|leftover| name == *leftover)
        })
    })
}

/// `dir` の直下の、`names` と完全に一致する名前の項目を消す。
#[must_use]
pub fn remove_leftovers(dir: &Path, names: &[&str]) -> Report {
    let mut report = Report::default();
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            report.dir = DirState::Symlink;
            return report;
        }
        Ok(metadata) if !metadata.is_dir() => {
            report.dir = DirState::NotADirectory;
            return report;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            report.dir = DirState::Missing;
            return report;
        }
        Err(error) => {
            report.failures.push(Failure {
                path: dir.to_owned(),
                error,
            });
            return report;
        }
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            report.failures.push(Failure {
                path: dir.to_owned(),
                error,
            });
            return report;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.failures.push(Failure {
                    path: dir.to_owned(),
                    error,
                });
                continue;
            }
        };
        let name = entry.file_name();
        if !names.iter().any(|leftover| name == *leftover) {
            continue;
        }
        let path = entry.path();
        match remove_entry(&path) {
            Ok(()) => report.removed.push(path),
            Err(error) => report.failures.push(Failure { path, error }),
        }
    }
    report
}

/// 1 つの項目を消す。シンボリックリンクは、指す先がディレクトリでもリンク自体だけを消す。
fn remove_entry(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::test_support::TempDir;

    fn touch(path: &Path) {
        fs::write(path, "x").expect("ファイルを置ける");
    }

    /// Electron 版の残りを置く。ディレクトリは中身を持たせ、ファイルはそのまま置く。
    fn plant_leftovers(dir: &Path) {
        for name in APP_SUPPORT_LEFTOVERS {
            let path = dir.join(name);
            if name.contains('.') || name.ends_with("-journal") || name.ends_with("-wal") {
                touch(&path);
            } else {
                fs::create_dir_all(path.join("nested")).expect("ディレクトリを置ける");
                touch(&path.join("nested").join("data"));
            }
        }
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .expect("ディレクトリを読める")
            .map(|entry| {
                entry
                    .expect("項目を読める")
                    .file_name()
                    .into_string()
                    .expect("名前は UTF-8")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn removes_only_the_exact_names() {
        let root = TempDir::new("cleanup-exact");
        let dir = root.path();
        plant_leftovers(dir);
        // 一覧に似た名前や、Rust 版も使うファイルは残す。
        let kept = [
            "config.json",
            "config.json.bak",
            "Cache2",
            "Local State.bak",
            "Preferences 2",
            "cache-old",
        ];
        for name in kept {
            touch(&dir.join(name));
        }
        let report = remove_leftovers(dir, &APP_SUPPORT_LEFTOVERS);
        assert_eq!(report.dir, DirState::Cleaned, "ディレクトリを片付けた");
        assert!(
            report.failures.is_empty(),
            "失敗はない: {:?}",
            report.failures
        );
        assert_eq!(
            report.removed.len(),
            APP_SUPPORT_LEFTOVERS.len(),
            "一覧の名前を全部消す"
        );
        let mut expected: Vec<_> = kept.iter().map(|name| (*name).to_owned()).collect();
        expected.sort();
        assert_eq!(names_in(dir), expected, "一覧にない名前は残す");
    }

    #[test]
    fn does_not_match_names_by_case() {
        // macOS の既定のファイルシステムは大文字と小文字を区別しない。名前を組み立てて消すと、
        // 一覧の「Cache」で「cache」も消えてしまう。
        let root = TempDir::new("cleanup-case");
        let dir = root.path();
        touch(&dir.join("cache"));
        touch(&dir.join("local state"));
        let report = remove_leftovers(dir, &APP_SUPPORT_LEFTOVERS);
        assert!(
            report.removed.is_empty(),
            "大文字と小文字が違う名前は消さない"
        );
        assert_eq!(names_in(dir), ["cache", "local state"], "残す");
    }

    #[test]
    fn removes_a_symlink_without_following_it() {
        let root = TempDir::new("cleanup-link");
        let dir = root.path().join("SnipDiff");
        let outside = root.path().join("outside");
        fs::create_dir(&dir).expect("ディレクトリを作れる");
        fs::create_dir(&outside).expect("ディレクトリを作れる");
        touch(&outside.join("precious"));
        symlink(&outside, dir.join("Cache")).expect("リンクを作れる");
        touch(&outside.join("file"));
        symlink(outside.join("file"), dir.join("Local State")).expect("リンクを作れる");
        // 消すディレクトリの中のリンクも辿らない。
        fs::create_dir(dir.join("GPUCache")).expect("ディレクトリを作れる");
        symlink(&outside, dir.join("GPUCache").join("inner")).expect("リンクを作れる");

        let report = remove_leftovers(&dir, &APP_SUPPORT_LEFTOVERS);
        assert!(
            report.failures.is_empty(),
            "失敗はない: {:?}",
            report.failures
        );
        assert!(names_in(&dir).is_empty(), "リンク自体は消す");
        assert_eq!(
            names_in(&outside),
            ["file", "precious"],
            "リンク先には触らない"
        );
    }

    #[test]
    fn does_nothing_when_the_directory_is_a_symlink() {
        let root = TempDir::new("cleanup-dir-link");
        let target = root.path().join("real");
        fs::create_dir(&target).expect("ディレクトリを作れる");
        plant_leftovers(&target);
        let dir = root.path().join("SnipDiff");
        symlink(&target, &dir).expect("リンクを作れる");
        let report = remove_leftovers(&dir, &APP_SUPPORT_LEFTOVERS);
        assert_eq!(
            report.dir,
            DirState::Symlink,
            "リンクのディレクトリは片付けない"
        );
        assert!(report.removed.is_empty(), "何も消さない");
        assert_eq!(
            names_in(&target).len(),
            APP_SUPPORT_LEFTOVERS.len(),
            "リンク先の残りはそのまま"
        );
    }

    #[test]
    fn reports_a_missing_directory() {
        let root = TempDir::new("cleanup-missing");
        let report = remove_leftovers(&root.path().join("SnipDiff"), &APP_SUPPORT_LEFTOVERS);
        assert_eq!(
            report.dir,
            DirState::Missing,
            "ないディレクトリは片付けない"
        );
        assert!(report.failures.is_empty(), "ないのは失敗ではない");
    }

    #[test]
    fn keeps_going_after_a_failure_and_can_run_again() {
        let root = TempDir::new("cleanup-failure");
        let dir = root.path();
        plant_leftovers(dir);
        // 中身を消せないディレクトリ（書き込みの権限がない）を 1 つ作る。
        let locked = dir.join("Cache").join("nested");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).expect("権限を変えられる");
        let report = remove_leftovers(dir, &APP_SUPPORT_LEFTOVERS);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("権限を戻せる");
        assert_eq!(
            report.failures.len(),
            1,
            "消せなかった 1 つだけを失敗にする"
        );
        assert_eq!(
            report.failures[0].path,
            dir.join("Cache"),
            "消せなかった項目の場所を残す"
        );
        assert_eq!(
            report.removed.len(),
            APP_SUPPORT_LEFTOVERS.len() - 1,
            "ほかは消す"
        );

        // 2 回目の起動でもう一度行う。消せなかった分だけを消し、ほかは何もしない。
        let again = remove_leftovers(dir, &APP_SUPPORT_LEFTOVERS);
        assert!(
            again.failures.is_empty(),
            "失敗はない: {:?}",
            again.failures
        );
        assert_eq!(again.removed, [dir.join("Cache")], "残っていた分だけを消す");
        assert!(names_in(dir).is_empty(), "全部消えた");
    }

    #[test]
    fn removes_the_updater_caches() {
        let root = TempDir::new("cleanup-caches");
        let dir = root.path();
        for name in CACHE_LEFTOVERS {
            fs::create_dir_all(dir.join(name).join("pending")).expect("ディレクトリを置ける");
        }
        // Rust 版や他のアプリのキャッシュは残す。
        fs::create_dir(dir.join("com.snipdiff.app")).expect("ディレクトリを置ける");
        fs::create_dir(dir.join("com.example.other")).expect("ディレクトリを置ける");
        let report = remove_leftovers(dir, &CACHE_LEFTOVERS);
        assert!(
            report.failures.is_empty(),
            "失敗はない: {:?}",
            report.failures
        );
        assert_eq!(
            names_in(dir),
            ["com.example.other", "com.snipdiff.app"],
            "一覧の名前だけを消す"
        );
    }

    #[test]
    fn detects_electron_leftovers() {
        let root = TempDir::new("cleanup-detect");
        let dir = root.path();
        touch(&dir.join("config.json"));
        assert!(
            !has_electron_leftovers(dir),
            "設定ファイルだけなら移行ではない"
        );
        touch(&dir.join("Local State"));
        assert!(has_electron_leftovers(dir), "Electron 版の残りがあれば移行");
        assert!(
            !has_electron_leftovers(&dir.join("missing")),
            "ディレクトリがなければ移行ではない"
        );
    }
}
