// SPDX-License-Identifier: MIT
//! Legacy stage pagination and scene-selection behavior on the real runtime.
#![cfg(feature = "ui-test")]

use anima_core::settings::CardsSettings;
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::json;

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn empty_card_page_stops_without_requesting_another_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor().block_on(async { Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let first = executor()
        .block_on(handle.create_card("One", json!({"name": "One"}).to_string()))
        .unwrap();
    executor()
        .block_on(handle.create_card("Two", json!({"name": "Two"}).to_string()))
        .unwrap();
    let page = executor().block_on(handle.cards_page(1, None)).unwrap();
    assert_eq!(page.records.len(), 1);
    let cursor = page
        .next
        .expect("a truncated first page advertises a continuation");
    let selected = first.id.clone();
    executor()
        .block_on(
            handle.update::<CardsSettings>(move |settings| settings.active_card_id = selected),
        )
        .unwrap();
    assert_eq!(
        executor().block_on(handle.delete_card(&first.id)).unwrap(),
        true
    );
    let empty = executor()
        .block_on(handle.cards_page(1, Some(cursor)))
        .unwrap();
    assert!(
        empty.records.is_empty(),
        "a page with no remaining rows selects nothing"
    );
    assert!(empty.next.is_none(), "an empty page must stop paging");
    assert!(
        executor()
            .block_on(handle.card(&first.id))
            .unwrap()
            .is_none(),
        "the selected card is gone"
    );
    assert!(
        executor()
            .block_on(handle.cards())
            .unwrap()
            .iter()
            .all(|card| card.id != first.id),
        "the remaining library contains no deleted selection"
    );
    executor().block_on(runtime.shutdown()).unwrap();
}
