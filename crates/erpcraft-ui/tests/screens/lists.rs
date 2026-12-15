// SPDX-License-Identifier: AGPL-3.0-only
//! Lists: rows drawn and opened, what a table with no rows says while its rows are coming, once
//! a load finished with none, and after a load failed, and what a table with more rows says.

use erpcraft_ui::{BUSY_ID, EMPTY_TABLE_ID, MORE_ROWS_ID, NOTICE_ID, ROW_ID};
use erpcraft_ui_model::{Command, Notice, NoticeLevel, Snapshot, TableContent};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, Role, TestAppContext};

use crate::snapshots::company_list;
use crate::support::{Script, open};

/// The list of companies with no rows, its table in `content`.
fn without_rows(content: TableContent) -> Snapshot {
    let mut snapshot = company_list();
    if let Some(table) = snapshot.table.as_mut() {
        table.rows.clear();
        table.content = content;
    }
    snapshot
}

#[gpui_kit::test]
fn a_list_draws_its_rows_and_a_click_opens_one(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_list()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find((ROW_ID, 0usize)).label(), Some("Acme Ltd"));
        assert_eq!(window.find((ROW_ID, 1usize)).label(), Some("Globex"));
        assert!(window.try_find(EMPTY_TABLE_ID).is_none());
        window.click((ROW_ID, 1usize), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, vec![Command::OpenRow { key: "Globex".to_owned() }]);
}

#[gpui_kit::test]
fn a_list_still_loading_shows_only_that_it_is_working(cx: &mut TestAppContext) {
    let snapshot = Snapshot { busy: true, ..without_rows(TableContent::Loading) };
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BUSY_ID).visible());
        assert!(window.try_find(EMPTY_TABLE_ID).is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_list_loaded_with_no_rows_says_it_is_empty(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(without_rows(TableContent::Empty)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(BUSY_ID).is_none());
        let empty = window.find(EMPTY_TABLE_ID);
        assert_eq!(empty.role(), Some(Role::Status));
        assert_eq!(empty.label(), Some("Nothing here yet."));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_list_whose_load_failed_shows_the_error_and_not_that_it_is_empty(cx: &mut TestAppContext) {
    let unreachable = "The server could not be reached. Check the connection and try again.";
    let notice = Notice { level: NoticeLevel::Error, text: unreachable.to_owned() };
    let snapshot = Snapshot { notice: Some(notice), ..without_rows(TableContent::Failed) };
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let error = window.find(NOTICE_ID);
        assert_eq!(error.role(), Some(Role::Alert));
        assert_eq!(error.label(), Some(unreachable));
        assert!(window.try_find(EMPTY_TABLE_ID).is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_list_with_more_rows_says_so(cx: &mut TestAppContext) {
    let mut snapshot = company_list();
    if let Some(table) = snapshot.table.as_mut() {
        table.has_more = true;
    }
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let more = window.find(MORE_ROWS_ID);
        assert_eq!(more.role(), Some(Role::Status));
        assert_eq!(more.label(), Some("There are more rows to load."));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_list_with_no_more_rows_does_not_say_there_are_more(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(company_list()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(MORE_ROWS_ID).is_none());
    })
    .unwrap();
}
