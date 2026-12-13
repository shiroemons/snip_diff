//! 入力 1 つ分の解析状態と、行ごとの結果（設計書 7 章）。
//!
//! - 先頭から順に解析した行（`frontier` より前）の結果は正確。解析状態は 16 行ごとに保存する。
//! - 編集されたら、前後で一致する行を除いた範囲だけ結果を捨て、その手前の保存点から解析し直す。
//!   編集より後ろの保存点で状態が元と一致したら、そこから先の結果はずらすだけで使える（収束）。
//! - 先頭からの解析がまだ届いていない表示範囲は、Monaco と同じ推定で開始状態を作って仮に塗る
//!   （textModelTokens.js の guessStartState）。仮の結果は、先頭からの解析が届いたときに上書きする。
//! - もう片側の入力と同じ内容の行が続く範囲では、行頭の状態が相手の正確な状態と一致したら、相手の
//!   結果を写して先へ飛ぶ（借用）。行の結果と行末の状態は、行頭の状態と行の中身だけで決まるため。

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::iter;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use super::align::Run;
use super::styles::{Highlighters, StyleId, StylePalette, StyleResolver};
use crate::diff::Timeout;
use crate::engine::Cancelled;
use crate::text::LineIndex;

/// 解析状態を保存する間隔（行）。保存点の数を抑えてメモリを節約し、編集の後は保存点 1 つ分の
/// 範囲を余分に解析するだけで済む。もう片側の結果を借りるときも、借りられるのは保存点の間だけ。
/// 2 万行の JS で比べて決めた（100 行ごとに 1 行を変えた右の全行の解析が、32 で 3.4 秒、16 で
/// 2.9 秒、8 で 2.7 秒。ピークのメモリは 32 と比べて 16 で約 1 MiB、8 で約 6 MiB 増える）。
const CHECKPOINT_INTERVAL: u32 = 16;

/// これより長い行（UTF-16 のコードユニット数）は解析しない。1 回の正規表現の照合は途中で
/// 止められず、病的な長い行で解析のスレッドが長く止まるのを防ぐため（Sublime Text と同じ守り）。
pub const MAX_LINE_LEN: usize = 10_000;

/// 同じ文字色が続く範囲。`end` は行頭から測った範囲の終わり（UTF-16 のコードユニット数、含まない）で、
/// 範囲の始まりは前の範囲の終わり（先頭の範囲は行頭）。
///
/// 長さでなく終わりで持つのは、描画で文字の色を引くときに二分探索するため。長さで持つと行頭から
/// 足していくことになり、1 文字ごとに色が変わる 1 万文字の行では、描くたびに約 5,000 万回足していた。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub end: u32,
    pub style: StyleId,
}

/// 1 行分の結果。行頭から順に並び、末尾の既定の文字色の範囲は持たない（空なら行全体が既定の色）。
pub type LineTokens = Arc<[Token]>;

/// 色のない行の結果。行ごとに確保しないよう、すべての行で共有する。
fn plain() -> LineTokens {
    static PLAIN: LazyLock<LineTokens> = LazyLock::new(|| Arc::from([]));
    Arc::clone(&PLAIN)
}

/// 行頭での解析状態。syntect の解析状態と、そこまでのスコープの並びの組。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    parse: ParseState,
    scopes: ScopeStack,
}

/// 1 行を解析して色の範囲にする。解析の 1 回分の間だけ作る。
#[derive(Debug)]
pub(super) struct Tokenizer<'a> {
    pub(super) syntaxes: &'a SyntaxSet,
    pub(super) highlighters: &'a Highlighters<'a>,
    pub(super) palette: &'a StylePalette,
    pub(super) resolver: &'a mut StyleResolver,
    #[cfg(test)]
    pub(super) tokenized: usize,
}

impl Tokenizer<'_> {
    fn resolve(&mut self, scopes: &ScopeStack) -> StyleId {
        self.resolver
            .resolve(self.palette, self.highlighters, scopes.as_slice())
    }

    /// `line`（LF を含まない）を `state` から解析し、`state` を行末の状態に進める。
    fn tokenize(&mut self, state: &mut State, line: &[u16]) -> LineTokens {
        #[cfg(test)]
        {
            self.tokenized += 1;
        }
        if line.len() > MAX_LINE_LEN {
            return plain();
        }
        // syntect は UTF-8 の文字列を取る。対にならないサロゲートは U+FFFD（どちらも 1 ユニット）に
        // なるので、UTF-16 の長さは変わらない。構文は改行つきの版を読むので、LF を足して渡す。
        let mut source = String::from_utf16_lossy(line);
        let body = source.len();
        source.push('\n');
        let Ok(ops) = state.parse.parse_line(&source, self.syntaxes) else {
            return plain();
        };
        let mut tokens = TokenBuilder::default();
        let mut done = 0;
        for (at, op) in &ops {
            let at = (*at).min(body);
            if at > done {
                let style = self.resolve(&state.scopes);
                tokens.push(&source[done..at], style);
                done = at;
            }
            // 文法の誤りで空の並びから pop するなどの失敗は、並びをそのまま使って続ける。
            state.scopes.apply(op).unwrap_or_default();
        }
        if body > done {
            let style = self.resolve(&state.scopes);
            tokens.push(&source[done..body], style);
        }
        tokens.finish()
    }
}

/// 色の範囲を集め、同じ色の隣り合う範囲をまとめる。
#[derive(Debug, Default)]
struct TokenBuilder {
    tokens: Vec<Token>,
}

impl TokenBuilder {
    fn push(&mut self, text: &str, style: StyleId) {
        let len = u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX);
        let end = self
            .tokens
            .last()
            .map_or(0, |last| last.end)
            .saturating_add(len);
        match self.tokens.last_mut() {
            Some(last) if last.style == style => last.end = end,
            _ => self.tokens.push(Token { end, style }),
        }
    }

    fn finish(mut self) -> LineTokens {
        while self
            .tokens
            .last()
            .is_some_and(|token| token.style.is_default())
        {
            self.tokens.pop();
        }
        if self.tokens.is_empty() {
            plain()
        } else {
            Arc::from(self.tokens)
        }
    }
}

/// 編集の後、元の結果と突き合わせて収束を見るための材料。
#[derive(Debug)]
struct Resync {
    /// 編集より後ろの保存点（新しい行番号）。ここで状態が一致すれば収束する。
    candidates: BTreeMap<u32, State>,
    /// 編集の前に解析が届いていた行（新しい行番号）とその状態。収束したら、ここまで飛ぶ。
    resume: (u32, State),
}

/// 結果を借りられる、もう片側の入力。
#[derive(Clone, Copy, Debug)]
pub(super) struct Peer<'a> {
    pub(super) document: &'a Document,
    /// 左右で同じ内容の行が続く範囲（`align::matching_runs`）。
    pub(super) runs: &'a [Run],
    /// 借りる側の、`Run::start` の添字。
    pub(super) slot: usize,
}

/// 先頭からの解析で、解析せずに飛ばした回数。乱択のテストが収束と借用の道を通ったかを確かめる。
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shortcuts {
    /// 編集の前の結果に収束した回数。
    pub(super) converged: usize,
    /// 相手の解析の先端まで借りた回数（相手が途中まで解析しているとき）。
    pub(super) borrowed_to_frontier: usize,
    /// 相手の保存点まで借りた回数。
    pub(super) borrowed_to_checkpoint: usize,
}

#[cfg(test)]
impl std::ops::Add for Shortcuts {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self {
            converged: self.converged + rhs.converged,
            borrowed_to_frontier: self.borrowed_to_frontier + rhs.borrowed_to_frontier,
            borrowed_to_checkpoint: self.borrowed_to_checkpoint + rhs.borrowed_to_checkpoint,
        }
    }
}

/// 入力 1 つ分の解析状態と結果。
#[derive(Debug)]
pub struct Document {
    text: Arc<[u16]>,
    /// テキストの中身が変わるたびに増える。左右の行の対応を作り直すかの判定に使う。
    text_version: u64,
    /// 結果を渡すときに一緒に渡す（受け取る側が位置から行を引く）ので、`Arc` で共有する。
    index: Arc<LineIndex>,
    /// 行ごとの結果（添字は 0 始まりの行）。結果を渡すときは `Arc` ごと複製し、次に書き換えるときに
    /// 中身を複製する（渡した結果は変わらない）。
    lines: Arc<Vec<LineTokens>>,
    /// 結果を持っている行か（正確か、仮か、編集の前の結果をずらしたものかは問わない）。
    painted: Vec<bool>,
    initial: State,
    /// 0 始まりで、この行より前は先頭から解析した正確な結果。
    frontier: u32,
    /// `frontier` の行頭の状態。
    frontier_state: State,
    /// 保存点（0 始まりの行 → その行頭の状態）。`frontier` 以下の行だけを持つ。
    checkpoints: BTreeMap<u32, State>,
    resync: Option<Resync>,
    /// 結果が変わるたびに増える。結果を渡したかどうかの判定に使う。
    revision: u64,
    #[cfg(test)]
    pub(super) shortcuts: Shortcuts,
}

impl Document {
    pub(super) fn new(text: Arc<[u16]>, syntax: &SyntaxReference) -> Self {
        let index = Arc::new(LineIndex::new(&text));
        let count = index.line_count() as usize;
        let initial = State {
            parse: ParseState::new(syntax),
            scopes: ScopeStack::new(),
        };
        Self {
            text,
            text_version: 0,
            index,
            lines: Arc::new(vec![plain(); count]),
            painted: vec![false; count],
            frontier_state: initial.clone(),
            checkpoints: BTreeMap::new(),
            initial,
            frontier: 0,
            resync: None,
            revision: 0,
            #[cfg(test)]
            shortcuts: Shortcuts::default(),
        }
    }

    /// 結果の元にしたテキスト。
    #[must_use]
    pub const fn text(&self) -> &Arc<[u16]> {
        &self.text
    }

    /// 結果の元にしたテキストの行の索引。
    #[must_use]
    pub const fn index(&self) -> &Arc<LineIndex> {
        &self.index
    }

    /// 行ごとの結果（添字は 0 始まりの行）。
    #[must_use]
    pub fn lines(&self) -> Arc<Vec<LineTokens>> {
        Arc::clone(&self.lines)
    }

    /// UTF-16 の位置の範囲に掛かる行（0 始まり、終わりを含まない）。
    pub(super) fn lines_of(&self, chars: &Range<usize>) -> Range<u32> {
        let first = self.index.line_of_offset(chars.start);
        let last = self.index.line_of_offset(chars.end).max(first);
        first - 1..last
    }

    /// 全行を先頭から正確に解析し終えたか。
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.frontier >= self.index.line_count()
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) const fn text_version(&self) -> u64 {
        self.text_version
    }

    /// 行ごとのテキスト（LF を含まない）。添字は 0 始まりの行。
    pub(super) fn line_texts(&self) -> Vec<&[u16]> {
        (0..self.index.line_count())
            .map(|line| self.line_text(line))
            .collect()
    }

    /// これから解析する見込みの行の数。編集の後で前の結果への収束を待っている間は、収束できる最初の
    /// 行までの数（打鍵の後なら数十行）。
    pub(super) fn backlog(&self) -> u32 {
        let until = self
            .resync
            .as_ref()
            .and_then(|resync| resync.candidates.keys().next().copied())
            .unwrap_or_else(|| self.index.line_count());
        until.saturating_sub(self.frontier)
    }

    /// テキストを新しい版にする。前後で一致する行の結果は残し、間の行の結果を捨てる。
    pub(super) fn set_text(&mut self, text: Arc<[u16]>) {
        if Arc::ptr_eq(&self.text, &text) {
            return;
        }
        // 中身が同じでも版（Arc）は替わるので、結果を渡し直す。
        self.revision += 1;
        if *self.text == *text {
            self.text = text;
            return;
        }
        self.text_version += 1;
        let index = Arc::new(LineIndex::new(&text));
        let (prefix, suffix) = common_lines(&self.text, &self.index, &text, &index);
        let old_count = self.index.line_count();
        let new_count = index.line_count();
        let old_end = old_count - suffix;
        let new_end = new_count - suffix;
        let shift = |line: u32| line - old_end + new_end;

        let replaced = (prefix as usize)..(old_end as usize);
        let inserted = (new_end - prefix) as usize;
        Arc::make_mut(&mut self.lines).splice(replaced.clone(), iter::repeat_n(plain(), inserted));
        self.painted
            .splice(replaced, iter::repeat_n(false, inserted));

        // 編集より後ろの保存点は、状態が元と一致するかを見る材料に回す（まだ正しいとは限らない）。
        // 保存点の行頭の状態は、その行より前の行だけで決まるので、prefix 以下の保存点はそのまま使える。
        let later = self.checkpoints.split_off(&(prefix + 1));
        let mut candidates: BTreeMap<u32, State> = later
            .into_iter()
            .filter(|&(line, _)| line >= old_end)
            .map(|(line, state)| (shift(line), state))
            .collect();
        let mut resume =
            (self.frontier >= old_end).then(|| (shift(self.frontier), self.frontier_state.clone()));
        // 前の編集の収束を待っている間に次の編集が来たら、その材料も同じようにずらして引き継ぐ。
        // 解析が通り過ぎた材料は一致しなかったものなので引き継がない。
        if let Some(previous) = self.resync.take() {
            let frontier = self.frontier;
            candidates.extend(
                previous
                    .candidates
                    .into_iter()
                    .filter(|&(line, _)| line >= old_end && line >= frontier)
                    .map(|(line, state)| (shift(line), state)),
            );
            if resume.is_none() && previous.resume.0 >= old_end {
                resume = Some((shift(previous.resume.0), previous.resume.1));
            }
        }
        if self.frontier > prefix {
            let (line, state) = self.checkpoints.range(..=prefix).next_back().map_or_else(
                || (0, self.initial.clone()),
                |(&line, state)| (line, state.clone()),
            );
            self.frontier = line;
            self.frontier_state = state;
        }
        self.resync = resume.map(|resume| Resync { candidates, resume });
        self.text = text;
        self.index = index;
    }

    /// 0 始まりの行の範囲 `lines` のうち、先頭からの解析がまだ届いていない行を、推定した開始状態から
    /// 仮に塗る。すでに結果を持つ行は上書きしない。
    pub(super) fn paint_provisional(
        &mut self,
        tokenizer: &mut Tokenizer<'_>,
        lines: Range<u32>,
        cancel: &dyn Timeout,
    ) -> Result<(), Cancelled> {
        let start = lines.start.max(self.frontier);
        let end = lines.end.min(self.index.line_count());
        if start >= end || (start..end).all(|line| self.painted[line as usize]) {
            return Ok(());
        }
        let mut state = self.guess_start_state(tokenizer, start);
        for line in start..end {
            if !cancel.is_valid() {
                return Err(Cancelled);
            }
            let tokens = tokenizer.tokenize(&mut state, self.line_text(line));
            if !self.painted[line as usize] {
                self.store(line, tokens);
            }
        }
        Ok(())
    }

    /// 先頭からの解析を、解析する行が最大 `max_lines` 行になるまで進める（収束や借用で飛んだ行は
    /// 数えない）。`peer` があれば、同じ内容の行が続く範囲で相手の結果を借りる。行ごとに取り消しを確かめる。
    pub(super) fn advance(
        &mut self,
        tokenizer: &mut Tokenizer<'_>,
        max_lines: u32,
        peer: Option<Peer<'_>>,
        cancel: &dyn Timeout,
    ) -> Result<(), Cancelled> {
        let count = self.index.line_count();
        let mut parsed = 0;
        while self.frontier < count && parsed < max_lines {
            if !cancel.is_valid() {
                return Err(Cancelled);
            }
            let line = self.frontier;
            // 収束の材料の保存点は、行数が変わる編集でずれて 32 の倍数の行に来ないので、
            // 保存点を置く行とは別に、材料の行ごとに確かめる。
            if self.try_converge(line) || peer.is_some_and(|peer| self.borrow(peer)) {
                continue;
            }
            if line.is_multiple_of(CHECKPOINT_INTERVAL) {
                self.checkpoints.insert(line, self.frontier_state.clone());
            }
            // 解析状態だけを書き換えるので、行の中身はフィールドから直接借りる。
            let text = self.index.line_text(&self.text, line + 1);
            let tokens = tokenizer.tokenize(&mut self.frontier_state, text);
            self.store(line, tokens);
            self.frontier += 1;
            parsed += 1;
        }
        // 通り過ぎた保存点はもう収束の材料にならない。
        if let Some(resync) = &mut self.resync {
            resync.candidates = resync.candidates.split_off(&self.frontier);
            if resync.candidates.is_empty() {
                self.resync = None;
            }
        }
        Ok(())
    }

    /// 行 `line` の行頭の状態が編集の前と同じなら、そこから先は前の結果をずらしたものが正しいので、
    /// 編集の前に解析が届いていた行まで飛ぶ。
    fn try_converge(&mut self, line: u32) -> bool {
        let Some(resync) = &mut self.resync else {
            return false;
        };
        // 通り過ぎた材料は、状態が一致しなかったか、借りて飛ばした行のもの。一致を確かめていないので、
        // 後で保存点に入れないよう、行ごとに捨てる（取り消しで `advance` の最後の片付けが飛んでも残らない）。
        while resync
            .candidates
            .first_key_value()
            .is_some_and(|(&at, _)| at < line)
        {
            resync.candidates.pop_first();
        }
        if resync.candidates.get(&line) != Some(&self.frontier_state) {
            return false;
        }
        let Some(Resync {
            candidates,
            resume: (resume_line, resume_state),
        }) = self.resync.take()
        else {
            return false;
        };
        // 編集の前の解析がこの行より先に届いていなければ、飛べる行はない。
        if resume_line <= line {
            return false;
        }
        // 一致した行から先の材料は、元の状態をずらしたものが正しいので保存点にする。
        self.checkpoints.extend(
            candidates
                .into_iter()
                .take_while(|&(at, _)| at <= resume_line),
        );
        self.frontier = resume_line;
        self.frontier_state = resume_state;
        #[cfg(test)]
        {
            self.shortcuts.converged += 1;
        }
        true
    }

    /// `frontier` の行が相手と同じ内容の行が続く範囲にあり、行頭の状態が相手の正確な状態と一致したら、
    /// 相手の結果と保存点を写し、範囲の中で相手の行頭の正確な状態が分かっている最も先の行まで飛ぶ。
    ///
    /// 相手の正確な状態が分かるのは保存点と `frontier` の行だけなので、範囲に入ってから最初の相手の
    /// 保存点までと、範囲の最後の保存点から先は、自分で解析する。
    fn borrow(&mut self, peer: Peer<'_>) -> bool {
        let line = self.frontier;
        let (own, other) = (peer.slot, 1 - peer.slot);
        let at = peer.runs.partition_point(|run| run.end(own) <= line);
        let Some(run) = peer.runs.get(at).filter(|run| run.start[own] <= line) else {
            return false;
        };
        let source = peer.document;
        let from = run.start[other] + (line - run.start[own]);
        if source.exact_state(from) != Some(&self.frontier_state) {
            return false;
        }
        // 範囲の直後の行の行頭の状態も、範囲の中の行だけで決まるので使える。
        let limit = run.end(other);
        let to_frontier = source.frontier <= limit;
        let (to, state) = if to_frontier {
            (source.frontier, &source.frontier_state)
        } else {
            match source.checkpoints.range(from + 1..=limit).next_back() {
                Some((&to, state)) => (to, state),
                None => return false,
            }
        };
        if to <= from {
            return false;
        }
        let shift = |source_line: u32| source_line - from + line;
        for (&at, state) in source.checkpoints.range(from..to) {
            self.checkpoints.insert(shift(at), state.clone());
        }
        for source_line in from..to {
            self.store(
                shift(source_line),
                Arc::clone(&source.lines[source_line as usize]),
            );
        }
        self.frontier = shift(to);
        self.frontier_state = state.clone();
        #[cfg(test)]
        {
            if to_frontier {
                self.shortcuts.borrowed_to_frontier += 1;
            } else {
                self.shortcuts.borrowed_to_checkpoint += 1;
            }
        }
        true
    }

    /// Monaco の guessStartState: `line` から上へ、字下げが浅くなる行だけを集め、正確な状態が分かる行に
    /// 当たればそこから、なければ初期状態から、集めた行を順に解析した状態を仮の開始状態にする。
    fn guess_start_state(&self, tokenizer: &mut Tokenizer<'_>, line: u32) -> State {
        let mut indent = self.indent(line).unwrap_or(0);
        let mut relevant = Vec::new();
        let mut start = None;
        let mut above = line;
        while indent > 0 && above > 0 {
            above -= 1;
            let Some(column) = self.indent(above) else {
                continue;
            };
            if column < indent {
                relevant.push(above);
                indent = column;
                if let Some(state) = self.exact_state(above) {
                    start = Some(state.clone());
                    break;
                }
            }
        }
        let mut state = start.unwrap_or_else(|| self.initial.clone());
        for &line in relevant.iter().rev() {
            tokenizer.tokenize(&mut state, self.line_text(line));
        }
        state
    }

    /// 行頭の正確な状態が分かっている行なら、その状態。
    fn exact_state(&self, line: u32) -> Option<&State> {
        match line.cmp(&self.frontier) {
            Ordering::Equal => Some(&self.frontier_state),
            Ordering::Less => self.checkpoints.get(&line),
            Ordering::Greater => None,
        }
    }

    /// 行頭の空白（スペースとタブ）の数。空白だけの行は `None`（Monaco の getLineFirstNonWhitespaceColumn が
    /// 0 を返す行）。
    fn indent(&self, line: u32) -> Option<u32> {
        let text = self.line_text(line);
        let blank = text
            .iter()
            .position(|&unit| unit != u16::from(b' ') && unit != u16::from(b'\t'))?;
        u32::try_from(blank).ok()
    }

    fn line_text(&self, line: u32) -> &[u16] {
        self.index.line_text(&self.text, line + 1)
    }

    /// 行の結果を入れる。中身が同じなら元の `Arc` を残す（受け取る側がポインタの比較で変化を見るため）。
    fn store(&mut self, line: u32, tokens: LineTokens) {
        let slot = line as usize;
        self.painted[slot] = true;
        if *self.lines[slot] == *tokens {
            return;
        }
        Arc::make_mut(&mut self.lines)[slot] = tokens;
        self.revision += 1;
    }
}

/// 新旧のテキストで、先頭から一致する行の数と、末尾から一致する行の数（両者は重ならない）。
fn common_lines(
    old: &[u16],
    old_index: &LineIndex,
    new: &[u16],
    new_index: &LineIndex,
) -> (u32, u32) {
    let old_count = old_index.line_count();
    let new_count = new_index.line_count();
    let limit = old_count.min(new_count);
    let same = |old_line: u32, new_line: u32| {
        old_index.line_text(old, old_line) == new_index.line_text(new, new_line)
    };
    let prefix = (1..=limit).take_while(|&line| same(line, line)).count();
    let prefix = u32::try_from(prefix).unwrap_or(limit);
    let suffix = (0..limit - prefix)
        .take_while(|&back| same(old_count - back, new_count - back))
        .count();
    (prefix, u32::try_from(suffix).unwrap_or(0))
}
