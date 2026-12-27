# Static localization

The framework core `kosmo-ui` provides compiled-in shell user-interface
localization in its `l10n` module without external crate dependencies, build
scripts, hash maps, or runtime file I/O. Externalized `.msg` message catalogs
are compiled into the binary through `include_str!`, addressed through the
strongly typed `MessageId` enum, validated for key and placeholder parity,
tested under deterministic pseudo-localization (`qps-ploc`), and paired with
compiled-in locale formatting data (`LocaleData`).

Mathematical expressions and exact calculation results never pass through this
module: decimal points, operators, variable names, and formatted results stay
locale-invariant across every supported locale.

## Supported locales and message catalogs

`Locale` defines three built-in BCP 47 locales (`Locale::ALL`), each resolvable
through `Locale::tag` and `Locale::from_tag`:

| Variant | BCP 47 tag | Source |
| --- | --- | --- |
| `Locale::En` | `en` | Compiled in from `framework/ui/assets/l10n/en.msg` (reference catalog) and `functions.en.msg` |
| `Locale::De` | `de` | Compiled in from `framework/ui/assets/l10n/de.msg` and `functions.de.msg` |
| `Locale::QpsPloc` | `qps-ploc` | Deterministically derived from `Locale::En` via `pseudo_localize` |

Catalog files use a deterministic line-oriented `key = value` format (ignoring
blank lines and `#` comments) stored in a `BTreeMap<String, String>`. All 165
externalized shell UI messages are enumerated by `MessageId::ALL`. The messages
`cmd.*` name commands, `menu.*` name menus, and `reason.*` say why a command is
disabled, as [menus and command
states](runtime.md#menus-and-command-states) describes. The messages `error.*`
explain an error under its result, as [what a result
shows](../math/formula-conversion.md#what-a-result-shows) describes. The messages
`math.omitted_*` say how much of a [long
formula](../math/presentation-tree.md#long-formulas) is left out, and
`math.full_*` say so where no more of it fits. The messages `cursor.*` tell a
screen reader where the cursor of a formula is, as [the formula editing
control](controls.md#its-accessibility-node) describes, and `refused.*` say why
an edit of the line changed nothing, as [refused
edits](../desktop/calculator.md#refused-edits) describes. The messages `wrong.*`
say what is wrong with a line that cannot be submitted, as [errors in the
line](../desktop/calculator.md#errors-in-the-line) describes, and `note.*` what an
entry of the history left out or brought back, as [using an entry
again](../desktop/calculator.md#using-an-entry-again) describes, which operation was
chosen in the panel of functions, or [that a copy is whole or why nothing was
copied](../desktop/calculator.md#copying). The messages `panel.*` are the words of the
[panels of templates and
functions](controls.md#the-panels-of-templates-and-functions), and `hint.*` is the
text about the [argument at the
cursor](../math/templates-and-catalog.md#the-argument-at-the-cursor). The messages
`display.*` are the words of the line with the [display
settings](controls.md#the-display-settings), and `calc.approximately` is the word
before a rounded number:

| `MessageId` | Key | Placeholders | English (`en`) | German (`de`) |
| --- | --- | --- | --- | --- |
| `CalcWindowTitle` | `calc.window_title` | — | `Calculator` | `Rechner` |
| `CalcHistoryTitle` | `calc.history_title` | — | `History` | `Verlauf` |
| `CalcInputLabel` | `calc.input_label` | — | `Input` | `Eingabe` |
| `CalcResultLabel` | `calc.result_label` | — | `Result` | `Ergebnis` |
| `CalcResultStale` | `calc.result_stale` | — | `Stale` | `Veraltet` |
| `CalcHistoryCount` | `calc.history_count` | `count` (plural) | `{count\|one:1 entry\|other:{count} entries}` | `{count\|one:1 Eintrag\|other:{count} Einträge}` |
| `CalcStatusRunning` | `calc.status_running` | — | `Running` | `Wird ausgeführt` |
| `CalcStatusCancelled` | `calc.status_cancelled` | — | `Cancelled` | `Abgebrochen` |
| `CalcConditionIf` | `calc.condition_if` | — | `if` | `wenn` |
| `CalcConditionAnd` | `calc.condition_and` | — | `and` | `und` |
| `CalcAssuming` | `calc.assuming` | — | `assuming` | `unter der Annahme` |
| `CalcApproximately` | `calc.approximately` | — | `approximately` | `ungefähr` |
| `CmdEvaluate` | `cmd.evaluate` | — | `Evaluate` | `Berechnen` |
| `CmdCancel` | `cmd.cancel` | — | `Cancel` | `Abbrechen` |
| `CmdCopy` | `cmd.copy` | — | `Copy` | `Kopieren` |
| `CmdCut` | `cmd.cut` | — | `Cut` | `Ausschneiden` |
| `CmdPaste` | `cmd.paste` | — | `Paste` | `Einfügen` |
| `CmdUndo` | `cmd.undo` | — | `Undo` | `Rückgängig` |
| `CmdRedo` | `cmd.redo` | — | `Redo` | `Wiederholen` |
| `CmdToggleHighContrast` | `cmd.toggle_high_contrast` | — | `Toggle High Contrast` | `Hohen Kontrast umschalten` |
| `CmdCycleFontTier` | `cmd.cycle_font_tier` | — | `Next Font Size` | `Nächste Schriftgröße` |
| `CmdContextMenu` | `cmd.context_menu` | — | `Context Menu` | `Kontextmenü` |
| `CmdSwitchOperation` | `cmd.switch_operation` | — | `Switch Operation` | `Operation wechseln` |
| `CmdClearLine` | `cmd.clear_line` | — | `Clear Line` | `Zeile leeren` |
| `CmdInsertTemplate` | `cmd.insert_template` | — | `Insert Template` | `Vorlage einfügen` |
| `CmdInsertFunction` | `cmd.insert_function` | — | `Insert Function` | `Funktion einfügen` |
| `CmdDifferentiateX` | `cmd.differentiate_x` | — | `Differentiate x` | `Nach x ableiten` |
| `CmdRootsX` | `cmd.roots_x` | — | `Find Roots in x` | `Nullstellen in x finden` |
| `CmdFactorX` | `cmd.factor_x` | — | `Factor in x` | `In x faktorisieren` |
| `CmdExpandX` | `cmd.expand_x` | — | `Expand in x` | `In x ausmultiplizieren` |
| `CmdShowCondition` | `cmd.show_condition` | — | `Show Condition` | `Bedingung anzeigen` |
| `CmdSolveInequalityX` | `cmd.solve_inequality_x` | — | `Solve Inequality in x` | `Ungleichung in x lösen` |
| `CmdScrollUp` | `cmd.scroll_up` | — | `Scroll Up` | `Nach oben scrollen` |
| `CmdScrollDown` | `cmd.scroll_down` | — | `Scroll Down` | `Nach unten scrollen` |
| `CmdPageUp` | `cmd.page_up` | — | `Page Up` | `Seite nach oben` |
| `CmdPageDown` | `cmd.page_down` | — | `Page Down` | `Seite nach unten` |
| `CmdScrollResultUp` | `cmd.scroll_result_up` | — | `Scroll Result Up` | `Ergebnis nach oben scrollen` |
| `CmdScrollResultDown` | `cmd.scroll_result_down` | — | `Scroll Result Down` | `Ergebnis nach unten scrollen` |
| `CmdScrollResultPageUp` | `cmd.scroll_result_page_up` | — | `Scroll Result Page Up` | `Ergebnis eine Seite nach oben` |
| `CmdScrollResultPageDown` | `cmd.scroll_result_page_down` | — | `Scroll Result Page Down` | `Ergebnis eine Seite nach unten` |
| `CmdScrollResultLeft` | `cmd.scroll_result_left` | — | `Scroll Result Left` | `Ergebnis nach links scrollen` |
| `CmdScrollResultRight` | `cmd.scroll_result_right` | — | `Scroll Result Right` | `Ergebnis nach rechts scrollen` |
| `CmdNextOmission` | `cmd.next_omission` | — | `Next Omission` | `Nächste Auslassung` |
| `CmdPreviousOmission` | `cmd.previous_omission` | — | `Previous Omission` | `Vorige Auslassung` |
| `CmdShowMore` | `cmd.show_more` | — | `Show More` | `Mehr zeigen` |
| `CmdShowLess` | `cmd.show_less` | — | `Show Less` | `Weniger zeigen` |
| `CmdDigits06` | `cmd.digits_06` | — | `6 Digits` | `6 Ziffern` |
| `CmdDigits10` | `cmd.digits_10` | — | `10 Digits` | `10 Ziffern` |
| `CmdDigits12` | `cmd.digits_12` | — | `12 Digits` | `12 Ziffern` |
| `CmdDigits30` | `cmd.digits_30` | — | `30 Digits` | `30 Ziffern` |
| `CmdNextNotation` | `cmd.next_notation` | — | `Next Notation` | `Nächste Darstellung` |
| `CmdNotationFraction` | `cmd.notation_fraction` | — | `Fraction Notation` | `Darstellung: Bruch` |
| `CmdNotationDecimal` | `cmd.notation_decimal` | — | `Decimal Notation` | `Darstellung: dezimal` |
| `CmdNotationScientific` | `cmd.notation_scientific` | — | `Scientific Notation` | `Darstellung: wissenschaftlich` |
| `CmdNotationEngineering` | `cmd.notation_engineering` | — | `Engineering Notation` | `Darstellung: technisch` |
| `CmdShowApproximateOnly` | `cmd.show_approximate_only` | — | `Show Approximate Only` | `Nur Näherung zeigen` |
| `CmdShowExactAndApproximate` | `cmd.show_exact_and_approximate` | — | `Show Exact and Approximate` | `Exakt und Näherung zeigen` |
| `CmdShowPolar` | `cmd.show_polar` | — | `Show Polar Form` | `Polarform zeigen` |
| `CmdUseComplexDomain` | `cmd.use_complex_domain` | — | `Use Complex Domain` | `Komplex rechnen` |
| `CmdUseDegrees` | `cmd.use_degrees` | — | `Use Degrees` | `In Grad rechnen` |
| `CmdUseHexadecimal` | `cmd.use_hexadecimal` | — | `Use Hexadecimal` | `Hexadezimal rechnen` |
| `CmdReuseInput` | `cmd.reuse_input` | — | `Reuse Input` | `Eingabe übernehmen` |
| `CmdReuseResult` | `cmd.reuse_result` | — | `Reuse Result` | `Ergebnis übernehmen` |
| `CmdDeleteEntry` | `cmd.delete_entry` | — | `Delete Entry` | `Eintrag löschen` |
| `CmdClearHistory` | `cmd.clear_history` | — | `Clear History` | `Verlauf löschen` |
| `CmdUndoEdit` | `cmd.undo_edit` | — | `Undo Edit` | `Eingabe rückgängig machen` |
| `CmdUndoDeletion` | `cmd.undo_deletion` | — | `Undo Delete Entry` | `Löschen des Eintrags rückgängig machen` |
| `CmdUndoClearing` | `cmd.undo_clearing` | — | `Undo Clear History` | `Löschen des Verlaufs rückgängig machen` |
| `CmdRedoEdit` | `cmd.redo_edit` | — | `Redo Edit` | `Eingabe wiederholen` |
| `CmdRedoDeletion` | `cmd.redo_deletion` | — | `Redo Delete Entry` | `Löschen des Eintrags wiederholen` |
| `CmdRedoClearing` | `cmd.redo_clearing` | — | `Redo Clear History` | `Löschen des Verlaufs wiederholen` |
| `CursorAtHole` | `cursor.at_hole` | — | `Something is missing here` | `Hier fehlt etwas` |
| `CursorInAbsolute` | `cursor.in_absolute` | — | `In the absolute value` | `Im Betrag` |
| `CursorInCondition` | `cursor.in_condition` | — | `In the condition` | `In der Bedingung` |
| `CursorInDegree` | `cursor.in_degree` | — | `In the degree of the root` | `Im Wurzelexponenten` |
| `CursorInDenominator` | `cursor.in_denominator` | — | `In the denominator` | `Im Nenner` |
| `CursorInExponent` | `cursor.in_exponent` | — | `In the exponent` | `Im Exponenten` |
| `CursorInLine` | `cursor.in_line` | — | `In the line` | `In der Zeile` |
| `CursorInNumerator` | `cursor.in_numerator` | — | `In the numerator` | `Im Zähler` |
| `CursorInOtherwise` | `cursor.in_otherwise` | — | `In the value otherwise` | `Im Wert für den Sonst-Fall` |
| `CursorInRadicand` | `cursor.in_radicand` | — | `Under the root` | `Unter der Wurzel` |
| `CursorInValue` | `cursor.in_value` | — | `In the value where the condition holds` | `Im Wert, wenn die Bedingung gilt` |
| `DialogOk` | `dialog.ok` | — | `OK` | `OK` |
| `DialogClose` | `dialog.close` | — | `Close` | `Schließen` |
| `DisplayDecimal` | `display.decimal` | — | `Decimal` | `Dezimal` |
| `DisplayDigits` | `display.digits` | `count` (plural) | `{count\|one:1 digit\|other:{count} digits}` | `{count\|one:1 Ziffer\|other:{count} Ziffern}` |
| `DisplayEngineering` | `display.engineering` | — | `Engineering` | `Technisch` |
| `DisplayExact` | `display.exact` | — | `Exact` | `Exakt` |
| `DisplayFraction` | `display.fraction` | — | `Fraction` | `Bruch` |
| `DisplayRadians` | `display.radians` | — | `Radians` | `Bogenmaß` |
| `DisplayScientific` | `display.scientific` | — | `Scientific` | `Wissenschaftlich` |
| `DisplaySettings` | `display.settings` | — | `Display settings` | `Anzeigeeinstellungen` |
| `ErrorOutsideDomain` | `error.outside_domain` | — | `A function or the operation is not defined for this input` | `Eine Funktion oder die Operation ist für diese Eingabe nicht definiert` |
| `ErrorVariableMismatch` | `error.variable_mismatch` | — | `The operands do not belong together, such as elements of two fields` | `Die Operanden passen nicht zusammen, etwa Elemente zweier Körper` |
| `ErrorInvalidInterval` | `error.invalid_interval` | — | `The operation cannot use this interval or width, for example because the ends are in the wrong order` | `Die Operation kann dieses Intervall oder diese Breite nicht verwenden, etwa weil die Enden vertauscht sind` |
| `ErrorContradictoryAssumptions` | `error.contradictory_assumptions` | — | `The assumptions contradict each other` | `Die Annahmen widersprechen einander` |
| `ErrorInvalidBinding` | `error.invalid_binding` | — | `A name is given a value twice or cannot have one, or the value is not written as name = value` | `Ein Name erhält zweimal einen Wert oder kann keinen erhalten, oder der Wert steht nicht als Name = Wert` |
| `HintArgument` | `hint.argument` | `function`, `number`, `name`, `explanation` | `{function}, argument {number} ({name}): {explanation}` | `{function}, Argument {number} ({name}): {explanation}` |
| `HintCall` | `hint.call` | `signature`, `explanation` | `{signature}: {explanation}` | `{signature}: {explanation}` |
| `MathFullDigits` | `math.full_digits` | `count` | `1 more digit does not fit` / `{count} more digits do not fit` | `1 weitere Ziffer passt nicht` / `{count} weitere Ziffern passen nicht` |
| `MathFullFactors` | `math.full_factors` | `count` | `1 more factor does not fit` / `{count} more factors do not fit` | `1 weiterer Faktor passt nicht` / `{count} weitere Faktoren passen nicht` |
| `MathFullLevels` | `math.full_levels` | `count` | `1 more level does not fit` / `{count} more levels do not fit` | `1 weitere Ebene passt nicht` / `{count} weitere Ebenen passen nicht` |
| `MathFullTerms` | `math.full_terms` | `count` | `1 more term does not fit` / `{count} more terms do not fit` | `1 weiterer Summand passt nicht` / `{count} weitere Summanden passen nicht` |
| `MathOmittedDigits` | `math.omitted_digits` | `count` | `1 digit` / `{count} digits` | `1 Ziffer` / `{count} Ziffern` |
| `MathOmittedFactors` | `math.omitted_factors` | `count` | `1 factor` / `{count} factors` | `1 Faktor` / `{count} Faktoren` |
| `MathOmittedLevels` | `math.omitted_levels` | `count` | `1 level` / `{count} levels` | `1 Ebene` / `{count} Ebenen` |
| `MathOmittedTerms` | `math.omitted_terms` | `count` | `1 term` / `{count} terms` | `1 Summand` / `{count} Summanden` |
| `MenuCalculator` | `menu.calculator` | — | `Calculator menu` | `Rechnermenü` |
| `MenuClipboard` | `menu.clipboard` | — | `Clipboard` | `Zwischenablage` |
| `MenuDisplay` | `menu.display` | — | `Display` | `Anzeige` |
| `MenuHistoryEntry` | `menu.history_entry` | — | `History Entry` | `Verlaufseintrag` |
| `MenuOperation` | `menu.operation` | — | `Operation` | `Operation` |
| `MenuScroll` | `menu.scroll` | — | `Scroll` | `Scrollen` |
| `PaletteTitle` | `palette.title` | — | `Command Palette` | `Befehlspalette` |
| `PaletteQueryPlaceholder` | `palette.query_placeholder` | — | `Type a command...` | `Befehl eingeben...` |
| `PaletteNoMatches` | `palette.no_matches` | — | `No matching commands` | `Keine passenden Befehle` |
| `PanelEntries` | `panel.entries` | — | `Matching entries` | `Passende Einträge` |
| `PanelFunctions` | `panel.functions` | — | `Functions and Operations` | `Funktionen und Operationen` |
| `PanelInTerminal` | `panel.in_terminal` | `command` | `In the terminal: {command}` | `Im Terminal: {command}` |
| `PanelNoMatches` | `panel.no_matches` | — | `Nothing matches` | `Nichts passt` |
| `PanelQuery` | `panel.query` | — | `Search` | `Suche` |
| `PanelQueryPlaceholder` | `panel.query_placeholder` | — | `Type a name or a word...` | `Name oder Wort eingeben...` |
| `PanelTemplates` | `panel.templates` | — | `Templates` | `Vorlagen` |
| `ProgressPercent` | `progress.percent` | `percent` | `{percent}%` | `{percent} %` |
| `ProgressStep` | `progress.step` | `current`, `total` | `Step {current} of {total}` | `Schritt {current} von {total}` |
| `ReasonLineEmpty` | `reason.line_empty` | — | `The line is empty` | `Die Zeile ist leer` |
| `ReasonLineIncomplete` | `reason.line_incomplete` | — | `The line is incomplete or invalid` | `Die Zeile ist unvollständig oder ungültig` |
| `ReasonNoJob` | `reason.no_job` | — | `No calculation is running` | `Es läuft keine Berechnung` |
| `ReasonCancelling` | `reason.cancelling` | — | `The calculation is being cancelled` | `Die Berechnung wird bereits abgebrochen` |
| `ReasonNoRoom` | `reason.no_room` | — | `Too many calculations at once` | `Zu viele Berechnungen gleichzeitig` |
| `ReasonNothingToUndo` | `reason.nothing_to_undo` | — | `Nothing to undo` | `Nichts rückgängig zu machen` |
| `ReasonNothingToRedo` | `reason.nothing_to_redo` | — | `Nothing to redo` | `Nichts zu wiederholen` |
| `ReasonCannotRun` | `reason.cannot_run` | — | `This version cannot run it` | `Diese Version kann das nicht ausführen` |
| `ReasonNoFormula` | `reason.no_formula` | — | `The cursor is not in a formula` | `Der Cursor steht nicht in einer Formel` |
| `ReasonTerminalOnly` | `reason.terminal_only` | — | `It runs only in the terminal` | `Das läuft nur im Terminal` |
| `ReasonNotSupported` | `reason.not_supported` | — | `Not supported by this version of kalyx` | `Diese Version von kalyx unterstützt das nicht` |
| `ReasonNoEntry` | `reason.no_entry` | — | `No entry is selected` | `Kein Eintrag ist ausgewählt` |
| `ReasonNoResult` | `reason.no_result` | — | `There is no result` | `Es gibt kein Ergebnis` |
| `ReasonResultError` | `reason.result_error` | — | `The result is an error` | `Das Ergebnis ist ein Fehler` |
| `ReasonResultState` | `reason.result_state` | — | `The result is not a value` | `Das Ergebnis ist kein Wert` |
| `ReasonResultKind` | `reason.result_kind` | — | `The line cannot take this result` | `Die Zeile kann dieses Ergebnis nicht aufnehmen` |
| `ReasonPartKind` | `reason.part_kind` | — | `The line cannot take this part` | `Die Zeile kann diesen Teil nicht aufnehmen` |
| `ReasonHistoryEmpty` | `reason.history_empty` | — | `The history is empty` | `Der Verlauf ist leer` |
| `RefusedCharacter` | `refused.character` | — | `This character cannot be typed here` | `Dieses Zeichen kann hier nicht eingegeben werden` |
| `RefusedLineTooLong` | `refused.line_too_long` | — | `The line would be too long` | `Die Zeile würde zu lang` |
| `RefusedOther` | `refused.other` | — | `The line cannot be changed in this way` | `Die Zeile kann so nicht geändert werden` |
| `RefusedTextTooLong` | `refused.text_too_long` | — | `The text is too long to insert` | `Der Text ist zum Einfügen zu lang` |
| `RefusedTooDeep` | `refused.too_deep` | — | `The formula is nested too deep` | `Die Formel ist zu tief verschachtelt` |
| `RefusedUnpairedBracket` | `refused.unpaired_bracket` | — | `Bracket without a partner: add one or delete it first` | `Klammer ohne Gegenstück: erst ergänzen oder löschen` |
| `NoteCopiedWhole` | `note.copied_whole` | — | `Copied in full, with what is left out here` | `Vollständig kopiert, auch was hier fehlt` |
| `NoteLeftOut` | `note.left_out` | `conditions` | `Not in the line: {conditions}` | `Nicht in der Zeile: {conditions}` |
| `NoteNotCopiedHole` | `note.not_copied_hole` | — | `Not copied: something is missing in the formula` | `Nicht kopiert: In der Formel fehlt etwas` |
| `NoteNotCopiedLong` | `note.not_copied_long` | `bytes`, `limit` | `Not copied: the text has {bytes} bytes, and the clipboard takes {limit}` | `Nicht kopiert: Der Text hat {bytes} Byte, und die Zwischenablage fasst {limit}` |
| `NoteOperation` | `note.operation` | `operation` | `Current operation: {operation}` | `Aktuelle Operation: {operation}` |
| `ShellStop` | `shell.stop` | — | `Stop` | `Stopp` |
| `ShellSwitch` | `shell.switch` | — | `Switch` | `Wechseln` |
| `WrongBracket` | `wrong.bracket` | — | `This bracket closes nothing` | `Diese Klammer schließt nichts` |
| `WrongCharacter` | `wrong.character` | — | `This character cannot be read` | `Dieses Zeichen ist nicht lesbar` |
| `WrongComma` | `wrong.comma` | — | `This comma is one too many` | `Dieses Komma ist zu viel` |
| `WrongCondition` | `wrong.condition` | — | `A condition cannot be used as a value` | `Eine Bedingung ist kein Wert` |
| `WrongEquals` | `wrong.equals` | — | `An = cannot stand here; == compares two values` | `Ein = passt hier nicht; == vergleicht zwei Werte` |
| `WrongName` | `wrong.name` | — | `Only a name can stand here` | `Hier kann nur ein Name stehen` |
| `WrongNumber` | `wrong.number` | — | `This is not a number` | `Das ist keine Zahl` |
| `WrongRepeatedName` | `wrong.repeated_name` | — | `This name already has a value` | `Dieser Name hat schon einen Wert` |
| `WrongToken` | `wrong.token` | — | `This cannot stand here` | `Das kann hier nicht stehen` |

## Parsing, validation and formatting

- `Catalog::parse(raw, locale)` rejects malformed lines, empty or
  whitespace-only values, duplicate keys (`L10nError::DuplicateKey`), unbalanced
  braces (`{` or `}`), empty or non-identifier placeholders (`{}`, `{bad-name}`,
  `{{nested}}`), and malformed plural syntax (extra `|...` branches, unknown
  branch names, or empty branches) with `L10nError::Syntax`.
- `Catalog::validate(reference, target)` verifies:
  1. every `MessageId::ALL` key exists in both catalogs (`L10nError::MissingKey`),
  2. neither catalog defines unknown or extra keys (`L10nError::ExtraKey`),
  3. every reference entry matches `MessageId::expected_placeholders()` and every
     target entry has the exact same sorted placeholder set
     (`L10nError::PlaceholderMismatch`), and
  4. both catalogs agree on plain vs. plural structure and on the plural selector
     variable name (`L10nError::PluralMismatch`).
- `Catalog::format(id, args)` substitutes `{name}` placeholders and returns
  `L10nError::MissingArgument` when a required argument is absent.
- `Catalog::format_count(id, (name, count), extra)` selects the `one` or `other`
  branch via `LocaleData::plural_rule` and verifies that `name` matches the
  template's selector variable before substituting placeholders.

### Texts about functions

`Catalog::functions(locale)` gives another catalog, of the texts that name the
templates, explain the functions, the constants and the operations of kalyx, and
say where they are defined. They are in `functions.en.msg` and `functions.de.msg`,
in the same format and without placeholders. No `MessageId` names them, because
the names in their keys come from kalyx: `Catalog::text(key)` finds one, such as
`function.sin`, `operation.diff` or `domain.every_number`, and `Catalog::keys()`
lists the keys. How something is typed, such as `rootn(x, n)`, is in no catalog
and is never translated.

## Pseudo-localization

`pseudo_localize(template)` deterministically transforms English templates into
`qps-ploc`:

- ASCII letters are mapped to accented Latin-1 Supplement characters
  (`U+00C0..=U+00FF`) covered by both interface fonts (Fira Sans and Fira Mono),
  producing zero missing glyphs (`.notdef`).
- Visible text is padded with Latin-1 characters so every formatted message
  expands by at least 35%, then wrapped in `[...]` boundary brackets to expose
  truncation or clipping.
- Placeholder tokens (`{percent}`, `{current}`, `{total}`) and cardinal plural
  structures (`{count|one:...|other:...}`) are preserved intact so
  `Catalog::validate(&en, &qps)` passes and every branch expands independently.

The integration test suite in `framework/controls/tests/matrix.rs` renders all
165 pseudo-localized messages inside a `640 × 360` viewport across all four font
tiers (`100%`, `125%`, `150%`, `200%`) and both contrast modes (`Standard`,
`HighContrast`), asserting zero paint errors, zero root overflow, and zero
horizontal overflow on every control.

## Mathematical non-localization boundary

Shell UI formatting respects `LocaleData` (for example, `Locale::De` formats
decimal shell statistics with a comma as `1,5`). Mathematical expressions and
exact calculation models (`kosmo-math-model::EditBuffer`) never pass through
`kosmo-ui::l10n` and remain byte-identical (`1.5`, `x^2+1`, `3.14159+2.5`)
across `en`, `de`, and `qps-ploc`. The word that says that a [number in another
notation](../math/presentation-tree.md#numbers-in-another-notation) is rounded comes
from the catalog, and the number itself has the same digits and the same point in
every language.

## Compiled-in locale data and binary size

`LocaleData::for_locale(locale)` returns a compile-time constant record holding
five locale formatting keys across all three locales:

| Key | `en` | `de` | `qps-ploc` |
| --- | --- | --- | --- |
| `decimal_separator` | `"."` | `","` | `"."` |
| `grouping_separator` | `","` | `"."` | `","` |
| `percent_symbol` | `"%"` | `"%"` | `"%"` |
| `list_separator` | `", "` | `", "` | `", "` |
| `plural_rule` | `CardinalOneOther` (`n == 1` -> `One`, else `Other`) | `CardinalOneOther` | `CardinalOneOther` |

Runtime loading of external locale files is disallowed:
`LocaleData::load_external(path)` always returns
`Err(L10nError::ExternalDataForbidden)` without accessing the filesystem.

`compiled_l10n_size()` reports the exact compiled-in static footprint:

| Component | Exact size |
| --- | --- |
| `framework/ui/assets/l10n/en.msg` | `6,940` bytes |
| `framework/ui/assets/l10n/de.msg` | `7,513` bytes |
| `framework/ui/assets/l10n/functions.en.msg` and `functions.de.msg` | `22,857` bytes |
| `LocaleData` static string slices (3 locales × 5 bytes) | `15` bytes |
| Architecture-independent raw asset + string payload | `37,325` bytes |
| `LocaleData` static tables on 64-bit (`3 × 64` B structs + `15` B strings) | `207` bytes |
| Total compiled-in static size on 64-bit (`compiled_l10n_size().total_bytes`) | `37,517` bytes |

## Requirements

The unit tests live in `framework/ui/src/l10n.rs` and the responsive
pseudo-localization layout test lives in `framework/controls/tests/matrix.rs`:

1. Built-in `en`, `de`, and `qps-ploc` catalogs parse, validate against each
   other, and format all 165 messages (including cardinal plural counts `0`,
   `1`, and `5` and multi-placeholder messages). Test:
   `l10n::tests::builtin_catalogs_validate_and_format_all_messages`.
2. Missing keys, extra keys, and mismatched placeholder sets fail
   `Catalog::validate` with distinct errors. Tests:
   `l10n::tests::negative_missing_key_fails_validation`,
   `l10n::tests::negative_extra_key_fails_validation`,
   `l10n::tests::negative_placeholder_mismatch_fails_validation`.
3. Malformed syntax, whitespace-only values, unbalanced or invalid braces,
   malformed plural branches, duplicate keys, plural degradation, selector
   swaps, nested plural placeholder mismatches, reference schema drift, and
   missing format arguments are rejected deterministically. Tests:
   `l10n::tests::negative_malformed_braces_syntax_and_duplicate_keys_fail_parsing`,
   `l10n::tests::negative_plural_and_schema_validation_and_missing_arguments`.
4. Pseudo-localization covers all 165 messages (both `one` and `other` plural
   branches) with `[...]` framing, at least 35% character expansion, and zero
   `.notdef` glyphs in Fira Sans and Fira Mono, and lays out all 165 strings in
   a `640 × 360` viewport across all four font tiers and both contrast modes
   with zero horizontal overflow. Tests:
   `l10n::tests::pseudo_localization_covers_all_messages_with_expansion_and_zero_missing_glyphs`;
   `framework/controls/tests/matrix.rs`:
   `pseudo_localized_strings_lay_out_without_overflow_at_minimum_viewport`.
5. Compiled-in `LocaleData` exposes all five formatting keys for `en`, `de`,
   and `qps-ploc`, reports exact static byte counts, and rejects external file
   loading without filesystem I/O. Test:
   `l10n::tests::compiled_locale_data_covers_five_keys_and_forbids_external_files`.
6. Mathematical expressions remain byte-identical across `en`, `de`, and
   `qps-ploc` while shell UI decimal formatting follows the active locale.
   Test: `l10n::tests::mathematical_expressions_are_never_localized_across_locales`.
7. The texts about functions have the same keys in `en` and `de`, no
   placeholders, and only characters of ASCII and Latin-1; there is one for each
   row of the tables of functions, constants and operations, one for each domain
   that a row names, one for the name of each template, and none beside them.
   Tests: `l10n::tests::the_texts_about_functions_are_plain_and_translated`;
   `kosmo-math-controls` `catalog::tests::each_row_is_explained`.

## Running the tests

From the repository root:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-ui --lib l10n
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-controls --test matrix
```
