use crate::ConversationState as G;
use crate::*;

pub(super) fn install(ui: &AppWindow, actions: &Runtime) {
    global_callback!(ui, actions, G, on_clear_history, |ui, d, id, period| {
        let chat = ChatId(id.to_string());
        if d.state.selected.as_ref() != Some(&chat) || !d.state.chats.contains_key(&chat) {
            return;
        }
        let now = chrono::Utc::now();
        let before_ms = match period {
            HistoryPeriod::OneWeek => (now - chrono::Duration::weeks(1)).timestamp_millis(),
            HistoryPeriod::ThreeMonths => (now - chrono::Months::new(3)).timestamp_millis(),
            HistoryPeriod::SixMonths => (now - chrono::Months::new(6)).timestamp_millis(),
            HistoryPeriod::OneYear => (now - chrono::Months::new(12)).timestamp_millis(),
            HistoryPeriod::TwoYears => (now - chrono::Months::new(24)).timestamp_millis(),
            HistoryPeriod::All => now.timestamp_millis() + 1,
        };
        d.history.reset_for_chat();
        d.state.window_anchor = Anchor::Latest;
        d.state.unread_divider = None;
        let g = ui.global::<G>();
        g.set_return_visible(false);
        g.set_highlight_message("".into());
        g.set_history_selection("".into());
        d.sender.send(Intent::ClearHistory { chat, before_ms });
    });
    global_callback!(ui, actions, G, on_react, |ui, d, id, kind| {
        let g = ui.global::<G>();
        if let Some(key) = super::message_key(&id) {
            g.set_reaction_error_id("".into());
            d.sender.send(Intent::React {
                key,
                kind: kind as u32,
            });
        }
    });
    global_callback!(ui, actions, G, on_cancel_reaction, |ui, d, id| {
        if let Some(key) = super::message_key(&id) {
            ui.global::<G>().set_reaction_error_id("".into());
            d.sender.send(Intent::CancelReaction(key));
        }
    });
    global_callback!(ui, actions, G, on_retry_message, |_ui, d, id| {
        let Some(key) = super::message_key(&id) else {
            return;
        };
        d.sender.send(Intent::Retry(key));
    });
    global_callback!(ui, actions, G, on_resolve_recovery, |ui, d, action| {
        let g = ui.global::<G>();
        let id = g.get_recovery_id();
        let Some(key) = super::message_key(&id) else {
            return;
        };
        let kind = g.get_recovery_kind();
        g.set_recovery_kind(RecoveryKind::None);
        if action == RecoveryAction::Cancel || kind == RecoveryKind::Unsend {
            ui.invoke_focus_history();
        }
        if action == RecoveryAction::Unsend {
            g.set_unsend_feedback_id("".into());
            d.sender.send(Intent::Unsend(key));
        }
        if action == RecoveryAction::Replace {
            d.sender.send(Intent::Copy(key));
            ui.invoke_focus_composer();
        }
        if action == RecoveryAction::Append {
            let Some(m) = d.state.messages.get(&key) else {
                return;
            };
            d.state.composer = format!(
                "{}\n{}",
                ui.global::<ComposerState>().get_draft(),
                m.body.as_text()
            );
            ui.global::<ComposerState>()
                .set_draft(d.state.composer.clone().into());
            d.capture_draft(&ui);
            ui.invoke_restore_editor(d.state.composer.len() as i32, d.state.composer.len() as i32);
            ui.invoke_focus_composer();
        }
    });
    global_callback!(ui, actions, G, on_recover_message, |ui, d, id| {
        let g = ui.global::<G>();
        let Some(key) = super::message_key(&id) else {
            return;
        };
        if ui.global::<ComposerState>().get_draft().is_empty() {
            d.sender.send(Intent::Copy(key));
        } else {
            g.set_recovery_id(id);
            g.set_recovery_kind(RecoveryKind::Edit);
        }
    });
    global_callback!(ui, actions, G, on_discard_message, |_ui, d, id| {
        let Some(key) = super::message_key(&id) else {
            return;
        };
        d.sender.send(Intent::Discard(key));
    });
    global_callback!(ui, actions, G, on_read_state_changed, |ui, d| {
        d.observe_reading(&ui);
    });

    global_callback!(ui, actions, G, on_jump_message, |ui, d, id| {
        let Ok(server_id) = ServerId::new(id.to_string()) else {
            return;
        };
        let target = d.state.reply_target(&server_id).map(|m| m.key);
        if let Some(key) = target {
            d.jump_to_message(&ui, key);
        } else if let Some(chat) = d.state.selected.clone() {
            let id = server_id;
            d.history.jump_target = Some(id.clone());
            d.sender.send(Intent::Page {
                chat,
                kind: PageKind::Around { id },
            });
        }
    });
    global_callback!(ui, actions, G, on_return_to_message, |ui, d| {
        let g = ui.global::<G>();
        d.history.jump_target = None;
        if let Some((key, offset)) = d.history.return_anchor.take() {
            // The origin is kept below the top cover, which may have changed.
            d.history.jump_to(key, offset - g.get_reading().visible_top);
            g.set_following(false);
            g.set_return_visible(false);
            g.set_highlight_message("".into());
            let intent = d.state.subscribe_window(Anchor::Key(key), 80, 80);
            d.sender.send(intent);
        }
    });
    global_callback!(ui, actions, G, on_latest_request, |ui, d| {
        let g = ui.global::<G>();
        d.history.jump_target = None;
        g.set_return_visible(false);
        g.set_highlight_message("".into());
        d.history.return_anchor = None;
        d.history.opening_history = false;
        if !matches!(d.state.window_anchor, Anchor::Latest) {
            d.history.latest_requested = true;
            d.history.restore_anchor = None;
            d.history.paging_anchor = None;
            d.history.requested_gaps.clear();
            let intent = d.state.subscribe_window(Anchor::Latest, 80, 0);
            d.sender.send(intent);
            g.set_following(true);
        }
    });
    global_callback!(ui, actions, G, on_row_geometry, |ui, d, k, id, y, h| {
        match k {
            HistoryRowKind::Unread => d.history.divider_top = Some(y),
            HistoryRowKind::Gap | HistoryRowKind::Message => {
                let id = if k == HistoryRowKind::Gap {
                    id.strip_prefix("gap-").unwrap_or("")
                } else {
                    &id
                };
                let Some(key) = super::message_key(id) else {
                    return;
                };
                let geometry = if k == HistoryRowKind::Gap {
                    &mut d.history.gap_geometry
                } else {
                    &mut d.history.geometry
                };
                geometry.insert(key, (y, h));
            }
        }
        // Row geometry can change without changing the viewport (opening and restoring anchors).
        d.observe_reading(&ui);
    });
    global_callback!(ui, actions, G, on_history_scrolled, |ui, d| {
        let g = ui.global::<G>();
        let geometry = g.get_reading();
        let flushed = if !geometry.dragging {
            d.history.virtual_scroll.finish_seek_if_moved(geometry.y);
            d.history.virtual_scroll.flush_dirty()
        } else {
            None
        };
        publish_scroll(&ui, d, flushed);
        for intent in reading::page_older(&mut d.history, &mut d.state, geometry) {
            d.sender.send(intent);
        }
    });
    global_callback!(
        ui,
        actions,
        G,
        on_virtual_row_height,
        |ui, d, index, height| {
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let dragging = ui.global::<G>().get_reading().dragging;
            let total = d
                .history
                .virtual_scroll
                .record_height(index, height, dragging);
            publish_scroll(&ui, d, total);
        }
    );
    global_callback!(
        ui,
        actions,
        G,
        on_virtual_top_enter,
        |ui, d, index, offset, height| {
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let dragging = ui.global::<G>().get_reading().dragging;
            let total = d
                .history
                .virtual_scroll
                .top_enter(index, offset, height, dragging);
            publish_scroll(&ui, d, total);
        }
    );
    global_callback!(
        ui,
        actions,
        G,
        on_virtual_row_offset,
        |ui, d, index, viewport_y| {
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            if d.history.virtual_scroll.row_offset(index, viewport_y) {
                publish_scroll(&ui, d, None);
            }
        }
    );
    global_callback!(ui, actions, G, on_history_scrub, |ui, d, ratio| {
        let g = ui.global::<G>();
        let reading = g.get_reading();
        let extent = g.get_reading_viewport().extent;
        if let Some(action) = d.history.virtual_scroll.scrub(
            ratio,
            reading.height,
            g.get_history_y(),
            extent + reading.height,
        ) {
            match action {
                crate::history_scroll::ScrubAction::SetOffset(y) => g.set_history_y(y),
                crate::history_scroll::ScrubAction::SeekRow(row) => ui.invoke_history_seek_row(row),
            }
        }
    });
}

pub(crate) fn publish_scroll(ui: &AppWindow, d: &Desktop, new_total: Option<f32>) {
    let g = ui.global::<G>();
    if let Some(total) = new_total {
        g.set_scroll_total(total);
    }
    if g.get_history_virtual() {
        let reading = g.get_reading();
        let extent = g.get_reading_viewport().extent;
        let ratio = d.history.virtual_scroll.ratio(
            reading.height,
            reading.y,
            extent + reading.height,
            g.get_following(),
        );
        g.set_scroll_ratio(ratio);
    }
}
