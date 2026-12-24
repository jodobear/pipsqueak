// Additional independent state/paint controls for explicit home replacement.
fn refresh_named_notes() -> Vec<VerifiedEvent> {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as NostrKeys, Kind, Timestamp};
    let keys = [
        NostrKeys::generate(),
        NostrKeys::generate(),
        NostrKeys::generate(),
    ];
    [
        ("A120", 0, 120),
        ("B110", 1, 110),
        ("A100", 0, 100),
        ("C90", 2, 90),
        ("B90", 1, 90),
        ("B70", 1, 70),
    ]
    .into_iter()
    .map(|(text, author, time)| {
        let event = EventBuilder::new(Kind::TextNote, text)
            .custom_created_at(Timestamp::from_secs(time))
            .finalize(&keys[author])
            .unwrap();
        VerifiedEvent::try_from(
            serde_json::from_value::<applecider::event::Event>(
                serde_json::to_value(event).unwrap(),
            )
            .unwrap(),
        )
        .unwrap()
    })
    .collect()
}
#[test]
fn home_refresh_preserves_free_and_preexisting_pinned_arrival_behavior() {
    let rows = notes();
    for pinned in [false, true] {
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&rows[..3]);
        if pinned {
            projection.view.borrow_mut().rebase_selection();
        }
        let anchor = projection
            .view
            .borrow()
            .pages
            .anchor_note()
            .map(|n| n.as_event().id.clone());
        projection.view.borrow_mut().request_refresh();
        assert_eq!(
            projection
                .view
                .borrow()
                .pages
                .anchor_note()
                .map(|n| n.as_event().id.clone()),
            anchor
        );
        projection
            .refresh_update(crate::refresh::Update::Failed(
                1,
                "Refresh failed: held refusal".into(),
            ))
            .unwrap();
        projection.timeline(&page(&rows)).unwrap();
        assert_eq!(
            projection.view.borrow().pages.anchor_note().is_some(),
            pinned
        );
        assert_eq!(
            projection.view.borrow().page.as_ref().unwrap().events.len(),
            if pinned { 3 } else { 4 }
        );
        projection.view.borrow_mut().request_refresh();
        projection
            .refresh_update(crate::refresh::Update::Committed(
                2,
                refresh_selection(&rows, Instant::now() + Duration::from_secs(1)),
                true,
                false,
                Some(page(&rows)),
            ))
            .unwrap();
        assert_eq!(
            projection.view.borrow().pages.anchor_note().is_some(),
            pinned
        );
        assert_eq!(
            projection.view.borrow().page.as_ref().unwrap().events.len(),
            if pinned { 3 } else { 4 }
        );
    }
}
#[test]
fn home_refresh_latest_keyboard_and_mouse_selection_get_canonical_fallback() {
    let rows = refresh_named_notes();
    let initial = [
        rows[0].clone(),
        rows[1].clone(),
        rows[2].clone(),
        rows[4].clone(),
    ];
    let eligible = [rows[1].clone(), rows[4].clone()];
    for mouse in [false, true] {
        let mut projection = Projection::default();
        *projection.view.borrow_mut() = home_for_author(&initial);
        projection.view.borrow_mut().viewport_size = (120, 28);
        projection.view.borrow_mut().request_refresh();
        if mouse {
            let mut view = projection.view.borrow_mut();
            let painted = paint(&view, None, 120, 28);
            let hit = painted
                .hits
                .iter()
                .find(|hit| hit.id == rows[2].as_event().id)
                .unwrap();
            let input = format!("\x1b[<0;{};{}M", hit.start + 1, hit.row + 1);
            let generation = view.generation;
            consume_input(
                input.as_bytes(),
                &mut Keys::default(),
                &mut mouse::Mouse::default(),
                &mut view,
                (120, 28),
                InputFrame {
                    rendered: Some(((120, 28), generation)),
                    pending: false,
                    hits: &painted.hits,
                },
            );
        } else {
            Keys::default().consume(b"jj", &mut projection.view.borrow_mut());
        }
        assert_eq!(
            projection.view.borrow().selected.as_deref(),
            Some(rows[2].as_event().id.as_str())
        );
        assert!(projection.view.borrow().selection_intent.is_none());
        projection
            .refresh_update(crate::refresh::Update::Committed(
                1,
                refresh_selection(&eligible, Instant::now() + Duration::from_secs(1)),
                true,
                false,
                Some(page(&eligible)),
            ))
            .unwrap();
        assert_eq!(
            projection.view.borrow().selected.as_deref(),
            Some(rows[4].as_event().id.as_str())
        );
        assert!(
            projection
                .view
                .borrow()
                .navigation_notice
                .contains("nearest older")
        );
        // A formerly selected author returning must not take the fallback.
        projection
            .timeline(&page(&[rows[2].clone(), rows[4].clone()]))
            .unwrap();
        assert_eq!(
            projection.view.borrow().selected.as_deref(),
            Some(rows[4].as_event().id.as_str())
        );
    }
}
#[test]
fn home_refresh_fallback_uses_full_eligible_snapshot_and_clears_empty_notice() {
    let rows = refresh_named_notes();
    let mut projection = Projection::default();
    *projection.view.borrow_mut() = home_for_author(&[rows[2].clone(), rows[5].clone()]);
    projection.view.borrow_mut().request_refresh();
    // C90 was retained by the owner but not in the previous A/B projection.
    let eligible = [rows[3].clone(), rows[5].clone()];
    projection
        .refresh_update(crate::refresh::Update::Committed(
            1,
            refresh_selection(&eligible, Instant::now() + Duration::from_secs(1)),
            true,
            false,
            Some(page(&eligible)),
        ))
        .unwrap();
    assert_eq!(
        projection.view.borrow().selected.as_deref(),
        Some(rows[3].as_event().id.as_str())
    );
    projection.view.borrow_mut().request_refresh();
    projection
        .refresh_update(crate::refresh::Update::Committed(
            2,
            refresh_selection(&[], Instant::now() + Duration::from_secs(1)),
            true,
            false,
            Some(page(&[])),
        ))
        .unwrap();
    assert!(projection.view.borrow().selected.is_none());
    assert!(
        projection
            .view
            .borrow()
            .navigation_notice
            .contains("no retained notes")
    );
    projection.view.borrow_mut().request_refresh();
    projection
        .refresh_update(crate::refresh::Update::Committed(
            3,
            refresh_selection(&eligible, Instant::now() + Duration::from_secs(1)),
            true,
            false,
            Some(page(&eligible)),
        ))
        .unwrap();
    assert_eq!(
        projection.view.borrow().selected.as_deref(),
        Some(rows[3].as_event().id.as_str())
    );
    assert!(projection.view.borrow().navigation_notice.is_empty());
}
#[test]
fn home_refresh_compact_source_and_attempt_keep_whole_quit_labels() {
    let rows = notes();
    let mut view = home_for_author(&rows);
    view.ended_sources.insert("ws://127.0.0.1:1".into());
    for pending in [false, true] {
        view.refresh_pending = pending;
        view.refresh_failure = if pending {
            ""
        } else {
            "Refresh failed: test refusal"
        }
        .into();
        for (columns, source, outcome) in [
            (
                32,
                "Source ended",
                if pending {
                    "Refresh pending"
                } else {
                    "Refresh failed"
                },
            ),
            (
                20,
                "Source ended",
                if pending { "r pending" } else { "r failed" },
            ),
            (13, "Source ended", if pending { "r ..." } else { "r err" }),
        ] {
            let text = String::from_utf8(frame(&view, columns, 10)).unwrap();
            assert!(
                text.contains(source) && text.contains(outcome) && text.contains("q quit"),
                "{columns}: {text}"
            );
        }
    }
}
#[tokio::test(start_paused = true)]
async fn home_refresh_early_key_refuses_without_sticking_behind_frame_gate() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let mut config = Config::parse(
        ["--home", AUTHOR, "--relay", &url, "--timeout-ms", "1000"].map(str::to_owned),
    )
    .unwrap();
    config.home_authors = Some(vec![AUTHOR.into()]);
    config.home_deadline = Some(Instant::now() + Duration::from_secs(1));
    let projection = Projection::default();
    *projection.view.borrow_mut() = home_for_author(&notes());
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    projection.view.borrow_mut().ui_sender = Some(tx);
    *projection.ui_commands.borrow_mut() = Some(rx);
    projection.view.borrow_mut().request_refresh();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let (_, close) = tokio::sync::oneshot::channel();
    let mut output = projection.clone();
    let runtime = crate::run_inner(
        config,
        crate::Recovered {
            store: EventStore::new(),
            gaps: None,
        },
        &mut output,
        async {
            let _ = stopped.await;
            Ok(())
        },
        close,
        std::future::pending(),
    );
    tokio::pin!(runtime);
    loop {
        tokio::select! {
            result = &mut runtime => panic!("runtime exited before explicit stop: {}", result.is_ok()),
            () = projection.changed.notified() => if !projection.view.borrow().refresh_pending { break; },
        }
    }
    assert!(
        projection
            .view
            .borrow()
            .refresh_failure
            .contains("initial feed frame")
    );
    stop.send(()).unwrap();
    runtime.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(1), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test(start_paused = true)]
async fn home_refresh_empty_startup_has_no_second_frame_admission_cutoff() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let mut config = Config::parse(
        ["--home", AUTHOR, "--relay", &url, "--timeout-ms", "1000"].map(str::to_owned),
    )
    .unwrap();
    config.home_authors = Some(vec![]);
    config.home_deadline = Some(Instant::now() + Duration::from_secs(1));
    let (_, close) = tokio::sync::oneshot::channel();
    let mut output = Projection::default();
    let (_, rx) = tokio::sync::mpsc::channel(256);
    *output.ui_commands.borrow_mut() = Some(rx);
    crate::run_inner(
        config,
        crate::Recovered {
            store: EventStore::new(),
            gaps: None,
        },
        &mut output,
        async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Ok(())
        },
        close,
        async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(1), listener.accept())
            .await
            .is_err()
    );
}

#[test]
fn home_refresh_retains_selection_or_fallback_beyond_newest_fifty() {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys as NostrKeys, Kind, Timestamp};
    let rows = refresh_named_notes();
    let key = NostrKeys::generate();
    let newer = (0..55)
        .map(|n| {
            let event = EventBuilder::new(Kind::TextNote, format!("newly eligible {n}"))
                .custom_created_at(Timestamp::from_secs(200 + n))
                .finalize(&key)
                .unwrap();
            VerifiedEvent::try_from(
                serde_json::from_value::<applecider::event::Event>(
                    serde_json::to_value(event).unwrap(),
                )
                .unwrap(),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    for count in [49, 50, 55] {
        for retained in [false, true] {
            let mut projection = Projection::default();
            *projection.view.borrow_mut() = home_for_author(&[rows[2].clone(), rows[5].clone()]);
            projection.view.borrow_mut().request_refresh();
            let expected = if retained { &rows[2] } else { &rows[4] };
            let eligible = newer[..count]
                .iter()
                .cloned()
                .chain([expected.clone(), rows[5].clone()])
                .collect::<Vec<_>>();
            let mut store = EventStore::new();
            for note in &eligible {
                store.insert(note.clone(), None, u64::MAX);
            }
            let snapshot = store.timeline(
                &Filter::default(),
                Capacity::new(crate::STORE_EVENTS).unwrap(),
            );
            assert!(snapshot.events.len() > 50);
            projection
                .refresh_update(crate::refresh::Update::Committed(
                    1,
                    refresh_selection(&eligible, Instant::now() + Duration::from_secs(1)),
                    true,
                    false,
                    Some(snapshot),
                ))
                .unwrap();
            let view = projection.view.borrow();
            assert_eq!(
                view.selected.as_deref(),
                Some(expected.as_event().id.as_str()),
                "{count} retained={retained}"
            );
            assert!(
                view.page
                    .as_ref()
                    .unwrap()
                    .events
                    .iter()
                    .any(|note| note.as_event().id == expected.as_event().id)
            );
            assert_eq!(view.pages.start > 0, count >= 50);
            if !retained {
                assert!(view.navigation_notice.contains("nearest older"));
            }
        }
    }
}
#[test]
fn home_refresh_first_ordinary_note_clears_only_its_stale_empty_notice() {
    let rows = refresh_named_notes();
    let mut projection = Projection::default();
    *projection.view.borrow_mut() = home_for_author(&[rows[2].clone()]);
    projection.view.borrow_mut().request_refresh();
    projection
        .refresh_update(crate::refresh::Update::Committed(
            1,
            refresh_selection(&[rows[5].clone()], Instant::now() + Duration::from_secs(1)),
            true,
            false,
            Some(page(&[])),
        ))
        .unwrap();
    assert!(
        projection
            .view
            .borrow()
            .navigation_notice
            .contains("no retained notes")
    );
    projection.timeline(&page(&[rows[5].clone()])).unwrap();
    assert_eq!(
        projection.view.borrow().selected.as_deref(),
        Some(rows[5].as_event().id.as_str())
    );
    assert!(projection.view.borrow().navigation_notice.is_empty());
    projection.view.borrow_mut().home = None;
    projection.view.borrow_mut().selected = None;
    projection.view.borrow_mut().navigation_notice = "selection evicted · no retained notes".into();
    projection.timeline(&page(&[rows[5].clone()])).unwrap();
    assert!(
        projection
            .view
            .borrow()
            .navigation_notice
            .contains("no retained notes")
    );
}
#[test]
fn home_refresh_healthy_tiny_and_two_row_failure_keeps_quit_and_attempt() {
    let rows = notes();
    let mut view = home_for_author(&rows);
    for ended in [false, true] {
        if ended {
            view.ended_sources.insert("ws://127.0.0.1:1".into());
        }
        for pending in [false, true] {
            view.refresh_pending = pending;
            view.refresh_failure = if pending {
                ""
            } else {
                "Refresh failed: refused"
            }
            .into();
            for full_note in [false, true] {
                view.full_note = full_note;
                for (columns, lines) in [(80, 2), (32, 2), (20, 2), (13, 2), (13, 8)] {
                    let text = String::from_utf8(frame(&view, columns, lines)).unwrap();
                    assert!(
                        text.contains("q quit"),
                        "{columns}x{lines} full={full_note}: {text}"
                    );
                    if ended && columns == 13 && lines == 2 {
                        assert!(
                            text.contains(if pending {
                                "q quit E r…"
                            } else {
                                "q quit E r!"
                            }),
                            "{text}"
                        );
                    } else if ended && columns == 20 && lines == 2 {
                        assert!(
                            text.contains(if pending {
                                "ended r ... q quit"
                            } else {
                                "ended r err q quit"
                            }),
                            "{text}"
                        );
                    } else {
                        assert!(
                            text.contains(if pending { "pending" } else { "failed" })
                                || text.contains(if pending { "r ..." } else { "r err" }),
                            "{columns}x{lines}: {text}"
                        );
                    }
                    if ended && lines == 8 {
                        assert!(text.contains("Source ended"));
                    }
                }
            }
        }
    }
    view.home = None;
    view.refresh_pending = false;
    view.refresh_failure.clear();
    view.ended_sources.clear();
    assert!(shortcuts(&view, &view, 79).contains("Full note"));
    assert!(!shortcuts(&view, &view, 79).contains("r err"));
}
