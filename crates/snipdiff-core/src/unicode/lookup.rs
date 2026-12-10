//! 生成した表（tables.rs）を引く。
//!
//! 検出は 1 文字ずつ表を引くので、BMP の文字は起動後に 1 度だけ作るビットの表（1 つ 8 KiB）で引く。
//! 日本語の文書では、ほぼすべての単位が ASCII 以外になり、二分探索では 2 万行で数千万回の比較になるため。
//! BMP の外の文字は少ないので、元の表を二分探索する。

use std::sync::LazyLock;

use super::tables;

const BMP_LEN: usize = 0x1_0000;

/// 文字の集合。BMP はビットの表、BMP の外は元の表（閉区間の範囲か、組の左側を平らに並べたもの）で引く。
struct CodePointSet {
    bmp: Box<[u64]>,
    table: &'static [u32],
    shape: Shape,
}

#[derive(Clone, Copy)]
enum Shape {
    /// （始まり, 終わり）の閉区間。
    Ranges,
    /// （文字, 値）の組。文字の昇順。
    Keys,
}

impl CodePointSet {
    fn new(table: &'static [u32], shape: Shape) -> Self {
        let mut bmp = vec![0u64; BMP_LEN / 64].into_boxed_slice();
        for &[first, second] in pairs(table) {
            let last = match shape {
                Shape::Ranges => second,
                Shape::Keys => first,
            };
            for code_point in first..=last.min(0xFFFF) {
                let code_point = code_point as usize;
                bmp[code_point / 64] |= 1 << (code_point % 64);
            }
        }
        Self { bmp, table, shape }
    }

    fn contains(&self, code_point: u32) -> bool {
        if let Ok(unit) = u16::try_from(code_point) {
            let unit = usize::from(unit);
            return self.bmp[unit / 64] & (1 << (unit % 64)) != 0;
        }
        let pairs = pairs(self.table);
        match self.shape {
            Shape::Ranges => {
                let i = pairs.partition_point(|&[_, last]| last < code_point);
                pairs.get(i).is_some_and(|&[first, _]| first <= code_point)
            }
            Shape::Keys => pairs
                .binary_search_by_key(&code_point, |&[key, _]| key)
                .is_ok(),
        }
    }
}

/// 平らに並べた表を組にする。生成した表は必ず偶数の長さ（テストで確かめる）。
pub(super) fn pairs(table: &'static [u32]) -> &'static [[u32; 2]] {
    let (pairs, rest) = table.as_chunks::<2>();
    debug_assert!(rest.is_empty(), "表の長さが奇数");
    pairs
}

static MONACO_INVISIBLE: LazyLock<CodePointSet> =
    LazyLock::new(|| CodePointSet::new(tables::MONACO_INVISIBLE, Shape::Ranges));
static UCD_INVISIBLE: LazyLock<CodePointSet> =
    LazyLock::new(|| CodePointSet::new(tables::UCD_INVISIBLE, Shape::Ranges));
static AMBIGUOUS: LazyLock<CodePointSet> =
    LazyLock::new(|| CodePointSet::new(tables::AMBIGUOUS, Shape::Keys));

/// 不可視文字の表の選び方。製品は UCD の属性を足した表を使う。Monaco の表だけの判定は、移植の正しさを
/// Monaco そのままの出力（フィクスチャの monaco）と比べるために残す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InvisibleTable {
    #[cfg(test)]
    Monaco,
    MonacoAndUcd,
}

impl InvisibleTable {
    /// Monaco の `InvisibleCharacters.isInvisibleCharacter`（に UCD の属性を足したもの）。
    pub(super) fn contains(self, code_point: u32) -> bool {
        MONACO_INVISIBLE.contains(code_point)
            || (self == Self::MonacoAndUcd && UCD_INVISIBLE.contains(code_point))
    }
}

/// Monaco の `AmbiguousCharacters.isAmbiguous`（ロケール ja）。
pub(super) fn is_ambiguous(code_point: u32) -> bool {
    AMBIGUOUS.contains(code_point)
}

/// 取り違えやすい文字（Monaco の `getPrimaryConfusable`）。
pub(super) fn confusable_with(code_point: u32) -> Option<u32> {
    let pairs = pairs(tables::AMBIGUOUS);
    pairs
        .binary_search_by_key(&code_point, |&[key, _]| key)
        .ok()
        .map(|i| pairs[i][1])
}

/// 文字の名前（UnicodeData.txt）。表にあるのは検出しうる文字（不可視・紛らわしい・制御文字）だけ。
pub(super) fn name(code_point: u32) -> Option<&'static str> {
    let ends = pairs(tables::NAME_ENDS);
    let i = ends
        .binary_search_by_key(&code_point, |&[key, _]| key)
        .ok()?;
    let start = i.checked_sub(1).map_or(0, |previous| ends[previous][1]);
    tables::NAMES.get(start as usize..ends[i][1] as usize)
}
