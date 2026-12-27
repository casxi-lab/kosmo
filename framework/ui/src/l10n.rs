//! Static externalized localization catalogs, typed message formatting,
//! completeness validation, deterministic pseudo-localization and compiled-in
//! locale data without external dependencies or runtime file I/O.
//!
//! Shell user-interface strings live in `assets/l10n/{en,de}.msg` and are
//! compiled into the binary via `include_str!`. The texts that explain
//! templates, functions and operations live in
//! `assets/l10n/functions.{en,de}.msg` and are found by a key with the name
//! of what they explain, since the names come from kalyx. Mathematical
//! expressions and exact calculation results never pass through this module.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Raw compiled-in English catalog source.
const EN_RAW: &str = include_str!("../assets/l10n/en.msg");

/// Raw compiled-in German catalog source.
const DE_RAW: &str = include_str!("../assets/l10n/de.msg");

/// Raw compiled-in English texts about templates, functions and operations.
const EN_FUNCTIONS: &str = include_str!("../assets/l10n/functions.en.msg");

/// Raw compiled-in German texts about templates, functions and operations.
const DE_FUNCTIONS: &str = include_str!("../assets/l10n/functions.de.msg");

/// Supported shell UI locales.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Locale {
    /// Reference English (`en`).
    #[default]
    En,
    /// German (`de`).
    De,
    /// Deterministic pseudo-locale (`qps-ploc`) with accented Latin-1 glyphs,
    /// +35% minimum expansion and bracketed boundaries.
    QpsPloc,
}

impl Locale {
    /// All built-in locales.
    pub const ALL: [Locale; 3] = [Locale::En, Locale::De, Locale::QpsPloc];

    /// The BCP 47 tag for this locale.
    pub const fn tag(self) -> &'static str {
        match self {
            Locale::En => "en",
            Locale::De => "de",
            Locale::QpsPloc => "qps-ploc",
        }
    }

    /// Looks up a built-in locale by its BCP 47 tag.
    pub fn from_tag(tag: &str) -> Option<Locale> {
        match tag {
            "en" => Some(Locale::En),
            "de" => Some(Locale::De),
            "qps-ploc" => Some(Locale::QpsPloc),
            _ => None,
        }
    }
}

/// Strongly typed identifier for every externalized shell UI message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageId {
    /// Calculator window title and accessible name (`calc.window_title`).
    CalcWindowTitle,
    /// Calculator history title and accessible name (`calc.history_title`).
    CalcHistoryTitle,
    /// Calculator input field label (`calc.input_label`).
    CalcInputLabel,
    /// Calculator result region label (`calc.result_label`).
    CalcResultLabel,
    /// Stale result badge label (`calc.result_stale`).
    CalcResultStale,
    /// History entry count with cardinal pluralization (`calc.history_count`).
    CalcHistoryCount,
    /// Running calculation job status (`calc.status_running`).
    CalcStatusRunning,
    /// Cancelled calculation job status (`calc.status_cancelled`).
    CalcStatusCancelled,
    /// The word before the condition under which a value holds
    /// (`calc.condition_if`).
    CalcConditionIf,
    /// The word between two conditions or assumptions (`calc.condition_and`).
    CalcConditionAnd,
    /// The word before the assumptions of a value (`calc.assuming`).
    CalcAssuming,
    /// The word before a rounded number in the text of a result (`calc.approximately`).
    CalcApproximately,
    /// Evaluate semantic command label (`cmd.evaluate`).
    CmdEvaluate,
    /// Cancel semantic command and button label (`cmd.cancel`).
    CmdCancel,
    /// Copy semantic command label (`cmd.copy`).
    CmdCopy,
    /// Cut semantic command label (`cmd.cut`).
    CmdCut,
    /// Paste semantic command label (`cmd.paste`).
    CmdPaste,
    /// Undo semantic command label (`cmd.undo`).
    CmdUndo,
    /// Redo semantic command label (`cmd.redo`).
    CmdRedo,
    /// Toggle high-contrast appearance command label (`cmd.toggle_high_contrast`).
    CmdToggleHighContrast,
    /// Cycle font-size scaling tier command label (`cmd.cycle_font_tier`).
    CmdCycleFontTier,
    /// Open context menu command label (`cmd.context_menu`).
    CmdContextMenu,
    /// Switch calculator operation command label (`cmd.switch_operation`).
    CmdSwitchOperation,
    /// Clear input line command label (`cmd.clear_line`).
    CmdClearLine,
    /// Open the panel of templates command label (`cmd.insert_template`).
    CmdInsertTemplate,
    /// Open the panel of functions command label (`cmd.insert_function`).
    CmdInsertFunction,
    /// Differentiate with respect to `x` command label (`cmd.differentiate_x`).
    CmdDifferentiateX,
    /// Find the roots in `x` command label (`cmd.roots_x`).
    CmdRootsX,
    /// Factor in `x` command label (`cmd.factor_x`).
    CmdFactorX,
    /// Expand in `x` command label (`cmd.expand_x`).
    CmdExpandX,
    /// Show condition command label (`cmd.show_condition`).
    CmdShowCondition,
    /// Solve an inequality in `x` command label (`cmd.solve_inequality_x`).
    CmdSolveInequalityX,
    /// Scroll up command label (`cmd.scroll_up`).
    CmdScrollUp,
    /// Scroll down command label (`cmd.scroll_down`).
    CmdScrollDown,
    /// Scroll one page up command label (`cmd.page_up`).
    CmdPageUp,
    /// Scroll one page down command label (`cmd.page_down`).
    CmdPageDown,
    /// Scroll the result up command label (`cmd.scroll_result_up`).
    CmdScrollResultUp,
    /// Scroll the result down command label (`cmd.scroll_result_down`).
    CmdScrollResultDown,
    /// Scroll the result one page up command label (`cmd.scroll_result_page_up`).
    CmdScrollResultPageUp,
    /// Scroll the result one page down command label (`cmd.scroll_result_page_down`).
    CmdScrollResultPageDown,
    /// Scroll the result to the left command label
    /// (`cmd.scroll_result_left`).
    CmdScrollResultLeft,
    /// Scroll the result to the right command label
    /// (`cmd.scroll_result_right`).
    CmdScrollResultRight,
    /// Select the next omission of the result command label
    /// (`cmd.next_omission`).
    CmdNextOmission,
    /// Select the previous omission of the result command label
    /// (`cmd.previous_omission`).
    CmdPreviousOmission,
    /// Show more at the selected omission command label
    /// (`cmd.show_more`).
    CmdShowMore,
    /// Show less again command label
    /// (`cmd.show_less`).
    CmdShowLess,
    /// Show numbers with 6 significant digits command label (`cmd.digits_06`).
    CmdDigits06,
    /// Show numbers with 10 significant digits command label (`cmd.digits_10`).
    CmdDigits10,
    /// Show numbers with 12 significant digits command label (`cmd.digits_12`).
    CmdDigits12,
    /// Show numbers with 30 significant digits command label (`cmd.digits_30`).
    CmdDigits30,
    /// Show numbers in the next notation command label (`cmd.next_notation`).
    CmdNextNotation,
    /// Show numbers as integers and fractions command label (`cmd.notation_fraction`).
    CmdNotationFraction,
    /// Show numbers as decimals command label (`cmd.notation_decimal`).
    CmdNotationDecimal,
    /// Show numbers in scientific notation command label (`cmd.notation_scientific`).
    CmdNotationScientific,
    /// Show numbers in engineering notation command label (`cmd.notation_engineering`).
    CmdNotationEngineering,
    /// Show the approximate value alone command label (`cmd.show_approximate_only`).
    CmdShowApproximateOnly,
    /// Show the exact and the approximate value command label
    /// (`cmd.show_exact_and_approximate`).
    CmdShowExactAndApproximate,
    /// Show complex numbers in polar form command label (`cmd.show_polar`).
    CmdShowPolar,
    /// Compute with complex numbers command label (`cmd.use_complex_domain`).
    CmdUseComplexDomain,
    /// Compute with angles in degrees command label (`cmd.use_degrees`).
    CmdUseDegrees,
    /// Compute with hexadecimal numbers command label (`cmd.use_hexadecimal`).
    CmdUseHexadecimal,
    /// Reuse history entry input command label (`cmd.reuse_input`).
    CmdReuseInput,
    /// Reuse history entry result command label (`cmd.reuse_result`).
    CmdReuseResult,
    /// Command label: delete the selected entry of the history (`cmd.delete_entry`).
    CmdDeleteEntry,
    /// Command label: delete every entry of the history (`cmd.clear_history`).
    CmdClearHistory,
    /// Command label: undo an edit of the line (`cmd.undo_edit`).
    CmdUndoEdit,
    /// Command label: undo the deletion of an entry (`cmd.undo_deletion`).
    CmdUndoDeletion,
    /// Command label: undo the clearing of the history (`cmd.undo_clearing`).
    CmdUndoClearing,
    /// Command label: make an edit of the line again (`cmd.redo_edit`).
    CmdRedoEdit,
    /// Command label: make the deletion of an entry again (`cmd.redo_deletion`).
    CmdRedoDeletion,
    /// Command label: make the clearing of the history again (`cmd.redo_clearing`).
    CmdRedoClearing,
    /// Where the cursor is: at a place where something is missing
    /// (`cursor.at_hole`).
    CursorAtHole,
    /// Where the cursor is: in an absolute value (`cursor.in_absolute`).
    CursorInAbsolute,
    /// Where the cursor is: in the condition of a piecewise value
    /// (`cursor.in_condition`).
    CursorInCondition,
    /// Where the cursor is: in the degree of a root (`cursor.in_degree`).
    CursorInDegree,
    /// Where the cursor is: in a denominator (`cursor.in_denominator`).
    CursorInDenominator,
    /// Where the cursor is: in an exponent (`cursor.in_exponent`).
    CursorInExponent,
    /// Where the cursor is: in the line, outside every template
    /// (`cursor.in_line`).
    CursorInLine,
    /// Where the cursor is: in a numerator (`cursor.in_numerator`).
    CursorInNumerator,
    /// Where the cursor is: in the value of a piecewise value where its
    /// condition does not hold (`cursor.in_otherwise`).
    CursorInOtherwise,
    /// Where the cursor is: under a root (`cursor.in_radicand`).
    CursorInRadicand,
    /// Where the cursor is: in the value of a piecewise value where its
    /// condition holds (`cursor.in_value`).
    CursorInValue,
    /// Modal dialog default OK button label (`dialog.ok`).
    DialogOk,
    /// Modal dialog close button label (`dialog.close`).
    DialogClose,
    /// What the line with the display settings says while numbers are decimals
    /// (`display.decimal`).
    DisplayDecimal,
    /// How many significant digits numbers are shown with, with cardinal pluralization
    /// (`display.digits`).
    DisplayDigits,
    /// What the line with the display settings says for engineering notation
    /// (`display.engineering`).
    DisplayEngineering,
    /// What the line with the display settings says while results are exact
    /// (`display.exact`).
    DisplayExact,
    /// What the line with the display settings says while numbers are integers and
    /// fractions (`display.fraction`).
    DisplayFraction,
    /// What the line with the display settings says while angles are in radians
    /// (`display.radians`).
    DisplayRadians,
    /// What the line with the display settings says for scientific notation
    /// (`display.scientific`).
    DisplayScientific,
    /// Accessible name of the line with the display settings (`display.settings`).
    DisplaySettings,
    /// Explanation of the error `OutsideDomain` (`error.outside_domain`).
    ErrorOutsideDomain,
    /// Explanation of the error `VariableMismatch` (`error.variable_mismatch`).
    ErrorVariableMismatch,
    /// Explanation of the error `InvalidInterval` (`error.invalid_interval`).
    ErrorInvalidInterval,
    /// Explanation of the error `ContradictoryAssumptions`
    /// (`error.contradictory_assumptions`).
    ErrorContradictoryAssumptions,
    /// Explanation of the error `InvalidBinding` (`error.invalid_binding`).
    ErrorInvalidBinding,
    /// The function and which of its arguments is being written, and what the
    /// function does (`hint.argument`).
    HintArgument,
    /// How the function is written and what it does, for an argument that it does
    /// not take (`hint.call`).
    HintCall,
    /// How many digits of a formula are left out because no more of them fit,
    /// with cardinal pluralization (`math.full_digits`).
    MathFullDigits,
    /// How many factors of a formula are left out because no more of them fit,
    /// with cardinal pluralization (`math.full_factors`).
    MathFullFactors,
    /// How many levels of a formula are left out because no more of them fit,
    /// with cardinal pluralization (`math.full_levels`).
    MathFullLevels,
    /// How many terms of a formula are left out because no more of them fit,
    /// with cardinal pluralization (`math.full_terms`).
    MathFullTerms,
    /// How many digits of a formula are left out, with cardinal pluralization
    /// (`math.omitted_digits`).
    MathOmittedDigits,
    /// How many factors of a formula are left out, with cardinal pluralization
    /// (`math.omitted_factors`).
    MathOmittedFactors,
    /// How many levels of a formula are left out, with cardinal pluralization
    /// (`math.omitted_levels`).
    MathOmittedLevels,
    /// How many terms of a formula are left out, with cardinal pluralization
    /// (`math.omitted_terms`).
    MathOmittedTerms,
    /// Calculator context menu accessible name (`menu.calculator`).
    MenuCalculator,
    /// Clipboard menu title (`menu.clipboard`).
    MenuClipboard,
    /// Display submenu label (`menu.display`).
    MenuDisplay,
    /// History entry context menu title (`menu.history_entry`).
    MenuHistoryEntry,
    /// Operation submenu label (`menu.operation`).
    MenuOperation,
    /// Scroll submenu label (`menu.scroll`).
    MenuScroll,
    /// Command palette title and accessible heading (`palette.title`).
    PaletteTitle,
    /// Command palette query input placeholder (`palette.query_placeholder`).
    PaletteQueryPlaceholder,
    /// Command palette empty-result text (`palette.no_matches`).
    PaletteNoMatches,
    /// The name of the list in a panel of templates or functions
    /// (`panel.entries`).
    PanelEntries,
    /// The title of the panel of functions, constants and operations
    /// (`panel.functions`).
    PanelFunctions,
    /// How an operation is written in the terminal (`panel.in_terminal`).
    PanelInTerminal,
    /// What a panel says when no entry matches the query (`panel.no_matches`).
    PanelNoMatches,
    /// The name of the query line of a panel (`panel.query`).
    PanelQuery,
    /// What the empty query line of a panel shows (`panel.query_placeholder`).
    PanelQueryPlaceholder,
    /// The title of the panel of templates (`panel.templates`).
    PanelTemplates,
    /// Determinate percentage progress format (`progress.percent`).
    ProgressPercent,
    /// Determinate step progress format (`progress.step`).
    ProgressStep,
    /// Disabled reason: the input line is empty (`reason.line_empty`).
    ReasonLineEmpty,
    /// Disabled reason: the input line is incomplete or invalid (`reason.line_incomplete`).
    ReasonLineIncomplete,
    /// Disabled reason: no calculation job is running (`reason.no_job`).
    ReasonNoJob,
    /// Disabled reason: what runs is being cancelled already
    /// (`reason.cancelling`).
    ReasonCancelling,
    /// Disabled reason: as many jobs run as the job layer takes
    /// (`reason.no_room`).
    ReasonNoRoom,
    /// Disabled reason: there is no edit to undo (`reason.nothing_to_undo`).
    ReasonNothingToUndo,
    /// Disabled reason: there is no undone edit to redo (`reason.nothing_to_redo`).
    ReasonNothingToRedo,
    /// Why an operation cannot be chosen: kosmo does not submit it
    /// (`reason.cannot_run`).
    ReasonCannotRun,
    /// Why nothing can be inserted: the cursor is not in a formula
    /// (`reason.no_formula`).
    ReasonNoFormula,
    /// Why an operation cannot be chosen: only the terminal runs it
    /// (`reason.terminal_only`).
    ReasonTerminalOnly,
    /// Disabled reason: the locked version of kalyx cannot do it
    /// (`reason.not_supported`).
    ReasonNotSupported,
    /// Disabled reason: no entry of the history is selected (`reason.no_entry`).
    ReasonNoEntry,
    /// Disabled reason: the entry has no result, or none yet (`reason.no_result`).
    ReasonNoResult,
    /// Disabled reason: the result of the entry is an error (`reason.result_error`).
    ReasonResultError,
    /// Disabled reason: the result of the entry is a state, not a value (`reason.result_state`).
    ReasonResultState,
    /// Disabled reason: the line takes no result of this kind (`reason.result_kind`).
    ReasonResultKind,
    /// Reason of a disabled command: the line takes no such part of a result, such as a
    /// sign or a condition (`reason.part_kind`).
    ReasonPartKind,
    /// Disabled reason: the history has no entry (`reason.history_empty`).
    ReasonHistoryEmpty,
    /// Why an edit changed nothing: the line does not take the character
    /// (`refused.character`).
    RefusedCharacter,
    /// Why an edit changed nothing: the line would be too long
    /// (`refused.line_too_long`).
    RefusedLineTooLong,
    /// Why an edit changed nothing, for any other reason (`refused.other`).
    RefusedOther,
    /// Why an edit changed nothing: the text to insert is too long
    /// (`refused.text_too_long`).
    RefusedTextTooLong,
    /// Why an edit changed nothing: too much would stand inside one another
    /// (`refused.too_deep`).
    RefusedTooDeep,
    /// Why an edit changed nothing: a bracket has no partner, in the template to
    /// take apart or in the selection that would become the argument of a function
    /// (`refused.unpaired_bracket`).
    RefusedUnpairedBracket,
    /// What is wrong in the line: a right bracket without a left one
    /// (`wrong.bracket`).
    WrongBracket,
    /// What is wrong in the line: a character that no formula holds
    /// (`wrong.character`).
    WrongCharacter,
    /// What is wrong in the line: a comma after the last argument or outside of a function
    /// (`wrong.comma`).
    WrongComma,
    /// What is wrong in the line: a condition where a value must stand, or what follows a whole one
    /// (`wrong.condition`).
    WrongCondition,
    /// What is wrong in the line: an equals sign that gives no name a value
    /// (`wrong.equals`).
    WrongEquals,
    /// What is wrong in the line: something else where a name must stand
    /// (`wrong.name`).
    WrongName,
    /// What is wrong in the line: digits and points that form no number
    /// (`wrong.number`).
    WrongNumber,
    /// What is wrong in the line: a name that is given a value twice
    /// (`wrong.repeated_name`).
    WrongRepeatedName,
    /// What is wrong in the line: anything else that cannot stand where it does
    /// (`wrong.token`).
    WrongToken,
    /// Note below the line: the copy of a long result has what its formula leaves
    /// out on the screen (`note.copied_whole`).
    NoteCopiedWhole,
    /// Note below the line: the conditions of a value that was reused are not in the line (`note.left_out`).
    NoteLeftOut,
    /// Note below the line: nothing was copied or cut, because the formula has a hole
    /// (`note.not_copied_hole`).
    NoteNotCopiedHole,
    /// Note below the line: nothing was copied or cut, because the text is longer than
    /// the clipboard takes (`note.not_copied_long`).
    NoteNotCopiedLong,
    /// Note below the line: the operation that a recalled input came with or that was
    /// chosen in the panel of functions (`note.operation`).
    NoteOperation,
    /// Shell stop action label (`shell.stop`).
    ShellStop,
    /// Shell switch action label (`shell.switch`).
    ShellSwitch,
}

impl MessageId {
    /// Every externalized message identifier in canonical key order.
    pub const ALL: [MessageId; 165] = [
        MessageId::CalcWindowTitle,
        MessageId::CalcHistoryTitle,
        MessageId::CalcInputLabel,
        MessageId::CalcResultLabel,
        MessageId::CalcResultStale,
        MessageId::CalcHistoryCount,
        MessageId::CalcStatusRunning,
        MessageId::CalcStatusCancelled,
        MessageId::CalcConditionIf,
        MessageId::CalcConditionAnd,
        MessageId::CalcAssuming,
        MessageId::CalcApproximately,
        MessageId::CmdEvaluate,
        MessageId::CmdCancel,
        MessageId::CmdCopy,
        MessageId::CmdCut,
        MessageId::CmdPaste,
        MessageId::CmdUndo,
        MessageId::CmdRedo,
        MessageId::CmdToggleHighContrast,
        MessageId::CmdCycleFontTier,
        MessageId::CmdContextMenu,
        MessageId::CmdSwitchOperation,
        MessageId::CmdClearLine,
        MessageId::CmdInsertTemplate,
        MessageId::CmdInsertFunction,
        MessageId::CmdDifferentiateX,
        MessageId::CmdRootsX,
        MessageId::CmdFactorX,
        MessageId::CmdExpandX,
        MessageId::CmdShowCondition,
        MessageId::CmdSolveInequalityX,
        MessageId::CmdScrollUp,
        MessageId::CmdScrollDown,
        MessageId::CmdPageUp,
        MessageId::CmdPageDown,
        MessageId::CmdScrollResultUp,
        MessageId::CmdScrollResultDown,
        MessageId::CmdScrollResultPageUp,
        MessageId::CmdScrollResultPageDown,
        MessageId::CmdScrollResultLeft,
        MessageId::CmdScrollResultRight,
        MessageId::CmdNextOmission,
        MessageId::CmdPreviousOmission,
        MessageId::CmdShowMore,
        MessageId::CmdShowLess,
        MessageId::CmdDigits06,
        MessageId::CmdDigits10,
        MessageId::CmdDigits12,
        MessageId::CmdDigits30,
        MessageId::CmdNextNotation,
        MessageId::CmdNotationFraction,
        MessageId::CmdNotationDecimal,
        MessageId::CmdNotationScientific,
        MessageId::CmdNotationEngineering,
        MessageId::CmdShowApproximateOnly,
        MessageId::CmdShowExactAndApproximate,
        MessageId::CmdShowPolar,
        MessageId::CmdUseComplexDomain,
        MessageId::CmdUseDegrees,
        MessageId::CmdUseHexadecimal,
        MessageId::CmdReuseInput,
        MessageId::CmdReuseResult,
        MessageId::CmdDeleteEntry,
        MessageId::CmdClearHistory,
        MessageId::CmdUndoEdit,
        MessageId::CmdUndoDeletion,
        MessageId::CmdUndoClearing,
        MessageId::CmdRedoEdit,
        MessageId::CmdRedoDeletion,
        MessageId::CmdRedoClearing,
        MessageId::CursorAtHole,
        MessageId::CursorInAbsolute,
        MessageId::CursorInCondition,
        MessageId::CursorInDegree,
        MessageId::CursorInDenominator,
        MessageId::CursorInExponent,
        MessageId::CursorInLine,
        MessageId::CursorInNumerator,
        MessageId::CursorInOtherwise,
        MessageId::CursorInRadicand,
        MessageId::CursorInValue,
        MessageId::DialogOk,
        MessageId::DialogClose,
        MessageId::DisplayDecimal,
        MessageId::DisplayDigits,
        MessageId::DisplayEngineering,
        MessageId::DisplayExact,
        MessageId::DisplayFraction,
        MessageId::DisplayRadians,
        MessageId::DisplayScientific,
        MessageId::DisplaySettings,
        MessageId::ErrorOutsideDomain,
        MessageId::ErrorVariableMismatch,
        MessageId::ErrorInvalidInterval,
        MessageId::ErrorContradictoryAssumptions,
        MessageId::ErrorInvalidBinding,
        MessageId::HintArgument,
        MessageId::HintCall,
        MessageId::MathFullDigits,
        MessageId::MathFullFactors,
        MessageId::MathFullLevels,
        MessageId::MathFullTerms,
        MessageId::MathOmittedDigits,
        MessageId::MathOmittedFactors,
        MessageId::MathOmittedLevels,
        MessageId::MathOmittedTerms,
        MessageId::MenuCalculator,
        MessageId::MenuClipboard,
        MessageId::MenuDisplay,
        MessageId::MenuHistoryEntry,
        MessageId::MenuOperation,
        MessageId::MenuScroll,
        MessageId::PaletteTitle,
        MessageId::PaletteQueryPlaceholder,
        MessageId::PaletteNoMatches,
        MessageId::PanelEntries,
        MessageId::PanelFunctions,
        MessageId::PanelInTerminal,
        MessageId::PanelNoMatches,
        MessageId::PanelQuery,
        MessageId::PanelQueryPlaceholder,
        MessageId::PanelTemplates,
        MessageId::ProgressPercent,
        MessageId::ProgressStep,
        MessageId::ReasonLineEmpty,
        MessageId::ReasonLineIncomplete,
        MessageId::ReasonNoJob,
        MessageId::ReasonCancelling,
        MessageId::ReasonNoRoom,
        MessageId::ReasonNothingToUndo,
        MessageId::ReasonNothingToRedo,
        MessageId::ReasonCannotRun,
        MessageId::ReasonNoFormula,
        MessageId::ReasonTerminalOnly,
        MessageId::ReasonNotSupported,
        MessageId::ReasonNoEntry,
        MessageId::ReasonNoResult,
        MessageId::ReasonResultError,
        MessageId::ReasonResultState,
        MessageId::ReasonResultKind,
        MessageId::ReasonPartKind,
        MessageId::ReasonHistoryEmpty,
        MessageId::RefusedCharacter,
        MessageId::RefusedLineTooLong,
        MessageId::RefusedOther,
        MessageId::RefusedTextTooLong,
        MessageId::RefusedTooDeep,
        MessageId::RefusedUnpairedBracket,
        MessageId::WrongBracket,
        MessageId::WrongCharacter,
        MessageId::WrongComma,
        MessageId::WrongCondition,
        MessageId::WrongEquals,
        MessageId::WrongName,
        MessageId::WrongNumber,
        MessageId::WrongRepeatedName,
        MessageId::WrongToken,
        MessageId::NoteCopiedWhole,
        MessageId::NoteLeftOut,
        MessageId::NoteNotCopiedHole,
        MessageId::NoteNotCopiedLong,
        MessageId::NoteOperation,
        MessageId::ShellStop,
        MessageId::ShellSwitch,
    ];

    /// The string key used in `.msg` catalog files.
    pub const fn key(self) -> &'static str {
        match self {
            MessageId::CalcWindowTitle => "calc.window_title",
            MessageId::CalcHistoryTitle => "calc.history_title",
            MessageId::CalcInputLabel => "calc.input_label",
            MessageId::CalcResultLabel => "calc.result_label",
            MessageId::CalcResultStale => "calc.result_stale",
            MessageId::CalcHistoryCount => "calc.history_count",
            MessageId::CalcStatusRunning => "calc.status_running",
            MessageId::CalcStatusCancelled => "calc.status_cancelled",
            MessageId::CalcConditionIf => "calc.condition_if",
            MessageId::CalcConditionAnd => "calc.condition_and",
            MessageId::CalcAssuming => "calc.assuming",
            MessageId::CalcApproximately => "calc.approximately",
            MessageId::CmdEvaluate => "cmd.evaluate",
            MessageId::CmdCancel => "cmd.cancel",
            MessageId::CmdCopy => "cmd.copy",
            MessageId::CmdCut => "cmd.cut",
            MessageId::CmdPaste => "cmd.paste",
            MessageId::CmdUndo => "cmd.undo",
            MessageId::CmdRedo => "cmd.redo",
            MessageId::CmdToggleHighContrast => "cmd.toggle_high_contrast",
            MessageId::CmdCycleFontTier => "cmd.cycle_font_tier",
            MessageId::CmdContextMenu => "cmd.context_menu",
            MessageId::CmdSwitchOperation => "cmd.switch_operation",
            MessageId::CmdClearLine => "cmd.clear_line",
            MessageId::CmdInsertTemplate => "cmd.insert_template",
            MessageId::CmdInsertFunction => "cmd.insert_function",
            MessageId::CmdDifferentiateX => "cmd.differentiate_x",
            MessageId::CmdRootsX => "cmd.roots_x",
            MessageId::CmdFactorX => "cmd.factor_x",
            MessageId::CmdExpandX => "cmd.expand_x",
            MessageId::CmdShowCondition => "cmd.show_condition",
            MessageId::CmdSolveInequalityX => "cmd.solve_inequality_x",
            MessageId::CmdScrollUp => "cmd.scroll_up",
            MessageId::CmdScrollDown => "cmd.scroll_down",
            MessageId::CmdPageUp => "cmd.page_up",
            MessageId::CmdPageDown => "cmd.page_down",
            MessageId::CmdScrollResultUp => "cmd.scroll_result_up",
            MessageId::CmdScrollResultDown => "cmd.scroll_result_down",
            MessageId::CmdScrollResultPageUp => "cmd.scroll_result_page_up",
            MessageId::CmdScrollResultPageDown => "cmd.scroll_result_page_down",
            MessageId::CmdScrollResultLeft => "cmd.scroll_result_left",
            MessageId::CmdScrollResultRight => "cmd.scroll_result_right",
            MessageId::CmdNextOmission => "cmd.next_omission",
            MessageId::CmdPreviousOmission => "cmd.previous_omission",
            MessageId::CmdShowMore => "cmd.show_more",
            MessageId::CmdShowLess => "cmd.show_less",
            MessageId::CmdDigits06 => "cmd.digits_06",
            MessageId::CmdDigits10 => "cmd.digits_10",
            MessageId::CmdDigits12 => "cmd.digits_12",
            MessageId::CmdDigits30 => "cmd.digits_30",
            MessageId::CmdNextNotation => "cmd.next_notation",
            MessageId::CmdNotationFraction => "cmd.notation_fraction",
            MessageId::CmdNotationDecimal => "cmd.notation_decimal",
            MessageId::CmdNotationScientific => "cmd.notation_scientific",
            MessageId::CmdNotationEngineering => "cmd.notation_engineering",
            MessageId::CmdShowApproximateOnly => "cmd.show_approximate_only",
            MessageId::CmdShowExactAndApproximate => "cmd.show_exact_and_approximate",
            MessageId::CmdShowPolar => "cmd.show_polar",
            MessageId::CmdUseComplexDomain => "cmd.use_complex_domain",
            MessageId::CmdUseDegrees => "cmd.use_degrees",
            MessageId::CmdUseHexadecimal => "cmd.use_hexadecimal",
            MessageId::CmdReuseInput => "cmd.reuse_input",
            MessageId::CmdReuseResult => "cmd.reuse_result",
            MessageId::CmdDeleteEntry => "cmd.delete_entry",
            MessageId::CmdClearHistory => "cmd.clear_history",
            MessageId::CmdUndoEdit => "cmd.undo_edit",
            MessageId::CmdUndoDeletion => "cmd.undo_deletion",
            MessageId::CmdUndoClearing => "cmd.undo_clearing",
            MessageId::CmdRedoEdit => "cmd.redo_edit",
            MessageId::CmdRedoDeletion => "cmd.redo_deletion",
            MessageId::CmdRedoClearing => "cmd.redo_clearing",
            MessageId::CursorAtHole => "cursor.at_hole",
            MessageId::CursorInAbsolute => "cursor.in_absolute",
            MessageId::CursorInCondition => "cursor.in_condition",
            MessageId::CursorInDegree => "cursor.in_degree",
            MessageId::CursorInDenominator => "cursor.in_denominator",
            MessageId::CursorInExponent => "cursor.in_exponent",
            MessageId::CursorInLine => "cursor.in_line",
            MessageId::CursorInNumerator => "cursor.in_numerator",
            MessageId::CursorInOtherwise => "cursor.in_otherwise",
            MessageId::CursorInRadicand => "cursor.in_radicand",
            MessageId::CursorInValue => "cursor.in_value",
            MessageId::DialogOk => "dialog.ok",
            MessageId::DialogClose => "dialog.close",
            MessageId::DisplayDecimal => "display.decimal",
            MessageId::DisplayDigits => "display.digits",
            MessageId::DisplayEngineering => "display.engineering",
            MessageId::DisplayExact => "display.exact",
            MessageId::DisplayFraction => "display.fraction",
            MessageId::DisplayRadians => "display.radians",
            MessageId::DisplayScientific => "display.scientific",
            MessageId::DisplaySettings => "display.settings",
            MessageId::ErrorOutsideDomain => "error.outside_domain",
            MessageId::ErrorVariableMismatch => "error.variable_mismatch",
            MessageId::ErrorInvalidInterval => "error.invalid_interval",
            MessageId::ErrorContradictoryAssumptions => "error.contradictory_assumptions",
            MessageId::ErrorInvalidBinding => "error.invalid_binding",
            MessageId::HintArgument => "hint.argument",
            MessageId::HintCall => "hint.call",
            MessageId::MathFullDigits => "math.full_digits",
            MessageId::MathFullFactors => "math.full_factors",
            MessageId::MathFullLevels => "math.full_levels",
            MessageId::MathFullTerms => "math.full_terms",
            MessageId::MathOmittedDigits => "math.omitted_digits",
            MessageId::MathOmittedFactors => "math.omitted_factors",
            MessageId::MathOmittedLevels => "math.omitted_levels",
            MessageId::MathOmittedTerms => "math.omitted_terms",
            MessageId::MenuCalculator => "menu.calculator",
            MessageId::MenuClipboard => "menu.clipboard",
            MessageId::MenuDisplay => "menu.display",
            MessageId::MenuHistoryEntry => "menu.history_entry",
            MessageId::MenuOperation => "menu.operation",
            MessageId::MenuScroll => "menu.scroll",
            MessageId::PaletteTitle => "palette.title",
            MessageId::PaletteQueryPlaceholder => "palette.query_placeholder",
            MessageId::PaletteNoMatches => "palette.no_matches",
            MessageId::PanelEntries => "panel.entries",
            MessageId::PanelFunctions => "panel.functions",
            MessageId::PanelInTerminal => "panel.in_terminal",
            MessageId::PanelNoMatches => "panel.no_matches",
            MessageId::PanelQuery => "panel.query",
            MessageId::PanelQueryPlaceholder => "panel.query_placeholder",
            MessageId::PanelTemplates => "panel.templates",
            MessageId::ProgressPercent => "progress.percent",
            MessageId::ProgressStep => "progress.step",
            MessageId::ReasonLineEmpty => "reason.line_empty",
            MessageId::ReasonLineIncomplete => "reason.line_incomplete",
            MessageId::ReasonNoJob => "reason.no_job",
            MessageId::ReasonCancelling => "reason.cancelling",
            MessageId::ReasonNoRoom => "reason.no_room",
            MessageId::ReasonNothingToUndo => "reason.nothing_to_undo",
            MessageId::ReasonNothingToRedo => "reason.nothing_to_redo",
            MessageId::ReasonCannotRun => "reason.cannot_run",
            MessageId::ReasonNoFormula => "reason.no_formula",
            MessageId::ReasonTerminalOnly => "reason.terminal_only",
            MessageId::ReasonNotSupported => "reason.not_supported",
            MessageId::ReasonNoEntry => "reason.no_entry",
            MessageId::ReasonNoResult => "reason.no_result",
            MessageId::ReasonResultError => "reason.result_error",
            MessageId::ReasonResultState => "reason.result_state",
            MessageId::ReasonResultKind => "reason.result_kind",
            MessageId::ReasonPartKind => "reason.part_kind",
            MessageId::ReasonHistoryEmpty => "reason.history_empty",
            MessageId::RefusedCharacter => "refused.character",
            MessageId::RefusedLineTooLong => "refused.line_too_long",
            MessageId::RefusedOther => "refused.other",
            MessageId::RefusedTextTooLong => "refused.text_too_long",
            MessageId::RefusedTooDeep => "refused.too_deep",
            MessageId::RefusedUnpairedBracket => "refused.unpaired_bracket",
            MessageId::WrongBracket => "wrong.bracket",
            MessageId::WrongCharacter => "wrong.character",
            MessageId::WrongComma => "wrong.comma",
            MessageId::WrongCondition => "wrong.condition",
            MessageId::WrongEquals => "wrong.equals",
            MessageId::WrongName => "wrong.name",
            MessageId::WrongNumber => "wrong.number",
            MessageId::WrongRepeatedName => "wrong.repeated_name",
            MessageId::WrongToken => "wrong.token",
            MessageId::NoteCopiedWhole => "note.copied_whole",
            MessageId::NoteLeftOut => "note.left_out",
            MessageId::NoteNotCopiedHole => "note.not_copied_hole",
            MessageId::NoteNotCopiedLong => "note.not_copied_long",
            MessageId::NoteOperation => "note.operation",
            MessageId::ShellStop => "shell.stop",
            MessageId::ShellSwitch => "shell.switch",
        }
    }

    /// Parses a `.msg` key string into a typed [`MessageId`].
    pub fn from_key(key: &str) -> Option<MessageId> {
        Self::ALL.into_iter().find(|id| id.key() == key)
    }

    /// The placeholder names expected by this message.
    pub const fn expected_placeholders(self) -> &'static [&'static str] {
        match self {
            MessageId::CalcHistoryCount
            | MessageId::DisplayDigits
            | MessageId::MathFullDigits
            | MessageId::MathFullFactors
            | MessageId::MathFullLevels
            | MessageId::MathFullTerms
            | MessageId::MathOmittedDigits
            | MessageId::MathOmittedFactors
            | MessageId::MathOmittedLevels
            | MessageId::MathOmittedTerms => &["count"],
            MessageId::HintArgument => &["explanation", "function", "name", "number"],
            MessageId::HintCall => &["explanation", "signature"],
            MessageId::PanelInTerminal => &["command"],
            MessageId::NoteLeftOut => &["conditions"],
            MessageId::NoteNotCopiedLong => &["bytes", "limit"],
            MessageId::NoteOperation => &["operation"],
            MessageId::ProgressPercent => &["percent"],
            MessageId::ProgressStep => &["current", "total"],
            _ => &[],
        }
    }
}

/// Cardinal plural category for shell UI count messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluralCategory {
    /// Singular (`n == 1`).
    One,
    /// Plural / default (`n != 1`).
    Other,
}

/// Cardinal plural selection rule compiled into [`LocaleData`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PluralRule {
    /// Standard Western European cardinal rule: `one` iff `n == 1`, else `other`.
    CardinalOneOther,
}

impl PluralRule {
    /// Selects the plural category for cardinal count `n`.
    pub const fn select(self, n: u64) -> PluralCategory {
        match self {
            PluralRule::CardinalOneOther => {
                if n == 1 {
                    PluralCategory::One
                } else {
                    PluralCategory::Other
                }
            }
        }
    }
}

/// Compiled-in locale formatting data (five keys) for shell UI chrome.
///
/// Mathematical input and exact outputs never read these separators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocaleData {
    /// Decimal separator for shell numbers (e.g. `.` in `en`, `,` in `de`).
    pub decimal_separator: &'static str,
    /// Thousands grouping separator for shell numbers (e.g. `,` in `en`, `.` in `de`).
    pub grouping_separator: &'static str,
    /// Percent symbol (`%`).
    pub percent_symbol: &'static str,
    /// List concatenation separator (`", "`).
    pub list_separator: &'static str,
    /// Cardinal plural rule.
    pub plural_rule: PluralRule,
}

const LOCALE_DATA_EN: LocaleData = LocaleData {
    decimal_separator: ".",
    grouping_separator: ",",
    percent_symbol: "%",
    list_separator: ", ",
    plural_rule: PluralRule::CardinalOneOther,
};

const LOCALE_DATA_DE: LocaleData = LocaleData {
    decimal_separator: ",",
    grouping_separator: ".",
    percent_symbol: "%",
    list_separator: ", ",
    plural_rule: PluralRule::CardinalOneOther,
};

const LOCALE_DATA_QPS: LocaleData = LocaleData {
    decimal_separator: ".",
    grouping_separator: ",",
    percent_symbol: "%",
    list_separator: ", ",
    plural_rule: PluralRule::CardinalOneOther,
};

impl LocaleData {
    /// Returns the compiled-in locale data for `locale`.
    pub const fn for_locale(locale: Locale) -> LocaleData {
        match locale {
            Locale::En => LOCALE_DATA_EN,
            Locale::De => LOCALE_DATA_DE,
            Locale::QpsPloc => LOCALE_DATA_QPS,
        }
    }

    /// Rejects runtime loading of external locale data files without accessing
    /// the filesystem. All locale data is statically compiled into the binary.
    pub fn load_external(path: &str) -> Result<LocaleData, L10nError> {
        let _ = path;
        Err(L10nError::ExternalDataForbidden)
    }

    /// Formats a shell decimal number (`integer` and fractional digits `fraction`)
    /// using this locale's decimal separator.
    pub fn format_decimal(&self, integer: i64, fraction: &str) -> String {
        if fraction.is_empty() {
            integer.to_string()
        } else {
            format!("{integer}{}{fraction}", self.decimal_separator)
        }
    }

    /// Formats a slice of shell list labels joined by `list_separator`.
    pub fn join_list(&self, items: &[&str]) -> String {
        items.join(self.list_separator)
    }

    /// Exact byte size of the static string slices stored in this locale record.
    const fn string_bytes(&self) -> usize {
        self.decimal_separator.len()
            + self.grouping_separator.len()
            + self.percent_symbol.len()
            + self.list_separator.len()
    }
}

/// Exact static byte counts of compiled-in localization assets and tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompiledL10nSize {
    /// Bytes of `assets/l10n/en.msg`.
    pub en_catalog_bytes: usize,
    /// Bytes of `assets/l10n/de.msg`.
    pub de_catalog_bytes: usize,
    /// Bytes of `assets/l10n/functions.en.msg` and
    /// `assets/l10n/functions.de.msg`.
    pub function_text_bytes: usize,
    /// Bytes of the compiled-in [`LocaleData`] tables (structs + string data)
    /// across all three locales (`en`, `de`, `qps-ploc`).
    pub locale_data_bytes: usize,
    /// Combined total compiled-in localization bytes.
    pub total_bytes: usize,
}

/// Returns the exact static byte size of all compiled-in message catalogs and
/// locale data tables.
pub const fn compiled_l10n_size() -> CompiledL10nSize {
    let en_catalog_bytes = EN_RAW.len();
    let de_catalog_bytes = DE_RAW.len();
    let function_text_bytes = EN_FUNCTIONS.len() + DE_FUNCTIONS.len();
    let struct_bytes = 3 * std::mem::size_of::<LocaleData>();
    let str_bytes = LOCALE_DATA_EN.string_bytes()
        + LOCALE_DATA_DE.string_bytes()
        + LOCALE_DATA_QPS.string_bytes();
    let locale_data_bytes = struct_bytes + str_bytes;
    CompiledL10nSize {
        en_catalog_bytes,
        de_catalog_bytes,
        function_text_bytes,
        locale_data_bytes,
        total_bytes: en_catalog_bytes + de_catalog_bytes + function_text_bytes + locale_data_bytes,
    }
}

/// Localization parsing, validation, formatting or boundary error.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum L10nError {
    /// A `.msg` line did not match `key = value` syntax.
    Syntax {
        /// 1-based line number.
        line: usize,
    },
    /// A `.msg` file defined the same key twice.
    DuplicateKey {
        /// The duplicated key.
        key: String,
        /// 1-based line number of the second definition.
        line: usize,
    },
    /// A required message key is absent from the catalog.
    MissingKey {
        /// The missing key.
        key: String,
    },
    /// The catalog contains a key absent from the reference catalog or schema.
    ExtraKey {
        /// The unexpected key.
        key: String,
    },
    /// The placeholder set for `key` differs from the reference catalog.
    PlaceholderMismatch {
        /// The message key.
        key: String,
        /// Sorted placeholder names expected by the reference catalog.
        expected: Vec<String>,
        /// Sorted placeholder names found in the target catalog.
        found: Vec<String>,
    },
    /// The plural structure or selector variable for `key` differs from the
    /// reference catalog.
    PluralMismatch {
        /// The message key.
        key: String,
        /// Selector variable expected by the reference catalog (`None` if plain).
        expected_var: Option<String>,
        /// Selector variable found in the target catalog (`None` if plain).
        found_var: Option<String>,
    },
    /// Formatting a message lacked a required placeholder argument.
    MissingArgument {
        /// The message key.
        key: String,
        /// The missing placeholder name.
        name: String,
    },
    /// Runtime external locale data loading is forbidden.
    ExternalDataForbidden,
}

impl fmt::Display for L10nError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            L10nError::Syntax { line } => write!(f, "invalid catalog entry on line {line}"),
            L10nError::DuplicateKey { key, line } => {
                write!(f, "duplicate catalog key `{key}` on line {line}")
            }
            L10nError::MissingKey { key } => write!(f, "missing catalog key `{key}`"),
            L10nError::ExtraKey { key } => write!(f, "unexpected catalog key `{key}`"),
            L10nError::PlaceholderMismatch {
                key,
                expected,
                found,
            } => write!(
                f,
                "placeholder mismatch for `{key}`: expected {expected:?}, found {found:?}"
            ),
            L10nError::PluralMismatch {
                key,
                expected_var,
                found_var,
            } => write!(
                f,
                "plural structure mismatch for `{key}`: expected {expected_var:?}, found {found_var:?}"
            ),
            L10nError::MissingArgument { key, name } => {
                write!(f, "missing argument `{name}` for message `{key}`")
            }
            L10nError::ExternalDataForbidden => {
                write!(f, "external locale data loading is forbidden")
            }
        }
    }
}

impl std::error::Error for L10nError {}

/// A parsed, deterministic message catalog for a [`Locale`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    locale: Locale,
    entries: BTreeMap<String, String>,
    data: LocaleData,
}

impl Catalog {
    /// Parses a `.msg` source string for `locale`.
    pub fn parse(raw: &str, locale: Locale) -> Result<Catalog, L10nError> {
        let mut entries = BTreeMap::new();
        for (idx, line) in raw.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once(" = ") else {
                return Err(L10nError::Syntax { line: line_no });
            };
            let key = raw_key.trim();
            if key.is_empty() || raw_val.trim().is_empty() {
                return Err(L10nError::Syntax { line: line_no });
            }
            if validate_template_shape(raw_val).is_err() {
                return Err(L10nError::Syntax { line: line_no });
            }
            if entries
                .insert(key.to_string(), raw_val.to_string())
                .is_some()
            {
                return Err(L10nError::DuplicateKey {
                    key: key.to_string(),
                    line: line_no,
                });
            }
        }
        Ok(Catalog {
            locale,
            entries,
            data: LocaleData::for_locale(locale),
        })
    }

    /// Builds the compiled-in catalog for `locale`.
    pub fn builtin(locale: Locale) -> Result<Catalog, L10nError> {
        Catalog::compiled(locale, EN_RAW, DE_RAW)
    }

    /// Builds the compiled-in texts for `locale` that name the templates,
    /// explain the functions, the constants and the operations and say where
    /// they are defined. No [`MessageId`] names them: [`text`](Catalog::text)
    /// finds each by its key, such as `function.sin`.
    pub fn functions(locale: Locale) -> Result<Catalog, L10nError> {
        Catalog::compiled(locale, EN_FUNCTIONS, DE_FUNCTIONS)
    }

    /// The catalog for `locale` of the source `en` and its translation `de`.
    fn compiled(locale: Locale, en: &str, de: &str) -> Result<Catalog, L10nError> {
        match locale {
            Locale::En => Catalog::parse(en, Locale::En),
            Locale::De => Catalog::parse(de, Locale::De),
            Locale::QpsPloc => {
                let en = Catalog::parse(en, Locale::En)?;
                let entries = en
                    .entries
                    .into_iter()
                    .map(|(k, v)| (k, pseudo_localize(&v)))
                    .collect();
                Ok(Catalog {
                    locale: Locale::QpsPloc,
                    entries,
                    data: LocaleData::for_locale(Locale::QpsPloc),
                })
            }
        }
    }

    /// Validates that `target` has the exact key set and placeholder sets of
    /// `reference` and covers every [`MessageId::ALL`] variant.
    pub fn validate(reference: &Catalog, target: &Catalog) -> Result<(), L10nError> {
        for id in MessageId::ALL {
            let key = id.key();
            if !reference.entries.contains_key(key) {
                return Err(L10nError::MissingKey {
                    key: key.to_string(),
                });
            }
            if !target.entries.contains_key(key) {
                return Err(L10nError::MissingKey {
                    key: key.to_string(),
                });
            }
        }
        for key in reference.entries.keys() {
            if MessageId::from_key(key).is_none() {
                return Err(L10nError::ExtraKey { key: key.clone() });
            }
            if !target.entries.contains_key(key) {
                return Err(L10nError::MissingKey { key: key.clone() });
            }
        }
        for key in target.entries.keys() {
            if !reference.entries.contains_key(key) {
                return Err(L10nError::ExtraKey { key: key.clone() });
            }
        }
        for (key, ref_tmpl) in &reference.entries {
            let Some(tgt_tmpl) = target.entries.get(key) else {
                return Err(L10nError::MissingKey { key: key.clone() });
            };
            let ref_shape =
                validate_template_shape(ref_tmpl).map_err(|()| L10nError::Syntax { line: 0 })?;
            let tgt_shape =
                validate_template_shape(tgt_tmpl).map_err(|()| L10nError::Syntax { line: 0 })?;
            if let Some(id) = MessageId::from_key(key) {
                let schema_expected: BTreeSet<String> = id
                    .expected_placeholders()
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect();
                if ref_shape.placeholders != schema_expected {
                    return Err(L10nError::PlaceholderMismatch {
                        key: key.clone(),
                        expected: schema_expected.into_iter().collect(),
                        found: ref_shape.placeholders.into_iter().collect(),
                    });
                }
            }
            if ref_shape.placeholders != tgt_shape.placeholders {
                return Err(L10nError::PlaceholderMismatch {
                    key: key.clone(),
                    expected: ref_shape.placeholders.into_iter().collect(),
                    found: tgt_shape.placeholders.into_iter().collect(),
                });
            }
            if ref_shape.plural_var != tgt_shape.plural_var {
                return Err(L10nError::PluralMismatch {
                    key: key.clone(),
                    expected_var: ref_shape.plural_var,
                    found_var: tgt_shape.plural_var,
                });
            }
        }
        Ok(())
    }

    /// The locale of this catalog.
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// The compiled-in locale formatting data for this catalog.
    pub const fn data(&self) -> LocaleData {
        self.data
    }

    /// The raw template for `id`, if present.
    pub fn raw(&self, id: MessageId) -> Option<&str> {
        self.entries.get(id.key()).map(String::as_str)
    }

    /// The text with the key `key`, if present.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    /// The keys of the catalog in ascending order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Formats a simple or placeholder message `id` with `args`.
    pub fn format(&self, id: MessageId, args: &[(&str, &str)]) -> Result<String, L10nError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::l10n_format");
        let key = id.key();
        let Some(template) = self.entries.get(key) else {
            return Err(L10nError::MissingKey {
                key: key.to_string(),
            });
        };
        substitute_placeholders(key, template, args)
    }

    /// Formats a cardinal plural message `id` using `count_arg` (`(name, value)`)
    /// and any additional `extra` placeholder arguments.
    pub fn format_count(
        &self,
        id: MessageId,
        count_arg: (&str, u64),
        extra: &[(&str, &str)],
    ) -> Result<String, L10nError> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-ui::l10n_format");
        let key = id.key();
        let Some(template) = self.entries.get(key) else {
            return Err(L10nError::MissingKey {
                key: key.to_string(),
            });
        };
        let count_text = count_arg.1.to_string();
        let mut all_args: Vec<(&str, &str)> = Vec::with_capacity(extra.len() + 1);
        all_args.push((count_arg.0, &count_text));
        all_args.extend_from_slice(extra);
        let category = self.data.plural_rule.select(count_arg.1);
        if let Ok(Some((var, one_branch, other_branch))) = parse_plural_strict(template) {
            if var != count_arg.0 {
                return Err(L10nError::MissingArgument {
                    key: key.to_string(),
                    name: var.to_string(),
                });
            }
            let chosen = match category {
                PluralCategory::One => one_branch,
                PluralCategory::Other => other_branch,
            };
            return substitute_placeholders(key, chosen, &all_args);
        }
        substitute_placeholders(key, template, &all_args)
    }
}

struct TemplateShape {
    plural_var: Option<String>,
    placeholders: BTreeSet<String>,
}

fn is_valid_ident(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// Strictly parses a top-level `{var|one:<branch>|other:<branch>}` plural template.
///
/// Returns `Ok(None)` for plain templates that do not use plural syntax, `Ok(Some(...))`
/// for a well-formed plural template, and `Err(())` for malformed plural templates.
fn parse_plural_strict(template: &str) -> Result<Option<(&str, &str, &str)>, ()> {
    if !(template.starts_with('{') && template.ends_with('}') && template.contains('|')) {
        return Ok(None);
    }
    let inner = &template[1..template.len() - 1];
    let (var, rest) = inner.split_once('|').ok_or(())?;
    if !is_valid_ident(var) {
        return Err(());
    }
    let after_one = rest.strip_prefix("one:").ok_or(())?;
    let (one_branch, other_branch) = after_one.split_once("|other:").ok_or(())?;
    if one_branch.contains('|')
        || other_branch.contains('|')
        || one_branch.trim().is_empty()
        || other_branch.trim().is_empty()
    {
        return Err(());
    }
    Ok(Some((var, one_branch, other_branch)))
}

/// Validates brace balance, placeholder identifiers, and plural syntax, returning
/// the extracted template shape.
fn validate_template_shape(template: &str) -> Result<TemplateShape, ()> {
    let mut placeholders = BTreeSet::new();
    if let Some((var, one_branch, other_branch)) = parse_plural_strict(template)? {
        placeholders.insert(var.to_string());
        validate_plain_placeholders(one_branch, &mut placeholders)?;
        validate_plain_placeholders(other_branch, &mut placeholders)?;
        return Ok(TemplateShape {
            plural_var: Some(var.to_string()),
            placeholders,
        });
    }
    validate_plain_placeholders(template, &mut placeholders)?;
    Ok(TemplateShape {
        plural_var: None,
        placeholders,
    })
}

fn validate_plain_placeholders(text: &str, out: &mut BTreeSet<String>) -> Result<(), ()> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let rel_end = text[i + 1..].find('}').ok_or(())?;
                let name = &text[i + 1..i + 1 + rel_end];
                if name.contains('{') || name.contains('|') || !is_valid_ident(name) {
                    return Err(());
                }
                out.insert(name.to_string());
                i += rel_end + 2;
            }
            b'}' => return Err(()),
            _ => i += 1,
        }
    }
    Ok(())
}

fn substitute_placeholders(
    key: &str,
    template: &str,
    args: &[(&str, &str)],
) -> Result<String, L10nError> {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let Some(rel_end) = template[i + 1..].find('}') else {
                    return Err(L10nError::Syntax { line: 0 });
                };
                let name = &template[i + 1..i + 1 + rel_end];
                if name.contains('{') || name.contains('|') || !is_valid_ident(name) {
                    return Err(L10nError::Syntax { line: 0 });
                }
                let Some((_, value)) = args.iter().find(|(arg, _)| *arg == name) else {
                    return Err(L10nError::MissingArgument {
                        key: key.to_string(),
                        name: name.to_string(),
                    });
                };
                out.push_str(value);
                i += rel_end + 2;
            }
            b'}' => return Err(L10nError::Syntax { line: 0 }),
            _ => {
                let Some(ch) = template[i..].chars().next() else {
                    break;
                };
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    Ok(out)
}

/// Deterministic pseudo-localization (`qps-ploc`): accents ASCII letters using
/// Latin-1 Supplement characters (`U+00C0..=U+00FF`) covered by both interface
/// fonts, pads visible text by at least 35%, wraps in `[...]`, and preserves
/// `{placeholder}` and `{var|one:...|other:...}` syntax intact.
pub fn pseudo_localize(template: &str) -> String {
    if let Ok(Some((var, one_branch, other_branch))) = parse_plural_strict(template) {
        return format!(
            "{{{var}|one:{}|other:{}}}",
            pseudo_segment(one_branch),
            pseudo_segment(other_branch)
        );
    }
    pseudo_segment(template)
}

fn pseudo_segment(segment: &str) -> String {
    const PAD: [char; 6] = [
        '~', '\u{00E0}', '\u{00E9}', '\u{00EE}', '\u{00F4}', '\u{00FB}',
    ];
    let mut accented = String::with_capacity(segment.len() * 2);
    let mut visible_chars: usize = 0;
    let mut rest = segment;
    while !rest.is_empty() {
        if let Some(open) = rest.find('{') {
            for ch in rest[..open].chars() {
                accented.push(accent_char(ch));
                visible_chars += 1;
            }
            let after_open = &rest[open + 1..];
            if let Some(close) = after_open.find('}') {
                accented.push('{');
                accented.push_str(&after_open[..close]);
                accented.push('}');
                rest = &after_open[close + 1..];
            } else {
                accented.push('{');
                visible_chars += 1;
                rest = after_open;
            }
        } else {
            for ch in rest.chars() {
                accented.push(accent_char(ch));
                visible_chars += 1;
            }
            break;
        }
    }
    let pad_len = (visible_chars * 35).div_ceil(100).max(2);
    let mut out = String::with_capacity(accented.len() + pad_len + 4);
    out.push('[');
    out.push_str(&accented);
    out.push(' ');
    for i in 0..pad_len {
        out.push(PAD[i % PAD.len()]);
    }
    out.push(']');
    out
}

/// Maps ASCII letters to Latin-1 Supplement (`U+00C0..=U+00FF`) accented
/// equivalents covered by Fira Sans and Fira Mono.
const fn accent_char(ch: char) -> char {
    match ch {
        'A' => '\u{00C0}',
        'C' => '\u{00C7}',
        'D' => '\u{00D0}',
        'E' => '\u{00C9}',
        'I' => '\u{00CE}',
        'N' => '\u{00D1}',
        'O' => '\u{00D3}',
        'P' => '\u{00DE}',
        'U' => '\u{00DB}',
        'Y' => '\u{00DD}',
        'a' => '\u{00E1}',
        'c' => '\u{00E7}',
        'd' => '\u{00F0}',
        'e' => '\u{00E9}',
        'i' => '\u{00EE}',
        'n' => '\u{00F1}',
        'o' => '\u{00F3}',
        'p' => '\u{00FE}',
        'u' => '\u{00FB}',
        'y' => '\u{00FD}',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use kosmo_math_model::{Completeness, EditBuffer, Item};
    use kosmo_text::{FontSet, MONO, SANS, TextStyle};

    use super::*;
    use crate::tokens::{FontSize, TOKENS};

    const SANS_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firasans/FiraSans-Regular.ttf");
    const MONO_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamono/FiraMono-Regular.ttf");
    const MATH_BYTES: &[u8] =
        include_bytes!("../../text/assets/fonts/firamath/FiraMath-Regular.otf");

    #[test]
    fn builtin_catalogs_validate_and_format_all_messages() {
        let en = Catalog::builtin(Locale::En).unwrap();
        let de = Catalog::builtin(Locale::De).unwrap();
        let qps = Catalog::builtin(Locale::QpsPloc).unwrap();
        assert_eq!(Catalog::validate(&en, &de), Ok(()));
        assert_eq!(Catalog::validate(&en, &qps), Ok(()));

        assert_eq!(Locale::from_tag("en"), Some(Locale::En));
        assert_eq!(Locale::from_tag("de"), Some(Locale::De));
        assert_eq!(Locale::from_tag("qps-ploc"), Some(Locale::QpsPloc));
        assert_eq!(Locale::from_tag("fr"), None);
        assert_eq!(en.locale(), Locale::En);
        assert_eq!(en.raw(MessageId::DialogOk), Some("OK"));

        let simple_expected: [(MessageId, &str, &str); 147] = [
            (MessageId::CalcApproximately, "approximately", "ungefähr"),
            (MessageId::CmdDigits06, "6 Digits", "6 Ziffern"),
            (MessageId::CmdDigits10, "10 Digits", "10 Ziffern"),
            (MessageId::CmdDigits12, "12 Digits", "12 Ziffern"),
            (MessageId::CmdDigits30, "30 Digits", "30 Ziffern"),
            (
                MessageId::CmdNextNotation,
                "Next Notation",
                "Nächste Darstellung",
            ),
            (
                MessageId::CmdNotationFraction,
                "Fraction Notation",
                "Darstellung: Bruch",
            ),
            (
                MessageId::CmdNotationDecimal,
                "Decimal Notation",
                "Darstellung: dezimal",
            ),
            (
                MessageId::CmdNotationScientific,
                "Scientific Notation",
                "Darstellung: wissenschaftlich",
            ),
            (
                MessageId::CmdNotationEngineering,
                "Engineering Notation",
                "Darstellung: technisch",
            ),
            (
                MessageId::CmdShowApproximateOnly,
                "Show Approximate Only",
                "Nur Näherung zeigen",
            ),
            (
                MessageId::CmdShowExactAndApproximate,
                "Show Exact and Approximate",
                "Exakt und Näherung zeigen",
            ),
            (
                MessageId::CmdShowPolar,
                "Show Polar Form",
                "Polarform zeigen",
            ),
            (
                MessageId::CmdUseComplexDomain,
                "Use Complex Domain",
                "Komplex rechnen",
            ),
            (MessageId::CmdUseDegrees, "Use Degrees", "In Grad rechnen"),
            (
                MessageId::CmdUseHexadecimal,
                "Use Hexadecimal",
                "Hexadezimal rechnen",
            ),
            (MessageId::DisplayDecimal, "Decimal", "Dezimal"),
            (MessageId::DisplayEngineering, "Engineering", "Technisch"),
            (MessageId::DisplayExact, "Exact", "Exakt"),
            (MessageId::DisplayFraction, "Fraction", "Bruch"),
            (MessageId::DisplayRadians, "Radians", "Bogenmaß"),
            (
                MessageId::DisplayScientific,
                "Scientific",
                "Wissenschaftlich",
            ),
            (
                MessageId::DisplaySettings,
                "Display settings",
                "Anzeigeeinstellungen",
            ),
            (MessageId::MenuDisplay, "Display", "Anzeige"),
            (
                MessageId::ReasonNotSupported,
                "Not supported by this version of kalyx",
                "Diese Version von kalyx unterstützt das nicht",
            ),
            (MessageId::CalcWindowTitle, "Calculator", "Rechner"),
            (MessageId::CalcHistoryTitle, "History", "Verlauf"),
            (MessageId::CalcInputLabel, "Input", "Eingabe"),
            (MessageId::CalcResultLabel, "Result", "Ergebnis"),
            (MessageId::CalcResultStale, "Stale", "Veraltet"),
            (MessageId::CalcStatusRunning, "Running", "Wird ausgeführt"),
            (MessageId::CalcStatusCancelled, "Cancelled", "Abgebrochen"),
            (MessageId::CalcConditionIf, "if", "wenn"),
            (MessageId::CalcConditionAnd, "and", "und"),
            (MessageId::CalcAssuming, "assuming", "unter der Annahme"),
            (MessageId::CmdEvaluate, "Evaluate", "Berechnen"),
            (MessageId::CmdCancel, "Cancel", "Abbrechen"),
            (MessageId::CmdCopy, "Copy", "Kopieren"),
            (MessageId::CmdCut, "Cut", "Ausschneiden"),
            (MessageId::CmdPaste, "Paste", "Einfügen"),
            (MessageId::CmdUndo, "Undo", "Rückgängig"),
            (MessageId::CmdRedo, "Redo", "Wiederholen"),
            (
                MessageId::CmdToggleHighContrast,
                "Toggle High Contrast",
                "Hohen Kontrast umschalten",
            ),
            (
                MessageId::CmdCycleFontTier,
                "Next Font Size",
                "Nächste Schriftgröße",
            ),
            (MessageId::CmdContextMenu, "Context Menu", "Kontextmenü"),
            (
                MessageId::CmdSwitchOperation,
                "Switch Operation",
                "Operation wechseln",
            ),
            (MessageId::CmdClearLine, "Clear Line", "Zeile leeren"),
            (
                MessageId::CmdInsertTemplate,
                "Insert Template",
                "Vorlage einfügen",
            ),
            (
                MessageId::CmdInsertFunction,
                "Insert Function",
                "Funktion einfügen",
            ),
            (
                MessageId::CmdDifferentiateX,
                "Differentiate x",
                "Nach x ableiten",
            ),
            (
                MessageId::CmdRootsX,
                "Find Roots in x",
                "Nullstellen in x finden",
            ),
            (MessageId::CmdFactorX, "Factor in x", "In x faktorisieren"),
            (
                MessageId::CmdExpandX,
                "Expand in x",
                "In x ausmultiplizieren",
            ),
            (
                MessageId::CmdShowCondition,
                "Show Condition",
                "Bedingung anzeigen",
            ),
            (
                MessageId::CmdSolveInequalityX,
                "Solve Inequality in x",
                "Ungleichung in x lösen",
            ),
            (MessageId::CmdScrollUp, "Scroll Up", "Nach oben scrollen"),
            (
                MessageId::CmdScrollDown,
                "Scroll Down",
                "Nach unten scrollen",
            ),
            (MessageId::CmdPageUp, "Page Up", "Seite nach oben"),
            (MessageId::CmdPageDown, "Page Down", "Seite nach unten"),
            (
                MessageId::CmdScrollResultUp,
                "Scroll Result Up",
                "Ergebnis nach oben scrollen",
            ),
            (
                MessageId::CmdScrollResultDown,
                "Scroll Result Down",
                "Ergebnis nach unten scrollen",
            ),
            (
                MessageId::CmdScrollResultPageUp,
                "Scroll Result Page Up",
                "Ergebnis eine Seite nach oben",
            ),
            (
                MessageId::CmdScrollResultPageDown,
                "Scroll Result Page Down",
                "Ergebnis eine Seite nach unten",
            ),
            (
                MessageId::CmdScrollResultLeft,
                "Scroll Result Left",
                "Ergebnis nach links scrollen",
            ),
            (
                MessageId::CmdScrollResultRight,
                "Scroll Result Right",
                "Ergebnis nach rechts scrollen",
            ),
            (
                MessageId::CmdNextOmission,
                "Next Omission",
                "Nächste Auslassung",
            ),
            (
                MessageId::CmdPreviousOmission,
                "Previous Omission",
                "Vorige Auslassung",
            ),
            (MessageId::CmdShowMore, "Show More", "Mehr zeigen"),
            (MessageId::CmdShowLess, "Show Less", "Weniger zeigen"),
            (
                MessageId::CmdReuseInput,
                "Reuse Input",
                "Eingabe übernehmen",
            ),
            (
                MessageId::CmdReuseResult,
                "Reuse Result",
                "Ergebnis übernehmen",
            ),
            (MessageId::CmdDeleteEntry, "Delete Entry", "Eintrag löschen"),
            (
                MessageId::CmdClearHistory,
                "Clear History",
                "Verlauf löschen",
            ),
            (
                MessageId::CmdUndoEdit,
                "Undo Edit",
                "Eingabe rückgängig machen",
            ),
            (
                MessageId::CmdUndoDeletion,
                "Undo Delete Entry",
                "Löschen des Eintrags rückgängig machen",
            ),
            (
                MessageId::CmdUndoClearing,
                "Undo Clear History",
                "Löschen des Verlaufs rückgängig machen",
            ),
            (MessageId::CmdRedoEdit, "Redo Edit", "Eingabe wiederholen"),
            (
                MessageId::CmdRedoDeletion,
                "Redo Delete Entry",
                "Löschen des Eintrags wiederholen",
            ),
            (
                MessageId::CmdRedoClearing,
                "Redo Clear History",
                "Löschen des Verlaufs wiederholen",
            ),
            (MessageId::DialogOk, "OK", "OK"),
            (MessageId::DialogClose, "Close", "Schließen"),
            (
                MessageId::ErrorOutsideDomain,
                "A function or the operation is not defined for this input",
                "Eine Funktion oder die Operation ist für diese Eingabe nicht definiert",
            ),
            (
                MessageId::ErrorVariableMismatch,
                "The operands do not belong together, such as elements of two fields",
                "Die Operanden passen nicht zusammen, etwa Elemente zweier Körper",
            ),
            (
                MessageId::ErrorInvalidInterval,
                "The operation cannot use this interval or width, for example because the ends are in the wrong order",
                "Die Operation kann dieses Intervall oder diese Breite nicht verwenden, etwa weil die Enden vertauscht sind",
            ),
            (
                MessageId::ErrorContradictoryAssumptions,
                "The assumptions contradict each other",
                "Die Annahmen widersprechen einander",
            ),
            (
                MessageId::ErrorInvalidBinding,
                "A name is given a value twice or cannot have one, or the value is not written as name = value",
                "Ein Name erhält zweimal einen Wert oder kann keinen erhalten, oder der Wert steht nicht als Name = Wert",
            ),
            (MessageId::MenuCalculator, "Calculator menu", "Rechnermenü"),
            (MessageId::MenuClipboard, "Clipboard", "Zwischenablage"),
            (
                MessageId::MenuHistoryEntry,
                "History Entry",
                "Verlaufseintrag",
            ),
            (MessageId::MenuOperation, "Operation", "Operation"),
            (MessageId::MenuScroll, "Scroll", "Scrollen"),
            (MessageId::PaletteTitle, "Command Palette", "Befehlspalette"),
            (
                MessageId::PaletteQueryPlaceholder,
                "Type a command...",
                "Befehl eingeben...",
            ),
            (
                MessageId::PaletteNoMatches,
                "No matching commands",
                "Keine passenden Befehle",
            ),
            (
                MessageId::PanelEntries,
                "Matching entries",
                "Passende Einträge",
            ),
            (
                MessageId::PanelFunctions,
                "Functions and Operations",
                "Funktionen und Operationen",
            ),
            (MessageId::PanelNoMatches, "Nothing matches", "Nichts passt"),
            (MessageId::PanelQuery, "Search", "Suche"),
            (
                MessageId::PanelQueryPlaceholder,
                "Type a name or a word...",
                "Name oder Wort eingeben...",
            ),
            (MessageId::PanelTemplates, "Templates", "Vorlagen"),
            (
                MessageId::ReasonLineEmpty,
                "The line is empty",
                "Die Zeile ist leer",
            ),
            (
                MessageId::ReasonLineIncomplete,
                "The line is incomplete or invalid",
                "Die Zeile ist unvollständig oder ungültig",
            ),
            (
                MessageId::ReasonNoJob,
                "No calculation is running",
                "Es läuft keine Berechnung",
            ),
            (
                MessageId::ReasonCancelling,
                "The calculation is being cancelled",
                "Die Berechnung wird bereits abgebrochen",
            ),
            (
                MessageId::ReasonNoRoom,
                "Too many calculations at once",
                "Zu viele Berechnungen gleichzeitig",
            ),
            (
                MessageId::ReasonNothingToUndo,
                "Nothing to undo",
                "Nichts rückgängig zu machen",
            ),
            (
                MessageId::ReasonNothingToRedo,
                "Nothing to redo",
                "Nichts zu wiederholen",
            ),
            (
                MessageId::ReasonCannotRun,
                "This version cannot run it",
                "Diese Version kann das nicht ausführen",
            ),
            (
                MessageId::ReasonNoFormula,
                "The cursor is not in a formula",
                "Der Cursor steht nicht in einer Formel",
            ),
            (
                MessageId::ReasonTerminalOnly,
                "It runs only in the terminal",
                "Das läuft nur im Terminal",
            ),
            (
                MessageId::ReasonNoEntry,
                "No entry is selected",
                "Kein Eintrag ist ausgewählt",
            ),
            (
                MessageId::ReasonNoResult,
                "There is no result",
                "Es gibt kein Ergebnis",
            ),
            (
                MessageId::ReasonResultError,
                "The result is an error",
                "Das Ergebnis ist ein Fehler",
            ),
            (
                MessageId::ReasonResultState,
                "The result is not a value",
                "Das Ergebnis ist kein Wert",
            ),
            (
                MessageId::ReasonResultKind,
                "The line cannot take this result",
                "Die Zeile kann dieses Ergebnis nicht aufnehmen",
            ),
            (
                MessageId::ReasonPartKind,
                "The line cannot take this part",
                "Die Zeile kann diesen Teil nicht aufnehmen",
            ),
            (
                MessageId::ReasonHistoryEmpty,
                "The history is empty",
                "Der Verlauf ist leer",
            ),
            (
                MessageId::CursorAtHole,
                "Something is missing here",
                "Hier fehlt etwas",
            ),
            (
                MessageId::CursorInAbsolute,
                "In the absolute value",
                "Im Betrag",
            ),
            (
                MessageId::CursorInCondition,
                "In the condition",
                "In der Bedingung",
            ),
            (
                MessageId::CursorInDegree,
                "In the degree of the root",
                "Im Wurzelexponenten",
            ),
            (
                MessageId::CursorInDenominator,
                "In the denominator",
                "Im Nenner",
            ),
            (
                MessageId::CursorInExponent,
                "In the exponent",
                "Im Exponenten",
            ),
            (MessageId::CursorInLine, "In the line", "In der Zeile"),
            (
                MessageId::CursorInNumerator,
                "In the numerator",
                "Im Zähler",
            ),
            (
                MessageId::CursorInOtherwise,
                "In the value otherwise",
                "Im Wert für den Sonst-Fall",
            ),
            (
                MessageId::CursorInRadicand,
                "Under the root",
                "Unter der Wurzel",
            ),
            (
                MessageId::CursorInValue,
                "In the value where the condition holds",
                "Im Wert, wenn die Bedingung gilt",
            ),
            (
                MessageId::RefusedCharacter,
                "This character cannot be typed here",
                "Dieses Zeichen kann hier nicht eingegeben werden",
            ),
            (
                MessageId::RefusedLineTooLong,
                "The line would be too long",
                "Die Zeile würde zu lang",
            ),
            (
                MessageId::RefusedOther,
                "The line cannot be changed in this way",
                "Die Zeile kann so nicht geändert werden",
            ),
            (
                MessageId::RefusedTextTooLong,
                "The text is too long to insert",
                "Der Text ist zum Einfügen zu lang",
            ),
            (
                MessageId::RefusedTooDeep,
                "The formula is nested too deep",
                "Die Formel ist zu tief verschachtelt",
            ),
            (
                MessageId::RefusedUnpairedBracket,
                "Bracket without a partner: add one or delete it first",
                "Klammer ohne Gegenstück: erst ergänzen oder löschen",
            ),
            (
                MessageId::WrongBracket,
                "This bracket closes nothing",
                "Diese Klammer schließt nichts",
            ),
            (
                MessageId::WrongCharacter,
                "This character cannot be read",
                "Dieses Zeichen ist nicht lesbar",
            ),
            (
                MessageId::WrongComma,
                "This comma is one too many",
                "Dieses Komma ist zu viel",
            ),
            (
                MessageId::WrongCondition,
                "A condition cannot be used as a value",
                "Eine Bedingung ist kein Wert",
            ),
            (
                MessageId::WrongEquals,
                "An = cannot stand here; == compares two values",
                "Ein = passt hier nicht; == vergleicht zwei Werte",
            ),
            (
                MessageId::WrongName,
                "Only a name can stand here",
                "Hier kann nur ein Name stehen",
            ),
            (
                MessageId::WrongNumber,
                "This is not a number",
                "Das ist keine Zahl",
            ),
            (
                MessageId::WrongRepeatedName,
                "This name already has a value",
                "Dieser Name hat schon einen Wert",
            ),
            (
                MessageId::WrongToken,
                "This cannot stand here",
                "Das kann hier nicht stehen",
            ),
            (
                MessageId::NoteCopiedWhole,
                "Copied in full, with what is left out here",
                "Vollständig kopiert, auch was hier fehlt",
            ),
            (
                MessageId::NoteNotCopiedHole,
                "Not copied: something is missing in the formula",
                "Nicht kopiert: In der Formel fehlt etwas",
            ),
            (MessageId::ShellStop, "Stop", "Stopp"),
            (MessageId::ShellSwitch, "Switch", "Wechseln"),
        ];
        // Ten counts, two messages about progress, two hints, three notes and one
        // message about the terminal have placeholders.
        assert_eq!(
            simple_expected.len() + 10 + 2 + 2 + 3 + 1,
            MessageId::ALL.len()
        );
        for (id, want_en, want_de) in simple_expected {
            assert_eq!(id.expected_placeholders(), &[] as &[&str]);
            assert_eq!(en.format(id, &[]), Ok(want_en.to_string()));
            assert_eq!(de.format(id, &[]), Ok(want_de.to_string()));
        }

        let counted: [(MessageId, [&str; 2], [&str; 2]); 9] = [
            (
                MessageId::DisplayDigits,
                ["1 digit", "31 digits"],
                ["1 Ziffer", "31 Ziffern"],
            ),
            (
                MessageId::MathFullDigits,
                ["1 more digit does not fit", "31 more digits do not fit"],
                [
                    "1 weitere Ziffer passt nicht",
                    "31 weitere Ziffern passen nicht",
                ],
            ),
            (
                MessageId::MathFullFactors,
                ["1 more factor does not fit", "31 more factors do not fit"],
                [
                    "1 weiterer Faktor passt nicht",
                    "31 weitere Faktoren passen nicht",
                ],
            ),
            (
                MessageId::MathFullLevels,
                ["1 more level does not fit", "31 more levels do not fit"],
                [
                    "1 weitere Ebene passt nicht",
                    "31 weitere Ebenen passen nicht",
                ],
            ),
            (
                MessageId::MathFullTerms,
                ["1 more term does not fit", "31 more terms do not fit"],
                [
                    "1 weiterer Summand passt nicht",
                    "31 weitere Summanden passen nicht",
                ],
            ),
            (
                MessageId::MathOmittedDigits,
                ["1 digit", "31 digits"],
                ["1 Ziffer", "31 Ziffern"],
            ),
            (
                MessageId::MathOmittedFactors,
                ["1 factor", "31 factors"],
                ["1 Faktor", "31 Faktoren"],
            ),
            (
                MessageId::MathOmittedLevels,
                ["1 level", "31 levels"],
                ["1 Ebene", "31 Ebenen"],
            ),
            (
                MessageId::MathOmittedTerms,
                ["1 term", "31 terms"],
                ["1 Summand", "31 Summanden"],
            ),
        ];
        for (id, want_en, want_de) in counted {
            assert_eq!(id.expected_placeholders(), &["count"]);
            for (catalog, want) in [(&en, want_en), (&de, want_de)] {
                let format = |count| catalog.format_count(id, ("count", count), &[]);
                assert_eq!(
                    [format(1), format(31)],
                    want.map(|text| Ok(text.to_string()))
                );
            }
        }
        assert_eq!(
            MessageId::CalcHistoryCount.expected_placeholders(),
            &["count"]
        );
        assert_eq!(
            en.format_count(MessageId::CalcHistoryCount, ("count", 0), &[]),
            Ok("0 entries".to_string())
        );
        assert_eq!(
            en.format_count(MessageId::CalcHistoryCount, ("count", 1), &[]),
            Ok("1 entry".to_string())
        );
        assert_eq!(
            en.format_count(MessageId::CalcHistoryCount, ("count", 5), &[]),
            Ok("5 entries".to_string())
        );
        assert_eq!(
            de.format_count(MessageId::CalcHistoryCount, ("count", 0), &[]),
            Ok("0 Einträge".to_string())
        );
        assert_eq!(
            de.format_count(MessageId::CalcHistoryCount, ("count", 1), &[]),
            Ok("1 Eintrag".to_string())
        );
        assert_eq!(
            de.format_count(MessageId::CalcHistoryCount, ("count", 5), &[]),
            Ok("5 Einträge".to_string())
        );

        for (id, name, want) in [
            (
                MessageId::NoteLeftOut,
                "conditions",
                ["Not in the line: x", "Nicht in der Zeile: x"],
            ),
            (
                MessageId::NoteOperation,
                "operation",
                ["Current operation: x", "Aktuelle Operation: x"],
            ),
        ] {
            assert_eq!(id.expected_placeholders(), &[name]);
            let got = [&en, &de].map(|catalog| catalog.format(id, &[(name, "x")]));
            assert_eq!(got, want.map(|text| Ok(text.to_string())));
        }

        let long = MessageId::NoteNotCopiedLong;
        assert_eq!(long.expected_placeholders(), &["bytes", "limit"]);
        let sizes = [("bytes", "4097"), ("limit", "4096")];
        let got = [&en, &de].map(|catalog| catalog.format(long, &sizes));
        let want = [
            "Not copied: the text has 4097 bytes, and the clipboard takes 4096",
            "Nicht kopiert: Der Text hat 4097 Byte, und die Zwischenablage fasst 4096",
        ];
        assert_eq!(got, want.map(|text| Ok(text.to_string())));

        assert_eq!(
            MessageId::ProgressPercent.expected_placeholders(),
            &["percent"]
        );
        assert_eq!(
            en.format(MessageId::ProgressPercent, &[("percent", "42")]),
            Ok("42%".to_string())
        );
        assert_eq!(
            de.format(MessageId::ProgressPercent, &[("percent", "42")]),
            Ok("42 %".to_string())
        );

        assert_eq!(
            MessageId::ProgressStep.expected_placeholders(),
            &["current", "total"]
        );
        assert_eq!(
            en.format(MessageId::ProgressStep, &[("current", "2"), ("total", "5")]),
            Ok("Step 2 of 5".to_string())
        );
        assert_eq!(
            de.format(MessageId::ProgressStep, &[("current", "2"), ("total", "5")]),
            Ok("Schritt 2 von 5".to_string())
        );
    }

    #[test]
    fn negative_missing_key_fails_validation() {
        let en = Catalog::builtin(Locale::En).unwrap();
        let missing_raw: String = DE_RAW
            .lines()
            .filter(|line| !line.starts_with("dialog.close ="))
            .collect::<Vec<_>>()
            .join("\n");
        let missing = Catalog::parse(&missing_raw, Locale::De).unwrap();
        assert_eq!(
            Catalog::validate(&en, &missing),
            Err(L10nError::MissingKey {
                key: "dialog.close".to_string(),
            })
        );
    }

    #[test]
    fn negative_extra_key_fails_validation() {
        let en = Catalog::builtin(Locale::En).unwrap();
        let extra_raw = format!("{DE_RAW}\nshell.extra = Unbekannt\n");
        let extra = Catalog::parse(&extra_raw, Locale::De).unwrap();
        assert_eq!(
            Catalog::validate(&en, &extra),
            Err(L10nError::ExtraKey {
                key: "shell.extra".to_string(),
            })
        );
    }

    #[test]
    fn negative_placeholder_mismatch_fails_validation() {
        let en = Catalog::builtin(Locale::En).unwrap();
        let bad_raw = DE_RAW.replace(
            "progress.step = Schritt {current} von {total}",
            "progress.step = Schritt {current} von {max}",
        );
        let bad = Catalog::parse(&bad_raw, Locale::De).unwrap();
        assert_eq!(
            Catalog::validate(&en, &bad),
            Err(L10nError::PlaceholderMismatch {
                key: "progress.step".to_string(),
                expected: vec!["current".to_string(), "total".to_string()],
                found: vec!["current".to_string(), "max".to_string()],
            })
        );
    }

    #[test]
    fn negative_malformed_braces_syntax_and_duplicate_keys_fail_parsing() {
        let bad_lines = [
            "dialog.ok",
            " = OK",
            "dialog.ok = ",
            "dialog.ok =    ",
            "calc.window_title = Calculator {unclosed",
            "calc.window_title = Calculator }",
            "calc.window_title = Calculator {}",
            "calc.window_title = Calculator {bad-name}",
            "calc.window_title = Calculator {{nested}}",
            "calc.history_count = {count|one:1|many:{count}}",
            "calc.history_count = {count|one:1|two:2|other:{count}}",
            "calc.history_count = {count|one:1|other:{count}|few:2}",
            "calc.history_count = {count|one:|other:{count}}",
            "calc.history_count = {count|one:1|many:{count}} ({count})",
        ];
        for line in bad_lines {
            assert_eq!(
                Catalog::parse(line, Locale::En),
                Err(L10nError::Syntax { line: 1 }),
                "expected syntax error for {line:?}"
            );
        }

        let dup = "dialog.ok = OK\ndialog.ok = Okay\n";
        assert_eq!(
            Catalog::parse(dup, Locale::En),
            Err(L10nError::DuplicateKey {
                key: "dialog.ok".to_string(),
                line: 2,
            })
        );
    }

    #[test]
    fn negative_plural_and_schema_validation_and_missing_arguments() {
        let en = Catalog::builtin(Locale::En).unwrap();

        // Plural degraded to plain non-plural template fails validation.
        let degraded_raw = DE_RAW.replace(
            "calc.history_count = {count|one:1 Eintrag|other:{count} Einträge}",
            "calc.history_count = {count} Einträge",
        );
        let degraded = Catalog::parse(&degraded_raw, Locale::De).unwrap();
        assert_eq!(
            Catalog::validate(&en, &degraded),
            Err(L10nError::PluralMismatch {
                key: "calc.history_count".to_string(),
                expected_var: Some("count".to_string()),
                found_var: None,
            })
        );

        // Selector variable swap on a plural message fails validation.
        let swapped_ref = Catalog::parse(
            &EN_RAW.replace(
                "progress.step = Step {current} of {total}",
                "progress.step = {current|one:Step 1 of {total}|other:Step {current} of {total}}",
            ),
            Locale::En,
        )
        .unwrap();
        let swapped_tgt = Catalog::parse(
            &DE_RAW.replace(
                "progress.step = Schritt {current} von {total}",
                "progress.step = {total|one:Schritt {current} von 1|other:Schritt {current} von {total}}",
            ),
            Locale::De,
        )
        .unwrap();
        assert_eq!(
            Catalog::validate(&swapped_ref, &swapped_tgt),
            Err(L10nError::PluralMismatch {
                key: "progress.step".to_string(),
                expected_var: Some("current".to_string()),
                found_var: Some("total".to_string()),
            })
        );

        // Nested plural placeholder mismatch fails validation.
        let nested_bad = Catalog::parse(
            &DE_RAW.replace(
                "calc.history_count = {count|one:1 Eintrag|other:{count} Einträge}",
                "calc.history_count = {count|one:1 Eintrag|other:{items} Einträge}",
            ),
            Locale::De,
        )
        .unwrap();
        assert_eq!(
            Catalog::validate(&en, &nested_bad),
            Err(L10nError::PlaceholderMismatch {
                key: "calc.history_count".to_string(),
                expected: vec!["count".to_string()],
                found: vec!["count".to_string(), "items".to_string()],
            })
        );

        // Reference catalog drifting from MessageId::expected_placeholders fails even if target matches.
        let drifted_en = Catalog::parse(
            &EN_RAW.replace("progress.percent = {percent}%", "progress.percent = %"),
            Locale::En,
        )
        .unwrap();
        let drifted_de = Catalog::parse(
            &DE_RAW.replace("progress.percent = {percent} %", "progress.percent = %"),
            Locale::De,
        )
        .unwrap();
        assert_eq!(
            Catalog::validate(&drifted_en, &drifted_de),
            Err(L10nError::PlaceholderMismatch {
                key: "progress.percent".to_string(),
                expected: vec!["percent".to_string()],
                found: vec![],
            })
        );

        // Missing arguments report the exact missing placeholder name.
        assert_eq!(
            en.format(MessageId::ProgressStep, &[("current", "2")]),
            Err(L10nError::MissingArgument {
                key: "progress.step".to_string(),
                name: "total".to_string(),
            })
        );
        assert_eq!(
            en.format_count(MessageId::CalcHistoryCount, ("items", 3), &[]),
            Err(L10nError::MissingArgument {
                key: "calc.history_count".to_string(),
                name: "count".to_string(),
            })
        );
    }

    #[test]
    fn pseudo_localization_covers_all_messages_with_expansion_and_zero_missing_glyphs() {
        let en = Catalog::builtin(Locale::En).unwrap();
        let qps = Catalog::builtin(Locale::QpsPloc).unwrap();
        let mut fonts = FontSet::new(SANS_BYTES, MONO_BYTES, MATH_BYTES).unwrap();
        let body = TOKENS.font_size(FontSize::Body);

        let mut pairs: Vec<(&'static str, String, String)> = Vec::new();
        for id in MessageId::ALL {
            match id {
                MessageId::CalcHistoryCount
                | MessageId::DisplayDigits
                | MessageId::MathFullDigits
                | MessageId::MathFullFactors
                | MessageId::MathFullLevels
                | MessageId::MathFullTerms
                | MessageId::MathOmittedDigits
                | MessageId::MathOmittedFactors
                | MessageId::MathOmittedLevels
                | MessageId::MathOmittedTerms => {
                    for count in [1u64, 3u64] {
                        pairs.push((
                            id.key(),
                            en.format_count(id, ("count", count), &[]).unwrap(),
                            qps.format_count(id, ("count", count), &[]).unwrap(),
                        ));
                    }
                }
                MessageId::HintArgument | MessageId::HintCall => {
                    // Short ones, because only the words of the message grow.
                    let all = [
                        ("function", "f"),
                        ("signature", "f"),
                        ("number", "2"),
                        ("name", "n"),
                        ("explanation", "e"),
                    ];
                    let is_expected =
                        |(name, _): &&(&str, &str)| id.expected_placeholders().contains(name);
                    let given: Vec<_> = all.iter().filter(is_expected).copied().collect();
                    pairs.push((
                        id.key(),
                        en.format(id, &given).unwrap(),
                        qps.format(id, &given).unwrap(),
                    ));
                }
                MessageId::PanelInTerminal => pairs.push((
                    id.key(),
                    en.format(id, &[("command", ":at")]).unwrap(),
                    qps.format(id, &[("command", ":at")]).unwrap(),
                )),
                MessageId::ProgressPercent => pairs.push((
                    id.key(),
                    en.format(id, &[("percent", "75")]).unwrap(),
                    qps.format(id, &[("percent", "75")]).unwrap(),
                )),
                MessageId::ProgressStep => pairs.push((
                    id.key(),
                    en.format(id, &[("current", "2"), ("total", "5")]).unwrap(),
                    qps.format(id, &[("current", "2"), ("total", "5")]).unwrap(),
                )),
                MessageId::NoteNotCopiedLong => pairs.push((
                    id.key(),
                    en.format(id, &[("bytes", "4097"), ("limit", "4096")])
                        .unwrap(),
                    qps.format(id, &[("bytes", "4097"), ("limit", "4096")])
                        .unwrap(),
                )),
                MessageId::NoteLeftOut => pairs.push((
                    id.key(),
                    en.format(id, &[("conditions", "if x > 1")]).unwrap(),
                    qps.format(id, &[("conditions", "if x > 1")]).unwrap(),
                )),
                MessageId::NoteOperation => pairs.push((
                    id.key(),
                    en.format(id, &[("operation", "Evaluate")]).unwrap(),
                    qps.format(id, &[("operation", "Evaluate")]).unwrap(),
                )),
                _ => pairs.push((
                    id.key(),
                    en.format(id, &[]).unwrap(),
                    qps.format(id, &[]).unwrap(),
                )),
            }
        }

        for (key, en_text, qps_text) in pairs {
            assert!(
                qps_text.starts_with('[') && qps_text.ends_with(']'),
                "{key}: missing brackets in {qps_text:?}"
            );
            let en_len = en_text.chars().count();
            let qps_len = qps_text.chars().count();
            assert!(
                qps_len * 100 >= en_len * 135,
                "{key}: expected >= 35% expansion, got {en_len} -> {qps_len} ({qps_text:?})"
            );
            for font in [SANS, MONO] {
                let style = TextStyle::new(font, body).unwrap();
                let para = fonts.layout(&qps_text, style, None).unwrap();
                for line in para.lines() {
                    for glyph in line.glyphs() {
                        assert_ne!(
                            glyph.id.get(),
                            0,
                            "{key}: missing glyph (.notdef) in {qps_text:?}"
                        );
                    }
                }
            }
        }
    }

    /// No text about a function has a placeholder, both languages have the
    /// same ones, and they use only the characters of ASCII and Latin-1, which
    /// `tests/coverage.rs` of `kosmo-text` finds in both interface fonts.
    #[test]
    fn the_texts_about_functions_are_plain_and_translated() {
        let en = Catalog::functions(Locale::En).unwrap();
        let de = Catalog::functions(Locale::De).unwrap();
        let qps = Catalog::functions(Locale::QpsPloc).unwrap();
        assert_eq!(en.text("function.sqrt"), Some("The principal square root"));
        assert_eq!(en.text("function.Sqrt"), None);
        assert!(en.keys().eq(de.keys()) && en.keys().eq(qps.keys()));
        assert!(en.keys().all(|key| MessageId::from_key(key).is_none()));
        for (key, text) in &en.entries {
            assert_ne!(de.text(key), Some(text.as_str()), "{key}");
        }
        for catalog in [&en, &de, &qps] {
            for (key, text) in &catalog.entries {
                let is_plain = |c| matches!(c, ' '..='~' | '\u{a1}'..='\u{ff}');
                assert!(text.chars().all(is_plain), "{key}: {text}");
                assert!(!text.contains(['{', '}']), "{key}: {text}");
            }
        }
    }

    #[test]
    fn compiled_locale_data_covers_five_keys_and_forbids_external_files() {
        let en = LocaleData::for_locale(Locale::En);
        let de = LocaleData::for_locale(Locale::De);
        let qps = LocaleData::for_locale(Locale::QpsPloc);

        assert_eq!(en.decimal_separator, ".");
        assert_eq!(en.grouping_separator, ",");
        assert_eq!(en.percent_symbol, "%");
        assert_eq!(en.list_separator, ", ");
        assert_eq!(en.plural_rule.select(1), PluralCategory::One);
        assert_eq!(en.plural_rule.select(2), PluralCategory::Other);

        assert_eq!(de.decimal_separator, ",");
        assert_eq!(de.grouping_separator, ".");
        assert_eq!(de.percent_symbol, "%");
        assert_eq!(de.list_separator, ", ");
        assert_eq!(de.plural_rule.select(0), PluralCategory::Other);
        assert_eq!(de.plural_rule.select(1), PluralCategory::One);

        assert_eq!(qps, en);
        assert_eq!(en.format_decimal(12, "5"), "12.5");
        assert_eq!(de.format_decimal(12, "5"), "12,5");
        assert_eq!(de.join_list(&["A", "B"]), "A, B");

        // Runtime negative test: external locale file loading is rejected.
        assert_eq!(
            LocaleData::load_external("/etc/locale.msg"),
            Err(L10nError::ExternalDataForbidden)
        );

        let size = compiled_l10n_size();
        assert_eq!(size.en_catalog_bytes, EN_RAW.len());
        assert_eq!(size.de_catalog_bytes, DE_RAW.len());
        let functions = EN_FUNCTIONS.len() + DE_FUNCTIONS.len();
        assert_eq!(size.function_text_bytes, functions);
        assert!(size.locale_data_bytes > 0);
        assert_eq!(
            size.total_bytes,
            size.en_catalog_bytes
                + size.de_catalog_bytes
                + size.function_text_bytes
                + size.locale_data_bytes
        );
    }

    #[test]
    fn mathematical_expressions_are_never_localized_across_locales() {
        let samples = ["1.5", "x^2+1", "3.14159+2.5"];
        let mut results_by_locale: Vec<Vec<String>> = Vec::new();

        for locale in Locale::ALL {
            let catalog = Catalog::builtin(locale).unwrap();
            let shell_decimal = catalog.data().format_decimal(1, "5");
            if locale == Locale::De {
                // Shell UI uses German decimal comma...
                assert_eq!(shell_decimal, "1,5");
            } else {
                assert_eq!(shell_decimal, "1.5");
            }
            // ...while mathematical expressions remain invariant byte-for-byte.
            let mut round_tripped = Vec::new();
            for expr in samples {
                let mut buffer = EditBuffer::new();
                buffer.insert_text(expr).unwrap();
                assert_eq!(buffer.completeness(), Completeness::Complete);
                let snapshot = buffer.snapshot();
                let rendered: String = snapshot
                    .items()
                    .iter()
                    .map(|item| match item {
                        Item::Char(c) => *c,
                        other => panic!("unexpected math item: {other:?}"),
                    })
                    .collect();
                assert_eq!(rendered, expr);
                round_tripped.push(rendered);
            }
            results_by_locale.push(round_tripped);
        }
        assert_eq!(results_by_locale[0], results_by_locale[1]);
        assert_eq!(results_by_locale[0], results_by_locale[2]);
    }
}
