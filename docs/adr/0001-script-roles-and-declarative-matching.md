---
status: accepted
---

# Decouple Scripts from Rules with Role-Based Exports and Declarative Matching

Previously zniff overloaded `hook` across loopback HTTP callbacks and QuickJS TSX scripts, requiring users to synchronize exported functions, Settings `stages` checkboxes, and Rules DSL glue (`hook <pattern> @id [req|res] [mode=preview]`). We decouple **Scripts** from **Rules** into a dedicated workspace and infer roles directly from exported functions (**Interceptor**: `onRequest`/`onResponse`, **Inspector**: whole-flow `inspect`, **Action**: `onAction`), with matching scope and metadata declared in code (`export const meta`) while `config.toml` (`[[scripts]]`) persists only runtime `enabled` and local `vars`. Loopback HTTP callbacks stay in Rules strictly as `webhook`, and we take a clean breaking switch to `<data_dir>/scripts/` and `zniff-script.d.ts` rather than carrying dual runtimes.

## Considered Options

- **Keep scripts wired through Rules DSL (`hook @id`)** — allows arbitrary interleaving between declarative rules and scripts, but breaks single-screen authoring, duplicates stage/mode flags, and ties read-only inspection to the global Rules toggle.
- **Maintain dual-track legacy compatibility (`hooks/`, `[[script_hooks]]`, `onPreview`/`onRun`, `hook @id`)** — avoids breaking early scripts, but preserves the exact conceptual and parser complexity we are removing.
- **Add an independent global toggle for Script Interceptors** — offers finer control, but risks surprising users who turn off Rules expecting zero active traffic mutation.

## Consequences

- **Single read-only safety switch & fixed pipeline**: `rules_enabled` gates all traffic-mutating mechanisms (Rules, **Webhook**, and Script **Interceptor**) in a fixed order (**Rules / Webhook → Script Interceptor**), while read-only **Inspector** (including offline and imported HAR flows) and on-demand **Action** continue working even when interception is off.
- **Zero metadata/stage drift**: active roles come solely from exported functions; **Interceptor** stays focused on traffic mutation (plus optional comment), and structured detail views belong exclusively to single-pass `inspect(ctx)` (`{ overview?, request?, response? }` using `view` without the duplicate `cards` alias).
- **Dedicated Scripts window**: script authoring moves out of the compact Settings window into its own resizable native desktop window (responsive large modal on `wasm32`) so users can edit scripts side-by-side with live captured flows.
- **Clean breaking transition**: deprecated `[[script_hooks]]` entries in `config.toml` are silently ignored; if a legacy `<data_dir>/hooks/` directory is non-empty, the UI shows a non-blocking migration hint; Web/MCP surfaces standardize on `/api/scripts`, `list_scripts`, and `run_script`.
