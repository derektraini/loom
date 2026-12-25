# loom-genui

Pure, zero-IO generative UI parser, expression evaluator, and single-source-of-truth component
catalog for Loom's fenced ```` ```openui ```` blocks. Re-exported from `loom-core` as
`loom_core::openui` and rendered natively by `loom-app`'s `view::openui`.

## Modules

| Module | What is in it |
|---|---|
| `lib.rs` | Public AST (`Document`, `Node`, `Action`, `Tone`, `Variant`, `TableOpts`, …), `parse`, `split_blocks`, `web_url`, `number`, and hard safety caps. |
| `catalog.rs` | Single-source-of-truth `COMPONENTS`, `BUILTINS`, `ACTIONS` specs and auto-generated `prompt_section()`. |
| `lex.rs` | Streaming-safe lexer for assignments, literals, `@Name` calls, and pure expression operators. |
| `parse.rs` | Recursive-descent parser with operator precedence (`?:`, `||`, `&&`, `==`/`!=`, `<`/`<=`/`>`/`>=`, `+`/`-`, `*`/`/`, unary `!`/`-`, `.field`, `[idx]`). |
| `eval.rs` | Bounded pure evaluator (`MAX_WORK`, `MAX_DEPTH`, `MAX_TABLE_CELLS`, `MAX_STRING_BYTES`, `MAX_LIST_ITEMS`, `MAX_CHART_POINTS`) and `@Name` built-in functions/actions. |
| `components.rs` | Typed constructors and validators for every catalog component. |
| `form.rs` | Form input components, validation rules, and form state helpers. |
| `helpers.rs` | Shared parsing, value conversion, and formatting helpers. |
| `telemetry.rs` | Pure per-turn GenUI render-health inspection (`inspect_reply`, `ReplyTelemetry`, `component_family`, `is_valid_mermaid_block`) with zero prompt/reply text retention. |

## Tests

| Target | Coverage |
|---|---|
| `--lib` unit tests | Lexer, parser, expression precedence, short-circuiting, all built-ins/actions/components, streaming tolerance, and hard cap enforcement. |
| `tests/pbt.rs` | `tear-pbt` property-based fuzzing for panic-freedom, DoS bounds, string-doubling bombs, and URL allowlist enforcement. |
