//! 1 つの比較（セッション）の状態と、その遷移（設計書 2.1 節・2.2 節）。
//!
//! コマンド（貼り付けて置換、クリア、入替、表示の切り替え、設定の反映など）と今の状態から、次の状態と
//! GUI に頼むこと（[`Effect`]）を返す。入力のテキストの正本は GUI の側（`NSTextStorage`）なので、ここには
//! 持たず、テキストへの操作は `Effect` で頼む。統計は差分の結果から導くので持たない。
//!
//! 依頼は、コマンドの前後の状態を比べて作る。状態が変わらないコマンドは、テキストへの操作のほかは
//! 何も頼まない（同じ言語を選び直しても、ハイライトをやり直さない）。

use crate::diff::DiffOptions;
use crate::highlight::Language;
use crate::text::{Eol, EolCounts};
use crate::view::{Layout, RenderWhitespace, Side};

/// Monaco の差分エディタの既定の時間の上限（`maxComputationTime`）。上限に当たったら簡易表示にする。
pub const MAX_COMPUTATION_TIME_MS: u64 = 5_000;

/// 文字の大きさの範囲と刻み（現行の設定画面とステータスバーの選択肢: 10〜36 の偶数）。
pub const FONT_SIZE_MIN: u8 = 10;
pub const FONT_SIZE_MAX: u8 = 36;
pub const FONT_SIZE_STEP: u8 = 2;

/// 差分ビューの形（設定の `viewMode`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewMode {
    Unified,
    SideBySide,
}

/// 不可視・紛らわしい文字の検出（設定の `unicodeHighlight`。設計書 8 章）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "設定の unicodeHighlight の独立したオン・オフに 1 つずつ対応する"
)]
pub struct UnicodeHighlight {
    pub invisible_characters: bool,
    pub ambiguous_characters: bool,
    pub non_basic_ascii: bool,
    pub include_comments: bool,
    pub include_strings: bool,
}

/// セッションの表示と比較の設定（設定の `defaultOptions` と同じ項目）。
///
/// `normalizeEOL` と `diffAlgorithm` は意味が固定（改行の違いは無視、advanced）なので持たない
/// （設定ファイルには保持だけする。設計書 11 章）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "設定の defaultOptions の独立したオン・オフに 1 つずつ対応する"
)]
pub struct Options {
    /// 前後の空白を無視して比べる。
    pub ignore_whitespace: bool,
    pub view_mode: ViewMode,
    pub compact: bool,
    /// 入力ペインの折り返し。
    pub word_wrap: bool,
    pub tab_size: u8,
    pub font_size: u8,
    /// Tab キーで空白を入れる。
    pub insert_spaces: bool,
    /// 変更のない範囲を折りたたむ。
    pub hide_unchanged_regions: bool,
    pub render_whitespace: RenderWhitespace,
    pub render_control_characters: bool,
    pub unicode_highlight: UnicodeHighlight,
}

impl Default for Options {
    /// 現行の既定（`INITIAL_DEFAULT_OPTIONS`）。
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            view_mode: ViewMode::SideBySide,
            compact: false,
            word_wrap: false,
            tab_size: 4,
            font_size: 14,
            insert_spaces: true,
            hide_unchanged_regions: false,
            render_whitespace: RenderWhitespace::All,
            render_control_characters: true,
            unicode_highlight: UnicodeHighlight {
                invisible_characters: true,
                ambiguous_characters: true,
                non_basic_ascii: false,
                include_comments: true,
                include_strings: true,
            },
        }
    }
}

/// 設定の `defaultEOL`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultEol {
    /// 貼り付けた文字列の多い方に従う。新しいセッションは、まだ改行がないので LF。
    #[default]
    Auto,
    Lf,
    Crlf,
}

impl DefaultEol {
    /// 決まった改行コード。`Auto` は `None`。
    #[must_use]
    pub const fn fixed(self) -> Option<Eol> {
        match self {
            Self::Auto => None,
            Self::Lf => Some(Eol::Lf),
            Self::Crlf => Some(Eol::Crlf),
        }
    }
}

/// 設定の既定値のうち、セッションに及ぶもの（`defaultOptions`・`defaultLanguage`・`defaultEOL`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Defaults {
    pub options: Options,
    /// `None` は Plain Text。
    pub language: Option<Language>,
    pub eol: DefaultEol,
}

/// セッションへのコマンド。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// 片側の全文を、ペーストボードの文字列で置き換える（貼り付けボタンと「貼り付けて置換」）。
    ///
    /// `eols` は正規化する前の文字列の改行の数で、多い方をその側の改行コードにする（改行がなければ
    /// 変えない）。⌘V とドロップはテキストビューに任せてここを通さず、改行コードの設定を変えない
    /// （設計書 6 章の 7）。
    PasteReplace {
        side: Side,
        eols: EolCounts,
    },
    /// 片側を空にする（入力ペインの上のクリア）。改行コードは変えない。
    Clear(Side),
    /// 両側を空にする（メニューのクリア）。改行コードは変えない。
    ClearBoth,
    /// 左右を入れ替える。改行コードはテキストの持ち物なので、一緒に入れ替える。
    Swap,
    SetEol(Side, Eol),
    /// `None` は Plain Text。
    SetLanguage(Option<Language>),
    SetViewMode(ViewMode),
    SetCompact(bool),
    SetIgnoreWhitespace(bool),
    SetWordWrap(bool),
    /// 範囲の外の値は、範囲の端にする。
    SetFontSize(u8),
    /// 次に大きい選択肢にする（⌘+）。最大なら変えない。
    LargerFont,
    /// 次に小さい選択肢にする（⌘-）。最小なら変えない。
    SmallerFont,
    SetTabSize(u8),
    SetInsertSpaces(bool),
    SetRenderWhitespace(RenderWhitespace),
    SetRenderControlCharacters(bool),
    SetUnicodeHighlight(UnicodeHighlight),
    /// 設定の既定値を、今のセッションにも反映する（設計書 11 章）。`DefaultEol::Auto` は、左右の
    /// 改行コードを変えない（テキストは LF で持つので、検出し直せない。今の値が貼り付けのときの検出の結果）。
    ApplyDefaults(Defaults),
}

/// GUI に頼むこと。1 回のコマンドの依頼は、この並びの順に返す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Effect {
    /// その側の全文を、貼り付けた文字列（改行は LF にしたもの）で置き換える。
    ReplaceInput(Side),
    ClearInput(Side),
    SwapInputs,
    /// その側のコピー時の改行コードが変わった。
    EolChanged(Side),
    /// 差分の計算に効く設定が変わったので、今の入力で計算し直す（射影もやり直す）。テキストを変える
    /// 依頼の後の計算は、入力の変更の通知から送るので、ここでは頼まない。
    Recompute,
    /// Compact の有無だけが変わったので、Compact の文字範囲と射影を作り直す。差分の設定は変わって
    /// いないので、表示中の差分が今の入力のものなら、行の差分は計算し直さずに使い回す。
    Recompact,
    /// 表示の形か折りたたみが変わったので、表示中の差分から射影し直す（差分は計算し直さない）。
    Reproject,
    /// 言語が変わったので、ハイライトをやり直す。
    Rehighlight,
    /// 文字の大きさ・タブ幅・折り返し・制御文字の記号の表示が変わったので、レイアウトし直す。
    Relayout,
    /// 空白・制御文字・Unicode の印の描き方が変わったので、描き直す。
    Redraw,
}

/// 1 つの比較の状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    options: Options,
    language: Option<Language>,
    /// 左・右のコピー時の改行コード。
    eol: [Eol; 2],
}

const SIDES: [Side; 2] = [Side::Original, Side::Modified];

const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}

impl Session {
    /// 設定の既定値から、新しいセッションを作る。
    #[must_use]
    pub fn new(defaults: &Defaults) -> Self {
        Self {
            options: defaults.options,
            language: defaults.language,
            eol: [defaults.eol.fixed().unwrap_or(Eol::Lf); 2],
        }
    }

    #[must_use]
    pub const fn options(&self) -> &Options {
        &self.options
    }

    /// `None` は Plain Text。
    #[must_use]
    pub const fn language(&self) -> Option<Language> {
        self.language
    }

    /// その側のコピー時の改行コード。
    #[must_use]
    pub const fn eol(&self, side: Side) -> Eol {
        self.eol[slot(side)]
    }

    /// 差分ペインの形。
    #[must_use]
    pub const fn layout(&self) -> Layout {
        match self.options.view_mode {
            ViewMode::SideBySide => Layout::SideBySide,
            ViewMode::Unified => Layout::Unified,
        }
    }

    /// 変更のない範囲を折りたたむか。Compact は折りたたみを含む（現行の ComparisonPanel.tsx と同じ）。
    #[must_use]
    pub const fn folding(&self) -> bool {
        self.options.compact || self.options.hide_unchanged_regions
    }

    /// Compact で表示するか。
    #[must_use]
    pub const fn compact(&self) -> bool {
        self.options.compact
    }

    /// 差分のワーカーに渡す設定。
    #[must_use]
    pub const fn diff_options(&self) -> DiffOptions {
        DiffOptions {
            ignore_trim_whitespace: self.options.ignore_whitespace,
            max_computation_time_ms: MAX_COMPUTATION_TIME_MS,
            extend_to_subwords: false,
        }
    }

    /// コマンドを適用し、GUI に頼むことを返す。
    #[must_use = "依頼を実行しないと、画面が状態に追いつかない"]
    pub fn apply(&mut self, command: Command) -> Vec<Effect> {
        let before = self.clone();
        let mut effects = Vec::new();
        match command {
            Command::PasteReplace { side, eols } => {
                effects.push(Effect::ReplaceInput(side));
                if let Some(eol) = eols.majority() {
                    self.eol[slot(side)] = eol;
                }
            }
            Command::Clear(side) => effects.push(Effect::ClearInput(side)),
            Command::ClearBoth => effects.extend(SIDES.map(Effect::ClearInput)),
            Command::Swap => {
                effects.push(Effect::SwapInputs);
                self.eol.reverse();
            }
            Command::SetEol(side, eol) => self.eol[slot(side)] = eol,
            Command::SetLanguage(language) => self.language = language,
            Command::SetViewMode(view_mode) => self.options.view_mode = view_mode,
            Command::SetCompact(compact) => self.options.compact = compact,
            Command::SetIgnoreWhitespace(ignore) => self.options.ignore_whitespace = ignore,
            Command::SetWordWrap(wrap) => self.options.word_wrap = wrap,
            Command::SetFontSize(size) => {
                self.options.font_size = size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
            }
            Command::LargerFont => {
                let current = self.options.font_size;
                self.options.font_size = font_sizes()
                    .find(|&size| size > current)
                    .unwrap_or(FONT_SIZE_MAX);
            }
            Command::SmallerFont => {
                let current = self.options.font_size;
                self.options.font_size = font_sizes()
                    .rev()
                    .find(|&size| size < current)
                    .unwrap_or(FONT_SIZE_MIN);
            }
            Command::SetTabSize(size) => self.options.tab_size = size,
            Command::SetInsertSpaces(spaces) => self.options.insert_spaces = spaces,
            Command::SetRenderWhitespace(mode) => self.options.render_whitespace = mode,
            Command::SetRenderControlCharacters(on) => self.options.render_control_characters = on,
            Command::SetUnicodeHighlight(highlight) => self.options.unicode_highlight = highlight,
            Command::ApplyDefaults(defaults) => {
                self.options = defaults.options;
                self.language = defaults.language;
                if let Some(eol) = defaults.eol.fixed() {
                    self.eol = [eol; 2];
                }
            }
        }
        push_changes(&before, self, &mut effects);
        effects
    }
}

/// 文字の大きさの選択肢（小さい順）。
fn font_sizes() -> impl DoubleEndedIterator<Item = u8> {
    (FONT_SIZE_MIN..=FONT_SIZE_MAX).step_by(usize::from(FONT_SIZE_STEP))
}

/// 前後の状態の違いから、テキストへの操作の後に続ける依頼を足す。
fn push_changes(before: &Session, after: &Session, effects: &mut Vec<Effect>) {
    for side in SIDES {
        if before.eol(side) != after.eol(side) {
            effects.push(Effect::EolChanged(side));
        }
    }
    // 項目を足したときに依頼の判定を書き忘れないよう、すべての項目を名前で取り出す。
    let Options {
        ignore_whitespace,
        view_mode,
        compact,
        word_wrap,
        tab_size,
        font_size,
        // Tab キーの挙動だけで、表示は変わらない（ステータスバーは状態から描く）。
        insert_spaces: _,
        hide_unchanged_regions,
        render_whitespace,
        render_control_characters,
        unicode_highlight,
    } = after.options;
    let old = &before.options;
    // Compact の文字範囲はワーカーで求める。差分の設定が変わらなければ、行の差分は使い回せる。
    let recompute = ignore_whitespace != old.ignore_whitespace;
    if recompute {
        effects.push(Effect::Recompute);
    } else if compact != old.compact {
        effects.push(Effect::Recompact);
    } else if view_mode != old.view_mode || hide_unchanged_regions != old.hide_unchanged_regions {
        effects.push(Effect::Reproject);
    }
    if before.language != after.language {
        effects.push(Effect::Rehighlight);
    }
    // 制御文字の記号は幅を持つ（記号の 1 桁か、名札の 8 桁）ので、表示を切り替えるとレイアウトが変わる。
    if word_wrap != old.word_wrap
        || tab_size != old.tab_size
        || font_size != old.font_size
        || render_control_characters != old.render_control_characters
    {
        effects.push(Effect::Relayout);
    }
    if render_whitespace != old.render_whitespace || unicode_highlight != old.unicode_highlight {
        effects.push(Effect::Redraw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(&Defaults::default())
    }

    /// 前提を作るためにコマンドを適用する。依頼は確かめないので捨てる。
    fn given(session: &mut Session, command: Command) {
        drop(session.apply(command));
    }

    const fn eols(lf: usize, crlf: usize, cr: usize) -> EolCounts {
        EolCounts { lf, crlf, cr }
    }

    #[test]
    fn a_new_session_takes_the_defaults() {
        let defaults = Defaults {
            options: Options {
                ignore_whitespace: true,
                font_size: 18,
                ..Options::default()
            },
            language: Some(Language::JavaScript),
            eol: DefaultEol::Crlf,
        };

        let session = Session::new(&defaults);

        assert_eq!(session.options(), &defaults.options);
        assert_eq!(session.language(), Some(Language::JavaScript));
        assert_eq!(session.eol(Side::Original), Eol::Crlf);
        assert_eq!(session.eol(Side::Modified), Eol::Crlf);
    }

    #[test]
    fn a_new_session_with_the_initial_defaults_is_plain_text_and_lf() {
        let session = session();

        assert_eq!(session.options(), &Options::default());
        assert_eq!(session.language(), None);
        assert_eq!(session.eol(Side::Original), Eol::Lf);
        assert_eq!(session.eol(Side::Modified), Eol::Lf);
        assert!(!session.diff_options().ignore_trim_whitespace);
        assert_eq!(
            session.diff_options().max_computation_time_ms,
            MAX_COMPUTATION_TIME_MS
        );
    }

    /// 初めて起動したときの設定は、現行版の `INITIAL_DEFAULT_OPTIONS` と同じ。空白はすべて見せ、
    /// 左右に並べ、Tab は 4 桁の空白を入れる。
    #[test]
    fn the_initial_options_match_the_current_app() {
        assert_eq!(
            Options::default(),
            Options {
                ignore_whitespace: false,
                view_mode: ViewMode::SideBySide,
                compact: false,
                word_wrap: false,
                tab_size: 4,
                font_size: 14,
                insert_spaces: true,
                hide_unchanged_regions: false,
                render_whitespace: RenderWhitespace::All,
                render_control_characters: true,
                unicode_highlight: UnicodeHighlight {
                    invisible_characters: true,
                    ambiguous_characters: true,
                    non_basic_ascii: false,
                    include_comments: true,
                    include_strings: true,
                },
            }
        );
    }

    #[test]
    fn paste_replace_takes_the_majority_eol_of_the_pasted_text() {
        let mut session = session();

        let effects = session.apply(Command::PasteReplace {
            side: Side::Modified,
            eols: eols(1, 2, 0),
        });

        assert_eq!(
            effects,
            [
                Effect::ReplaceInput(Side::Modified),
                Effect::EolChanged(Side::Modified)
            ]
        );
        assert_eq!(session.eol(Side::Modified), Eol::Crlf);
        assert_eq!(session.eol(Side::Original), Eol::Lf);
    }

    #[test]
    fn paste_replace_without_line_breaks_keeps_the_eol() {
        let mut session = session();
        given(&mut session, Command::SetEol(Side::Original, Eol::Crlf));

        let effects = session.apply(Command::PasteReplace {
            side: Side::Original,
            eols: EolCounts::default(),
        });

        assert_eq!(effects, [Effect::ReplaceInput(Side::Original)]);
        assert_eq!(session.eol(Side::Original), Eol::Crlf);
    }

    #[test]
    fn paste_replace_with_the_same_eol_only_replaces_the_text() {
        let mut session = session();

        let effects = session.apply(Command::PasteReplace {
            side: Side::Original,
            eols: eols(3, 1, 0),
        });

        assert_eq!(effects, [Effect::ReplaceInput(Side::Original)]);
    }

    #[test]
    fn clear_empties_one_side_and_keeps_the_eol() {
        let mut session = session();
        given(&mut session, Command::SetEol(Side::Original, Eol::Crlf));

        assert_eq!(
            session.apply(Command::Clear(Side::Original)),
            [Effect::ClearInput(Side::Original)]
        );
        assert_eq!(session.eol(Side::Original), Eol::Crlf);
    }

    #[test]
    fn clear_both_empties_both_sides_left_first() {
        let mut session = session();

        assert_eq!(
            session.apply(Command::ClearBoth),
            [
                Effect::ClearInput(Side::Original),
                Effect::ClearInput(Side::Modified)
            ]
        );
    }

    #[test]
    fn swap_exchanges_the_eols_with_the_texts() {
        let mut session = session();
        given(&mut session, Command::SetEol(Side::Modified, Eol::Crlf));

        let effects = session.apply(Command::Swap);

        assert_eq!(
            effects,
            [
                Effect::SwapInputs,
                Effect::EolChanged(Side::Original),
                Effect::EolChanged(Side::Modified)
            ]
        );
        assert_eq!(session.eol(Side::Original), Eol::Crlf);
        assert_eq!(session.eol(Side::Modified), Eol::Lf);
    }

    #[test]
    fn swap_with_the_same_eols_only_swaps_the_texts() {
        let mut session = session();

        assert_eq!(session.apply(Command::Swap), [Effect::SwapInputs]);
    }

    #[test]
    fn set_eol_changes_only_that_side() {
        let mut session = session();

        assert_eq!(
            session.apply(Command::SetEol(Side::Original, Eol::Crlf)),
            [Effect::EolChanged(Side::Original)]
        );
        assert_eq!(session.eol(Side::Original), Eol::Crlf);
        assert_eq!(session.eol(Side::Modified), Eol::Lf);
    }

    #[test]
    fn changing_the_language_rehighlights_and_choosing_it_again_does_nothing() {
        let mut session = session();

        assert_eq!(
            session.apply(Command::SetLanguage(Some(Language::JavaScript))),
            [Effect::Rehighlight]
        );
        assert_eq!(session.language(), Some(Language::JavaScript));
        assert_eq!(
            session.apply(Command::SetLanguage(Some(Language::JavaScript))),
            []
        );
    }

    #[test]
    fn ignoring_whitespace_recomputes_the_diff() {
        let mut session = session();
        assert_eq!(
            session.apply(Command::SetIgnoreWhitespace(true)),
            [Effect::Recompute]
        );
    }

    #[test]
    fn compact_recomputes_only_the_char_ranges() {
        let mut session = session();
        assert_eq!(
            session.apply(Command::SetCompact(true)),
            [Effect::Recompact]
        );
        assert!(session.compact());
    }

    #[test]
    fn ignoring_whitespace_and_compact_together_recompute_the_diff() {
        let mut session = session();
        let defaults = Defaults {
            options: Options {
                ignore_whitespace: true,
                compact: true,
                ..Options::default()
            },
            ..Defaults::default()
        };
        assert_eq!(
            session.apply(Command::ApplyDefaults(defaults)),
            [Effect::Recompute]
        );
    }

    #[test]
    fn the_view_mode_only_reprojects() {
        let mut session = session();

        assert_eq!(
            session.apply(Command::SetViewMode(ViewMode::Unified)),
            [Effect::Reproject]
        );
        assert_eq!(session.layout(), Layout::Unified);
    }

    #[test]
    fn compact_implies_folding() {
        let mut session = session();
        assert!(!session.folding());

        given(&mut session, Command::SetCompact(true));

        assert!(session.folding());
    }
    #[test]
    fn ignoring_whitespace_reaches_the_diff_options() {
        let mut session = session();

        given(&mut session, Command::SetIgnoreWhitespace(true));

        assert!(session.diff_options().ignore_trim_whitespace);
    }

    #[test]
    fn options_that_change_the_layout_relayout() {
        for command in [
            Command::SetWordWrap(true),
            Command::SetTabSize(2),
            Command::SetFontSize(16),
            Command::LargerFont,
            Command::SmallerFont,
        ] {
            let mut session = session();
            assert_eq!(session.apply(command), [Effect::Relayout], "{command:?}");
        }
    }

    #[test]
    fn the_whitespace_mode_redraws() {
        let mut session = session();

        assert_eq!(
            session.apply(Command::SetRenderWhitespace(RenderWhitespace::Trailing)),
            [Effect::Redraw]
        );
    }

    #[test]
    fn the_control_character_option_relayouts_and_the_unicode_option_redraws() {
        let highlight = UnicodeHighlight {
            non_basic_ascii: true,
            ..session().options().unicode_highlight
        };
        let mut session = session();

        assert_eq!(
            session.apply(Command::SetRenderControlCharacters(false)),
            [Effect::Relayout]
        );
        assert_eq!(
            session.apply(Command::SetUnicodeHighlight(highlight)),
            [Effect::Redraw]
        );
        assert!(!session.options().render_control_characters);
        assert_eq!(session.options().unicode_highlight, highlight);
    }

    #[test]
    fn insert_spaces_changes_the_state_without_requests() {
        let mut session = session();

        assert_eq!(session.apply(Command::SetInsertSpaces(false)), []);
        assert!(!session.options().insert_spaces);
    }

    #[test]
    fn setting_an_option_keeps_the_other_options() {
        let mut session = session();

        given(&mut session, Command::SetWordWrap(true));

        assert_eq!(
            session.options(),
            &Options {
                word_wrap: true,
                ..Options::default()
            }
        );
    }

    #[test]
    fn setting_the_same_value_requests_nothing() {
        let mut session = session();

        for command in [
            Command::SetViewMode(ViewMode::SideBySide),
            Command::SetFontSize(14),
            Command::SetEol(Side::Original, Eol::Lf),
            Command::SetLanguage(None),
            Command::ApplyDefaults(Defaults::default()),
        ] {
            assert_eq!(session.apply(command), [], "{command:?}");
        }
    }

    #[test]
    fn the_font_size_steps_through_the_choices_and_stops_at_the_ends() {
        let mut session = session();

        given(&mut session, Command::LargerFont);
        assert_eq!(session.options().font_size, 16);
        given(&mut session, Command::SetFontSize(FONT_SIZE_MAX));
        assert_eq!(session.apply(Command::LargerFont), []);
        assert_eq!(session.options().font_size, FONT_SIZE_MAX);

        given(&mut session, Command::SetFontSize(FONT_SIZE_MIN));
        assert_eq!(session.apply(Command::SmallerFont), []);
        assert_eq!(session.options().font_size, FONT_SIZE_MIN);
    }

    #[test]
    fn a_font_size_between_the_choices_steps_to_the_neighbors() {
        // 設定ファイルに奇数が書かれていても、⌘+ と ⌘- は選択肢に戻る。
        let mut session = Session::new(&Defaults {
            options: Options {
                font_size: 15,
                ..Options::default()
            },
            ..Defaults::default()
        });
        given(&mut session, Command::LargerFont);
        assert_eq!(session.options().font_size, 16);

        let mut session = Session::new(&Defaults {
            options: Options {
                font_size: 15,
                ..Options::default()
            },
            ..Defaults::default()
        });
        given(&mut session, Command::SmallerFont);
        assert_eq!(session.options().font_size, 14);
    }

    #[test]
    fn a_font_size_out_of_range_is_clamped() {
        let mut session = session();

        given(&mut session, Command::SetFontSize(200));
        assert_eq!(session.options().font_size, FONT_SIZE_MAX);
        given(&mut session, Command::SetFontSize(1));
        assert_eq!(session.options().font_size, FONT_SIZE_MIN);
    }

    #[test]
    fn apply_defaults_replaces_the_options_language_and_fixed_eol() {
        let mut session = session();
        let defaults = Defaults {
            options: Options {
                ignore_whitespace: true,
                font_size: 20,
                render_whitespace: RenderWhitespace::None,
                ..Options::default()
            },
            language: Some(Language::JavaScript),
            eol: DefaultEol::Crlf,
        };

        let effects = session.apply(Command::ApplyDefaults(defaults));

        assert_eq!(
            effects,
            [
                Effect::EolChanged(Side::Original),
                Effect::EolChanged(Side::Modified),
                Effect::Recompute,
                Effect::Rehighlight,
                Effect::Relayout,
                Effect::Redraw
            ]
        );
        assert_eq!(session, Session::new(&defaults));
    }

    #[test]
    fn apply_defaults_with_auto_eol_keeps_each_sides_eol() {
        let mut session = session();
        given(
            &mut session,
            Command::PasteReplace {
                side: Side::Modified,
                eols: eols(0, 5, 0),
            },
        );

        let effects = session.apply(Command::ApplyDefaults(Defaults::default()));

        assert_eq!(effects, []);
        assert_eq!(session.eol(Side::Original), Eol::Lf);
        assert_eq!(session.eol(Side::Modified), Eol::Crlf);
    }
}
