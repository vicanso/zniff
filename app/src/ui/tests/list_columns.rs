use super::*;

fn assert_filter_and_path_display_helpers() {
    let empty_url_row = super::RowLine {
        protocol: "HTTP/2".into(),
        url: SharedString::new_static(""),
        ..super::tests_v05::make_row(1, "api.example.com", "/v1/users")
    };
    let row = super::RowLine {
        url: SharedString::new_static("https://api.example.com/v1/users"),
        ..empty_url_row.clone()
    };
    assert_eq!(
        super::row_target_text(&row, super::EffectivePathDisplay::PathOnly),
        "/v1/users"
    );
    assert_eq!(
        super::row_target_text(&row, super::EffectivePathDisplay::HostAndPath),
        "api.example.com/v1/users"
    );
    assert_eq!(
        super::row_target_text(&row, super::EffectivePathDisplay::FullUrl),
        "https://api.example.com/v1/users"
    );
    assert_eq!(
        super::row_target_text(&empty_url_row, super::EffectivePathDisplay::FullUrl),
        "/v1/users"
    );
    for hit in [
        "host:api.example.com",
        "domain:api.example.com 2xx",
        "host:test.vicanso.dev|t1.vicanso.dev path:/finance-api",
        "host:a.com,b.com",
        "host:a.com | b.com",
        "host:*.example.com",
    ] {
        assert!(super::filter_has_host(hit), "{hit}");
    }
    for miss in [
        "",
        "host:",
        "host:|,",
        "-host:api.example.com",
        "-domain:api.example.com",
        "mute:api.example.com",
        "type:json status:500",
    ] {
        assert!(!super::filter_has_host(miss), "{miss}");
    }
    assert_eq!(
        super::list_host_path("api.example.com", "/v1/users?a=1", None, false, Lang::Zh),
        "api.example.com/v1/users"
    );
    assert_eq!(
        super::list_host_path(
            "api.example.com",
            "api.example.com:443",
            None,
            false,
            Lang::Zh
        ),
        "api.example.com:443"
    );
    assert_eq!(
        super::list_host_path("tcp.vicanso.dev", ":9000", None, false, Lang::Zh),
        "tcp.vicanso.dev:9000"
    );
    let open_tunnel_row = super::RowLine {
        method: "TCP".into(),
        status: None,
        tunnel_passthrough: true,
        tunnel_open: true,
        ..empty_url_row
    };
    assert_eq!(
        super::list_status_for_row(&open_tunnel_row, Lang::Zh),
        "隧道…"
    );
    assert_eq!(
        super::list_status_for_row(&open_tunnel_row, Lang::En),
        "TUNNEL…"
    );
    let closed_tunnel_row = super::RowLine {
        tunnel_open: false,
        ..open_tunnel_row
    };
    assert_eq!(
        super::list_status_for_row(&closed_tunnel_row, Lang::Zh),
        "隧道"
    );
    assert_eq!(
        super::list_status_for_row(&closed_tunnel_row, Lang::En),
        "TUNNEL"
    );
}

fn assert_layout_clamping_and_status_toasts() {
    assert_eq!(
        super::clamp_list_px(10.0),
        crate::config::LIST_WIDTH_MIN as f32
    );
    assert_eq!(
        super::clamp_list_px(5_000.0),
        crate::config::LIST_WIDTH_MAX as f32
    );
    assert_eq!(super::clamp_list_px(640.6), 641.0);
    assert_eq!(
        super::clamp_list_px(-20.0),
        crate::config::LIST_WIDTH_MIN as f32
    );
    assert_eq!(super::clamp_list_px_for_window(900.0, 1000.0), 660.0);
    assert_eq!(super::clamp_list_px_for_window(900.0, 0.0), 900.0);
    assert_eq!(super::clamp_list_px_for_window(900.0, 500.0), 280.0);
    assert_eq!(super::adaptive_filter_panel_width(0.0, 560.0), 760.0);
    assert_eq!(super::adaptive_filter_panel_width(600.0, 560.0), 580.0);
    assert_eq!(super::adaptive_filter_panel_width(900.0, 560.0), 680.0);
    assert_eq!(super::adaptive_filter_panel_width(1200.0, 560.0), 792.0);
    assert_eq!(super::adaptive_filter_panel_width(1448.0, 560.0), 1040.0);
    assert_eq!(super::adaptive_filter_panel_width(1448.0, 644.0), 981.0);
    assert_eq!(super::adaptive_rules_editor_height(0.0), 105.0);
    assert_eq!(super::adaptive_rules_editor_height(520.0), 84.0);
    assert_eq!(super::adaptive_rules_editor_height(760.0), 84.0);
    assert_eq!(super::adaptive_rules_editor_height(1018.0), 264.0);
    assert_eq!(super::adaptive_rules_editor_height_for(760.0, true), 56.0);
    assert_eq!(super::adaptive_rules_editor_height_for(1018.0, true), 82.0);
    for window_h in [520.0, 640.0, 760.0, 900.0, 1018.0, 1440.0] {
        for import_open in [false, true] {
            let panel_max = super::adaptive_filter_panel_max_height(window_h);
            let body_max = super::adaptive_filter_body_max_height(window_h, import_open);
            let import_h = if import_open {
                super::FILTER_PANEL_IMPORT_EXTRA_HEIGHT
            } else {
                0.0
            };
            assert!(48.0 + panel_max + 26.0 <= window_h);
            assert!(body_max + super::FILTER_PANEL_DOCK_HEIGHT + import_h <= panel_max);
        }
    }
    assert_eq!(
        super::StatusMsg::ProfilesExported { count: 2 }.toast_kind(),
        Some(false)
    );
    assert_eq!(
        super::StatusMsg::ExportFailed("err".into()).toast_kind(),
        Some(true)
    );
    assert_eq!(
        super::StatusMsg::Listening {
            port: 8877,
            via_system_proxy: false
        }
        .toast_kind(),
        None
    );
}

#[test]
fn list_columns_round_trip_and_the_pane_clamps() {
    let mut config = crate::config::Config::default();
    assert!(
        config.show_id
            && config.show_method
            && config.show_status
            && config.show_path
            && config.show_gap
            && config.show_elapsed
            && config.show_size
    );
    assert!(!config.show_protocol && !config.show_host && !config.show_client_ip);
    let columns = super::ListColumns::from_config(&config)
        .toggle(super::ListColumn::Protocol)
        .toggle(super::ListColumn::ClientIp)
        .toggle(super::ListColumn::Size)
        .with_path_display(crate::config::PathDisplay::FullUrl)
        .with_ellipsize(crate::config::ListEllipsize::Tail);
    columns.write(&mut config);
    assert!(config.show_protocol && config.show_client_ip && !config.show_size);
    assert!(config.show_path && config.show_full_url);
    assert_eq!(config.ellipsize, crate::config::ListEllipsize::Tail);
    assert_eq!(super::ListColumns::from_config(&config), columns);
    assert_eq!(columns.ellipsize_mode(), super::EllipsizeMode::Tail);

    assert_filter_and_path_display_helpers();

    let auto_cols = super::ListColumns::from_config(&crate::config::Config::default());
    assert_eq!(
        super::effective_path_display(auto_cols, ""),
        super::EffectivePathDisplay::HostAndPath
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "type:json"),
        super::EffectivePathDisplay::HostAndPath
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "-host:api.example.com"),
        super::EffectivePathDisplay::HostAndPath
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "mute:api.example.com"),
        super::EffectivePathDisplay::HostAndPath
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "host:test.vicanso.dev|t1.vicanso.dev"),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "host:*.example.com"),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_display(auto_cols, "host:api.example.com"),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_display(auto_cols.toggle(super::ListColumn::Host), ""),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_display(
            auto_cols.with_path_display(crate::config::PathDisplay::PathOnly),
            ""
        ),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_display(
            auto_cols.with_path_display(crate::config::PathDisplay::HostAndPath),
            "host:api.example.com"
        ),
        super::EffectivePathDisplay::HostAndPath
    );
    assert_eq!(
        super::effective_path_hover_display(auto_cols, "host:test.vicanso.dev|t1.vicanso.dev"),
        super::EffectivePathDisplay::FullUrl
    );
    assert_eq!(
        super::effective_path_hover_display(
            auto_cols.toggle(super::ListColumn::Host),
            "host:test.vicanso.dev"
        ),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_hover_display(
            auto_cols.with_path_display(crate::config::PathDisplay::PathOnly),
            "host:test.vicanso.dev"
        ),
        super::EffectivePathDisplay::PathOnly
    );
    assert_eq!(
        super::effective_path_hover_display(auto_cols, ""),
        super::EffectivePathDisplay::HostAndPath
    );

    assert_layout_clamping_and_status_toasts();
}

fn assert_column_padding(
    default_shown: super::ListColumns,
    all_shown: super::ListColumns,
    moved: super::ListColumns,
    dragged: super::ListColumns,
) {
    assert_eq!(
        super::column_pad_right(Some(super::ListColumn::Size), true, default_shown).0,
        14.0
    );
    assert_eq!(
        super::column_pad_right(Some(super::ListColumn::Size), true, dragged).0,
        6.0
    );
    assert_eq!(
        super::column_pad_right(Some(super::ListColumn::Gap), true, dragged).0,
        14.0
    );
    assert_eq!(
        super::column_pad_right(Some(super::ListColumn::ClientIp), false, all_shown).0,
        12.0
    );
    assert_eq!(
        super::column_pad_right(Some(super::ListColumn::Status), false, all_shown).0,
        4.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Id), default_shown).0,
        super::LIST_INSET
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Id, default_shown).0,
        super::LIST_INSET - 2.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Method), default_shown).0,
        super::LIST_INSET
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Method, default_shown).0,
        4.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Path), default_shown).0,
        4.0
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Path, default_shown).0,
        4.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Method), moved).0,
        super::LIST_INSET
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Method, moved).0,
        2.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Id), moved).0,
        4.0
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Id, moved).0,
        4.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Path), dragged).0,
        super::LIST_INSET
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Path, dragged).0,
        super::LIST_INSET - 2.0
    );
    assert_eq!(
        super::column_header_pad_left(Some(super::ListColumn::Id), dragged).0,
        4.0
    );
    assert_eq!(
        super::column_cell_pad_left(super::ListColumn::Id, dragged).0,
        4.0
    );
}

fn assert_column_order_and_padding(
    default_shown: super::ListColumns,
    all_shown: super::ListColumns,
    widths: &std::collections::HashMap<String, u32>,
) {
    assert!(!default_shown.has_custom_order());
    assert!(!default_shown.can_move(super::ListColumn::Id, -1));
    assert!(default_shown.can_move(super::ListColumn::Id, 1));
    assert!(!default_shown.can_move(super::ListColumn::Path, 1));
    assert!(!default_shown.can_move(super::ListColumn::Status, -1));
    assert!(!default_shown.can_move(super::ListColumn::ClientIp, 1));

    let moved = default_shown
        .move_by(super::ListColumn::Method, -1)
        .move_by(super::ListColumn::Elapsed, -1);
    assert!(moved.has_custom_order());
    assert_eq!(moved.first_visible(), Some(super::ListColumn::Method));
    let moved_keys: Vec<String> =
        super::flow_table_columns(moved, &std::collections::HashMap::new())
            .into_iter()
            .filter(|c| !c.hidden)
            .map(|c| c.key.to_string())
            .collect();
    assert_eq!(
        moved_keys,
        ["method", "id", "path", "status", "elapsed", "gap", "size"]
    );

    let dragged = moved.apply_visible_order(&[
        "path".into(),
        "method".into(),
        "id".into(),
        "size".into(),
        "status".into(),
        "elapsed".into(),
        "gap".into(),
    ]);
    assert_eq!(dragged.first_visible(), Some(super::ListColumn::Path));
    assert_eq!(dragged.last_visible(), Some(super::ListColumn::Gap));
    assert_column_padding(default_shown, all_shown, moved, dragged);

    let dragged_keys: Vec<String> = super::flow_table_columns(dragged, widths)
        .into_iter()
        .filter(|c| !c.hidden)
        .map(|c| c.key.to_string())
        .collect();
    assert_eq!(
        dragged_keys,
        ["path", "method", "id", "size", "status", "elapsed", "gap"]
    );
    let mut cfg = crate::config::Config::default();
    dragged.write(&mut cfg);
    assert_eq!(super::ListColumns::from_config(&cfg), dragged);
    assert_eq!(dragged.reset_order(), default_shown);
}

fn assert_hidden_path_column(
    shown: super::ListColumns,
    widths: &std::collections::HashMap<String, u32>,
) {
    let cols = super::flow_table_columns(
        super::ListColumns {
            path: false,
            ..shown
        },
        widths,
    );
    let visible_cols: Vec<_> = cols.iter().filter(|column| !column.hidden).collect();
    assert_eq!(visible_cols[0].key.as_ref(), "method");
    assert!(
        visible_cols
            .iter()
            .all(|column| column.key.as_ref() != "path")
    );
    let hidden_path_col = cols
        .iter()
        .find(|c| c.key.as_ref() == "path")
        .expect("hidden path col");
    assert!(hidden_path_col.hidden);
    assert_eq!(hidden_path_col.width.unwrap().0, 400.0);
    assert_eq!(
        visible_cols
            .iter()
            .filter(|c| c.fixed == super::ColumnFixed::Left)
            .count(),
        1
    );
}

#[test]
fn flow_columns_pin_method_and_path_and_keep_a_dragged_width() {
    let shown = super::ListColumns {
        id: false,
        method: true,
        path: true,
        status: true,
        gap: true,
        elapsed: true,
        size: false,
        protocol: false,
        host: false,
        client_ip: false,
        path_display: crate::config::PathDisplay::Auto,
        ellipsize: crate::config::ListEllipsize::Middle,
        order: super::ListColumn::ORDERED,
        order_rev: 0,
    };
    let mut widths = std::collections::HashMap::new();
    widths.insert("path".to_string(), 400);
    let cols = super::flow_table_columns(shown, &widths);
    assert_eq!(cols.len(), 10);
    let visible_cols: Vec<_> = cols.iter().filter(|column| !column.hidden).collect();
    let keys: Vec<&str> = visible_cols
        .iter()
        .map(|column| column.key.as_ref())
        .collect();
    assert_eq!(keys, ["method", "path", "status", "gap", "elapsed"]);
    assert_eq!(visible_cols[0].fixed, super::ColumnFixed::Left);
    assert_eq!(visible_cols[1].fixed, super::ColumnFixed::Left);
    assert!(
        visible_cols[2..]
            .iter()
            .all(|c| c.fixed == super::ColumnFixed::None)
    );
    assert_eq!(visible_cols[0].width.unwrap().0, 76.0);
    assert_eq!(visible_cols[1].width.unwrap().0, 400.0);
    assert_eq!(visible_cols[1].min_width.unwrap().0, 80.0);
    assert!(
        cols.iter()
            .all(|c| c.movable == Some(true) && c.resizable == Some(true))
    );

    assert_hidden_path_column(shown, &widths);

    let default_shown = super::ListColumns::from_config(&crate::config::Config::default());
    let default_cols: Vec<_> =
        super::flow_table_columns(default_shown, &std::collections::HashMap::new())
            .into_iter()
            .filter(|c| !c.hidden)
            .collect();
    let default_keys: Vec<&str> = default_cols.iter().map(|c| c.key.as_ref()).collect();
    assert_eq!(
        default_keys,
        ["id", "method", "path", "status", "gap", "elapsed", "size"]
    );
    assert!(
        default_cols[..3]
            .iter()
            .all(|c| c.fixed == super::ColumnFixed::Left)
    );
    assert_eq!(
        default_cols.iter().map(|c| c.width.unwrap().0).sum::<f32>(),
        662.0
    );

    let all_shown = super::ListColumns {
        id: true,
        size: true,
        protocol: true,
        host: true,
        client_ip: true,
        ..shown
    };
    let all_cols = super::flow_table_columns(all_shown, &widths);
    assert!(all_cols.iter().all(|c| !c.hidden));
    let toggle_keys: Vec<&str> = super::ListColumn::ORDERED.iter().map(|c| c.key()).collect();
    let table_keys: Vec<&str> = all_cols.iter().map(|c| c.key.as_ref()).collect();
    assert_eq!(
        toggle_keys,
        [
            "id",
            "method",
            "path",
            "status",
            "gap",
            "elapsed",
            "size",
            "protocol",
            "host",
            "client_ip"
        ]
    );
    assert_eq!(toggle_keys, table_keys);
    assert_column_order_and_padding(default_shown, all_shown, &std::collections::HashMap::new());
}

fn sort_fixture_rows() -> Vec<super::RowLine> {
    let make_row = |id: u64,
                    method: &str,
                    status: Option<u16>,
                    failed: bool,
                    size_bytes: u64,
                    elapsed_nanos: Option<u128>,
                    host: &str,
                    path: &str| super::RowLine {
        gap_nanos: id as u128 * 10,
        elapsed: "—".into(),
        size: "0 B".into(),
        method: method.to_owned().into(),
        status,
        failed,
        size_bytes,
        elapsed_nanos,
        ..super::tests_v05::make_row(id, host, path)
    };
    vec![
        make_row(
            1,
            "POST",
            Some(500),
            false,
            120,
            Some(300),
            "b.test",
            "/users",
        ),
        make_row(
            2,
            "GET",
            Some(200),
            false,
            4096,
            Some(50),
            "a.test",
            "/alpha",
        ),
        make_row(3, "DELETE", None, true, 0, None, "c.test", "/err"),
        make_row(
            4,
            "GET",
            Some(200),
            false,
            512,
            Some(100),
            "a.test",
            "/zeta",
        ),
    ]
}

#[test]
fn list_sort_cycles_asc_desc_none_and_orders_rows() {
    let s1 = super::ListSort::toggle(None, super::ListColumn::Method);
    assert_eq!(
        s1,
        Some(super::ListSort {
            column: super::ListColumn::Method,
            desc: false
        })
    );
    let s2 = super::ListSort::toggle(s1, super::ListColumn::Method);
    assert_eq!(
        s2,
        Some(super::ListSort {
            column: super::ListColumn::Method,
            desc: true
        })
    );
    assert_eq!(super::ListSort::toggle(s2, super::ListColumn::Method), None);
    assert_eq!(
        super::ListSort::toggle(s2, super::ListColumn::Status),
        Some(super::ListSort {
            column: super::ListColumn::Status,
            desc: false
        })
    );

    let base = sort_fixture_rows();
    for (column, desc, expected) in [
        (super::ListColumn::Method, false, vec![3, 2, 4, 1]),
        (super::ListColumn::Size, true, vec![2, 4, 1, 3]),
        (super::ListColumn::Elapsed, true, vec![1, 4, 2, 3]),
    ] {
        let mut rows = base.clone();
        super::sort_row_lines(
            &mut rows,
            super::ListSort { column, desc },
            super::EffectivePathDisplay::PathOnly,
        );
        let ids: Vec<u64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, expected);
    }

    let candidate = super::SeqCandidate {
        id: 9,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/v1/orders?limit=10".into(),
        status: Some(200),
        failed: false,
        elapsed: "12 ms".into(),
        comment: "fetch orders".into(),
        checked: true,
    };
    assert_eq!(
        super::seq_candidate_target(&candidate, false),
        "api.example.com/v1/orders"
    );
    assert_eq!(
        super::seq_candidate_target(&candidate, true),
        "api.example.com/v1/orders?limit=10"
    );
}

#[test]
fn path_cell_rule_badge_centers_icons_with_gap_and_clears_path() {
    use nsh_core::ViewKind;

    #[component]
    fn PathCellBadgeHarness() -> impl IntoElement {
        provide_context(signal(Some(crate::i18n::Lang::En)));
        super::provide_mono_font(false);
        let _ = super::provide_appearance_prefs(crate::config::ThemeMode::System, 100, false);

        let rows = signal(vec![Arc::new(super::RowLine {
            time: "10 ms".into(),
            gap_nanos: 10_000_000,
            clock: "13:13:00.000".into(),
            elapsed: "36.1 s".into(),
            elapsed_nanos: Some(36_100_000_000),
            elapsed_slow: true,
            size: "1 KB".into(),
            size_bytes: 1024,
            rule_marker: "✎⏱".into(),
            rule_summary: "replace, delay".into(),
            ..super::tests_v05::make_row(
                306,
                "test.example.com",
                "/finance-api/online-hall-v2/configs",
            )
        })]);
        let selected = signal(None::<u64>);
        let baseline = signal(None::<u64>);
        let columns = signal(super::ListColumns::from_config(
            &crate::config::Config::default(),
        ));
        let effective_filter = signal(String::new());
        let hover = super::CellHover {
            text: signal(None),
            at: signal(point(px(0.0), px(0.0))),
            intent: stored(None::<Spawned<()>>),
        };

        view().w(px(320.0)).h(px(34.0)).child(super::path_cell(
            rows,
            selected,
            baseline,
            columns,
            effective_filter,
            hover,
            0,
        ))
    }

    let (_core, tree) =
        mount_headless_component::<PathCellBadgeHarness>(Size::new(px(320.0), px(34.0)));
    let canvas_id = tree
        .kinds
        .iter()
        .find_map(|(id, kind)| (*kind == ViewKind::Canvas).then_some(*id))
        .expect("rule badge icon strip canvas");
    let badge_id = tree.parent[&canvas_id];
    let path_id = tree
        .texts
        .iter()
        .find_map(|(id, text)| {
            text.contains("/finance-api/online-hall-v2/configs")
                .then_some(*id)
        })
        .expect("path text node");

    let canvas = tree.abs_frame(canvas_id);
    let badge = tree.abs_frame(badge_id);
    let path = tree.abs_frame(path_id);

    // Width = horizontal padding (5 + 5) + two 12px glyphs separated by 3.5px = 37.5px
    let expected_canvas_w = crate::icon::glyph_strip_width(2, 12.0, 3.5);
    assert!(
        (canvas.size.width.0 - expected_canvas_w).abs() <= 0.5,
        "expected canvas strip width {expected_canvas_w}, got {}",
        canvas.size.width.0
    );
    assert!(
        (badge.size.width.0 - (expected_canvas_w + 10.0)).abs() <= 0.5,
        "expected badge width {}, got {}",
        expected_canvas_w + 10.0,
        badge.size.width.0
    );

    // Both pill and icon canvas must sit vertically centered inside the 34px row cell
    let row_mid_y = 17.0;
    let badge_mid_y = badge.origin.y.0 + badge.size.height.0 / 2.0;
    let canvas_mid_y = canvas.origin.y.0 + canvas.size.height.0 / 2.0;
    assert!(
        (badge_mid_y - row_mid_y).abs() <= 0.5,
        "badge center y={badge_mid_y} must align with row mid y={row_mid_y}"
    );
    assert!(
        (canvas_mid_y - row_mid_y).abs() <= 0.5,
        "icon strip center y={canvas_mid_y} must align with row mid y={row_mid_y}"
    );

    // Path text starts strictly after the badge pill + 6px right margin
    let badge_right = badge.origin.x.0 + badge.size.width.0;
    assert!(
        path.origin.x.0 >= badge_right + 6.0 - 0.5,
        "path x={} overlapped or crowded badge right edge={badge_right}",
        path.origin.x.0
    );
}
