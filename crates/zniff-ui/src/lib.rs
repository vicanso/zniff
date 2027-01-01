//! Cross-platform NSH 0.11 UI kit, design tokens, theme, accessibility, typography,
//! syntax highlighters, and shared L2 domain widgets for zniff desktop, web (`wasm32`),
//! and mobile shells.

pub mod a11y;
pub mod allow_denied_summary;
pub mod appearance;
pub mod body_search;
pub mod code_highlight;
pub mod context;
pub mod detail_cards;
pub mod detail_diff;
pub mod detail_timing;
pub mod filter_autocomplete;
pub mod filter_tokens;
pub mod font;
pub mod graphql_card;
pub mod icon;
pub mod json_tree;
pub mod kit;
pub mod llm_view;
pub mod primitives;
pub mod rule_badges;
pub mod theme;

#[cfg(test)]
mod domain_tests;
#[cfg(test)]
pub(crate) mod test_harness;

pub(crate) mod prelude {
    #[allow(unused_imports)]
    pub(crate) use std::cell::{Cell, RefCell};
    #[allow(unused_imports)]
    pub(crate) use std::collections::{HashMap, HashSet};
    #[allow(unused_imports)]
    pub(crate) use std::rc::Rc;
    #[allow(unused_imports)]
    pub(crate) use std::sync::Arc;
    #[allow(unused_imports)]
    pub(crate) use std::time::Duration;

    #[allow(unused_imports)]
    pub(crate) use nsh_base::{
        Anchor, ButtonElement, CheckboxEvent, DataTable, DataTableApi, DataTableCell,
        DataTableClasses, DataTableColumn, DataTableColumnMove, DataTableContextMenu,
        DataTableEvent, DataTableHeaderCell, DataTablePress, DataTableRange, DataTableRows,
        DataTableSelection, DiffLayout, Editor, EditorApi, HandleEdge, LinkEvent, LinkOpenWith,
        RadioEvent, ResizeHandleEvent, ResizeHandleState, SelectEntry, SelectEvent, SelectGroup,
        SelectItem, SelectValue, SheetEvent, ToastManager, ToastMotion, ToastOptions,
        ToastStackState, ToastTransitionStatus, Tree, TreeEntry, TreeEvent, TreeItem, button,
        checkbox, collapsible, data_table, dialog, diff_view, editor, input, link, menu, menu_item,
        menu_separator, popover, progress, radio, radio_group, resize_handle, select, sheet,
        switch, tab, tabs, theme, toast, toast_stack, toggle, toggle_group, toolbar_separator,
        tooltip, tree,
    };
    #[allow(unused_imports)]
    pub(crate) use nsh_core::EllipsizeMode;
    #[allow(unused_imports)]
    pub(crate) use nsh_core::geometry::Axis;
    #[allow(unused_imports)]
    pub(crate) use nsh_core::platform::Lifecycle;
    #[allow(unused_imports)]
    pub(crate) use nsh_core::prelude::*;

    #[allow(unused_imports)]
    pub(crate) use zniff_core::{
        allow_hosts, config, graphql_inspect,
        i18n::{self, Lang, lang_from_tag, t},
        llm_stream, present, redact, rules, session,
    };

    #[allow(unused_imports)]
    pub(crate) use crate::a11y::*;
    #[allow(unused_imports)]
    pub(crate) use crate::appearance::*;
    #[allow(unused_imports)]
    pub(crate) use crate::code_highlight::ensure_highlighters_registered;
    #[allow(unused_imports)]
    pub(crate) use crate::context::*;
    #[allow(unused_imports)]
    pub(crate) use crate::font::*;
    #[allow(unused_imports)]
    pub(crate) use crate::icon::{self, Glyph, glyph, glyph_px};
    #[allow(unused_imports)]
    pub(crate) use crate::kit::*;
    #[allow(unused_imports)]
    pub(crate) use crate::primitives::*;
    #[allow(unused_imports)]
    pub(crate) use crate::theme::*;
}
