---
status: accepted
---

# Adopt Apple Design UI Architecture, Material Hierarchy, and Three-Zone Navigation

Following Apple's *Designing Fluid Interfaces*, *The Details of UI Typography*, and *Principles of Great Design*, we reorganize zniff's desktop, `wasm32`, and companion HTML surfaces around physical material layering, spatial consistency, optical typography, and clearer task-driven information hierarchy. Because zniff renders dense virtualized traffic tables alongside long-form packet inspectors across macOS, Linux, Windows, and browser targets on `nsh 0.9.0`, applying these principles requires explicit platform boundaries rather than uniform CSS-style translucency everywhere.

## Considered Options

- **Global floating translucent toolbar and footer over `DataTable` and Detail** — gives every platform identical glass overlap, but `nsh_base::DataTable` does not expose `content_inset`, so a floating bottom bar would occlude the auto-scrolled newest flow at the bottom of the list and break visible-row auto-follow tracking; `scroll_edge_element` is also iOS-26-only in `nsh-core 0.9.0`.
- **Opaque chrome everywhere with blurred popovers only** — avoids window transparency complexity, but leaves macOS windows without native Finder/Xcode sidebar depth and keeps dead `backdrop_blur` calls on non-overlapping solid flex toolbars.
- **macOS `NSVisualEffectView` 3-window chrome + local frosted scroll regions + solid data surfaces** — delivers native desktop depth where content or the desktop actually sits behind chrome while keeping packet bodies and rows 100% crisp and accessible.

## Consequences

- **Three-window native macOS chrome (`main`, `settings`, `scripts`)**: On macOS (when `reduce_transparency` is false), all three desktop windows enable transparent window attributes with `BehindWindow` `NSVisualEffectView` materials (`Sidebar` / `Titlebar` following active window state). Windows, Linux, and `wasm32` render clean opaque fallback surfaces without unused `backdrop_blur`. Primary `DataTable` rows, detail cards, and code editors remain opaque, and the bottom `footer` stays in normal layout flow so it never covers the bottom-most captured flow.
- **Anti-stacking material rule (`InsideModalSurface`)**: Popovers, menus, sheets, modals, tooltips, toasts, and the Detail Inspector's sticky summary bar use graduated `WithinWindow` translucency (`MaterialTier`). Because stacking a translucent popover over a translucent modal collapses legibility, `ui_modal_shell` provides `InsideModalSurface`, forcing nested popovers/menus inside modals to switch to high-contrast opaque surfaces (`bg_popover_solid()`).
- **App-level `reduce_transparency` preference**: Because `nsh-core 0.9.0` does not expose system `reduce_transparency` or `prefers_contrast` signals, `config.toml` persists `reduce_transparency: bool` (toggled live under Settings → General → Appearance & Language) to disable window/overlay translucency in favor of high-contrast solid surfaces, while companion HTML (`/zniff`, `/s/{uuid}`) responds natively to `@media (prefers-reduced-transparency: reduce)` and `@media (prefers-contrast: more)`.
- **Three-zone Titlebar & proximity mapping**: The desktop toolbar drops the redundant `Z` brand chip and duplicate status dot in favor of Left (quiet `Sidebar` toggle when a sidebar module is present, plus `zniff` wordmark on `wasm32`), Center (unified context island for Preset, active Filter toggle, active-only Network throttling alert, and status/updates), and Right (`Filter`, `Rules`, `Scripts`, `More` — housing `View -> Layout` switching alongside Settings and Command Palette — and `Start/Stop`). `Summary N / M` moves next to the list filter inside `flow_list_toolbar`, idle `Network` throttling moves to the `footer`, and the Detail Inspector gains a sticky frosted summary bar above a unified vertical card stream with scroll-edge fades.
