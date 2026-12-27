//! Command palette model: deterministic case-folded subsequence filtering,
//! `(query, label)`-only scoring with [`CommandId`] tie-breaking, and
//! target-and-generation-checked execution reusing [`MenuTarget`] and
//! [`MenuExecError`].

use std::cmp::Reverse;
use std::fmt::Write as _;

use crate::command::{
    CommandId, DISMISS_OVERLAY, KeyMapProfile, MENU_ACTIVATE, MENU_NEXT, MENU_PREV,
};
use crate::focus::{EffectiveGen, SurfaceId};
use crate::menu::{CommandState, MenuExecError, MenuTarget};

/// Maximum number of candidate starting positions of the first query character
/// evaluated when choosing the best-scoring subsequence alignment.
///
/// The first occurrence of `query[0]` always finds a valid alignment whenever
/// `query` is a subsequence of `label`, so capping additional starting scans
/// preserves exact subsequence semantics while bounding worst-case work.
const MAX_START_SCANS: usize = 64;

/// Base score offset so gap and length penalties stay strictly non-negative.
const BASE_SCORE: u32 = 1_000_000;

/// Returns `true` when a character preceding a match marks a word boundary.
const fn is_word_boundary(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | ':' | '/')
}

/// Evaluates whether `query` is a case-folded subsequence of `label`, returning
/// a deterministic score computed solely from `(query, label)` where higher
/// scores rank earlier, or `None` when `query` does not match `label`.
///
/// Case folding uses Unicode `str::to_lowercase` (for example, `'İ'` folds to
/// two characters and `'ß'` stays `'ß'`). Whitespace in `query` is matched
/// literally rather than trimmed or tokenized into separate words.
///
/// An empty query matches every label with score `0`, leaving callers to order
/// entries strictly by [`CommandId`] `Ord`.
pub fn score_command(query: &str, label: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let l: Vec<char> = label.to_lowercase().chars().collect();
    if q.len() > l.len() {
        return None;
    }

    // Single backward pass: proves exact subsequence existence and records the
    // rightmost valid label index for each query character so forward alignment
    // choices can never strand remaining query characters.
    let mut rightmost = vec![0_usize; q.len()];
    let mut qi = q.len();
    for (li, &ch) in l.iter().enumerate().rev() {
        if qi > 0 && ch == q[qi - 1] {
            qi -= 1;
            rightmost[qi] = li;
            if qi == 0 {
                break;
            }
        }
    }
    if qi != 0 {
        return None;
    }

    let first = q[0];
    let last_start = rightmost[0];
    let mut best: Option<u32> = None;
    let mut scans = 0_usize;

    for (start, &ch) in l.iter().enumerate().take(last_start + 1) {
        if ch != first {
            continue;
        }
        if scans >= MAX_START_SCANS {
            break;
        }
        scans += 1;

        let score = score_from_start(&q, &l, &rightmost, start);
        best = Some(match best {
            Some(prev) if prev >= score => prev,
            _ => score,
        });
    }

    best
}

fn score_from_start(q: &[char], l: &[char], rightmost: &[usize], start: usize) -> u32 {
    let mut score = BASE_SCORE;
    if q == l {
        score = score.saturating_add(200);
    }
    if start == 0 {
        score = score.saturating_add(60);
    } else if is_word_boundary(l[start - 1]) {
        score = score.saturating_add(30);
    }
    score = score.saturating_add(10);

    let mut prev = start;
    for (qi, &qc) in q.iter().enumerate().skip(1) {
        let limit = rightmost[qi];
        let mut cursor = prev + 1;
        let mut chosen = None;
        let mut first_match = None;
        while cursor <= limit {
            if l[cursor] == qc {
                if cursor == prev + 1 {
                    chosen = Some(cursor);
                    break;
                }
                if first_match.is_none() {
                    first_match = Some(cursor);
                }
                if is_word_boundary(l[cursor - 1]) {
                    chosen = Some(cursor);
                    break;
                }
            }
            cursor += 1;
        }
        // `limit == rightmost[qi]` guarantees at least one match in
        // `(prev + 1)..=limit`.
        let pos = chosen.or(first_match).unwrap_or(limit);
        score = score.saturating_add(10);
        if pos == prev + 1 {
            score = score.saturating_add(24);
        } else {
            if is_word_boundary(l[pos - 1]) {
                score = score.saturating_add(18);
            }
            let gap = u32::try_from(pos - prev - 1).unwrap_or(u32::MAX);
            score = score.saturating_sub(gap.min(200));
        }
        prev = pos;
    }

    let leading_gap = u32::try_from(start).unwrap_or(u32::MAX);
    let extra_len = u32::try_from(l.len().saturating_sub(q.len())).unwrap_or(u32::MAX);
    score
        .saturating_sub(leading_gap.min(200))
        .saturating_sub(extra_len.min(500))
}

/// One matched command row produced by [`CommandPaletteModel::filter`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaletteMatch {
    /// Presentation and execution state of the matched command.
    pub state: CommandState,
    /// Deterministic score computed solely from `(query, state.label)`.
    pub score: u32,
}

/// Immutable command catalog feeding a command palette session.
///
/// Entries are stored in canonical [`CommandId`] `Ord` order (deduplicated by
/// `CommandId`) so empty queries and score ties are strictly deterministic. Those
/// of [`CommandPaletteModel::with_last`] are behind all others.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CommandPaletteModel {
    title: String,
    commands: Vec<CommandState>,
    last: Vec<CommandId>,
}

impl CommandPaletteModel {
    /// Builds an empty [`CommandPaletteModel`] titled `title`.
    pub fn empty(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            commands: Vec::new(),
            last: Vec::new(),
        }
    }

    /// Builds a [`CommandPaletteModel`] titled `title` from `commands`,
    /// normalizing entries into canonical [`CommandId`] `Ord` order and
    /// keeping the first state for any duplicate `CommandId`.
    pub fn new(title: impl Into<String>, mut commands: Vec<CommandState>) -> Self {
        commands.sort_by_key(|st| st.id);
        commands.dedup_by_key(|st| st.id);
        Self {
            title: title.into(),
            commands,
            last: Vec::new(),
        }
    }

    /// Lists the commands `last` behind all others, whatever the query is.
    ///
    /// The first match is highlighted, so one of these commands is only when no
    /// other command matches: meant for commands that remove something, which
    /// `Enter` pressed too early should not run.
    #[must_use]
    pub fn with_last(mut self, last: &[CommandId]) -> Self {
        self.last = last.to_vec();
        self.commands
            .sort_by_key(|st| (last.contains(&st.id), st.id));
        self
    }

    /// Palette title used for heading display and accessibility naming.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// All included commands in canonical [`CommandId`] `Ord` order, those of
    /// [`CommandPaletteModel::with_last`] behind the others.
    pub fn commands(&self) -> &[CommandState] {
        &self.commands
    }

    /// Filters and ranks commands against `query`.
    ///
    /// Only case-folded subsequence matches of [`CommandState::label`] are
    /// returned; [`CommandState::reason`] is never searched. Disabled commands
    /// remain listed when matched. Results are ordered by descending
    /// [`PaletteMatch::score`] and then ascending [`CommandId`] `Ord`; an empty
    /// query lists every included command in [`CommandId`] order. The commands of
    /// [`CommandPaletteModel::with_last`] come behind all others, in the same order
    /// among themselves.
    pub fn filter(&self, query: &str) -> Vec<PaletteMatch> {
        let mut out: Vec<PaletteMatch> = self
            .commands
            .iter()
            .filter_map(|state| {
                score_command(query, &state.label).map(|score| PaletteMatch {
                    state: state.clone(),
                    score,
                })
            })
            .collect();
        out.sort_by_key(|m| {
            let id = m.state.id;
            (self.last.contains(&id), Reverse(m.score), id)
        });
        out
    }

    /// Renders a deterministic canonical text snapshot of all included commands
    /// for `profile`.
    pub fn snapshot_text(&self, profile: KeyMapProfile) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "palette {:?} profile={}", self.title, profile.name());
        for st in &self.commands {
            let checked = st
                .checked
                .map_or("none", |b| if b { "true" } else { "false" });
            let shortcut = st.shortcut.as_deref().unwrap_or("none");
            let _ = write!(
                out,
                "  command {} {:?} enabled={} checked={} shortcut={}",
                st.id, st.label, st.enabled, checked, shortcut
            );
            if let Some(reason) = st.shown_reason() {
                let _ = write!(out, " reason={reason:?}");
            }
            out.push('\n');
        }
        out
    }
}

/// Outcome of handling one command from
/// [`PALETTE_NAV_BINDINGS`](crate::PALETTE_NAV_BINDINGS).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteNavOutcome {
    /// Highlight moved to another filtered entry.
    Moved,
    /// Caller should execute the highlighted entry via
    /// [`OpenPalette::execute_selected`].
    Activate(usize),
    /// Open palette closed cleanly via Cancel/dismiss; focus returns to the
    /// captured opener [`MenuTarget`] with zero command dispatch.
    Dismissed(MenuTarget),
    /// Command had no effect on palette list navigation.
    Unchanged,
}

/// Live session for an open command palette anchored to a captured
/// [`MenuTarget`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPalette {
    model: CommandPaletteModel,
    target: MenuTarget,
    query: String,
    matches: Vec<PaletteMatch>,
    selected: Option<usize>,
    closed: bool,
}

impl OpenPalette {
    /// Opens `model` anchored to `target` with an empty query (all included
    /// commands listed as in [`CommandPaletteModel::commands`]) and the first entry
    /// highlighted.
    pub fn open(model: CommandPaletteModel, target: MenuTarget) -> Self {
        let matches = model.filter("");
        let selected = (!matches.is_empty()).then_some(0);
        Self {
            model,
            target,
            query: String::new(),
            matches,
            selected,
            closed: false,
        }
    }

    /// Underlying command palette catalog.
    pub fn model(&self) -> &CommandPaletteModel {
        &self.model
    }

    /// Captured opener target `(surface, widget, effective_gen)`.
    pub const fn target(&self) -> MenuTarget {
        self.target
    }

    /// Whether the palette has been closed.
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Current query string.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Currently visible matched entries in deterministic rank order.
    pub fn matches(&self) -> &[PaletteMatch] {
        &self.matches
    }

    /// Highlighted index inside [`OpenPalette::matches`], or `None` if closed
    /// or empty.
    pub const fn selected_index(&self) -> Option<usize> {
        if self.closed { None } else { self.selected }
    }

    /// Currently highlighted [`PaletteMatch`], if any.
    pub fn selected_match(&self) -> Option<&PaletteMatch> {
        self.selected_index().and_then(|idx| self.matches.get(idx))
    }

    /// Currently highlighted [`CommandState`], if any.
    pub fn selected_state(&self) -> Option<&CommandState> {
        self.selected_match().map(|m| &m.state)
    }

    /// Replaces the current query string, re-filters the model deterministically,
    /// and resets selection to the top match (or `None` when no command matches).
    pub fn set_query(&mut self, query: impl Into<String>) {
        if self.closed {
            return;
        }
        self.query = query.into();
        self.matches = self.model.filter(&self.query);
        self.selected = (!self.matches.is_empty()).then_some(0);
    }

    /// Explicitly closes the palette.
    pub fn close(&mut self) {
        self.closed = true;
    }

    /// Cancels an open palette without dispatching any command, returning the
    /// captured opener [`MenuTarget`] so the caller can return focus to it.
    pub fn cancel(&mut self) -> Option<MenuTarget> {
        if self.closed {
            return None;
        }
        self.closed = true;
        Some(self.target)
    }

    /// Closes the palette if `(current_surface, current_gen)` no longer matches
    /// [`OpenPalette::target`]. Returns `true` when this call closed the palette.
    pub fn sync_focus(&mut self, current_surface: SurfaceId, current_gen: EffectiveGen) -> bool {
        if !self.closed && !self.target.matches(current_surface, current_gen) {
            self.close();
            return true;
        }
        false
    }

    /// Steps palette selection or dismissal for a command from
    /// [`PALETTE_NAV_BINDINGS`](crate::PALETTE_NAV_BINDINGS).
    pub fn handle_nav(&mut self, command: CommandId) -> PaletteNavOutcome {
        if self.closed {
            return PaletteNavOutcome::Unchanged;
        }
        match command {
            MENU_PREV => self.move_selection(false),
            MENU_NEXT => self.move_selection(true),
            MENU_ACTIVATE => match self.selected {
                Some(idx) if idx < self.matches.len() => PaletteNavOutcome::Activate(idx),
                _ => PaletteNavOutcome::Unchanged,
            },
            DISMISS_OVERLAY => {
                self.close();
                PaletteNavOutcome::Dismissed(self.target)
            }
            _ => PaletteNavOutcome::Unchanged,
        }
    }

    /// Executes the highlighted entry after validating
    /// `(current_surface, current_gen)`, returning both the [`CommandId`] and
    /// the captured [`MenuTarget`] so the caller dispatches to the original
    /// opener and returns focus to it.
    pub fn execute_selected(
        &mut self,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<(CommandId, MenuTarget), MenuExecError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::palette_execute");
        self.check_fresh(current_surface, current_gen)?;
        let idx = self.selected.ok_or(MenuExecError::NotExecutable)?;
        self.execute_index(idx)
    }

    /// Executes the entry at `index` in [`OpenPalette::matches`] after
    /// validating `(current_surface, current_gen)`.
    pub fn execute_at(
        &mut self,
        index: usize,
        current_surface: SurfaceId,
        current_gen: EffectiveGen,
    ) -> Result<(CommandId, MenuTarget), MenuExecError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::palette_execute");
        self.check_fresh(current_surface, current_gen)?;
        self.execute_index(index)
    }

    fn execute_index(&mut self, index: usize) -> Result<(CommandId, MenuTarget), MenuExecError> {
        let matched = self
            .matches
            .get(index)
            .ok_or(MenuExecError::NotExecutable)?;
        if matched.state.enabled {
            let id = matched.state.id;
            let target = self.target;
            self.close();
            Ok((id, target))
        } else {
            Err(MenuExecError::Disabled(matched.state.id))
        }
    }

    fn check_fresh(
        &mut self,
        actual_surface: SurfaceId,
        actual_gen: EffectiveGen,
    ) -> Result<(), MenuExecError> {
        if self.closed {
            return Err(MenuExecError::NotExecutable);
        }
        if !self.target.matches(actual_surface, actual_gen) {
            self.close();
            return Err(MenuExecError::StaleFocusGen {
                expected_surface: self.target.surface,
                expected_gen: self.target.effective_gen,
                actual_surface,
                actual_gen,
            });
        }
        Ok(())
    }

    fn move_selection(&mut self, forward: bool) -> PaletteNavOutcome {
        let len = self.matches.len();
        if len == 0 {
            self.selected = None;
            return PaletteNavOutcome::Unchanged;
        }
        let next = match self.selected {
            Some(cur) if cur < len => {
                if forward {
                    (cur + 1) % len
                } else if cur == 0 {
                    len - 1
                } else {
                    cur - 1
                }
            }
            _ => {
                if forward {
                    0
                } else {
                    len - 1
                }
            }
        };
        if self.selected == Some(next) {
            PaletteNavOutcome::Unchanged
        } else {
            self.selected = Some(next);
            PaletteNavOutcome::Moved
        }
    }
}
