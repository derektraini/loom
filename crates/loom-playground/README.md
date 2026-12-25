# loom-playground

`loom-playground` is Loom's standalone UI storybook (`rune::Playground<UiState>`). It builds and
launches without touching `~/Library/Application Support/Loom`, `hub.lock`, or running `Loom.app`.

## Modules

| Module | Responsibility |
|---|---|
| `lib.rs`, `main.rs` | `playground_spec` (`Boot { hub: false }`), `playground_config` (`.enabled(true)`, `.bar(false)`, `.shortcut(None)`), `normalize_args`, and the `loom-playground` entrypoint. |
| `scenes_catalog.rs` | Categorizes all `loom_app::scenes::SCENES` under `Scenes/<Category>/<name>` without altering any scene key in `loom-app`. |
| `side.rs` | Custom side-panel controls (`Slider`, `Switch`, `SegmentedControl`, `Button`) built with `rune-kit` and `loom_app::theme` (no `rune-knobs`). |
| `stories/` | Tier 1 isolated `Story<P>` component labs (`tokens`, `controls`, `emphasis`, `log_card`, `activity_rail`, `openui`, `safeguards`, `motion`). |

## Testing

```sh
./bin/agent-cli test -p loom-playground
```

| Target | What it covers |
|---|---|
| `tests/playground_smoke.rs` | Zero-hub isolation (`Boot { hub: false }`, empty `home`, `hub.is_none()`), `.bar(false)`, `.shortcut(None)` (`Shift+Cmd+D` does not close playground), `--playground <slug>` resolution for all Tier 1 labs and Tier 2 `SCENES`, Light/Dark + Reduce Motion rendering, and interactive `rune-kit` side-panel controls. |
